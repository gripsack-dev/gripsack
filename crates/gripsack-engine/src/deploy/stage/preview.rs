//! Spec: docs/spec/deploy.md
//!
//! `grip plan`: observe and decide, and perform nothing.

use super::super::generation::{Generation, Mode, Slot};
use super::super::hooks::{DueHook, HookDueReason};
use super::super::keys::View;
use super::super::observe::{self, Directories};
use super::super::origins::Origins;
use super::super::{DeployError, commit, hooks, read_generation};
use super::clear::{Cleared, Crossing};
use super::decide::{
    Consent, Decided, Preview, ReadObserved, Reason, RollbackPreview, ledger, place, previewed,
    seen_read,
};
use super::patch::entered;
use super::plan::{CopyAliases, Planned, PreviewPlan, copy_aliases};
use super::present::{missing, missing_deployable};
use super::publish::ToolCopyOrigin;
use super::reasons::diff_reasons;
use crate::port::{FsRead, Name};
use crate::workspace;
use gripsack_kernel::deploy::{self as kernel, Action, Live};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

/// `grip plan`: observe every destination of the current generation and of
/// the plan, and decide; nothing is written, so nothing is probed. Where a
/// file reads `0777`, as every file does on a filesystem that keeps no
/// permission bits, the destination is decided both ways: when the two
/// differ it is marked `unprobed` and shows what `apply` does on such a
/// filesystem, where files are compared by their bytes (#416, D-0076).
///
/// # Errors
///
/// `E0518` for something in the way; what the port refuses.
pub fn preview<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    planned: &Planned,
) -> Result<Preview, DeployError> {
    compare(
        fs,
        state,
        home,
        &planned.generation,
        &copy_aliases(planned),
        &planned.tool_copies,
    )
}

impl PreviewPlan {
    /// Compare the planned generation with the home without publishing it.
    ///
    /// # Errors
    ///
    /// The same observation failures as [`preview`].
    pub fn preview<F: FsRead>(
        &self,
        fs: &F,
        state: &Path,
        home: &Path,
    ) -> Result<Preview, DeployError> {
        compare(
            fs,
            state,
            home,
            &self.generation,
            &self.aliases,
            &self.tool_copies,
        )
    }
}

fn compare<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    to: &Generation,
    aliases: &CopyAliases,
    tool_copies: &BTreeMap<String, ToolCopyOrigin>,
) -> Result<Preview, DeployError> {
    let dirs = Directories::new(false);
    let recorded = recorded(fs, state)?;
    let current = recorded.current;
    let cleared = Crossing {
        fs,
        dirs: &dirs,
        home,
        state,
        origins: &recorded.origins,
        consent: &Consent::default(),
        modeless: &recorded.modeless,
    }
    .clear(recorded.had.as_ref(), to)?;
    let mut observing = Observing {
        fs,
        dirs: &dirs,
        home,
        state,
        modeless: &recorded.modeless,
        origins: &recorded.origins,
        cleared: &cleared,
        unprobed: Vec::new(),
    };
    let mut decided = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();
    for slot in &to.slots {
        let from = recorded
            .had
            .as_ref()
            .and_then(|generation| generation.slot(&slot.destination));
        let (mut item, staged) = observing.entering(slot, from, aliases)?;
        item.tool_copy = tool_copies.get(&staged.destination).cloned();
        decided.push(item);
        slots.push(staged);
    }
    if let Some(had) = &recorded.had {
        for slot in &had.slots {
            if to.slot(&slot.destination).is_some() {
                continue;
            }
            decided.push(observing.leaving(slot)?);
        }
    }
    let mut unprobed = observing.unprobed;
    unprobed.sort();
    decided.sort_by(|a, b| a.destination.cmp(&b.destination));
    let staged = Generation {
        slots,
        ..to.clone()
    };
    let same = current.as_ref().is_some_and(|current| *current == staged);
    let reasons = if same {
        Vec::new()
    } else {
        explain(current.as_ref(), &staged, &mut decided)
    };
    let missing_objects = if same {
        current
            .as_ref()
            .map(|current| missing_deployable(fs, state, current))
            .transpose()?
            .unwrap_or(false)
    } else {
        false
    };
    let actions: Vec<Action> = decided.iter().map(|item| item.action).collect();
    let repair = same && kernel::settle(&actions, missing_objects) == kernel::Settle::Repair;
    let due = due_hooks(fs, &staged, repair, recorded.hooks.as_ref())?;
    Ok(Preview {
        env: to.env.clone(),
        decided,
        same,
        pending: recorded.pending,
        missing_objects,
        due,
        unprobed,
        reasons,
    })
}

/// What the state directory says before anything is compared.
struct Recorded<D> {
    /// The current generation as it is left ([`Origins::left`]).
    had: Option<Generation>,
    /// The current generation, with the origins of its paths.
    current: Option<Generation>,
    pending: bool,
    hooks: Option<D>,
    /// The directories recorded as keeping no permission bits.
    modeless: BTreeSet<PathBuf>,
    origins: Origins,
}

fn recorded<F: FsRead>(fs: &F, state: &Path) -> Result<Recorded<F::Dir>, DeployError> {
    let nothing = || Recorded {
        current: None,
        pending: false,
        hooks: None,
        modeless: BTreeSet::new(),
        had: None,
        origins: Origins::default(),
    };
    let mut reached = match workspace::reach(fs, state) {
        Ok(reached) => reached,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(nothing()),
        Err(error) => return Err(error.into()),
    };
    let Some(dir) = reached.dirs.pop() else {
        return Ok(nothing());
    };
    let phase = super::super::phase(fs, &dir)?;
    let (current, pending) = match phase {
        super::super::Phase::Settled { current } => (current, false),
        super::super::Phase::Converging { to, .. } => (Some(to), true),
    };
    let open = |name: &str| -> io::Result<Option<F::Dir>> {
        match fs.open_dir(&dir, &Name::new(name)?) {
            Ok(found) => Ok(Some(found)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    };
    let modeless = observe::read_modeless(fs, &dir)?;
    let generations = open("generations")?;
    let written = match (current, &generations) {
        (Some(number), Some(generations)) => Some(read_generation(fs, generations, number)?),
        _ => None,
    };
    let origins = Origins::of(fs, &dir, written.as_ref())?;
    Ok(Recorded {
        had: written.clone().map(|written| origins.left(written)),
        current: written.map(|written| origins.joined(written)),
        pending,
        hooks: open("hooks")?,
        modeless,
        origins,
    })
}

/// The observation of each destination for a preview.
struct Observing<'a, F: FsRead> {
    fs: &'a F,
    dirs: &'a Directories<F::Dir>,
    home: &'a Path,
    state: &'a Path,
    modeless: &'a BTreeSet<PathBuf>,
    origins: &'a Origins,
    cleared: &'a Cleared,
    /// The directories in doubt, each once.
    unprobed: Vec<PathBuf>,
}

impl<F: FsRead> Observing<'_, F> {
    fn doubt(&mut self, resolved: PathBuf) {
        if !self.unprobed.contains(&resolved) {
            self.unprobed.push(resolved);
        }
    }

    /// A destination of the plan, and the slot it would be staged with.
    fn entering(
        &mut self,
        slot: &Slot,
        from: Option<&Slot>,
        aliases: &CopyAliases,
    ) -> Result<(Decided, Slot), DeployError> {
        let from_entry = from.map(Slot::entry);
        let held = || ledger(self.origins, from.is_some(), &slot.destination);
        let place = place(slot, self.home, self.state)?;
        let ReadObserved {
            live,
            modeless,
            regular_file,
        } = if self.cleared.is_empty(&slot.destination) {
            ReadObserved::ABSENT
        } else {
            seen_read(self.fs, self.dirs, &place, View::entering(from, slot))?
        };
        let (mut action, mut staged) = previewed(slot, from_entry.as_ref(), held(), &live, aliases);
        let mut modes = differing_modes(&live, action, slot, &staged);
        let mut differs = false;
        let mut best_effort = false;
        if let Some((modeless, resolved)) = modeless {
            if self.modeless.contains(&resolved) {
                best_effort = true;
                (action, staged) = previewed(slot, from_entry.as_ref(), held(), &modeless, aliases);
                modes = differing_modes(&modeless, action, slot, &staged);
            } else {
                self.doubt(resolved);
                let (other, other_slot) =
                    previewed(slot, from_entry.as_ref(), held(), &modeless, aliases);
                differs = other != action;
                best_effort = differs;
                (action, staged) = (other, other_slot);
            }
        }
        if slot.mode == Mode::Patch {
            let empty = self.cleared.is_empty(&slot.destination);
            staged = entered(self.fs, self.dirs, &place, empty, (from, slot))?;
        }
        let managed = from.is_some();
        let link_replaced_by_file = from
            .is_some_and(|prev| matches!(prev.mode, Mode::Link | Mode::Whole))
            && matches!(action, Action::Drift)
            && regular_file;
        let decided = Decided {
            destination: staged.destination.clone(),
            mode: staged.mode,
            managed,
            link_replaced_by_file,
            best_effort,
            modes,
            action,
            unprobed: differs,
            tool_copy: None,
            content_changed: false,
        };
        Ok((decided, staged))
    }

    /// A destination only the current generation has.
    fn leaving(&mut self, slot: &Slot) -> Result<Decided, DeployError> {
        let place = place(slot, self.home, self.state)?;
        let ReadObserved {
            live,
            modeless,
            regular_file,
        } = seen_read(self.fs, self.dirs, &place, View::leaving(slot))?;
        let entry = slot.entry();
        let mut action = kernel::decide(Some(&entry), None, &live);
        let mut differs = false;
        let mut best_effort = false;
        if let Some((modeless, resolved)) = modeless {
            if self.modeless.contains(&resolved) {
                best_effort = true;
                action = kernel::decide(Some(&entry), None, &modeless);
            } else {
                self.doubt(resolved);
                let other = kernel::decide(Some(&entry), None, &modeless);
                differs = other != action;
                best_effort = differs;
                action = other;
            }
        }
        let link_replaced_by_file = matches!(slot.mode, Mode::Link | Mode::Whole)
            && matches!(action, Action::Drift)
            && regular_file;
        Ok(Decided {
            destination: slot.destination.clone(),
            mode: slot.mode,
            managed: true,
            link_replaced_by_file,
            best_effort,
            modes: None,
            action,
            unprobed: differs,
            tool_copy: None,
            content_changed: false,
        })
    }
}

/// The observed bits and the entry's, when something is done and they differ.
fn differing_modes(live: &Live, action: Action, slot: &Slot, staged: &Slot) -> Option<(u16, u16)> {
    match live {
        Live::Node { perm, .. } if !matches!(action, Action::Nothing) => {
            let wants = kernel::bits(slot.exec, staged.private);
            (*perm != wants).then_some((*perm, wants))
        }
        _ => None,
    }
}

/// The reasons `to` differs from `from`, marking each decided destination whose
/// content changed behind a stable link.
fn explain(from: Option<&Generation>, to: &Generation, decided: &mut [Decided]) -> Vec<Reason> {
    let non_nothing: BTreeSet<&str> = decided
        .iter()
        .filter(|item| !matches!(item.action, Action::Nothing))
        .map(|item| item.destination.as_str())
        .collect();
    let reasons = diff_reasons(from, to, &non_nothing);
    let content_dests: BTreeSet<&str> = reasons
        .iter()
        .filter_map(|reason| match reason {
            Reason::Content { destination, .. } => Some(destination.as_str()),
            Reason::Command { .. }
            | Reason::Tool(_)
            | Reason::Hook(_)
            | Reason::Env(_)
            | Reason::Environment { .. }
            | Reason::Mirrors
            | Reason::Bin
            | Reason::Record => None,
        })
        .collect();
    for item in decided {
        item.content_changed = content_dests.contains(item.destination.as_str());
    }
    reasons
}

fn due_hooks<F: FsRead>(
    fs: &F,
    staged: &Generation,
    repair: bool,
    hooks_dir: Option<&F::Dir>,
) -> Result<Vec<DueHook>, DeployError> {
    let all = |reason: HookDueReason| {
        staged
            .hooks
            .iter()
            .map(|hook| DueHook {
                name: hook.name.clone(),
                reason: reason.clone(),
            })
            .collect()
    };
    Ok(if repair {
        // Repair converges from no generation and forgets prior hook records,
        // so every hook of the generation runs again (#789, D-0113).
        all(HookDueReason::Repair)
    } else {
        match hooks_dir {
            Some(dir) => hooks::due(fs, dir, staged)?,
            None => all(HookDueReason::Unrecorded),
        }
    })
}

/// Preview rolling back to retained generation `to` (or the one before
/// `current` when `to` is `None`), without opening the workspace or writing
/// anything (`#794`, `CLI-16`).
///
/// # Errors
///
/// `E0502` / `E0514` for state format; `E0503` when no target generation
/// exists; `E0508` when an object the target names is absent from the store;
/// `E0518` for something in the way; `E0509` for port failures.
pub fn preview_rollback<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    to: Option<u64>,
) -> Result<RollbackPreview, DeployError> {
    let dir = match workspace::reach(fs, state) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => {
                return Err(match to {
                    Some(n) => DeployError::NoSuchGeneration(n),
                    None => DeployError::NoEarlierGeneration,
                });
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(match to {
                Some(n) => DeployError::NoSuchGeneration(n),
                None => DeployError::NoEarlierGeneration,
            });
        }
        Err(error) => return Err(error.into()),
    };
    crate::state::check(fs, &dir)?;
    let phase = super::super::phase(fs, &dir)?;
    let current = match phase {
        super::super::Phase::Converging { to: pending_to, .. } => {
            // An unfinished convergence is reported as `plan` reports it, and
            // nothing is predicted past it.
            return Ok(RollbackPreview {
                from: Some(pending_to),
                target: to.unwrap_or(pending_to),
                preview: Preview {
                    env: None,
                    decided: Vec::new(),
                    same: true,
                    pending: true,
                    missing_objects: false,
                    due: Vec::new(),
                    unprobed: Vec::new(),
                    reasons: Vec::new(),
                },
            });
        }
        super::super::Phase::Settled { current } => current,
    };
    let generations = match fs.open_dir(&dir, &Name::new("generations").map_err(io::Error::from)?) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(match to {
                Some(n) => DeployError::NoSuchGeneration(n),
                None => DeployError::NoEarlierGeneration,
            });
        }
        Err(error) => return Err(error.into()),
    };
    let numbers = commit::numbers(fs, &generations)?;
    let target = match to {
        Some(number) => number,
        None => {
            let cur = current.unwrap_or(0);
            numbers
                .iter()
                .copied()
                .filter(|number| *number < cur)
                .max()
                .ok_or(DeployError::NoEarlierGeneration)?
        }
    };
    if !numbers.contains(&target) {
        return Err(DeployError::NoSuchGeneration(target));
    }
    let target_gen = read_generation(fs, &generations, target)?;
    if let Some(object) = missing(fs, state, &target_gen)? {
        return Err(DeployError::MissingObject {
            generation: target,
            object,
        });
    }
    let preview = compare(
        fs,
        state,
        home,
        &target_gen,
        &CopyAliases::default(),
        &BTreeMap::new(),
    )?;
    Ok(RollbackPreview {
        from: current,
        target,
        preview,
    })
}
