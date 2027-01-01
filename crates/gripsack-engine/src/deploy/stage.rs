//! Spec: docs/spec/deploy.md
//!
//! Stage: the generation a home plan asks for, written under
//! `generations/N` before anything in `$HOME` changes.
//!
//! - [`listing`] reads the workspace for `home_plan`: `home/`, every
//!   `home.NAME/`, the trees `[files]` names and the first line of each
//!   hook's script.
//! - [`planned`] turns the plan into a generation: each destination's
//!   object (a one-entry tree named by the destination, the digest of a
//!   block's content, or a tool's path), each hook's script, program and
//!   digest. [`preview_plan`] builds the same generation without keeping
//!   publishable bodies. A missing machine interpreter is `E0513` here.
//! - [`preview`] observes and decides, and performs nothing (`grip plan`).
//! - [`stage`] observes every destination, spends the consent of
//!   `--take-over` by storing what stands and recording it as the entry's
//!   `displaced` (D-0045), refuses the whole apply when any destination is
//!   Drift without it, and otherwise publishes every object (links under
//!   `store/`, everything else under `private/`: `deploy::area`), syncs both
//!   roots, and writes `generations/N` under `staging/` and renames it into
//!   place.
mod admit;
mod clear;
mod decide;
mod destination;
mod listing;
mod locate;
mod observe_slot;
mod patch;
mod plan;
mod plan_hooks;
mod plan_vars;
mod present;
mod preview;
mod publish;
mod reasons;
mod reenter;
mod source;
mod whole;
mod write;

use super::generation::Generation;
use super::observe::{self, Directories};
use super::origins::{Entering, Origins};
use super::{DeployCaps, DeployError, Layout, Settled, Staged, commit, layout, read_generation};
use crate::port::{Fs, Permissions};
use crate::progress::Task;
use clear::Crossing;
use gripsack_kernel::GenerationId;
use gripsack_kernel::deploy as kernel;
use gripsack_kernel::publication::{self, Allocation};
use observe_slot::{Observed, Observing};

pub(super) use admit::put;
pub use admit::seal_source;
pub(super) use clear::{above, over, released};
pub use decide::{Consent, Decided, Drifted, Preview, Reason, RollbackPreview};
pub(super) use decide::{place, seen};
pub use listing::listing;
pub(crate) use locate::located;
pub use locate::there;
pub(super) use patch::store as store_keys;
pub use plan::{Planned, PreviewPlan, planned, preview_plan};
pub(crate) use present::missing_deployable;
pub use present::{described, missing, present};
pub use preview::{preview, preview_rollback};
pub use publish::{
    Body, EXTERNAL_KIND, Publish, ToolCopyKind, ToolCopyOrigin, external_descriptor,
};
pub use reasons::diff_reasons;
pub(super) use reenter::reentering;

/// The manifest's name in a generation.
pub const MANIFEST: &str = "manifest";

const SHARED: Permissions = Permissions::new(0o711);
const PRIVATE: Permissions = Permissions::new(0o700);
const FILE: Permissions = Permissions::new(0o600);

/// What stage did.
#[derive(Debug, PartialEq, Eq)]
pub enum StageOutcome {
    /// The manifest equals the current one and every destination is `met`.
    Unchanged(Settled),
    /// The manifest equals the current one, no destination writes, and at
    /// least one destination is drifted: stay settled, report the drift, and
    /// run only hooks that are already due (#805, D-0113).
    Drifted {
        settled: Settled,
        left: Vec<super::Left>,
    },
    /// The manifest equals the current one and some destination writes:
    /// `pending` is `0`, and converge runs as from no generation.
    Repair(super::Converging),
    Staged(Staged),
    /// Foreign objects stand where nothing consented; nothing was written
    /// outside the state directory.
    Refused(Vec<Drifted>),
}

/// Stage the generation `planned` asks for.
///
/// # Errors
///
/// `E0504` for a block whose markers cannot be placed; `E0506` for a
/// directory or a special file at a destination; `E0507` for a destination
/// inside the workspace or the state directory; `E0509` when an effect
/// failed; `E0519` for a file that cannot be patched. Nothing outside the state directory has changed.
pub fn stage<F: Fs, S>(
    settled: &Settled,
    planned: Planned,
    consent: &Consent,
    caps: &DeployCaps<'_, F, S>,
) -> Result<StageOutcome, DeployError> {
    stage_observed(settled, planned, consent, caps, Task::default())
}

/// [`stage`], timing the observation of each destination, the admission of
/// each object and the generation's write under `--verbose`.
///
/// # Errors
///
/// What [`stage`] refuses.
pub fn stage_observed<F: Fs, S>(
    settled: &Settled,
    planned: Planned,
    consent: &Consent,
    caps: &DeployCaps<'_, F, S>,
    task: Task<'_>,
) -> Result<StageOutcome, DeployError> {
    let fs = caps.fs;
    let layout = layout(fs, caps.state)?;
    let state = layout.path.clone();
    let current = match settled.current {
        Some(number) => Some(read_generation(fs, &layout.generations, number)?),
        None => None,
    };
    let ledger = Origins::read(fs, &layout.dir)?;
    let origins = Origins::of(fs, &layout.dir, current.as_ref())?;
    let had = current.clone().map(|current| origins.left(current));
    let current = current.map(|current| origins.joined(current));
    let dirs = Directories::new(true);
    let cleared = Crossing {
        fs,
        dirs: &dirs,
        home: caps.home,
        state: &state,
        origins: &origins,
        consent,
        modeless: &observe::read_modeless(fs, &layout.dir)?,
    }
    .clear(had.as_ref(), &planned.generation)?;
    let Observed {
        slots,
        drifted,
        actions,
        mut captures,
        admissions,
        entered,
        coming,
    } = Observing {
        caps,
        state: &state,
        current: had.as_ref(),
        origins: &origins,
        consent,
        cleared: &cleared,
        aliases: plan::copy_aliases(&planned),
    }
    .observe_all(&layout, &dirs, &planned.generation, &task)?;
    let generation = Generation {
        slots,
        ..planned.generation
    };
    let switching = origins.switching(had.as_ref(), entered, coming, cleared.made);
    let entering = Entering {
        origins: (ledger.as_ref() != Some(&switching)).then_some(switching),
        admissions,
        ..Entering::default()
    };
    if let (Some(number), Some(current)) = (settled.current, &current)
        && captures.is_empty()
        && entering.admissions.is_empty()
        && *current == generation
    {
        let equal = Equal {
            settled,
            number,
            current,
            drifted,
            actions: &actions,
            entering: &entering,
        };
        return settle_equal(caps, &layout, equal, &planned.publish, &task);
    }
    if !drifted.is_empty() {
        return Ok(StageOutcome::Refused(drifted));
    }
    admit::admit_planned(fs, caps.state.home(), &planned.publish, &task)?;
    let number = allocated(fs, &layout, settled)?;
    for request in &mut captures {
        request.archive.generation = number;
    }
    crate::state::upgrade_format(fs, &layout.dir)?;
    task.during("deploy generation", || {
        write::write_generation(
            fs,
            caps.state,
            &layout,
            &generation,
            &planned.tool_links,
            number,
        )
    })?;
    Ok(StageOutcome::Staged(Staged {
        from: settled.current,
        to: number,
        captures,
        entering,
    }))
}

/// The number of the next generation.
fn allocated<F: Fs>(
    fs: &F,
    layout: &Layout<F::Dir>,
    settled: &Settled,
) -> Result<u64, DeployError> {
    let numbers = commit::numbers(fs, &layout.generations)?;
    let number = publication::allocate(&Allocation {
        current: settled.current.map(GenerationId::new),
        newest: numbers.last().copied().map(GenerationId::new),
        floor: commit::floor(fs, &layout.generations)?.map(GenerationId::new),
    })
    .ok_or_else(|| DeployError::Internal("generation numbers are exhausted".into()))?;
    Ok(number.value())
}

/// Write `generation`, which is the current one with fewer destinations, as
/// the next, and give its number.
///
/// # Errors
///
/// What the port refuses.
pub(super) fn lessened<F: Fs, S>(
    caps: &DeployCaps<'_, F, S>,
    layout: &Layout<F::Dir>,
    settled: &Settled,
    generation: &Generation,
) -> Result<u64, DeployError> {
    let fs = caps.fs;
    let links = match settled.current {
        Some(current) => write::tool_links(fs, &layout.generations, current)?,
        None => Vec::new(),
    };
    let number = allocated(fs, layout, settled)?;
    crate::state::upgrade_format(fs, &layout.dir)?;
    write::write_generation(fs, caps.state, layout, generation, &links, number)?;
    Ok(number)
}

/// A manifest equal to the current one, with what observing it found.
struct Equal<'a> {
    settled: &'a Settled,
    number: u64,
    current: &'a Generation,
    drifted: Vec<Drifted>,
    actions: &'a [kernel::Action],
    entering: &'a Entering,
}

fn settle_equal<F: Fs, S>(
    caps: &DeployCaps<'_, F, S>,
    layout: &Layout<F::Dir>,
    equal: Equal<'_>,
    publish: &[Publish],
    task: &Task<'_>,
) -> Result<StageOutcome, DeployError> {
    let Equal {
        settled,
        number,
        current,
        drifted,
        actions,
        entering,
    } = equal;
    let fs = caps.fs;
    // Every destination of an equal manifest is on the list: none is
    // only `from`'s. `deploy::settle` decides whether anything writes or
    // a current store object is missing (`#575`: Repair), only drift
    // stands (Drifted), or nothing changed (#805).
    let missing_current_objects = missing_deployable(fs, caps.state.path(), current)?;
    match kernel::settle(actions, missing_current_objects) {
        kernel::Settle::Unchanged => Ok(StageOutcome::Unchanged(*settled)),
        kernel::Settle::Drifted => Ok(StageOutcome::Drifted {
            settled: *settled,
            left: drifted
                .into_iter()
                .map(|item| super::Left::Drift(item.destination))
                .collect(),
        }),
        kernel::Settle::Repair => {
            if missing_current_objects {
                admit::admit_planned(fs, caps.state.home(), publish, task)?;
            }
            // A seed that is written again is this one now.
            entering.save(fs, &layout.dir)?;
            Ok(StageOutcome::Repair(commit::repair(fs, layout, number)?))
        }
    }
}
