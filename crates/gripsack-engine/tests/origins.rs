//! Spec: docs/spec/deploy.md
//!
//! The ledger of origins: what a path goes back to when it is no longer
//! managed is what stood there before Gripsack had it, whatever was applied,
//! edited, taken over and rolled back in between.

mod support;

use gripsack_engine::deploy::interpret::{Kind, Record};
use gripsack_engine::deploy::stage::Drifted;
use gripsack_engine::deploy::{Applied, ConvergeReport, Phase, Warning};
use gripsack_engine::gc::verify::{self, Finding};
use gripsack_engine::port::{CrashKinds, MemFs, PendingBound, explore};
use std::path::Path;
use support::deploy::*;

const PATH: &str = "~/.conf";
const LEAF: &str = ".conf";

fn plan(bytes: &[u8]) -> Plan {
    Plan::new()
        .copy(PATH, bytes, false)
        .link("~/.other", b"other\n")
}

fn without() -> Plan {
    Plan::new().link("~/.other", b"other\n")
}

fn converged(applied: Applied) -> ConvergeReport {
    match applied {
        Applied::Converged { report, .. } => report,
        other => panic!("not converged: {other:?}"),
    }
}

fn file(bytes: &[u8], mode: u32) -> Found {
    Found::File(bytes.to_vec(), mode)
}

fn records_of(fs: &MemFs, kind: Kind) -> Vec<Record> {
    records(fs)
        .into_iter()
        .filter(|record| record.kind == kind)
        .collect()
}

/// `x` stood there, generation 1 took it over, and the user then wrote `y`.
fn edited() -> MemFs {
    let fs = world();
    write(&fs, &home(LEAF), b"x\n", 0o640);
    converged(take_over(&fs, &plan(b"ours\n")).unwrap());
    write(&fs, &home(LEAF), b"y\n", 0o600);
    fs
}

// claim: DEP-62
#[test]
fn a_second_take_over_keeps_the_origin_and_records_the_edit() {
    let fs = edited();
    let Applied::Refused(drifted) = apply(&fs, &plan(b"ours 2\n")).unwrap() else {
        panic!("not refused");
    };
    assert!(matches!(&drifted[..], [Drifted { destination, .. }] if destination == PATH));
    let report = converged(take_over(&fs, &plan(b"ours 2\n")).unwrap());
    assert!(
        matches!(&report.warnings[..], [Warning::TakenOver { destination, .. }] if destination == PATH),
        "{report:?}"
    );
    assert_eq!(found(&fs, &home(LEAF)), file(b"ours 2\n", 0o600));

    // What stood there before Gripsack returns, with its bits.
    let report = converged(apply(&fs, &without()).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(LEAF)), file(b"x\n", 0o640));
    // The edit is listed, once, and gc keeps it.
    let taken = records_of(&fs, Kind::TakenOver);
    assert_eq!(taken.len(), 1, "{:?}", records(&fs));
    assert_eq!(taken[0].perm, 0o600);
    support::gc::collect(&fs, 1).unwrap();
    assert!(kept(&fs, b"y\n"));
}

/// The path is managed twice, with another file of the user's there each
/// time: the second one returns, also after a rollback into the first.
// claim: DEP-4
#[test]
fn the_origin_is_of_the_time_the_path_became_managed() {
    let fs = world();
    write(&fs, &home(LEAF), b"x\n", 0o640);
    converged(take_over(&fs, &plan(b"ours\n")).unwrap());
    converged(apply(&fs, &without()).unwrap());
    write(&fs, &home(LEAF), b"z\n", 0o600);
    converged(take_over(&fs, &plan(b"ours 3\n")).unwrap());

    let (settled, report) = rollback(&fs, Some(1)).unwrap();
    assert_eq!(settled.current(), Some(1));
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(LEAF)), file(b"ours\n", 0o644));
    let report = converged(apply(&fs, &without()).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(LEAF)), file(b"z\n", 0o600));
}

/// What stands where a rollback begins to manage a path is its origin when
/// it has the entry's bytes, and is left alone when it is the user's.
// claim: DEP-4
#[test]
fn a_rollback_into_a_path_observes_its_origin() {
    // Nothing there: nothing returns.
    let fs = world();
    write(&fs, &home(LEAF), b"x\n", 0o640);
    converged(take_over(&fs, &plan(b"ours\n")).unwrap());
    converged(apply(&fs, &without()).unwrap());
    remove(&fs, &home(LEAF));
    rollback(&fs, Some(1)).unwrap();
    assert_eq!(found(&fs, &home(LEAF)), file(b"ours\n", 0o644));
    converged(apply(&fs, &without()).unwrap());
    assert_eq!(found(&fs, &home(LEAF)), Found::Nothing);

    // The user's own file of the same bytes returns with its bits.
    write(&fs, &home(LEAF), b"ours\n", 0o664);
    rollback(&fs, Some(1)).unwrap();
    converged(apply(&fs, &without()).unwrap());
    assert_eq!(found(&fs, &home(LEAF)), file(b"ours\n", 0o664));

    // Anything else is the user's: left, reported, and theirs afterwards.
    write(&fs, &home(LEAF), b"mine\n", 0o600);
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert_eq!(report.left.len(), 1, "{report:?}");
    assert_eq!(found(&fs, &home(LEAF)), file(b"mine\n", 0o600));
    converged(take_over(&fs, &plan(b"ours 9\n")).unwrap());
    assert_eq!(found(&fs, &home(LEAF)), file(b"ours 9\n", 0o600));
    converged(apply(&fs, &without()).unwrap());
    assert_eq!(found(&fs, &home(LEAF)), file(b"mine\n", 0o600));
}

/// A state directory of 1.x has no ledger: the generation it is in says what
/// its paths displaced.
// claim: DEP-4
#[test]
fn a_state_directory_of_1_x_keeps_its_origins() {
    let fs = world();
    write(&fs, &home(LEAF), b"x\n", 0o640);
    converged(take_over(&fs, &plan(b"ours\n")).unwrap());
    remove(&fs, &format!("{STATE}/origins"));
    write(&fs, &format!("{STATE}/format"), b"1\n", 0o600);

    assert!(matches!(
        apply(&fs, &plan(b"ours\n")).unwrap(),
        Applied::Unchanged(_)
    ));
    converged(apply(&fs, &plan(b"ours 2\n")).unwrap());
    assert_eq!(found(&fs, &format!("{STATE}/format")), file(b"3\n", 0o600));
    converged(apply(&fs, &without()).unwrap());
    assert_eq!(found(&fs, &home(LEAF)), file(b"x\n", 0o640));
}

/// The ledger names the only copy of an origin, so gc keeps it when no
/// generation does, and doctor says when it is gone.
// claim: DEP-62
#[test]
fn an_origin_is_a_root_of_gc() {
    let fs = world();
    write(&fs, &home(LEAF), b"x\n", 0o640);
    converged(take_over(&fs, &plan(b"ours\n")).unwrap());
    converged(apply(&fs, &without()).unwrap());
    write(&fs, &home(LEAF), b"z\n", 0o600);
    converged(take_over(&fs, &plan(b"ours 3\n")).unwrap());
    rollback(&fs, Some(1)).unwrap();
    // Generation 1 names `x`; that `z` returns only the ledger knows.
    for number in [2, 3] {
        let generations = dir(&fs, &format!("{STATE}/generations")).unwrap();
        fs_remove(&fs, &generations, &number.to_string());
    }
    support::gc::collect(&fs, 1).unwrap();
    assert!(kept(&fs, b"z\n"));

    let findings = |fs: &MemFs| {
        verify::verify(
            fs,
            Path::new(STATE),
            Path::new(HOME),
            false,
            &gripsack_engine::port::MemLocks::new(),
        )
        .unwrap()
        .unwrap()
        .findings
    };
    let before = findings(&fs);
    assert!(before.is_empty(), "{before:?}");
    let private = dir(&fs, &format!("{STATE}/private")).unwrap();
    for digest in names(&fs, &format!("{STATE}/private")) {
        let object = format!("{STATE}/private/{digest}/{LEAF}");
        if matches!(found(&fs, &object), Found::File(bytes, _) if bytes == b"z\n") {
            fs_remove(&fs, &private, &digest);
        }
    }
    let after = findings(&fs);
    assert!(
        after
            .iter()
            .any(|found| matches!(found, Finding::Lost { destination, .. } if destination == PATH)),
        "{after:?}"
    );
}

fn fs_remove(fs: &MemFs, parent: &gripsack_engine::port::MemDir, leaf: &str) {
    use gripsack_engine::port::{Fs, FsRead, Permissions};
    let inside = fs.open_dir(parent, &name(leaf)).unwrap();
    fs.set_dir_mode(&inside, Permissions::new(0o755)).unwrap();
    fs.remove_tree(parent, &name(leaf)).unwrap();
}

/// Whatever moment the machine stops at, `x` is what returns, and `y` is at
/// the path or in a record.
fn returns(image: &MemFs, origin: &Found, edit: &[u8], entered: u64) -> Result<(), String> {
    recovered(image).map_err(|error| format!("recovery: {error}"))?;
    let Phase::Settled {
        current: Some(current),
    } = phase(image)
    else {
        return Err("not settled".into());
    };
    let live = found(image, &home(LEAF));
    if current != entered {
        return match &live {
            Found::File(bytes, _) if bytes == edit => Ok(()),
            other => Err(format!("the switch never was, and there is {other:?}")),
        };
    }
    converged(apply(image, &without()).map_err(|error| error.to_string())?);
    let live = found(image, &home(LEAF));
    if live != *origin {
        return Err(format!("{live:?} returned, not {origin:?}"));
    }
    let there = matches!(&live, Found::File(bytes, _) if bytes == edit);
    if !there && !(kept(image, edit) && !records_of(image, Kind::TakenOver).is_empty()) {
        return Err(format!("the edit is lost: {:?}", records(image)));
    }
    Ok(())
}

// claim: DEP-62
#[test]
fn a_second_take_over_survives_every_cut() {
    let initial = edited().settled();
    let origin = file(b"x\n", 0o640);
    for (kinds, bound) in [
        (CrashKinds::Kill, PendingBound::default()),
        (CrashKinds::PowerLoss, PendingBound(14)),
    ] {
        let explored = explore(
            &initial,
            kinds,
            bound,
            |fs| {
                take_over(fs, &plan(b"ours 2\n"))
                    .map(|_| ())
                    .map_err(|error| io(fs, error))
            },
            |image, _| returns(&image, &origin, b"y\n", 2),
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert!(explored.cuts > 30, "{explored:?}");
    }
}

/// The ledger is durable before the switch is: a rollback that took what
/// stood there as the origin knows it after any crash.
// claim: DEP-4
#[test]
fn a_rollback_into_a_path_survives_every_cut() {
    let initial = world();
    write(&initial, &home(LEAF), b"x\n", 0o640);
    converged(take_over(&initial, &plan(b"ours\n")).unwrap());
    converged(apply(&initial, &without()).unwrap());
    let initial = initial.settled();
    // `x` is there again, and the ledger says nothing of it.
    let origin = file(b"x\n", 0o640);
    for (kinds, bound) in [
        (CrashKinds::Kill, PendingBound::default()),
        (CrashKinds::PowerLoss, PendingBound(14)),
    ] {
        explore(
            &initial,
            kinds,
            bound,
            |fs| {
                rollback(fs, Some(1))
                    .map(|_| ())
                    .map_err(|error| io(fs, error))
            },
            |image, _| returns(&image, &origin, b"x\n", 1),
        )
        .unwrap_or_else(|error| panic!("{error}"));
    }
}
