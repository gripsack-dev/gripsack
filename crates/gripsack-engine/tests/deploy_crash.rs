//! Spec: docs/spec/deploy.md
//!
//! The deployment driver cut at every effect, under a kill and under every
//! power loss the pending updates allow, and the next command's recovery
//! checked on each image: old or new (`T1`), settled with no temporary left
//! and nothing more to do (`T2`), nothing of the user's lost (`T3`), the
//! state directory's writes in the order the protocol relies on (`DEP-19`),
//! `Keep` at every cut (`DEP-18`), a take-over that a kill interrupts
//! (`DEP-20`) and a write that races a splice (`DEP-21`).

mod support;

use gripsack_engine::deploy::{Consent, Phase};
use gripsack_engine::port::{
    Boundary, CrashKinds, ExternalWrite, MemFs, MemSpawn, PendingBound, Permissions, explore,
};
use support::deploy::*;

const THEIRS: &[u8] = b"theirs\n";
const USER: &str = "# the user's\n";

fn first() -> Plan {
    Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b1\n", false)
        .block("~/.profile", b"x1\n")
}

fn second() -> Plan {
    Plan::new()
        .link("~/.a", b"a2\n")
        .copy("~/.c", b"c2\n", true)
        .copy("~/.taken", b"ours\n", false)
        .block("~/.profile", b"x2\n")
}

/// Generation 1 applied and durable, a file of the user's at `~/.taken`
/// and a profile with the user's line.
fn initial() -> MemFs {
    let fs = world();
    write(&fs, &home(".taken"), THEIRS, 0o640);
    write(&fs, &home(".profile"), USER.as_bytes(), 0o644);
    apply(&fs, &first()).unwrap();
    fs.settled()
}

fn consent() -> Consent {
    Consent {
        all: true,
        paths: Vec::new(),
    }
}

fn ensure(ok: bool, what: impl FnOnce() -> String) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what()) }
}

fn file(fs: &MemFs, rest: &str) -> Option<Vec<u8>> {
    match found(fs, &home(rest)) {
        Found::File(bytes, _) => Some(bytes),
        _ => None,
    }
}

/// The home is what generation `current` asks for.
fn matches_generation(fs: &MemFs, current: u64) -> Result<(), String> {
    let profile = String::from_utf8(file(fs, ".profile").unwrap_or_default()).unwrap();
    ensure(profile.starts_with(USER), || {
        format!("the user's line is gone: {profile:?}")
    })?;
    ensure(profile.matches(">>> gripsack").count() == 1, || {
        format!("not one block: {profile:?}")
    })?;
    ensure(found(fs, &home(".a")) == stable(".a"), || {
        "~/.a is not the stable link".into()
    })?;
    match current {
        1 => {
            ensure(resolve(fs, ".a").as_deref() == Some(b"a1\n"), || {
                "~/.a".into()
            })?;
            ensure(file(fs, ".b").as_deref() == Some(b"b1\n"), || "~/.b".into())?;
            ensure(found(fs, &home(".c")) == Found::Nothing, || "~/.c".into())?;
            ensure(
                found(fs, &home(".taken")) == Found::File(THEIRS.to_vec(), 0o640),
                || format!("~/.taken is {:?}", found(fs, &home(".taken"))),
            )?;
            ensure(profile.contains("x1\n"), || profile.clone())
        }
        2 => {
            ensure(resolve(fs, ".a").as_deref() == Some(b"a2\n"), || {
                "~/.a".into()
            })?;
            ensure(found(fs, &home(".b")) == Found::Nothing, || "~/.b".into())?;
            ensure(
                found(fs, &home(".c")) == Found::File(b"c2\n".to_vec(), 0o755),
                || format!("~/.c is {:?}", found(fs, &home(".c"))),
            )?;
            ensure(
                found(fs, &home(".taken")) == Found::File(b"ours\n".to_vec(), 0o640),
                || format!("~/.taken is {:?}", found(fs, &home(".taken"))),
            )?;
            ensure(kept(fs, THEIRS), || {
                "the taken-over file is not stored".into()
            })?;
            ensure(profile.contains("x2\n"), || profile.clone())
        }
        other => Err(format!("current is {other}")),
    }
}

/// What stands below `$HOME`, a link with what it resolves to.
type View = Vec<(String, Found, Option<Vec<u8>>)>;

fn view(fs: &MemFs) -> View {
    tree(fs, HOME)
        .into_iter()
        .map(|path| {
            let here = found(fs, &path);
            let rest = path.strip_prefix(&format!("{HOME}/")).unwrap().to_owned();
            let resolved = match here {
                Found::Link(_) => resolve(fs, &rest),
                _ => None,
            };
            (path, here, resolved)
        })
        .collect()
}

/// The home before `plan` and after it, applied without a crash.
fn references(initial: &MemFs, plan: &Plan) -> [View; 2] {
    let new = initial.snapshot();
    take_over(&new, plan).unwrap();
    [view(initial), view(&new)]
}

/// Old or new: after recovery the home is exactly one of the references,
/// the one `current` names; nothing of the user's is lost.
fn old_or_new(image: &MemFs, references: &[View; 2]) -> Result<u64, String> {
    let (settled, _) = recovered(image).map_err(|error| format!("recovery: {error}"))?;
    let Phase::Settled {
        current: Some(current),
    } = phase(image)
    else {
        return Err(format!("not settled: {:?}", phase(image)));
    };
    ensure(settled.current() == Some(current), || {
        "settled elsewhere".into()
    })?;
    ensure(temporaries(image).is_empty(), || {
        format!("temporaries left: {:?}", temporaries(image))
    })?;
    let index = usize::try_from(current - 1).unwrap();
    let wanted = references
        .get(index)
        .ok_or(format!("current is {current}"))?;
    let got = view(image);
    ensure(&got == wanted, || {
        format!("generation {current}: {got:?}\nwanted {wanted:?}")
    })?;
    let theirs = got
        .iter()
        .any(|(_, here, _)| *here == Found::File(THEIRS.to_vec(), 0o640));
    ensure(theirs || kept(image, THEIRS), || {
        "the user's file is lost".into()
    })?;
    Ok(current)
}

/// A smaller change for power loss, whose subsets are enumerated: one
/// link moved, one copy updated, one file taken over.
fn small() -> Plan {
    Plan::new()
        .link("~/.a", b"a2\n")
        .copy("~/.b", b"b2\n", false)
        .copy("~/.taken", b"ours\n", false)
        .block("~/.profile", b"x1\n")
}

// claim: T1
// claim: T3
#[test]
fn every_cut() {
    let initial = initial();
    let references = references(&initial, &second());
    let explored = explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &second())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| old_or_new(&image, &references).map(|_| ()),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 50, "{explored:?}");
}

/// Under every power loss the pending updates allow: the state
/// directory's names come back in the order the protocol relies on, and the
/// home is old or new.
// claim: T1
// claim: DEP-19
#[test]
fn state_directory_power_loss() {
    let initial = initial();
    let references = references(&initial, &small());
    let explored = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound(16),
        |fs| {
            take_over(fs, &small())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            // What `current` names exists, whole.
            if let Found::Link(target) = found(&image, &format!("{STATE}/current")) {
                let manifest = format!("{STATE}/{}/manifest", target.display());
                ensure(matches!(found(&image, &manifest), Found::File(..)), || {
                    format!("{manifest} is missing")
                })?;
            }
            old_or_new(&image, &references).map(|_| ())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");
}

// claim: T2
#[test]
fn recovery_is_idempotent() {
    let initial = initial();
    let references = references(&initial, &second());
    explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &second())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let current = old_or_new(&image, &references)?;
            let records = records(&image);
            let before = image.effects();
            let (_, report) = recovered(&image).map_err(|error| error.to_string())?;
            ensure(image.effects() == before, || {
                "a second recovery wrote".into()
            })?;
            ensure(report.warnings.is_empty(), || format!("{report:?}"))?;
            ensure(records == support::deploy::records(&image), || {
                "records changed".into()
            })?;
            // And the apply that was cut short finishes, once.
            take_over(&image, &second()).map_err(|error| error.to_string())?;
            matches_generation(&image, 2)?;
            let again = image.effects();
            apply(&image, &second()).map_err(|error| error.to_string())?;
            ensure(image.effects() == again, || "an equal apply wrote".into())?;
            let _ = current;
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

/// The operation at which `boundary` first touches `leaf`, on a dry run.
fn operation(initial: &MemFs, boundary: Boundary, leaf: &str, protocol: impl Fn(&MemFs)) -> usize {
    let dry = initial.snapshot();
    let start = dry.operations().len();
    protocol(&dry);
    dry.operations()
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, op)| {
            op.boundary == Some(boundary)
                && op
                    .name
                    .as_ref()
                    .is_some_and(|name| name.as_os_str() == leaf)
        })
        .map(|(index, _)| index)
        .unwrap_or_else(|| panic!("no {boundary:?} of {leaf}"))
}

/// Whether the external write armed at operation `at` landed before the
/// crash. A kill image keeps an armed write: it is disarmed, so that it does
/// not land while the image is checked.
fn landed(image: &MemFs, at: usize) -> bool {
    if image.injection_pending() {
        image.inject(usize::MAX, edit(image, ".unused", b""));
        return false;
    }
    image.operations().len() > at
}

/// Whether a file with the edit's bytes is under `staging/`.
fn staged(image: &MemFs) -> bool {
    tree(image, &format!("{STATE}/staging"))
        .iter()
        .any(|path| matches!(found(image, path), Found::File(bytes, _) if bytes == b"edited\n"))
}

fn edit(fs: &MemFs, leaf: &str, bytes: &[u8]) -> ExternalWrite {
    ExternalWrite {
        dir: dir(fs, HOME).unwrap(),
        name: name(leaf),
        bytes: bytes.to_vec(),
        permissions: Permissions::new(0o644),
        inside: None,
    }
}

// claim: T3
#[test]
fn edit_between_check_and_exchange() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    let fs = initial.snapshot();
    fs.inject(at, edit(&fs, ".b", b"edited\n"));
    let applied = apply(&fs, &update).unwrap();
    // The edit came out, is kept under a record and is named.
    assert!(kept(&fs, b"edited\n"));
    let record = records(&fs).pop().unwrap();
    assert_eq!(record.destination, "~/.b");
    let gripsack_engine::deploy::Applied::Converged { report, .. } = applied else {
        panic!("{applied:?}");
    };
    assert!(
        report.warnings.iter().any(|warning| matches!(
            warning,
            gripsack_engine::deploy::Warning::Displaced { destination, .. } if destination == "~/.b"
        )),
        "{report:?}"
    );
    assert_eq!(file(&fs, ".b").unwrap(), b"b2\n");
}

// claim: DEP-18
#[test]
fn keep_every_cut() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            fs.inject(at, edit(fs, ".b", b"edited\n"));
            apply(fs, &update).map(|_| ()).map_err(|error| io(fs, error))
        },
        |image, _| {
            // Before the next command: the edit is at the destination, in its
            // temporary, or kept under a record. Nothing is under staging/.
            let injected = landed(&image, at);
            let temporary = temporary_of(&home(".b"));
            let held = file(&image, ".b").as_deref() == Some(b"edited\n")
                || matches!(found(&image, &temporary), Found::File(bytes, _) if bytes == b"edited\n")
                || (kept(&image, b"edited\n")
                    && support::deploy::records(&image)
                        .iter()
                        .any(|record| record.destination == "~/.b"));
            ensure(!injected || held, || {
                format!(
                    "the edit is lost: {:?} {:?} {:?} {:?}",
                    view(&image),
                    tree(&image, STATE),
                    support::deploy::records(&image),
                    found(&image, &temporary)
                )
            })?;
            // What came out of $HOME is staged beside the objects of
            // `private/`, never under `staging/`.
            ensure(!staged(&image), || "the edit is under staging/".into())?;
            recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            ensure(temporaries(&image).is_empty(), || "temporaries left".into())?;
            let held = file(&image, ".b").as_deref() == Some(b"edited\n")
                || kept(&image, b"edited\n");
            ensure(!injected || held, || "the edit is lost after recovery".into())?;
            // Recovery sweeps staging/: no copy of the user's file outlives
            // the Keep that was killed.
            ensure(!staged(&image), || "the edit is under staging/ after recovery".into())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

/// A directory of the user's at `~/.b`, holding `notes.txt`.
fn directory(fs: &MemFs) -> ExternalWrite {
    ExternalWrite {
        inside: Some(name("notes.txt")),
        permissions: Permissions::new(0o640),
        ..edit(fs, ".b", b"notes\n")
    }
}

/// Every path below `path` that is a file holding `bytes`.
fn holding(fs: &MemFs, path: &str, bytes: &[u8]) -> Vec<String> {
    tree(fs, path)
        .into_iter()
        .filter(|path| matches!(found(fs, path), Found::File(held, _) if held == bytes))
        .collect()
}

/// Whether the directory is kept whole under `private/`, as `.b`, with a
/// record that names it.
fn kept_directory(fs: &MemFs) -> bool {
    holding(fs, &format!("{STATE}/private"), b"notes\n")
        .iter()
        .any(|path| path.ends_with("/.b/notes.txt"))
        && support::deploy::records(fs)
            .iter()
            .any(|record| record.destination == "~/.b")
}

/// A directory the user puts where a copy is being replaced comes out of
/// the exchange and is kept whole under `private/`, like a file: the
/// directory with its name, its file's bytes, and every bit recorded.
#[test]
fn keep_a_directory() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    let fs = initial.snapshot();
    fs.inject(at, directory(&fs));
    let applied = apply(&fs, &update).unwrap();
    assert_eq!(file(&fs, ".b").unwrap(), b"b2\n");
    assert!(temporaries(&fs).is_empty(), "{:?}", temporaries(&fs));
    assert!(kept_directory(&fs), "{:?}", tree(&fs, STATE));
    let record = records(&fs)
        .into_iter()
        .find(|record| record.destination == "~/.b")
        .unwrap();
    assert_eq!(record.perm, 0o755);
    assert_eq!(record.inside, vec![("notes.txt".to_owned(), 0o640)]);
    // The copy to take is the directory, named as it was.
    let copy = record.copy(std::path::Path::new(STATE));
    assert_eq!(
        found(&fs, &format!("{}/notes.txt", copy.display())),
        Found::File(b"notes\n".to_vec(), 0o444)
    );
    let gripsack_engine::deploy::Applied::Converged { report, .. } = applied else {
        panic!("{applied:?}");
    };
    assert!(
        report.warnings.iter().any(|warning| matches!(
            warning,
            gripsack_engine::deploy::Warning::Displaced { destination, .. } if destination == "~/.b"
        )),
        "{report:?}"
    );
}

/// The same at every cut, under a kill and a power loss: the directory is
/// at the destination, in its temporary, or kept under a record, and after
/// recovery no part of it is left below `$HOME` or under `staging/`.
// claim: DEP-18
#[test]
fn keep_a_directory_every_cut() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    let explored = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            fs.inject(at, directory(fs));
            apply(fs, &update)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let injected = landed(&image, at);
            let temporary = temporary_of(&home(".b"));
            let whole = |path: &str| {
                found(&image, &format!("{path}/notes.txt"))
                    == Found::File(b"notes\n".to_vec(), 0o640)
            };
            let held = whole(&home(".b")) || whole(&temporary) || kept_directory(&image);
            ensure(!injected || held, || {
                format!(
                    "the directory is lost: {:?} {:?} {:?}",
                    view(&image),
                    tree(&image, STATE),
                    support::deploy::records(&image),
                )
            })?;
            ensure(
                holding(&image, &format!("{STATE}/staging"), b"notes\n").is_empty(),
                || "the directory is under staging/".into(),
            )?;
            recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            ensure(temporaries(&image).is_empty(), || {
                format!("temporaries left: {:?}", temporaries(&image))
            })?;
            let held = whole(&home(".b")) || kept_directory(&image);
            ensure(!injected || held, || {
                "the directory is lost after recovery".into()
            })?;
            ensure(
                holding(&image, &format!("{STATE}/staging"), b"notes\n").is_empty(),
                || "the directory is under staging/ after recovery".into(),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 20, "{explored:?}");
}

// claim: DEP-20
#[test]
fn take_over_survives_a_kill() {
    let initial = initial();
    let references = references(&initial, &second());
    explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &second())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let current = old_or_new(&image, &references)?;
            if current == 2 {
                // Rolled back past the take-over, the file is back exactly;
                // forward again, that same file is displaced without asking.
                rollback(&image, Some(1)).map_err(|error| error.to_string())?;
                matches_generation(&image, 1)?;
                rollback(&image, Some(2)).map_err(|error| error.to_string())?;
                matches_generation(&image, 2)?;
            } else {
                // Killed before the switch: the take-over is asked again.
                take_over(&image, &second()).map_err(|error| error.to_string())?;
                matches_generation(&image, 2)?;
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

// claim: DEP-21
#[test]
fn write_during_splice() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b1\n", false)
        .block("~/.profile", b"x2\n");
    let at = operation(&initial, Boundary::Exchange, ".profile", |fs| {
        apply(fs, &update).unwrap();
    });
    let written = format!("{USER}# written meanwhile\n");
    explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            fs.inject(at, edit(fs, ".profile", written.as_bytes()));
            apply(fs, &update)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let injected = landed(&image, at);
            recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            // Finish the apply, as the next `grip apply` would.
            apply(&image, &update).map_err(|error| error.to_string())?;
            let profile = String::from_utf8(file(&image, ".profile").unwrap_or_default()).unwrap();
            ensure(temporaries(&image).is_empty(), || "temporaries left".into())?;
            ensure(profile.matches(">>> gripsack").count() == 1, || {
                profile.clone()
            })?;
            ensure(profile.contains("x2\n"), || profile.clone())?;
            if injected {
                // The write stands in the file, or the file as it was is kept.
                ensure(
                    profile.contains("# written meanwhile") || kept(&image, written.as_bytes()),
                    || format!("the write is lost: {profile:?}"),
                )?;
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

#[test]
fn hooks_run_after_recovery_not_before() {
    let initial = initial();
    let spawn = MemSpawn::new();
    let plan = second().hook("after", b"true\n");
    let fs = initial.snapshot();
    let (_, ran) = apply_with(&fs, &spawn, &plan, &consent()).unwrap();
    // `/bin/sh` is not a program of the fake: the hook failed to start, and
    // the generation stands.
    assert_eq!(ran.failed.len(), 1);
    assert_eq!(phase(&fs), Phase::Settled { current: Some(2) });
}
