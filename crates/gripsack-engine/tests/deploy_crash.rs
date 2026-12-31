//! Spec: docs/spec/deploy.md
//!
//! The deployment driver cut at every effect, under a kill and under every
//! power loss the pending updates allow, and the next command's recovery
//! checked on each image: old or new (`T1`), settled with every interrupted
//! public slot intact and reported (`T2`), nothing of the user's lost (`T3`), the
//! state directory's writes in the order the protocol relies on (`DEP-19`),
//! `Keep` at every cut (`DEP-18`), a take-over that a kill interrupts
//! (`DEP-20`) and a write that races a splice (`DEP-21`).

mod support;

use gripsack_engine::deploy::{self, Applied, Consent, Phase};
use gripsack_engine::gc::verify::{self, Left};
use gripsack_engine::port::{
    Boundary, CrashKinds, ExternalWrite, Fs, FsRead, MemFs, MemLocks, MemSpawn, Mount,
    PendingBound, Permissions, explore,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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

/// Every entry of the public slots, including directory modes and link
/// targets. It is the *pre-recovery* image that defines what must remain.
type Slots = BTreeMap<String, (Found, u32)>;

fn slots(fs: &MemFs) -> Slots {
    let mut out = Slots::new();
    for slot in temporaries(fs) {
        let entries = tree(fs, &slot);
        for path in std::iter::once(slot).chain(entries) {
            let (parent, leaf) = path.rsplit_once('/').unwrap();
            let meta = fs.metadata(&dir(fs, parent).unwrap(), &name(leaf)).unwrap();
            out.insert(path.clone(), (found(fs, &path), meta.permissions.bits()));
        }
    }
    out
}

/// The two read-only inventories that the real status and doctor display.
/// Key equality (not a prefix of another path) identifies a public slot.
fn reports(fs: &MemFs) -> (BTreeMap<PathBuf, String>, BTreeMap<PathBuf, String>) {
    let home = Path::new(HOME);
    let state = Path::new(STATE);
    let current = deploy::current(fs, state).unwrap();
    let generations: Vec<_> = current.iter().map(|(_, generation)| generation).collect();
    let status = deploy::retained::paths(fs, home, state, &generations).unwrap();
    let doctor = verify::verify(fs, state, home, false, &MemLocks::new())
        .unwrap()
        .unwrap()
        .left
        .into_iter()
        .filter_map(|entry| match entry {
            Left::Retained { path, detail } => Some((path, detail)),
            Left::Beside { path, destination } => Some((path, destination)),
            Left::Staging(_) | Left::Unfinished(_) => None,
        })
        .collect();
    (status, doctor)
}

fn check_slots(fs: &MemFs, before: &Slots) -> Result<(), String> {
    let after = slots(fs);
    ensure(&after == before, || {
        format!("recovery changed a public slot: {before:?} -> {after:?}")
    })?;
    if !before.is_empty() {
        let (status, doctor) = reports(fs);
        for path in temporaries(fs) {
            for report in [&status, &doctor] {
                ensure(report.contains_key(Path::new(&path)), || {
                    format!("{path} was not reported: {report:?}")
                })?;
            }
        }
    }
    Ok(())
}

fn recover_keeping_slots(fs: &MemFs) -> Result<(deploy::Settled, deploy::ConvergeReport), String> {
    let before = slots(fs);
    let result = recovered(fs).map_err(|error| format!("recovery: {error}"))?;
    check_slots(fs, &before)?;
    Ok(result)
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
    let before = slots(image);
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
    check_slots(image, &before)?;
    let index = usize::try_from(current - 1).unwrap();
    let wanted = references
        .get(index)
        .ok_or(format!("current is {current}"))?;
    let mut got = view(image);
    got.retain(|(path, _, _)| !before.contains_key(path));
    // A directory Gripsack made stays only for the working file in it.
    got.retain(|entry| {
        let (path, here, _) = entry;
        let holds = before
            .keys()
            .any(|kept| kept.starts_with(&format!("{path}/")));
        *here != Found::Dir || !holds || wanted.contains(entry)
    });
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

/// Generation 1 as in `initial`, in a home on a filesystem without
/// `RENAME_NOREPLACE` (WSL drvfs, #589): every absent destination is
/// created by an exclusive `linkat` or `symlinkat` and its temporary
/// removed.
fn initial_without_noreplace() -> MemFs {
    let fs = world();
    fs.mount(
        &dir(&fs, HOME).unwrap(),
        Mount {
            noreplace: false,
            ..Mount::default()
        },
    );
    write(&fs, &home(".taken"), THEIRS, 0o640);
    write(&fs, &home(".profile"), USER.as_bytes(), 0o644);
    apply(&fs, &first()).unwrap();
    fs.settled()
}

/// `second` without the removal of `~/.b`: Withdraw keeps
/// `RENAME_NOREPLACE` alone and fails where it is missing (#589).
fn grown() -> Plan {
    Plan::new()
        .link("~/.a", b"a2\n")
        .copy("~/.b", b"b1\n", false)
        .copy("~/.c", b"c2\n", true)
        .link("~/.d", b"d2\n")
        .copy("~/.taken", b"ours\n", false)
        .block("~/.profile", b"x2\n")
}

// claim: DEP-36
#[test]
fn without_noreplace_every_cut_is_old_or_new() {
    let initial = initial_without_noreplace();
    assert_eq!(temporaries(&initial), Vec::<String>::new());
    assert_eq!(file(&initial, ".b").unwrap(), b"b1\n");
    let references = references(&initial, &grown());
    let explored = explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &grown())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            // A public slot the kill interrupted stays and is reported (T2).
            let before = slots(&image);
            old_or_new(&image, &references)?;
            // The apply that was cut short finishes, and leaves no
            // temporary of its own beside a destination.
            take_over(&image, &grown()).map_err(|error| error.to_string())?;
            let [_, wanted] = &references;
            let mut got = view(&image);
            got.retain(|(path, _, _)| !before.contains_key(path));
            ensure(got == *wanted, || {
                format!("finished: {got:?}\nwanted {wanted:?}")
            })?;
            let left: Vec<String> = temporaries(&image)
                .into_iter()
                .filter(|path| !before.contains_key(path))
                .collect();
            ensure(left.is_empty(), || format!("left {left:?}"))
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 50, "{explored:?}");
}

/// Without `RENAME_NOREPLACE` an object that appears at an absent
/// destination just before the exclusive link is never replaced (#589).
// claim: DEP-36
#[test]
fn without_noreplace_a_racing_create_is_not_replaced() {
    let initial = initial_without_noreplace();
    let racing = edit(&initial, ".c", b"edited\n");
    let at = operation(&initial, Boundary::Link, ".c", |fs| {
        take_over(fs, &grown()).unwrap();
    });
    let fs = initial.snapshot();
    fs.inject(at, racing);
    let _ = take_over(&fs, &grown());
    assert!(
        file(&fs, ".c").as_deref() == Some(b"edited\n".as_slice()) || kept(&fs, b"edited\n"),
        "the racing file is lost"
    );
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
fn landed(image: &MemFs, at: usize, injection: &ExternalWrite) -> bool {
    if image.injection_pending() {
        // Opening the home would advance the operation counter and could
        // deliver the pending edit while inspecting this image.
        image.inject(usize::MAX, injection.clone());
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
    let edited = edit(&initial, ".b", b"edited\n");
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    let fs = initial.snapshot();
    fs.inject(at, edited);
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

// claim: DEP-12
#[test]
fn copy_admission_survives_recovery_but_not_a_racing_edit() {
    let initial = world();
    write(&initial, &home("app"), b"same", 0o777);
    let initial = initial.settled();
    let plan = Plan::new().copy("~/app", b"same", false);
    explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| apply(fs, &plan).map(|_| ()).map_err(|error| io(fs, error)),
        |image, _| {
            let (settled, _) = recovered(&image).map_err(|error| error.to_string())?;
            let perm = if settled.current().is_some() {
                0o664
            } else {
                0o777
            };
            ensure(
                found(&image, &home("app")) == Found::File(b"same".to_vec(), perm),
                || format!("after recovery: {:?}", found(&image, &home("app"))),
            )
        },
    )
    .unwrap();

    let at = operation(&initial, Boundary::Exchange, "app", |fs| {
        apply(fs, &plan).unwrap();
    });
    let fs = initial.snapshot();
    fs.inject(at, edit(&fs, "app", b"new bytes"));
    apply(&fs, &plan).unwrap();
    assert!(kept(&fs, b"new bytes"));
    assert_eq!(records(&fs).pop().unwrap().destination, "~/app");
}

// claim: DEP-18
#[test]
fn keep_every_cut() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let edited = edit(&initial, ".b", b"edited\n");
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            fs.inject(at, edited.clone());
            apply(fs, &update)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            // Before the next command: the edit is at the destination, in its
            // temporary, or kept under a record. Nothing is under staging/.
            let injected = landed(&image, at, &edited);
            let public_edit = |fs: &MemFs| {
                temporaries(fs)
                    .iter()
                    .any(|path| found(fs, path) == Found::File(b"edited\n".to_vec(), 0o644))
            };
            let held = file(&image, ".b").as_deref() == Some(b"edited\n")
                || public_edit(&image)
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
                    temporaries(&image)
                )
            })?;
            // What came out of $HOME is staged beside the objects of
            // `private/`, never under `staging/`.
            ensure(!staged(&image), || "the edit is under staging/".into())?;
            recover_keeping_slots(&image)?;
            let held = file(&image, ".b").as_deref() == Some(b"edited\n")
                || public_edit(&image)
                || kept(&image, b"edited\n");
            ensure(!injected || held, || {
                "the edit is lost after recovery".into()
            })?;
            // Recovery sweeps staging/: no copy of the user's file outlives
            // the Keep that was killed.
            ensure(!staged(&image), || {
                "the edit is under staging/ after recovery".into()
            })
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
    records(fs).iter().any(|record| {
        record.destination == "~/.b"
            && record.perm == 0o755
            && record.inside == [("notes.txt".into(), 0o640)]
            && found(
                fs,
                record
                    .copy(Path::new(STATE))
                    .join("notes.txt")
                    .to_str()
                    .unwrap(),
            ) == Found::File(b"notes\n".to_vec(), 0o444)
    })
}

fn notes_at(fs: &MemFs, path: &str) -> bool {
    found(fs, &format!("{path}/notes.txt")) == Found::File(b"notes\n".to_vec(), 0o640)
}

fn sole_aside(fs: &MemFs) -> String {
    let asides = temporaries(fs);
    let [aside] = asides.as_slice() else {
        panic!("expected one visible retained path, found {asides:?}");
    };
    assert!(aside.starts_with(&home("gripsack-kept-")), "{aside}");
    aside.clone()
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
    let replacement = directory(&initial);
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    let fs = initial.snapshot();
    fs.inject(at, replacement);
    let applied = apply(&fs, &update).unwrap();
    assert_eq!(file(&fs, ".b").unwrap(), b"b2\n");
    let aside = sole_aside(&fs);
    assert!(notes_at(&fs, &aside));
    let (status, doctor) = reports(&fs);
    for report in [status, doctor] {
        assert!(report.contains_key(Path::new(&aside)), "{report:?}");
    }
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

fn directory_takeover() -> (MemFs, Plan) {
    let fs = world();
    write(&fs, &home("entry/notes.txt"), b"notes\n", 0o640);
    (
        fs.settled(),
        Plan::new().copy("~/entry", b"deployed\n", false),
    )
}

/// Actual planned destination and syscall indexes, from an uncut replay.
/// MemFs allocates the same nonce from the same initial image.
fn capture_boundary(initial: &MemFs, plan: &Plan) -> (String, usize, usize) {
    let dry = initial.snapshot();
    let result = take_over(&dry, plan).unwrap();
    assert!(matches!(result, Applied::Converged { .. }), "{result:?}");
    let aside = sole_aside(&dry);
    assert!(notes_at(&dry, &aside));
    assert_eq!(file(&dry, "entry").as_deref(), Some(&b"deployed\n"[..]));
    let leaf = name(aside.rsplit('/').next().unwrap());
    let op = dry
        .operations()
        .iter()
        .position(|op| {
            op.boundary == Some(Boundary::TreePublish) && op.name.as_ref() == Some(&leaf)
        })
        .unwrap();
    let effect = dry
        .trace()
        .iter()
        .position(|op| op.boundary == Boundary::TreePublish && op.name.as_ref() == Some(&leaf))
        .unwrap();
    (aside, op, effect)
}

/// The record identifies the *archived* directory, even when something
/// entirely different stood at its public path at the capture syscall.
fn directory_archive(fs: &MemFs) -> PathBuf {
    let records = records(fs);
    let [record] = records.as_slice() else {
        panic!("expected one directory archive record: {records:?}");
    };
    assert_eq!(record.destination, "~/entry");
    assert_eq!(record.perm, 0o755);
    assert_eq!(record.inside, [("notes.txt".to_owned(), 0o640)]);
    let copy = record.copy(Path::new(STATE));
    assert_eq!(names(fs, copy.to_str().unwrap()), ["notes.txt"]);
    assert_eq!(
        found(fs, copy.join("notes.txt").to_str().unwrap()),
        Found::File(b"notes\n".to_vec(), 0o444)
    );
    copy
}

fn capture_report(fs: &MemFs, aside: &str, confirmed: bool) {
    let archive = directory_archive(fs);
    let (status, doctor) = reports(fs);
    for report in [status, doctor] {
        let detail = report
            .get(Path::new(aside))
            .unwrap_or_else(|| panic!("did not individually report {aside}: {report:?}"));
        for expected in [home("entry").as_str(), archive.to_str().unwrap()] {
            assert!(detail.contains(expected), "{aside}: {detail}");
        }
        assert!(detail.contains("may differ"), "{aside}: {detail}");
        assert_eq!(
            detail.contains("move not confirmed"),
            !confirmed,
            "{detail}"
        );
    }
}

fn move_in_home(fs: &MemFs, from: &str, to: &str) {
    let parent = dir(fs, HOME).unwrap();
    fs.rename_noreplace(&parent, &name(from), &parent, &name(to))
        .unwrap();
}

#[test]
fn capture_archives_a_but_moves_the_replacement_b() {
    let (fs, plan) = directory_takeover();
    let replacement = ExternalWrite {
        inside: Some(name("replacement")),
        permissions: Permissions::new(0o610),
        ..edit(&fs, "entry", b"B, not the archive\n")
    };
    let (aside, at, _) = capture_boundary(&fs, &plan);
    fs.inject(at, replacement);
    let applied = take_over(&fs, &plan).unwrap();
    assert!(matches!(applied, Applied::Converged { .. }), "{applied:?}");
    assert!(!fs.injection_pending());
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
    assert_eq!(file(&fs, "entry").unwrap(), b"deployed\n");
    assert_eq!(sole_aside(&fs), aside);
    assert_eq!(names(&fs, &aside), ["replacement"]);
    assert_eq!(
        found(&fs, &format!("{aside}/replacement")),
        Found::File(b"B, not the archive\n".to_vec(), 0o610)
    );
    capture_report(&fs, &aside, true);
}

#[test]
fn occupied_aside_never_rearms_capture() {
    let (fs, plan) = directory_takeover();
    let parent = dir(&fs, HOME).unwrap();
    let (aside, at, _) = capture_boundary(&fs, &plan);
    let leaf = aside.rsplit('/').next().unwrap();
    // The collision is installed AT rename, after the allocation check.
    fs.inject(
        at,
        ExternalWrite {
            inside: Some(name("foreign")),
            permissions: Permissions::new(0o640),
            dir: parent,
            name: name(leaf),
            bytes: b"never move or clear this\n".to_vec(),
        },
    );
    take_over(&fs, &plan).unwrap_err();
    assert!(!fs.injection_pending());
    assert_eq!(phase(&fs), Phase::Converging { from: 0, to: 1 });
    let collision = Found::File(b"never move or clear this\n".to_vec(), 0o640);
    assert_eq!(found(&fs, &format!("{aside}/foreign")), collision);
    assert!(notes_at(&fs, &home("entry")));
    capture_report(&fs, &aside, false);
    // Even when that name becomes vacant, the authority was spent.
    move_in_home(&fs, leaf, "owner-saved-collision");
    recovered(&fs).unwrap_err();
    assert_eq!(found(&fs, &aside), Found::Nothing);
    assert!(notes_at(&fs, &home("entry")));
    capture_report(&fs, &aside, false);
    move_in_home(&fs, "entry", "owner-saved-source");
    let (settled, _) = recovered(&fs).unwrap();
    assert_eq!(settled.current(), Some(1));
    assert_eq!(file(&fs, "entry").unwrap(), b"deployed\n");
    assert!(notes_at(&fs, &home("owner-saved-source")));
    assert_eq!(
        found(&fs, &home("owner-saved-collision/foreign")),
        collision
    );
    assert!(temporaries(&fs).is_empty());
}

/// An intent without a receipt of completion looks the same before the
/// syscall and after someone moves the aside and reoccupies the live path.
/// Neither history can grant another move, on kill or on durable restart.
#[test]
fn ambiguous_restart_never_moves_a_reoccupied_destination() {
    let (initial, plan) = directory_takeover();
    let (aside, _, at) = capture_boundary(&initial, &plan);
    for moved in [false, true] {
        let fs = initial.snapshot();
        fs.crash_at(at + usize::from(moved));
        let crash = take_over(&fs, &plan).unwrap_err();
        assert!(MemFs::is_crash(&io(&fs, crash)));
        for image in [fs.kill(), fs.power_loss(|_| true).0] {
            if moved {
                assert!(notes_at(&image, &aside));
                move_in_home(&image, aside.rsplit('/').next().unwrap(), "owner-saved-a");
            } else {
                assert!(notes_at(&image, &home("entry")));
                move_in_home(&image, "entry", "owner-saved-a");
            }
            write(&image, &home("entry/new"), b"later occupant\n", 0o600);
            for _ in 0..2 {
                recovered(&image).unwrap_err();
                assert_eq!(phase(&image), Phase::Converging { from: 0, to: 1 });
                assert_eq!(found(&image, &aside), Found::Nothing);
                assert_eq!(names(&image, &home("entry")), ["new"]);
                assert_eq!(
                    found(&image, &home("entry/new")),
                    Found::File(b"later occupant\n".to_vec(), 0o600)
                );
                capture_report(&image, &aside, false);
            }
            move_in_home(&image, "entry", "owner-saved-b");
            assert_eq!(recovered(&image).unwrap().0.current(), Some(1));
            assert_eq!(file(&image, "entry").unwrap(), b"deployed\n");
            assert!(notes_at(&image, &home("owner-saved-a")));
            assert_eq!(
                found(&image, &home("owner-saved-b/new")),
                Found::File(b"later occupant\n".to_vec(), 0o600)
            );
            assert!(temporaries(&image).is_empty());
        }
    }
}

#[test]
fn consented_capture_every_cut() {
    let (initial, plan) = directory_takeover();
    let (aside, _, _) = capture_boundary(&initial, &plan);
    let explored = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            take_over(fs, &plan)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let source = home("entry");
            let saved = home("owner-saved");
            let at_live = notes_at(&image, &source);
            let at_aside = notes_at(&image, &aside);
            ensure(at_live ^ at_aside, || {
                format!("not one original directory: {:?}", view(&image))
            })?;
            if at_aside {
                directory_archive(&image);
            }
            let before = slots(&image);
            let current = match recovered(&image) {
                Ok((settled, _)) => settled.current(),
                Err(error) => {
                    // Only a durable one-shot intent + an occupied live path
                    // permits this refusal. Resolve it as the owner would.
                    ensure(
                        at_live && matches!(phase(&image), Phase::Converging { from: 0, to: 1 }),
                        || format!("unexpected refusal: {error}"),
                    )?;
                    capture_report(&image, &aside, false);
                    check_slots(&image, &before)?;
                    ensure(notes_at(&image, &source), || {
                        "source moved on restart".to_owned()
                    })?;
                    move_in_home(&image, "entry", "owner-saved");
                    recovered(&image).map_err(|e| e.to_string())?.0.current()
                }
            };
            if current.is_none() {
                // The original apply never switched: no authority to capture
                // until consent is given again.
                ensure(notes_at(&image, &source), || {
                    "source moved before commit".to_owned()
                })?;
                take_over(&image, &plan).map_err(|e| e.to_string())?;
            }
            ensure(
                matches!(phase(&image), Phase::Settled { current: Some(_) }),
                || "not settled after the next apply".to_owned(),
            )?;
            ensure(
                file(&image, "entry").as_deref() == Some(b"deployed\n"),
                || format!("destination did not converge: {:?}", view(&image)),
            )?;
            directory_archive(&image);
            let after = slots(&image);
            for (path, occupant) in &before {
                ensure(after.get(path) == Some(occupant), || {
                    format!("changed {path}")
                })?;
            }
            let original = temporaries(&image)
                .into_iter()
                .filter(|p| notes_at(&image, p))
                .count()
                + usize::from(notes_at(&image, &saved));
            ensure(original == 1, || {
                format!("lost or duplicated original: {:?}", view(&image))
            })?;
            check_slots(&image, &after)?;
            recovered(&image).map_err(|e| e.to_string())?;
            check_slots(&image, &after)
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(explored.images > explored.cuts);
}

/// The same at every cut, under a kill and a power loss: the directory is
/// at the destination or in its visible slot. No public occupant is removed
/// to settle the managed destinations; no part of the directory is in staging.
// claim: DEP-18
#[test]
fn keep_a_directory_every_cut() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let references = references(&initial, &update);
    let replacement = directory(&initial);
    let at = operation(&initial, Boundary::Exchange, ".b", |fs| {
        apply(fs, &update).unwrap();
    });
    let explored = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            fs.inject(at, replacement.clone());
            apply(fs, &update)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let injected = landed(&image, at, &replacement);
            // Exactly on return from exchange no archive receipt has yet
            // been written. Do not let an imagined private copy discharge
            // the preservation requirement on this cut.
            if injected
                && image.trace().last().is_some_and(|event| {
                    event.boundary == Boundary::Exchange && event.name.as_ref() == Some(&name(".b"))
                })
            {
                ensure(records(&image).is_empty(), || {
                    "premature displaced record".into()
                })?;
                ensure(
                    holding(&image, &format!("{STATE}/private"), b"notes\n").is_empty(),
                    || "an archive was claimed at the exchange cut".into(),
                )?;
            }
            let at_live = home(".b");
            let stands = |fs: &MemFs| {
                notes_at(fs, &at_live) || temporaries(fs).iter().any(|p| notes_at(fs, p))
            };
            let held = stands(&image);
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
            let before = slots(&image);
            let (settled, report) = recover_keeping_slots(&image)?;
            let Some(generation @ (1 | 2)) = settled.current() else {
                return Err(format!("wrong generation: {settled:?}"));
            };
            let live_directory = notes_at(&image, &at_live);
            if live_directory && generation == 2 {
                ensure(
                    report.left.contains(&deploy::Left::Drift("~/.b".into())),
                    || format!("unreported drift at {at_live}: {report:?}"),
                )?;
            }
            let expected = &references[usize::try_from(generation - 1).unwrap()];
            let managed = |path: &str| {
                !before.contains_key(path)
                    && !(live_directory && Path::new(path).starts_with(&at_live))
            };
            let current = view(&image);
            ensure(
                current
                    .iter()
                    .filter(|(p, ..)| managed(p))
                    .eq(expected.iter().filter(|(p, ..)| managed(p))),
                || format!("did not converge to generation {generation}: {current:?}"),
            )?;
            ensure(!injected || stands(&image), || {
                "the original directory is lost after recovery".into()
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
    let written = format!("{USER}# written meanwhile\n");
    let edited = edit(&initial, ".profile", written.as_bytes());
    let at = operation(&initial, Boundary::Exchange, ".profile", |fs| {
        apply(fs, &update).unwrap();
    });
    explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            fs.inject(at, edited.clone());
            apply(fs, &update)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let injected = landed(&image, at, &edited);
            recover_keeping_slots(&image)?;
            let after_recovery = slots(&image);
            // Finish the apply, as the next `grip apply` would.
            apply(&image, &update).map_err(|error| error.to_string())?;
            let profile = String::from_utf8(file(&image, ".profile").unwrap_or_default()).unwrap();
            check_slots(&image, &after_recovery)?;
            ensure(profile.matches(">>> gripsack").count() == 1, || {
                profile.clone()
            })?;
            ensure(profile.contains("x2\n"), || profile.clone())?;
            if injected {
                // The write stands in the file, or the file as it was is kept.
                ensure(
                    profile.contains("# written meanwhile")
                        || kept(&image, written.as_bytes())
                        || after_recovery.values().any(|(node, _)| {
                            matches!(node, Found::File(bytes, _) if bytes == written.as_bytes())
                        }),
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

// ---- an external link that takes over a link of the user's (#613) ---------

const ORIGINAL: &str = "/usr/old/clangd";
const VENDOR: &str = "/opt/vendor/clangd";

fn link_at(fs: &MemFs, rest: &str, target: &str) {
    let (parent, leaf) = rest.rsplit_once('/').unwrap();
    write(fs, &home(&format!("{parent}/.keep")), b"", 0o644);
    fs.symlink(
        &dir(fs, &home(parent)).unwrap(),
        &name(leaf),
        Path::new(target),
    )
    .unwrap();
}

fn external_first() -> Plan {
    Plan::new().link("~/.a", b"a1\n")
}

fn external_second() -> Plan {
    Plan::new()
        .link("~/.a", b"a1\n")
        .external("~/.local/bin/clangd", VENDOR)
}

/// Generation 1 applied, and the user's own link where generation 2 puts
/// an external one; neither target exists.
fn external_initial() -> MemFs {
    let fs = world();
    link_at(&fs, ".local/bin/clangd", ORIGINAL);
    apply(&fs, &external_first()).unwrap();
    fs.settled()
}

/// Whether `private/` keeps the user's link, as a link.
fn kept_link(fs: &MemFs, target: &str) -> bool {
    names(fs, &format!("{STATE}/private")).iter().any(|digest| {
        found(fs, &format!("{STATE}/private/{digest}/clangd")) == Found::Link(PathBuf::from(target))
    })
}

/// The generation's link of `~/REST`, as text.
fn served(fs: &MemFs, rest: &str) -> Found {
    let Found::Link(current) = found(fs, &format!("{STATE}/current")) else {
        return Found::Nothing;
    };
    found(fs, &format!("{STATE}/{}/home/{rest}", current.display()))
}

/// Killed at every effect of a take-over by an external link, the next
/// command finds the user's link where it was or kept as a link, and the
/// stable link through a generation that names the target as written; a
/// rollback then puts the user's link back, records nothing new and reads
/// neither target.
// claim: DEP-35
#[test]
fn every_cut_of_an_external_take_over() {
    let initial = external_initial();
    let explored = explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &external_second())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            recovered(&image).map_err(|error| error.to_string())?;
            let at = found(&image, &home(".local/bin/clangd"));
            if at == stable(".local/bin/clangd") {
                ensure(
                    served(&image, ".local/bin/clangd") == Found::Link(VENDOR.into()),
                    || format!("served {:?}", served(&image, ".local/bin/clangd")),
                )?;
                ensure(kept_link(&image, ORIGINAL), || {
                    "the user's link is lost".into()
                })?;
            } else {
                ensure(at == Found::Link(ORIGINAL.into()), || {
                    format!("~ holds {at:?}")
                })?;
            }
            let before = records(&image).len();
            take_over(&image, &external_second()).map_err(|error| error.to_string())?;
            rollback(&image, Some(1)).map_err(|error| error.to_string())?;
            ensure(
                found(&image, &home(".local/bin/clangd")) == Found::Link(ORIGINAL.into()),
                || {
                    format!(
                        "after rollback: {:?}",
                        found(&image, &home(".local/bin/clangd"))
                    )
                },
            )?;
            ensure(records(&image).len() == before, || {
                "a rollback recaptured".into()
            })?;
            ensure(
                found(&image, ORIGINAL) == Found::Nothing
                    && found(&image, VENDOR) == Found::Nothing,
                || "a target was made".into(),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 10, "{explored:?}");
}

/// A file written over the destination between the check and the
/// exchange comes out and is kept; the user's link stays kept as a link.
// claim: DEP-35
#[test]
fn a_retarget_that_races_an_external_take_over_is_kept() {
    let initial = external_initial();
    let at = operation(&initial, Boundary::Exchange, "clangd", |fs| {
        take_over(fs, &external_second()).unwrap();
    });
    let fs = initial.snapshot();
    // Opening the directory is an operation the dry run did not make: count
    // it, so that the write lands right before the exchange of the dry run.
    let bin = dir(&fs, &home(".local/bin")).unwrap();
    let at = at + fs.operations().len() - initial.operations().len();
    fs.inject(
        at,
        ExternalWrite {
            dir: bin,
            name: name("clangd"),
            bytes: b"edited\n".to_vec(),
            permissions: Permissions::new(0o755),
            inside: None,
        },
    );
    take_over(&fs, &external_second()).unwrap();
    assert!(kept(&fs, b"edited\n"), "the racing write is lost");
    assert!(kept_link(&fs, ORIGINAL), "the user's link is lost");
    assert_eq!(
        found(&fs, &home(".local/bin/clangd")),
        stable(".local/bin/clangd")
    );
    assert_eq!(served(&fs, ".local/bin/clangd"), Found::Link(VENDOR.into()));
    let before = records(&fs).len();
    recovered(&fs).unwrap();
    assert_eq!(records(&fs).len(), before);
}

/// A command moved to a command directory (#610): killed anywhere, the
/// home after recovery is the old layout or the new one, never a command
/// in both directories or in neither.
// claim: DEP-37
#[test]
fn moved_command_every_cut() {
    const PROGRAM: &[u8] = b"#!/bin/sh\n";
    let old = || first().command("~/.local/bin/tool", PROGRAM);
    let new = || first().command("~/bin/tool", PROGRAM).bin("~/bin");
    let initial = {
        let fs = world();
        write(&fs, &home(".taken"), THEIRS, 0o640);
        write(&fs, &home(".profile"), USER.as_bytes(), 0o644);
        write(&fs, &home("bin/theirs"), PROGRAM, 0o755);
        apply(&fs, &old()).unwrap();
        fs.settled()
    };
    let references = references(&initial, &new());
    let explored = explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &new())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let current = old_or_new(&image, &references)?;
            let (here, there) = (
                found(&image, &home(".local/bin/tool")),
                found(&image, &home("bin/tool")),
            );
            ensure(
                (here == Found::Nothing) != (there == Found::Nothing),
                || format!("generation {current}: {here:?} and {there:?}"),
            )
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 20, "{explored:?}");
}

/// Links in nested directories, so the generation has directories within
/// directories under `home/` (#646).
fn nested() -> Plan {
    Plan::new()
        .link("~/.config/a/one", b"1\n")
        .link("~/.config/a/two", b"2\n")
        .link("~/.config/b/three", b"3\n")
        .link("~/.top", b"t\n")
}

/// Every directory of `path`, the directory itself first.
fn directories(fs: &MemFs, path: &str) -> Vec<(String, u64)> {
    let held = dir(fs, path).unwrap();
    let mut found = Vec::new();
    for name in fs.read_dir(&held).unwrap() {
        let meta = fs.metadata(&held, &name).unwrap();
        if meta.kind == gripsack_engine::port::ObjectKind::Dir {
            found.extend(directories(
                fs,
                &format!("{path}/{}", name.as_os_str().display()),
            ));
        }
    }
    let parent = Path::new(path).parent().unwrap().to_str().unwrap();
    let leaf = Path::new(path).file_name().unwrap();
    let meta = fs
        .metadata(
            &dir(fs, parent).unwrap(),
            &gripsack_engine::port::Name::new(leaf).unwrap(),
        )
        .unwrap();
    found.insert(0, (path.to_owned(), meta.object.inode));
    found
}

/// Writing a generation syncs each of its directories once, after its
/// children and the root last, and its files once each (#646).
// claim: DEP-41
#[test]
fn a_generation_syncs_each_directory_once() {
    let fs = world();
    apply(&fs, &nested()).unwrap();
    let generation = format!("{STATE}/generations/1");
    let dirs = directories(&fs, &generation);
    assert!(dirs.len() >= 6, "{dirs:?}");
    let syncs: Vec<u64> = fs
        .trace()
        .iter()
        .filter(|event| event.boundary == Boundary::DirSync)
        .map(|event| event.object.inode)
        .collect();
    for (path, inode) in &dirs {
        let count = syncs.iter().filter(|synced| *synced == inode).count();
        assert_eq!(count, 1, "{path} synced {count} times");
    }
    // Children before their parent, the generation's root after them all.
    let at = |inode: u64| syncs.iter().position(|synced| *synced == inode).unwrap();
    for (path, inode) in &dirs {
        for (other, child) in &dirs {
            if other.starts_with(&format!("{path}/")) {
                assert!(at(*child) < at(*inode), "{other} after {path}");
            }
        }
    }
}

/// Under every power loss while a generation with nested directories is
/// written: a generation that `current` names is whole, and the home is old
/// or new (#646).
// claim: DEP-41
#[test]
fn nested_generation_power_loss() {
    let initial = initial();
    let references = references(&initial, &nested());
    let explored = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound(16),
        |fs| {
            take_over(fs, &nested())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            if let Found::Link(target) = found(&image, &format!("{STATE}/current"))
                && target.ends_with("2")
            {
                let generation = format!("{STATE}/{}", target.display());
                for leaf in [
                    "manifest",
                    "home/.config/a/one",
                    "home/.config/a/two",
                    "home/.config/b/three",
                    "home/.top",
                ] {
                    let path = format!("{generation}/{leaf}");
                    ensure(!matches!(found(&image, &path), Found::Nothing), || {
                        format!("{path} is missing")
                    })?;
                }
            }
            old_or_new(&image, &references).map(|_| ())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");
}

/// What `pending` says of a switch: its target and its nonce for working
/// names, when it is the JSON form that carries one (D-0107).
fn nonce(fs: &MemFs) -> Option<(u64, String)> {
    let Found::File(bytes, _) = found(fs, &format!("{STATE}/pending")) else {
        return None;
    };
    let text = String::from_utf8(bytes).ok()?;
    let after = |key: &str| text.split_once(key).map(|(_, rest)| rest.to_owned());
    let to = after("\"to\":")?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    let work = after("\"work\":\"")?.chars().take(16).collect();
    Some((to, work))
}

/// The paths a switch planned for its working slots: one per destination of
/// the generation `current` names, which is the switch's target.
fn planned_paths(fs: &MemFs) -> Vec<String> {
    let Some((to, work)) = nonce(fs) else {
        return Vec::new();
    };
    let state = Path::new(STATE);
    let Some((number, generation)) = deploy::current(fs, state).unwrap() else {
        return Vec::new();
    };
    if number != to {
        return Vec::new();
    }
    generation
        .slots
        .iter()
        .map(|slot| {
            let leaf = deploy::retained::planned(&work, to, &slot.destination).unwrap();
            let at = home(slot.destination.strip_prefix("~/").unwrap());
            let (parent, _) = at.rsplit_once('/').unwrap();
            format!("{parent}/{}", leaf.as_os_str().to_string_lossy())
        })
        .collect()
}

/// Under a kill and under every power loss, from the first apply and from
/// a second generation that exchanges, creates and withdraws: recovery
/// settles on the old or the new home, each slot a cut left is unchanged and
/// reported by `status` and `doctor`, and a first apply cut anywhere between
/// the sync of `pending` and its first command recovers forward (D-0107).
// claim: DEP-43
#[test]
fn planned_names_survive_every_cut() {
    let initial = initial();
    let references = references(&initial, &second());
    let explored = explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            take_over(fs, &second())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| old_or_new(&image, &references).map(|_| ()),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");

    let empty = world();
    let new = empty.snapshot();
    apply(&new, &first()).unwrap();
    let references = [view(&empty), view(&new)];
    let explored = explore(
        &empty,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            apply(fs, &first())
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let had = nonce(&image).is_some();
            let (settled, _) = recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            let index = usize::from(settled.current().is_some());
            ensure(!had || index == 1, || {
                "a pending that was written did not recover forward".into()
            })?;
            let mut got = view(&image);
            got.retain(|(path, _, _)| !temporaries(&image).contains(path));
            ensure(Some(&got) == references.get(index), || {
                format!("settled on {:?}: {got:?}", settled.current())
            })?;
            ensure(matches!(phase(&image), Phase::Settled { .. }), || {
                "not settled".into()
            })
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.images > explored.cuts, "{explored:?}");
}

/// A planned name that something stands under is never used, cleared or
/// moved: whatever is put there between the commit and the recovery is
/// there afterwards, reported, and the destination still converges.
// claim: DEP-43
#[test]
fn an_occupied_planned_name_is_left_alone() {
    let initial = initial();
    let stranger: &[u8] = b"not ours\n";
    let mut met = 0;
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
            let planned = planned_paths(&image);
            let before = slots(&image);
            for path in &planned {
                if found(&image, path) == Found::Nothing {
                    write(&image, path, stranger, 0o600);
                }
            }
            let (settled, _) = recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            if planned.is_empty() {
                return Ok(());
            }
            met += 1;
            ensure(settled.current() == Some(2), || {
                format!("settled on {:?}", settled.current())
            })?;
            matches_generation(&image, 2)?;
            for path in &planned {
                let at = found(&image, path);
                ensure(
                    before.contains_key(path)
                        || at == Found::File(stranger.to_vec(), 0o600)
                        || at == Found::Nothing,
                    || format!("{path} holds {at:?}"),
                )?;
            }
            let (status, doctor) = reports(&image);
            for path in &planned {
                if found(&image, path) != Found::Nothing {
                    for report in [&status, &doctor] {
                        ensure(report.contains_key(Path::new(path)), || {
                            format!("{path} was not reported: {report:?}")
                        })?;
                    }
                }
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(met > 5, "{met} cuts had a planned name");
}

/// An exchange the crashed run finished leaves its old content under the
/// planned name of a destination that recovery does not visit again. When
/// recovery completes, that path has a receipt of its own, so that `status`
/// names it as a working path after `pending` is gone.
// claim: DEP-43
#[test]
fn a_temporary_of_a_finished_destination_is_recorded_before_pending_goes() {
    let initial = initial();
    let update = Plan::new()
        .link("~/.a", b"a1\n")
        .copy("~/.b", b"b2\n", false)
        .block("~/.profile", b"x1\n");
    let mut left = 0;
    explore(
        &initial,
        CrashKinds::Both,
        PendingBound(14),
        |fs| {
            apply(fs, &update)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let before = temporaries(&image);
            recovered(&image).map_err(|error| format!("recovery: {error}"))?;
            ensure(matches!(phase(&image), Phase::Settled { .. }), || {
                "not settled".into()
            })?;
            let (status, _) = reports(&image);
            for path in temporaries(&image) {
                if before.contains(&path) {
                    left += 1;
                    let text = status.get(Path::new(&path)).cloned().unwrap_or_default();
                    ensure(text.starts_with("Working path"), || {
                        format!("{path} is not recorded by a receipt: {text:?}")
                    })?;
                }
            }
            Ok(())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(left > 0, "no cut left a temporary behind");
}

// claim: DEP-54
#[test]
fn whole_link_take_over_every_cut() {
    use gripsack_engine::store::directory::{Entry as WholeEntry, Kind as WholeEntryKind};

    let fs = world();
    write(&fs, &home(".config/plugin/user.txt"), b"mine\n", 0o600);
    let initial = fs.settled();
    let plan = Plan::new().whole(
        "~/.config/plugin",
        vec![WholeEntry {
            rel: "main.py".to_owned(),
            kind: WholeEntryKind::File {
                bytes: b"print('hi')\n".to_vec(),
                executable: true,
            },
        }],
    );
    let explored = explore(
        &initial,
        CrashKinds::Kill,
        PendingBound::default(),
        |fs| {
            take_over(fs, &plan)
                .map(|_| ())
                .map_err(|error| io(fs, error))
        },
        |image, _| {
            let live_kept = found(&image, &home(".config/plugin/user.txt"))
                == Found::File(b"mine\n".to_vec(), 0o600);
            let aside_kept = names(&image, &home(".config")).iter().any(|entry| {
                entry != "plugin"
                    && found(&image, &home(&format!(".config/{entry}/user.txt")))
                        == Found::File(b"mine\n".to_vec(), 0o600)
            });
            let archived = !holding(&image, &format!("{STATE}/private"), b"mine\n").is_empty();
            ensure(live_kept || aside_kept || archived, || {
                "taken-over directory bytes lost at crash cut".into()
            })?;
            // Recovery settles or stops cleanly for inspection without losing user bytes.
            let _ = recovered(&image);
            let live_after = found(&image, &home(".config/plugin/user.txt"))
                == Found::File(b"mine\n".to_vec(), 0o600);
            let aside_after = names(&image, &home(".config")).iter().any(|entry| {
                entry != "plugin"
                    && found(&image, &home(&format!(".config/{entry}/user.txt")))
                        == Found::File(b"mine\n".to_vec(), 0o600)
            });
            let archived_after =
                !holding(&image, &format!("{STATE}/private"), b"mine\n").is_empty();
            ensure(live_after || aside_after || archived_after, || {
                "taken-over directory bytes lost after recovery".into()
            })
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert!(explored.cuts > 5, "{explored:?}");
}
