//! Spec: docs/spec/deploy.md
//!
//! Observing a destination and deciding what it needs.

use super::super::generation::{self, Admission, Displaced, Mode, Slot};
use super::super::hooks::DueHook;
use super::super::keys::View;
use super::super::observe::{self, Bits, Directories, Place};
use super::super::origins::Origins;
use super::plan::CopyAliases;
use super::publish::ToolCopyOrigin;
use crate::port::{Fs, FsRead, ObjectKind};
use gripsack_kernel::deploy::{self as kernel, Action, Entry, Held, Kept, Live};
use std::io;
use std::path::{Path, PathBuf};

/// What the ledger says of a destination: nothing when the current
/// generation does not have it, whatever an abandoned switch left there.
#[tauten::pure]
pub(super) fn ledger(origins: &Origins, managed: bool, destination: &str) -> Held {
    if managed {
        origins.held(destination)
    } else {
        Held::Never
    }
}

/// The right to replace exactly what stands there, stored as `kept`.
#[tauten::pure]
pub(super) fn admitted(live: &Live, kept: &Kept) -> Option<Admission> {
    let Live::Node { object, perm } = live else {
        return None;
    };
    let observed = Displaced {
        object: generation::sha(object),
        perm: *perm,
    };
    Some(Admission::new(observed, Displaced::of(kept)))
}

/// The private bit of a copy that is admitted over what stands there, and
/// that object.
#[tauten::pure]
pub(super) fn admission(
    slot: &Slot,
    first: bool,
    live: &Live,
    takeover: bool,
    aliases: &CopyAliases,
) -> Option<(bool, Displaced)> {
    if slot.mode != Mode::Copy {
        return None;
    }
    let alternate = aliases.get(&slot.object)?;
    let Live::Node { object, perm } = live else {
        return None;
    };
    let object = generation::sha(object);
    let same = object == slot.object || object == *alternate;
    let private = kernel::copy_admission(first, same, takeover, *perm, slot.exec, slot.private)?;
    Some((
        private,
        Displaced {
            object,
            perm: *perm,
        },
    ))
}

/// What `--take-over` consents to: every drifted destination, or these.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Consent {
    pub all: bool,
    /// Destinations as the manifest writes them, or absolute paths.
    pub paths: Vec<String>,
}

impl Consent {
    pub(super) fn covers(&self, place: &Place, destination: &str) -> bool {
        self.all
            || self
                .paths
                .iter()
                .any(|path| path == destination || Path::new(path) == place.path)
    }
}

/// A destination where a foreign object stands and nothing consented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drifted {
    pub destination: String,
    pub path: PathBuf,
    /// What stands there has the entry's bytes, or its link's target, and
    /// differs only by the executable or the private bit (D-0037).
    pub bits_only: bool,
    /// The keys of a patch that hold someone else's values.
    pub keys: Vec<String>,
}

/// What a destination is decided to need, as `plan` and `status` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    pub destination: String,
    pub mode: Mode,
    pub action: Action,
    /// Whether the current generation already manages this destination
    /// (`false` distinguishes a foreign unmanaged occupant from drift, `#325`).
    pub managed: bool,
    /// A managed link whose live occupant is now a regular file (`#325`).
    pub link_replaced_by_file: bool,
    /// Whether the destination sits on a filesystem without permission bits
    /// (recorded or unprobed; `#325`, `#416`).
    pub best_effort: bool,
    /// Observed mode and entry's default mode, not a filesystem diagnosis.
    pub modes: Option<(u16, u16)>,
    /// The destination's directory may keep no permission bits and `plan`,
    /// which writes nothing, could not probe it; the action differs by
    /// whether it does. `action` is the one `apply` takes where it keeps
    /// none: files compared by their bytes.
    pub unprobed: bool,
    /// Present for a destination copied out of a tool tree (`#711`).
    pub tool_copy: Option<ToolCopyOrigin>,
    /// True when `action` is `Nothing` and the object behind a stable link
    /// differs from the current generation (`#793`).
    pub content_changed: bool,
}

/// One reason a new generation (or rollback) differs from the current one
/// (`docs/rfcs/2026-12-18-plan-reasons-and-rollback-preview.md`, `#793`, `#794`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A destination whose action is `nothing` and whose object differs.
    Content { destination: String, mode: Mode },
    /// A command link whose tool's tree differs.
    Command { command: String, tool: String },
    /// A tool whose tree differs and that no listed `Command` belongs to.
    Tool(String),
    /// A hook added, removed, or whose retained record differs.
    Hook(String),
    /// An environment variable added, removed, or changed (never its value).
    Env(String),
    /// The generation is for a different environment than the current one.
    Environment { from: String, to: String },
    /// The download mirror rules differ.
    Mirrors,
    /// The command directory differs.
    Bin,
    /// Something else in the generation record differs.
    Record,
}

/// What `grip plan` shows: every destination with its action, whether the
/// manifest equals the current one, the reasons for a new generation, and the
/// hooks that are due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub env: Option<String>,
    pub decided: Vec<Decided>,
    pub same: bool,
    pub pending: bool,
    /// The current generation lacks at least one deployable store object (`#575`).
    pub missing_objects: bool,
    pub due: Vec<DueHook>,
    /// The directories where a file reads `0777`, as on a filesystem that
    /// keeps no permission bits: `apply` probes them, `plan` cannot.
    pub unprobed: Vec<PathBuf>,
    /// Ordered reasons why `to` differs from the current generation (`#793`).
    pub reasons: Vec<Reason>,
}

/// Result of `grip plan --rollback [N]` (`#794`): read-only preview against a
/// retained generation without opening the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollbackPreview {
    /// Current generation number, if settled or converging.
    pub from: Option<u64>,
    /// Target generation number to roll back to.
    pub target: u64,
    pub preview: Preview,
}

impl Preview {
    /// An `apply` would do nothing (`plan --check`, D-0035). A destination
    /// whose action depends on a probe `plan` cannot make is a difference:
    /// the answer is "nothing" only when it is certain.
    pub fn nothing(&self) -> bool {
        self.same
            && !self.pending
            && !self.missing_objects
            && self.due.is_empty()
            && self
                .decided
                .iter()
                .all(|decided| matches!(decided.action, Action::Nothing) && !decided.unprobed)
    }
}

/// The place of a slot.
pub(in crate::deploy) fn place(slot: &Slot, home: &Path, state: &Path) -> io::Result<Place> {
    let served = slot
        .served()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, slot.destination.clone()))?;
    Place::new(home, state, &slot.destination, &served)
}

/// The destination observed as `view` sees it.
pub(in crate::deploy) fn seen<F: Fs>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    view: View<'_>,
) -> io::Result<(Live, Bits)> {
    let Some((dir, resolved)) = dirs.reach(fs, &place.parent)? else {
        return Ok((Live::Absent, Bits::Kept));
    };
    let bits = dirs.bits(
        fs,
        &dir,
        &resolved,
        &[&place.name],
        view.slot().map(|slot| (slot.exec, slot.private)),
    )?;
    Ok((observe::live(fs, &dir, place, view, bits)?, bits))
}

pub(super) struct ReadObserved {
    pub(super) live: Live,
    pub(super) modeless: Option<(Live, PathBuf)>,
    pub(super) regular_file: bool,
}

impl ReadObserved {
    /// Nothing is there.
    pub(super) const ABSENT: Self = Self {
        live: Live::Absent,
        modeless: None,
        regular_file: false,
    };
}

/// The same, through `FsRead` alone: as observed, and, when a file there
/// reads `0777` (the read-only half of `apply`'s probe), also as `apply`
/// observes it where the filesystem keeps no permission bits; and the
/// directory, resolved, when it is in doubt; plus whether the live occupant
/// is a regular file (`#325`).
pub(super) fn seen_read<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    view: View<'_>,
) -> io::Result<ReadObserved> {
    let Some((dir, resolved)) = dirs.reach(fs, &place.parent)? else {
        return Ok(ReadObserved::ABSENT);
    };
    let regular_file = match fs.metadata(&dir, &place.name) {
        Ok(meta) => meta.kind == ObjectKind::File,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let live = observe::live(fs, &dir, place, view, Bits::Kept)?;
    if !observe::suspect(fs, &dir, &[&place.name, &place.temporary])? {
        return Ok(ReadObserved {
            live,
            modeless: None,
            regular_file,
        });
    }
    let bits = Bits::Entry {
        exec: view.slot().is_some_and(|slot| slot.exec),
        private: view.slot().is_some_and(|slot| slot.private),
    };
    let modeless = observe::live(fs, &dir, place, view, bits)?;
    Ok(ReadObserved {
        live,
        modeless: Some((modeless, resolved)),
        regular_file,
    })
}

/// The action and the slot `plan` shows for one destination of the plan,
/// observed as `live`.
#[tauten::pure]
pub(super) fn previewed(
    slot: &Slot,
    from: Option<&Entry>,
    held: Held,
    live: &Live,
    aliases: &CopyAliases,
) -> (Action, Slot) {
    let mut slot = slot.clone();
    slot.private = private_bit(&slot, from, live, false);
    let entry = kernel::carry(held, slot.entry());
    slot.displaced = entry.origin.as_ref().map(Displaced::of);
    if let Some((private, _)) = admission(&slot, from.is_none(), live, false, aliases) {
        slot.private = private;
        return (Action::Install, slot);
    }
    (kernel::decide(from, Some(&entry), live), slot)
}

/// A copy that is not declared private is so exactly when
/// `landing(standing, exec)` is, where
/// `standing` is the bits of the file stage found when it is `own`, has the
/// entry's object, or consent was given.
#[tauten::pure]
pub(super) fn private_bit(slot: &Slot, from: Option<&Entry>, live: &Live, consented: bool) -> bool {
    if slot.mode != Mode::Copy || slot.private {
        return slot.private;
    }
    let Live::Node { object, perm } = live else {
        return false;
    };
    let ours = generation::digest(&slot.object);
    let standing = kernel::own(from, live) || object.same(&ours) || consented;
    standing && kernel::private(kernel::landing(Some(*perm), slot.exec))
}

/// `E0507`: a destination whose directory resolves into the workspace or
/// the state directory.
pub(super) fn inside<F: FsRead>(
    fs: &F,
    dirs: &Directories<F::Dir>,
    place: &Place,
    workspace: &Path,
    state: &Path,
) -> io::Result<bool> {
    let mut path = place.parent.clone();
    let mut rest = Vec::new();
    let resolved = loop {
        if let Some((_, resolved)) = dirs.reach(fs, &path)? {
            break resolved;
        }
        match (path.file_name(), path.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name.to_owned());
                path = parent.to_path_buf();
            }
            _ => break path,
        }
    };
    let mut full = resolved;
    while let Some(name) = rest.pop() {
        full.push(name);
    }
    Ok(full.starts_with(workspace) || full.starts_with(state))
}
