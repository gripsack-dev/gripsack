//! Spec: docs/spec/store.md
//!
//! `grip doctor [--store] [--repair]`: check the state directory and say
//! what is wrong with it (docs/spec/cli.md). Without `--repair` it is
//! `gc::verify::verify`, which takes `FsRead` and no port that writes:
//! the check cannot change what it checks. `--store` hashes every object
//! again (`E0601`). `--repair` is the one form that writes: it hashes every
//! object and removes the corrupt ones as `gc` removes an object
//! (`gc::verify::repair`), replacing deployed trees only from verified bytes,
//! keeping what is the only copy of a file of the
//! user's. Each finding is a diagnostic; what a killed process left and the
//! roots that name what the store lacks are said on stderr, as `gc` says
//! what it did.

mod source;

use super::Caps;
use super::deploy::{failure, home_of, no_state};
use super::opened;
use crate::exit::Outcome;
use crate::output::Output;
use crate::render;
use gripsack_engine::gc::verify::{self, Checkup, Dangles, Finding, Kept, Left};
use gripsack_engine::port::{Fs, FsRead, Host, Locks, Net, Spawn, Spool};
use gripsack_engine::state;
use gripsack_engine::store::Area;
use gripsack_kernel::repair::ExchangeRefusal;
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report, StoreCode};
use std::path::Path;

/// `store/HEX` or `private/HEX`.
fn object_path(object: &impl std::fmt::Display, area: Area) -> String {
    let root = match area {
        Area::Shared => "store",
        Area::Private => "private",
    };
    format!("{root}/{object}")
}

/// One finding as the user reads it.
fn diagnostic(finding: &Finding, checkup: &Checkup) -> Diagnostic {
    let state: &Path = &checkup.path;
    match finding {
        Finding::Mode { dir, mode, shared } => {
            let named = if dir.as_os_str().is_empty() {
                String::from("the state directory")
            } else {
                format!("`{}/` in the state directory", dir.display())
            };
            let path = state.join(dir);
            if *shared {
                Diagnostic::new(
                    Code::Deploy(DeployCode::StateDirectory),
                    format!("{named} has mode {mode}, which lets group or others write to it"),
                )
                .help(format!("chmod go-w {}", path.display()))
            } else {
                Diagnostic::new(
                    Code::Deploy(DeployCode::StateDirectory),
                    format!("{named} has mode {mode}, open to group or others"),
                )
                .help(format!("chmod 700 {}", path.display()))
            }
        }
        Finding::Manifest { generation, why } => Diagnostic::new(
            Code::Store(StoreCode::UnreadableManifest),
            format!("the manifest of generation {generation} cannot be read: {why}"),
        )
        .help("roll back or apply so that the generation is not needed, then move its directory out of `generations/`"),
        Finding::Missing { generation, object } => {
            let help = if checkup.current_generation == Some(*generation) {
                String::from(
                    "run `grip apply` to restore the missing object from the workspace, or `grip rollback` to an intact generation",
                )
            } else {
                let newer = checkup
                    .generation_numbers
                    .iter()
                    .filter(|&&n| n > *generation)
                    .count()
                    .max(1);
                format!(
                    "a rollback to it is refused; run `grip gc --keep {newer}` to drop generation {generation} if you no longer need it"
                )
            };
            Diagnostic::new(
                Code::Deploy(DeployCode::MissingObject),
                format!(
                    "generation {generation} names the object {object}, which the store does not hold"
                ),
            )
            .help(help)
        }
        Finding::MissingSource { generation, path } => Diagnostic::new(
            Code::Deploy(DeployCode::MissingObject),
            format!("generation {generation} uses an `editable:` tool whose source is missing: `{}`", path.display()),
        ).help("restore the workspace source; an `editable:` tool has no store object to re-fetch"),
        Finding::Lost {
            destination,
            object,
        } => Diagnostic::new(
            Code::Deploy(DeployCode::MissingObject),
            format!(
                "the record of what `{destination}` held names the object {object}, which the store does not hold"
            ),
        )
        .help("the file it kept cannot be copied back from the state directory; restore it from a backup if you need it"),
        Finding::Root { path, why } => Diagnostic::new(
            Code::Store(StoreCode::UnreadableRoot),
            format!("the root `{}` cannot be read: {why}", path.display()),
        )
        .help("make the file readable, or move it out of `roots/` if nothing needs what it keeps"),
        Finding::Corrupt {
            object,
            area,
            actual,
        } => Diagnostic::new(
            Code::Store(StoreCode::CorruptObject),
            format!(
                "the object `{}` does not match its digest: its tree is now {actual}",
                object_path(object, *area)
            ),
        )
        .help("run `grip doctor --repair`; a deployed tree is replaced only with verified bytes, and the only copy of a displaced file is kept"),
        Finding::CorruptPrefix {
            object,
            expected,
            actual,
        } => {
            let message = match expected {
                Some(expected) => format!(
                    "Conda prefix `store/{object}` differs from what was assembled: expected {expected}, found {actual}"
                ),
                None => format!(
                    "Conda prefix `store/{object}` has an unreadable or invalid tree record (`conda-meta/gripsack-tree`); its tree is {actual}"
                ),
            };
            Diagnostic::new(Code::Store(StoreCode::CorruptObject), message)
                .help("run `grip doctor --repair` to assemble it again from its packages")
        }
    }
}

/// What a killed process left, and who removes it.
fn left(left: &Left) -> String {
    match left {
        Left::Staging(path) => format!(
            "Left by a stopped process: {} (the next `grip apply`, `grip rollback` or `grip gc` removes it)\n",
            path.display()
        ),
        Left::Unfinished(path) => format!(
            "A write cut short: {} (the next write of the file replaces it)\n",
            path.display()
        ),
        Left::Beside { destination, path } => format!(
            "Unverified sibling beside {destination}: {} (inspect by hand; Gripsack does not remove it)\n",
            path.display()
        ),
        Left::Retained { path, detail } => format!("{detail}: {}\n", path.display()),
    }
}

/// `W0517`, one per external link of the current generation whose target
/// is not found: an advisory, which no `--repair` changes (#613).
fn dangling(checkup: &Checkup) -> Vec<Diagnostic> {
    checkup
        .dangling
        .iter()
        .map(|found| {
            let (what, help) = match &found.why {
                Dangles::Absent => (
                    "is not there".to_owned(),
                    "install or restore it; the link follows it once it is there, and nothing needs applying",
                ),
                Dangles::Loop => (
                    "is a loop of links".to_owned(),
                    "fix the links on its path; Gripsack manages the link, not what it names",
                ),
                Dangles::Unverifiable(why) => (
                    format!("could not be checked: {why}"),
                    "it may be there; check its directories' permissions",
                ),
            };
            Diagnostic::new(
                Code::Deploy(DeployCode::DanglingTarget),
                format!(
                    "`{}` links to `{}`, which {what}",
                    found.destination, found.target
                ),
            )
            .help(help)
        })
        .collect()
}

/// What `doctor` says besides its diagnostics.
fn area_word(area: Area) -> &'static str {
    match area {
        Area::Shared => "store",
        Area::Private => "private",
    }
}

fn doctor_json(
    state_path: &Path,
    exists: bool,
    store: bool,
    repair: bool,
    checkup: Option<&Checkup>,
    repaired: Option<&verify::Repaired>,
) -> String {
    let Some(checkup) = checkup else {
        return format!(
            "{{\"format\":1,\"state\":{},\"exists\":{exists},\"store\":{store},\"repair\":{repair},\"generations\":0,\"records\":0,\"hashed\":0,\"prefixes_verified\":0,\"prefixes\":0,\"findings\":0,\"left\":[],\"unheld\":[],\"repaired\":null}}",
            render::quoted(&state_path.to_string_lossy()),
        );
    };
    let left: Vec<String> = checkup
        .left
        .iter()
        .map(|item| match item {
            Left::Staging(path) => format!(
                "{{\"kind\":\"staging\",\"path\":{},\"destination\":null,\"detail\":null}}",
                render::quoted(&path.to_string_lossy()),
            ),
            Left::Unfinished(path) => format!(
                "{{\"kind\":\"unfinished\",\"path\":{},\"destination\":null,\"detail\":null}}",
                render::quoted(&path.to_string_lossy()),
            ),
            Left::Beside { destination, path } => format!(
                "{{\"kind\":\"beside\",\"path\":{},\"destination\":{},\"detail\":null}}",
                render::quoted(&path.to_string_lossy()),
                render::quoted(destination),
            ),
            Left::Retained { path, detail } => format!(
                "{{\"kind\":\"retained\",\"path\":{},\"destination\":null,\"detail\":{}}}",
                render::quoted(&path.to_string_lossy()),
                render::quoted(detail),
            ),
        })
        .collect();
    let unheld: Vec<String> = checkup
        .unheld
        .iter()
        .map(|item| {
            let objects: Vec<String> = item
                .objects
                .iter()
                .map(|o| render::quoted(&o.to_string()))
                .collect();
            format!(
                "{{\"root\":{},\"objects\":[{}]}}",
                render::quoted(&item.root.to_string_lossy()),
                objects.join(","),
            )
        })
        .collect();
    let repaired_json = match repaired {
        None => "null".to_owned(),
        Some(rep) => {
            let obj_list = |items: &[(gripsack_engine::store::Sha256, Area)]| -> String {
                let rows: Vec<String> = items
                    .iter()
                    .map(|(obj, area)| {
                        format!(
                            "{{\"area\":\"{}\",\"object\":{}}}",
                            area_word(*area),
                            render::quoted(&obj.to_string()),
                        )
                    })
                    .collect();
                format!("[{}]", rows.join(","))
            };
            let swept: Vec<String> = rep
                .swept
                .iter()
                .map(|p| render::quoted(&p.to_string_lossy()))
                .collect();
            let kept: Vec<String> = rep
                .kept
                .iter()
                .map(|(obj, area, why)| {
                    let reason = match why {
                        Kept::Theirs => "theirs",
                        Kept::DeferredHeldRoot => "deferred_held_root",
                        Kept::CannotExchange {
                            reason: ExchangeRefusal::Unavailable,
                            ..
                        } => "unavailable",
                        Kept::CannotExchange {
                            reason: ExchangeRefusal::WrongTree,
                            ..
                        } => "wrong_tree",
                    };
                    format!(
                        "{{\"area\":\"{}\",\"object\":{},\"reason\":\"{reason}\"}}",
                        area_word(*area),
                        render::quoted(&obj.to_string()),
                    )
                })
                .collect();
            format!(
                "{{\"replaced\":{},\"removed\":{},\"swept\":[{}],\"kept\":[{}]}}",
                obj_list(&rep.replaced),
                obj_list(&rep.removed),
                swept.join(","),
                kept.join(","),
            )
        }
    };
    format!(
        "{{\"format\":1,\"state\":{},\"exists\":true,\"store\":{store},\"repair\":{repair},\"generations\":{},\"records\":{},\"hashed\":{},\"prefixes_verified\":{},\"prefixes\":{},\"findings\":{},\"left\":[{}],\"unheld\":[{}],\"repaired\":{repaired_json}}}",
        render::quoted(&checkup.path.to_string_lossy()),
        checkup.generations,
        checkup.records,
        checkup.hashed,
        checkup.prefixes_verified,
        checkup.prefixes,
        checkup.findings.len(),
        left.join(","),
        unheld.join(","),
    )
}

fn said(checkup: &Checkup, store: bool, out: &mut Output<'_>) {
    let advisories = dangling(checkup);
    if !advisories.is_empty() {
        out.diagnostics(&advisories);
    }
    if out.json() {
        return;
    }
    let count = |number: usize, word: &str| {
        let s = if number == 1 { "" } else { "s" };
        format!("{number} {word}{s}")
    };
    let mut parts = vec![
        count(checkup.generations, "generation"),
        count(checkup.records, "record"),
    ];
    if store {
        let prefix_count = |n: usize| {
            if n == 1 {
                String::from("1 Conda prefix")
            } else {
                format!("{n} Conda prefixes")
            }
        };
        parts.push(format!("{} hashed", count(checkup.hashed, "object")));
        if checkup.prefixes_verified > 0 {
            parts.push(format!(
                "{} verified",
                prefix_count(checkup.prefixes_verified)
            ));
        }
        if checkup.prefixes > 0 {
            let verb = if checkup.prefixes == 1 {
                "has no record and was not hashed"
            } else {
                "have no record and were not hashed"
            };
            parts.push(format!(
                "{} built before 1.7 {verb}",
                prefix_count(checkup.prefixes)
            ));
        }
    }
    out.say(&format!(
        "Checked {}: {}\n",
        checkup.path.display(),
        parts.join(", ")
    ));
    for found in &checkup.left {
        out.say(&left(found));
    }
    for unheld in &checkup.unheld {
        out.say(&format!(
            "{} names {} the store does not hold; the next `grip sync` of its workspace fetches them again\n",
            unheld.root.display(),
            count(unheld.objects.len(), "object")
        ));
    }
}

/// The findings as the outcome: a report when there is one.
fn outcome(findings: &[Finding], checkup: &Checkup) -> Result<Outcome, Report> {
    let diagnostics = findings
        .iter()
        .map(|finding| diagnostic(finding, checkup))
        .collect();
    match Report::in_order(diagnostics) {
        Some(report) => Err(report),
        None => Ok(Outcome::Done),
    }
}

/// `grip doctor [--store]`: through `FsRead` alone.
fn check<F: FsRead, L: Locks>(
    fs: &F,
    host: &Host,
    locks: &L,
    store: bool,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let Some(location) = state::location(host) else {
        return Err(no_state());
    };
    let home = home_of(host)?;
    let checked =
        verify::verify(fs, &location, &home, store, locks).map_err(|error| failure(&error))?;
    let Some(checkup) = checked else {
        if out.json() {
            out.member(
                "doctor",
                doctor_json(&location, false, store, false, None, None),
            );
        } else {
            out.say(&format!(
                "No state directory at {}: nothing to check\n",
                location.display()
            ));
        }
        return Ok(Outcome::Done);
    };
    said(&checkup, store, out);
    if out.json() {
        out.member(
            "doctor",
            doctor_json(&location, true, store, false, Some(&checkup), None),
        );
    }
    outcome(&checkup.findings, &checkup)
}

/// `grip doctor [--store] [--repair]`.
///
/// # Errors
///
/// Every finding: `E0509`, `E0508`, `E0602`, `E0603` and, with `--store`,
/// `E0601`; `E0502` for state another release wrote.
pub(super) fn doctor<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    caps: &Caps<'_, F, N, P, S, L>,
    store: bool,
    repair: bool,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let Some(state_locks) = &caps.state else {
        return Err(no_state());
    };
    if !repair {
        return check(caps.fs, caps.host, state_locks.locks, store, out);
    }
    let Some(location) = state::location(caps.host) else {
        return Err(no_state());
    };
    let home = home_of(caps.host)?;
    // Nothing to repair, and nothing is made.
    if verify::verify(caps.fs, &location, &home, false, state_locks.locks)
        .map_err(|error| failure(&error))?
        .is_none()
    {
        if out.json() {
            out.member(
                "doctor",
                doctor_json(&location, false, true, true, None, None),
            );
        } else {
            out.say(&format!(
                "No state directory at {}: nothing to check\n",
                location.display()
            ));
        }
        return Ok(Outcome::Done);
    }
    let state =
        gripsack_engine::env::open_state(caps.fs, &location).map_err(|error| opened(&error))?;
    let repaired = verify::repair(
        caps.fs,
        &state,
        &home,
        state_locks.locks,
        state_locks.roots,
        |generation, object, area| match source::candidate(
            caps, &state, generation, object, area, out,
        ) {
            Ok(sealed) => sealed,
            Err(report) => {
                out.diagnostics(report.diagnostics());
                None
            }
        },
    )
    .map_err(|error| failure(&error))?;
    said(&repaired.checkup, true, out);
    if out.json() {
        out.member(
            "doctor",
            doctor_json(
                &location,
                true,
                true,
                true,
                Some(&repaired.checkup),
                Some(&repaired),
            ),
        );
    } else {
        for (object, area) in &repaired.replaced {
            out.say(&format!(
                "Repaired {} (verified replacement)\n",
                object_path(object, *area)
            ));
        }
        for (object, area) in &repaired.removed {
            out.say(&format!(
                "{} {} (corrupt)\n",
                out.palette().good("Removed"),
                object_path(object, *area)
            ));
        }
        for path in &repaired.swept {
            out.say(&format!(
                "{} {} (left by a stopped process)\n",
                out.palette().good("Removed"),
                path.display()
            ));
        }
        for (object, area, why) in &repaired.kept {
            let why = match why {
                Kept::Theirs => String::from("it is the only copy of a file of yours"),
                Kept::DeferredHeldRoot => {
                    String::from("a running process holds a root for it; retry once it exits")
                }
                Kept::CannotExchange {
                    generation,
                    reason: ExchangeRefusal::Unavailable,
                } => {
                    format!(
                        "generation {generation} deploys it and no verified replacement was available"
                    )
                }
                Kept::CannotExchange {
                    generation,
                    reason: ExchangeRefusal::WrongTree,
                } => {
                    format!(
                        "generation {generation} deploys it and the replacement tree did not match its expected digest"
                    )
                }
            };
            out.say(&format!("Kept {}: {why}\n", object_path(object, *area)));
        }
    }
    let left: Vec<Finding> = repaired
        .checkup
        .findings
        .iter()
        .filter(|finding| match finding {
            Finding::Corrupt { object, area, .. } => {
                !repaired.removed.contains(&(*object, *area))
                    && !repaired.replaced.contains(&(*object, *area))
            }
            Finding::CorruptPrefix { object, .. } => {
                !repaired.removed.contains(&(*object, Area::Shared))
                    && !repaired.replaced.contains(&(*object, Area::Shared))
            }
            Finding::Mode { .. }
            | Finding::Manifest { .. }
            | Finding::Missing { .. }
            | Finding::MissingSource { .. }
            | Finding::Lost { .. }
            | Finding::Root { .. } => true,
        })
        .cloned()
        .collect();
    outcome(&left, &repaired.checkup)
}
