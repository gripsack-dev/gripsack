//! Spec: docs/spec/gc.md
//!
//! `grip gc [--dry-run] [--keep N]`: under the lifecycle lock, recover, then
//! collect what nothing kept needs (`gc::collect`); with `--dry-run`, say
//! what would go and take no write capability (`gc::preview`, `GC-4`).
//! `keep` is `--keep N`, else `[home] keep_generations` of the home
//! workspace, else 5. What it did is said on stderr (D-0073):
//! `Pruned generation N` for each generation, then one line for the objects
//! and the environments of `envs/` (#568).

use super::deploy::{failure as deploy_failure, home_of, no_state, said};
use super::{Caps, Told, load, opened};
use crate::exit::Outcome;
use crate::output::Output;
use crate::render;
use gripsack_engine::deploy::{self, DeployCaps, DeployError, stage};
use gripsack_engine::gc::{self, AllocationEstimate, GcCaps, GcError, GcReport};
use gripsack_engine::port::{Fs, Locks, Net, Spawn, Spool};
use gripsack_engine::store::{Area, DAMAGED_HELP, INTERNAL_HELP, PREDATES_HELP, StoreError};
use gripsack_engine::workspace::{self, Scope};
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report, WorkspaceCode};
use gripsack_manifest::model::HomeSettings;

/// The code a collection's failure names.
fn code(error: &GcError) -> Code {
    let named = error.code();
    Code::ALL
        .iter()
        .copied()
        .find(|code| code.to_string() == named)
        .unwrap_or(Code::Deploy(DeployCode::StateDirectory))
}

/// Why the collection stopped.
pub(super) fn failure(error: &GcError) -> Report {
    let owned;
    let help = match error {
        GcError::Manifest { .. } => {
            "nothing was deleted: roll back or apply so that the generation is whole, or move its directory out of `generations/`"
        }
        GcError::Root { .. } => {
            "nothing was deleted: make the file readable, or move it out of `roots/` if nothing needs what it keeps"
        }
        GcError::Deploy(error) => return deploy_failure(error),
        GcError::State(StoreError::DamagedState) => DAMAGED_HELP,
        GcError::State(StoreError::Predates { .. }) => PREDATES_HELP,
        GcError::State(StoreError::Internal(_)) | GcError::Internal(_) => INTERNAL_HELP,
        GcError::State(state) => {
            owned = super::state_help(state);
            &owned
        }
        GcError::Io(_) => super::STATE_HELP,
    };
    Report::one(Diagnostic::new(code(error), error.to_string()).help(help))
}

/// A size as a person reads it.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes;
    let mut unit = "B";
    let mut tenths = 0;
    for next in UNITS {
        if value < 1024 {
            break;
        }
        // 1024 is not zero, and a remainder below 1024 times 10 does not
        // overflow: neither `checked_*` can give `None`.
        let rest = value.checked_rem(1024).unwrap_or(0);
        tenths = rest.saturating_mul(10).checked_div(1024).unwrap_or(0);
        value = value.checked_div(1024).unwrap_or(0);
        unit = next;
    }
    format!("{value}.{tenths} {unit}")
}

/// What `apply` and `gc` say of the generations they pruned.
pub(super) fn said_pruned(pruned: &[u64], dry_run: bool, out: &mut Output<'_>) {
    for number in pruned {
        let verb = if dry_run {
            out.palette().bold("Would prune")
        } else {
            out.palette().good("Pruned")
        };
        out.say(&format!("{verb} generation {number}\n"));
    }
}

fn opt_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| v.to_string())
}

fn gc_json(report: &GcReport, dry_run: bool) -> String {
    let pruned: Vec<String> = report.pruned.iter().map(ToString::to_string).collect();
    let deleted: Vec<String> = report
        .deleted
        .iter()
        .map(|item| {
            let area = match item.area {
                Area::Shared => "store",
                Area::Private => "private",
            };
            format!(
                "{{\"area\":\"{area}\",\"object\":{},\"logical_bytes\":{}}}",
                render::quoted(&item.object.to_string()),
                item.logical_bytes,
            )
        })
        .collect();
    let environments: Vec<String> = report
        .environments
        .iter()
        .map(|env| render::quoted(&env.to_string()))
        .collect();
    let reclaimable = match report.reclaimable_bytes {
        AllocationEstimate::Bytes(bytes) => bytes.to_string(),
        AllocationEstimate::Unknown => "null".to_owned(),
    };
    let ret = &report.retained;
    let kept_gens: Vec<String> = ret.generations.iter().map(ToString::to_string).collect();
    let kept_projects: Vec<String> = ret
        .projects
        .iter()
        .map(|proj| {
            format!(
                "{{\"workspace\":{},\"environment\":{},\"objects\":{}}}",
                render::quoted(&proj.workspace.to_string_lossy()),
                render::quoted(&proj.environment),
                proj.objects,
            )
        })
        .collect();
    let kept_processes: Vec<String> = ret
        .processes
        .iter()
        .map(|proc_root| {
            format!(
                "{{\"name\":{},\"objects\":{}}}",
                render::quoted(&proc_root.name),
                proc_root.objects,
            )
        })
        .collect();
    let kept = format!(
        "{{\"generations\":[{}],\"current\":{},\"pending\":{},\"generation_objects\":{},\"projects\":[{}],\"processes\":[{}],\"displaced_files\":{},\"displaced_objects\":{},\"environment_roots\":{},\"environment_objects\":{}}}",
        kept_gens.join(","),
        opt_u64(ret.current),
        opt_u64(ret.pending),
        ret.generation_objects,
        kept_projects.join(","),
        kept_processes.join(","),
        ret.displaced_files,
        ret.displaced_objects,
        ret.environment_roots,
        ret.environment_objects,
    );
    format!(
        "{{\"format\":1,\"dry_run\":{dry_run},\"pruned\":[{}],\"deleted\":[{}],\"environments\":[{}],\"logical_bytes\":{},\"reclaimable_bytes\":{reclaimable},\"kept\":{kept}}}",
        pruned.join(","),
        deleted.join(","),
        environments.join(","),
        report.logical_bytes(),
    )
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    let word = if count == 1 { singular } else { plural };
    format!("{count} {word}")
}

fn said_retained(report: &GcReport, out: &mut Output<'_>) {
    let ret = &report.retained;
    if let (Some(&first), Some(&last)) = (ret.generations.first(), ret.generations.last()) {
        let range = if first == last {
            format!("generation {first}")
        } else {
            format!("generations {first} to {last}")
        };
        let mut notes = Vec::new();
        if let Some(cur) = ret.current {
            notes.push(format!("current {cur}"));
        }
        if let Some(pend) = ret.pending {
            notes.push(format!("pending {pend}"));
        }
        let detail = if notes.is_empty() {
            String::new()
        } else {
            format!(" ({})", notes.join(", "))
        };
        out.say(&format!(
            "Kept by {range}{detail}: {}\n",
            plural(ret.generation_objects, "object", "objects")
        ));
    }
    for proj in &ret.projects {
        out.say(&format!(
            "Kept by project {} ({}): {}\n",
            proj.workspace.display(),
            proj.environment,
            plural(proj.objects, "object", "objects")
        ));
    }
    for proc_root in &ret.processes {
        out.say(&format!(
            "Kept by live process {}: {}\n",
            proc_root.name,
            plural(proc_root.objects, "object", "objects")
        ));
    }
    if ret.displaced_files > 0 {
        out.say(&format!(
            "Kept by {}: {}\n",
            plural(ret.displaced_files, "displaced file", "displaced files"),
            plural(ret.displaced_objects, "object", "objects")
        ));
    }
    if ret.environment_roots > 0 {
        out.say(&format!(
            "Kept by {}: {}\n",
            plural(
                ret.environment_roots,
                "environment root",
                "environment roots"
            ),
            plural(ret.environment_objects, "object", "objects")
        ));
    }
}

/// What a collection says: the generations, each object and environment
/// under `--dry-run`, and the logical plus estimated reclaimable space (#791).
fn said_report(report: &GcReport, dry_run: bool, out: &mut Output<'_>) {
    if out.json() {
        out.member("gc", gc_json(report, dry_run));
        return;
    }
    said_pruned(&report.pruned, dry_run, out);
    if dry_run {
        for deleted in &report.deleted {
            let root = match deleted.area {
                Area::Shared => "store",
                Area::Private => "private",
            };
            out.say(&format!(
                "{} {root}/{} ({} logical)\n",
                out.palette().bold("Would delete"),
                deleted.object,
                size(deleted.logical_bytes)
            ));
        }
        for env in &report.environments {
            out.say(&format!(
                "{} envs/{env}\n",
                out.palette().bold("Would delete")
            ));
        }
    }
    let objects = report.deleted.len();
    let object_word = if objects == 1 { "object" } else { "objects" };
    let environments = match report.environments.len() {
        0 => String::new(),
        1 => " and 1 environment".to_owned(),
        many => format!(" and {many} environments"),
    };
    let space = match report.reclaimable_bytes {
        AllocationEstimate::Bytes(bytes) => format!(
            "{} logical, estimated reclaimable {}",
            size(report.logical_bytes()),
            size(bytes)
        ),
        AllocationEstimate::Unknown => format!(
            "{} logical, estimated reclaimable unknown",
            size(report.logical_bytes())
        ),
    };
    if report.pruned.is_empty() && objects == 0 && report.environments.is_empty() {
        out.say("Nothing to delete\n");
    } else if dry_run {
        out.say(&format!(
            "{} {objects} {object_word}{environments} ({space})\n",
            out.palette().bold("Would delete"),
        ));
    } else {
        out.say(&format!(
            "{} {objects} {object_word}{environments} ({space})\n",
            out.palette().good("Deleted"),
        ));
    }
    if dry_run {
        said_retained(report, out);
    }
}

/// `--keep N`, else the home workspace's `keep_generations`, else 5.
fn keep<F: Fs, N, P, S, L>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    asked: Option<u64>,
    out: &mut Output<'_>,
) -> Result<usize, Report> {
    let kept = match asked {
        Some(number) => number,
        None => match workspace::discover(caps.fs, caps.host, &told.start, Scope::Home) {
            Err(_) => u64::from(HomeSettings::KEEP_GENERATIONS),
            Ok(found) => {
                let mut diagnostics = Vec::new();
                let (manifest, _) = load(
                    caps.fs,
                    &found,
                    &told.start,
                    out.sources(),
                    &mut diagnostics,
                );
                let Some(manifest) = manifest else {
                    return Err(Report::in_order(diagnostics).unwrap_or_else(|| {
                        Report::one(Diagnostic::new(
                            Code::Workspace(WorkspaceCode::NoWorkspace),
                            "the home workspace cannot be read",
                        ))
                    }));
                };
                u64::from(manifest.home().effective_keep_generations())
            }
        },
    };
    Ok(usize::try_from(kept).unwrap_or(usize::MAX))
}

/// `grip gc`.
///
/// # Errors
///
/// `E0602` or `E0603` when what is live cannot be read (nothing is
/// deleted); `E0502` for state another release wrote; `E0509` when an
/// effect failed.
pub(super) fn gc<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    told: &Told,
    dry_run: bool,
    asked: Option<u64>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let (Some(location), Some(state_locks)) =
        (gripsack_engine::state::location(caps.host), &caps.state)
    else {
        return Err(no_state());
    };
    let keep = keep(caps, told, asked, out)?;
    if dry_run {
        let report = gc::preview(
            keep,
            caps.fs,
            &location,
            state_locks.locks,
            state_locks.roots,
        )
        .map_err(|error| failure(&error))?;
        said_report(&report, true, out);
        return Ok(Outcome::Done);
    }
    // No state directory: nothing to delete, and nothing is made.
    let there = stage::there(caps.fs, &location).map_err(|error| failure(&GcError::Io(error)))?;
    if !there {
        said_report(&GcReport::default(), false, out);
        return Ok(Outcome::Done);
    }
    let state =
        gripsack_engine::env::open_state(caps.fs, &location).map_err(|error| opened(&error))?;
    let home = home_of(caps.host)?;
    let found = workspace::discover(caps.fs, caps.host, &told.start, Scope::Home)
        .map(|found| found.path)
        .unwrap_or_else(|_| home.clone());
    let deploy_caps = DeployCaps {
        fs: caps.fs,
        spawn: caps.spawn,
        state: &state,
        host: caps.host,
        home: &home,
        workspace: &found,
    };
    let held = deploy::lifecycle(state_locks.locks)
        .map_err(|error| deploy_failure(&DeployError::Io(error)))?;
    let (settled, recovered) = deploy::recover(&held, state_locks.locks, &deploy_caps)
        .map_err(|error| deploy_failure(&error))?;
    said(&recovered, out);
    let report = gc::collect(
        &settled,
        keep,
        &GcCaps {
            fs: caps.fs,
            state: &state,
            locks: state_locks.locks,
            roots: state_locks.roots,
        },
    )
    .map_err(|error| failure(&error))?;
    drop(held);
    said_report(&report, false, out);
    Ok(Outcome::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_a_person_reads_them() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1024), "1.0 KiB");
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(size(5 * 1024 * 1024), "5.0 MiB");
    }
}
