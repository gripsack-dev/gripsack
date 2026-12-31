//! Spec: docs/spec/store.md
//!
//! `grip doctor --repair`.

use super::generations::missing;
use super::{Finding, Kept, Left, Repaired, examine, open};
use crate::deploy::generation::Generation;
use crate::deploy::interpret::Record;
use crate::deploy::origins::Origins;
use crate::deploy::{self, DeployError, Phase};
use crate::gc::{inventory, sweep};
use crate::port::{Fs, Locks};
use crate::state::home::State;
use crate::store::{Area, Sha256, object};
use gripsack_kernel::ids::Digest;
use gripsack_kernel::repair::{RepairDisposition, RepairFacts, classify};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// `grip doctor --repair`: under the lifecycle and store locks held
/// exclusively, check everything with `--store`, then remove each corrupt
/// object as `gc` removes one: renamed into `staging/`, then swept with
/// what stopped processes left. A deployed tree is exchanged only when
/// `candidate` supplies verified bytes, otherwise kept and reported
/// ([`Kept`]). Displaced originals stay put.
///
/// # Errors
///
/// What [`verify`](super::verify) refuses; `E0509` when an effect failed, and what was
/// moved into `staging/` is swept by the next recovery.
pub fn repair<F: Fs, L: Locks>(
    fs: &F,
    state: &State<F::Dir>,
    home: &Path,
    locks: &L,
    processes: &L,
    mut candidate: impl FnMut(&Generation, Sha256, Area) -> Option<object::Sealed<F::Dir>>,
) -> Result<Repaired, DeployError> {
    let _lifecycle = deploy::lifecycle(locks)?;
    let store = object::repair_guard(locks)?;
    let Some(opened) = open(fs, state.path())? else {
        return Ok(Repaired::default());
    };
    let (mut checkup, generations, records, origins) = examine(fs, &opened, home, true)?;
    let theirs = theirs(&records, &origins, &generations);
    let visited: Vec<u64> = match deploy::phase(fs, &opened.dir)? {
        Phase::Settled { current } => current.into_iter().collect(),
        Phase::Converging { from, to } => vec![to, from],
    };
    // Without the active manifests we cannot classify any tree as unused.
    if let Some(number) = unread(&visited, &generations) {
        report_missing_manifest(&mut checkup.findings, number);
        return Ok(Repaired {
            checkup,
            ..Repaired::default()
        });
    }
    let dirs = inventory::Dirs::open(fs, &opened.dir, &opened.path)?;
    let leased = inventory::leased_by_processes(fs, &dirs, processes)
        .ok()
        .flatten();
    let judged = Judged {
        theirs,
        leased,
        deployed: deployed(&generations, &visited),
    };
    let mut repaired = Repaired {
        checkup,
        ..Repaired::default()
    };
    // Retire non-deployed corrupt objects (including any corrupt shared Conda
    // Package objects) before building replacement candidates for deployed
    // trees and Conda prefixes (#709).
    let mut corrupt_targets = repaired.checkup.corrupt_targets();
    corrupt_targets.sort_by_key(|(object, _, _)| judged.deployed.contains_key(object));
    for target in corrupt_targets {
        judged.mend(fs, state, &store, target, &mut candidate, &mut repaired)?;
    }
    if !repaired.removed.is_empty() || !repaired.replaced.is_empty() {
        sweep_removed(fs, state, &mut repaired)?;
    }
    // A missing deployed leaf may have been restored by exchanging its
    // parent tree. Only revisit generations that were already incomplete.
    if !repaired.replaced.is_empty() {
        let findings = std::mem::take(&mut repaired.checkup.findings);
        repaired.checkup.findings = revisit(fs, state.path(), findings, &generations)?;
    }
    Ok(repaired)
}

/// What a record, the ledger of origins or a generation's `displaced` names.
fn theirs(
    records: &[Record],
    origins: &Origins,
    generations: &[(u64, Generation)],
) -> BTreeSet<Sha256> {
    let mut theirs: BTreeSet<Sha256> = records.iter().map(|record| record.object).collect();
    theirs.extend(origins.objects());
    for (_, generation) in generations {
        theirs.extend(
            generation
                .slots
                .iter()
                .filter_map(|slot| slot.displaced.map(|kept| kept.object)),
        );
    }
    theirs
}

/// The first active generation whose manifest was not read.
fn unread(visited: &[u64], generations: &[(u64, Generation)]) -> Option<u64> {
    visited
        .iter()
        .copied()
        .filter(|n| *n != 0)
        .find(|number| !generations.iter().any(|(known, _)| known == number))
}

fn report_missing_manifest(findings: &mut Vec<Finding>, number: u64) {
    let reported = findings
        .iter()
        .any(|f| matches!(f, Finding::Manifest { generation, .. } if *generation == number));
    if !reported {
        findings.push(Finding::Manifest {
            generation: number,
            why: "it is missing".into(),
        });
    }
}

/// Each object an active generation names, with that generation.
type Deployed<'a> = BTreeMap<Sha256, (u64, &'a Generation)>;

fn deployed<'a>(generations: &'a [(u64, Generation)], visited: &[u64]) -> Deployed<'a> {
    let mut deployed = BTreeMap::new();
    for (number, generation) in generations
        .iter()
        .filter(|(number, _)| visited.contains(number))
    {
        for object in inventory::pins(generation).0 {
            deployed.entry(object).or_insert((*number, generation));
        }
    }
    deployed
}

/// What is known about every object before any is judged.
struct Judged<'a> {
    theirs: BTreeSet<Sha256>,
    /// `None` when the process roots cannot be told: everything is leased.
    leased: Option<BTreeSet<Sha256>>,
    deployed: Deployed<'a>,
}

impl Judged<'_> {
    /// Exchange, retire or keep one corrupt object, as `repair::classify`
    /// says.
    fn mend<F: Fs, G>(
        &self,
        fs: &F,
        state: &State<F::Dir>,
        store: &object::RepairGuard<G>,
        (object, area, expected_tree): (Sha256, Area, Option<Sha256>),
        candidate: &mut impl FnMut(&Generation, Sha256, Area) -> Option<object::Sealed<F::Dir>>,
        repaired: &mut Repaired,
    ) -> Result<(), DeployError> {
        let is_private = area == Area::Private;
        let is_theirs = self.theirs.contains(&object);
        let is_leased = match &self.leased {
            Some(set) => set.contains(&object),
            None => true,
        };
        let deployed_entry = self.deployed.get(&object).copied();
        let is_deployed = deployed_entry.is_some();
        let sealed = if !(is_private && is_theirs) && !is_leased && expected_tree.is_some() {
            deployed_entry.and_then(|(_, generation)| candidate(generation, object, area))
        } else {
            None
        };
        let expected = expected_tree.unwrap_or(object);
        let to_digest = |sha: Sha256| Digest::from_bytes(*sha.as_bytes());
        let facts = RepairFacts {
            is_private,
            is_theirs,
            is_leased,
            is_deployed,
            expected: to_digest(expected),
            candidate: sealed.as_ref().map(|tree| to_digest(tree.digest())),
        };
        match classify(&facts) {
            RepairDisposition::KeepTheirs => {
                discard(sealed, fs, state);
                repaired.kept.push((object, area, Kept::Theirs));
            }
            RepairDisposition::DeferHeldRoot => {
                discard(sealed, fs, state);
                repaired.kept.push((object, area, Kept::DeferredHeldRoot));
            }
            RepairDisposition::ExchangeVerified => {
                if store.replace_named(object, expected, sealed, area, state.home(), fs)? {
                    repaired.replaced.push((object, area));
                }
            }
            RepairDisposition::CannotExchange(reason) => {
                discard(sealed, fs, state);
                let number = deployed_entry.map_or(0, |(n, _)| n);
                repaired.kept.push((
                    object,
                    area,
                    Kept::CannotExchange {
                        generation: number,
                        reason,
                    },
                ));
            }
            RepairDisposition::Retire => {
                discard(sealed, fs, state);
                sweep::retire(fs, state.home(), state.home().root(area), &object.name()?)?;
                repaired.removed.push((object, area));
            }
        }
        Ok(())
    }
}

/// Abandon a candidate that is not exchanged.
fn discard<F: Fs>(sealed: Option<object::Sealed<F::Dir>>, fs: &F, state: &State<F::Dir>) {
    if let Some(sealed) = sealed {
        object::abandon(sealed.into_staged(), state.home(), fs);
    }
}

/// Sweep what was moved into `staging/`, with what was there before.
fn sweep_removed<F: Fs>(
    fs: &F,
    state: &State<F::Dir>,
    repaired: &mut Repaired,
) -> Result<(), DeployError> {
    let layout = deploy::layout(fs, state)?;
    object::sweep(state.home(), fs, &[&layout.generations, state.envs()])?;
    repaired.checkup.left.retain(|left| match left {
        Left::Staging(path) => {
            repaired.swept.push(path.clone());
            false
        }
        Left::Unfinished(_) | Left::Beside { .. } | Left::Retained { .. } => true,
    });
    Ok(())
}

/// `findings`, with each missing object looked for again.
fn revisit<F: Fs>(
    fs: &F,
    state: &Path,
    findings: Vec<Finding>,
    generations: &[(u64, Generation)],
) -> Result<Vec<Finding>, DeployError> {
    let mut still = Vec::new();
    for finding in findings {
        if let Finding::Missing {
            generation: number, ..
        } = &finding
            && let Some((_, generation)) = generations.iter().find(|(n, _)| n == number)
        {
            still.extend(missing(fs, state, *number, generation)?);
        } else {
            still.push(finding);
        }
    }
    Ok(still)
}
