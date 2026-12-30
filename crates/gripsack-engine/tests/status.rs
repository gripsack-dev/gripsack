//! Spec: docs/spec/deploy.md
//!
//! `overview::read` and `overview::status`, the two views of state on a
//! `MemFs`: every generation with its phase, whether a rollback reaches it
//! (exactly when `rollback` does not refuse with `E0508`), the records of
//! `roots/displaced/` that converge wrote, and no effect at all.

mod support;

use gripsack_engine::deploy::interpret::Kind;
use gripsack_engine::deploy::overview::{self, Overview, Reach};
use gripsack_engine::deploy::{Applied, Phase};
use gripsack_engine::port::{Fs, MemFs, MemLocks, Permissions};
use std::path::Path;
use support::deploy::*;

fn read(fs: &MemFs) -> Option<Overview> {
    overview::read(fs, Path::new(STATE), &MemLocks::new()).unwrap()
}

#[test]
fn every_generation_is_listed_with_its_phase_and_nothing_is_written() {
    let fs = world();
    assert_eq!(
        read(&fs).map(|overview| overview.generations),
        Some(Vec::new())
    );
    let first = Plan::new().link("~/.bashrc", b"one\n").env("work");
    let second = Plan::new().link("~/.bashrc", b"two\n");
    assert!(matches!(
        apply(&fs, &first).unwrap(),
        Applied::Converged { .. }
    ));
    assert!(matches!(
        apply(&fs, &second).unwrap(),
        Applied::Converged { .. }
    ));

    let effects = fs.effects();
    let overview = read(&fs).unwrap();
    assert_eq!(fs.effects(), effects, "reading wrote");
    assert_eq!(overview.phase, Phase::Settled { current: Some(2) });
    let listed: Vec<(u64, Option<&str>, bool, bool, &Reach)> = overview
        .generations
        .iter()
        .map(|listed| {
            (
                listed.number,
                listed.env.as_deref(),
                listed.current,
                listed.left,
                &listed.reach,
            )
        })
        .collect();
    assert_eq!(
        listed,
        vec![
            (1, Some("work"), false, false, &Reach::Whole),
            (2, None, true, false, &Reach::Whole),
        ]
    );
    assert_eq!(
        overview.current.as_ref().map(|(number, _)| *number),
        Some(2)
    );
    assert!(overview.records.is_empty());
    // `MemFs` keeps no time.
    assert!(
        overview
            .generations
            .iter()
            .all(|listed| listed.made.is_none())
    );

    // A convergence that was not finished: the generation being left.
    write(&fs, &format!("{STATE}/pending"), b"1\n", 0o600);
    let overview = read(&fs).unwrap();
    assert_eq!(overview.phase, Phase::Converging { from: 1, to: 2 });
    assert!(overview.listed(1).unwrap().left && overview.listed(2).unwrap().current);

    // No state directory: nothing to show, and none is made.
    let empty = MemFs::new();
    assert!(read(&empty).is_none());
    assert_eq!(empty.effects(), 0);
}

#[test]
fn a_generation_is_reachable_exactly_when_a_rollback_to_it_starts() {
    let fs = world();
    let first = Plan::new()
        .link("~/.bashrc", b"one\n")
        .copy("~/.app", b"one\n", false);
    let second = Plan::new().link("~/.bashrc", b"two\n");
    apply(&fs, &first).unwrap();
    apply(&fs, &second).unwrap();
    assert_eq!(read(&fs).unwrap().listed(1).unwrap().reach, Reach::Whole);

    // The copy's object goes: generation 1 cannot be reached, and a
    // rollback to it is refused for the same object.
    let copy = first.planned().generation.slot("~/.app").unwrap().object;
    let object = dir(&fs, &format!("{STATE}/private/{copy}")).unwrap();
    fs.set_dir_mode(&object, Permissions::new(0o755)).unwrap();
    fs.remove_tree(
        &dir(&fs, &format!("{STATE}/private")).unwrap(),
        &name(&copy.to_string()),
    )
    .unwrap();
    assert_eq!(
        read(&fs).unwrap().listed(1).unwrap().reach,
        Reach::Missing(copy)
    );
    match rollback(&fs, Some(1)) {
        Err(gripsack_engine::deploy::DeployError::MissingObject { generation, object }) => {
            assert_eq!((generation, object), (1, copy));
        }
        other => panic!("{other:?}"),
    }
    // The current one still is.
    assert_eq!(read(&fs).unwrap().listed(2).unwrap().reach, Reach::Whole);

    // A manifest that cannot be read is said so.
    write(&fs, &format!("{STATE}/generations/1/manifest"), b"{", 0o600);
    assert!(matches!(
        read(&fs).unwrap().listed(1).unwrap().reach,
        Reach::Unreadable(_)
    ));
}

// claim: DEP-46
#[test]
fn status_reads_only_the_active_manifest() {
    let fs = world();
    apply(&fs, &Plan::new().link("~/.bashrc", b"one\n")).unwrap();
    apply(&fs, &Plan::new().link("~/.bashrc", b"two\n")).unwrap();
    let check = || {
        let full = read(&fs).unwrap();
        let start = fs.operations().len();
        let effects = fs.effects();
        let status = overview::status(&fs, Path::new(STATE), &MemLocks::new())
            .unwrap()
            .unwrap();
        assert_eq!(fs.effects(), effects);
        assert_eq!(status.phase, full.phase);
        assert_eq!(status.current, full.current);
        assert_eq!(status.current_made, full.current_made);
        assert_eq!(status.records, full.records);
        assert!(status.generations.is_empty());
        for op in &fs.operations()[start..] {
            for skipped in ["1", "store", "private"] {
                assert_ne!(op.name.as_ref(), Some(&name(skipped)));
            }
        }
    };
    check();
    write(&fs, &format!("{STATE}/pending"), b"1\n", 0o600);
    check();
    write(&fs, &format!("{STATE}/generations/2/manifest"), b"{", 0o600);
    check();
}

// claim: DEP-22
#[test]
fn the_records_converge_wrote_are_listed() {
    let fs = world();
    write(&fs, &home(".gitconfig"), b"theirs\n", 0o640);
    // Taken over, then edited, then no longer managed: what was displaced
    // cannot go back over the edit and is kept with a record.
    take_over(&fs, &Plan::new().copy("~/.gitconfig", b"ours\n", false)).unwrap();
    write(&fs, &home(".gitconfig"), b"edited\n", 0o640);
    apply(&fs, &Plan::new().link("~/.bashrc", b"one\n")).unwrap();
    let overview = read(&fs).unwrap();
    assert_eq!(overview.records, records(&fs));
    let status = overview::status(&fs, Path::new(STATE), &MemLocks::new())
        .unwrap()
        .unwrap();
    assert_eq!(status.records, overview.records);
    let [record] = overview.records.as_slice() else {
        panic!("{:?}", overview.records);
    };
    assert_eq!(record.destination, "~/.gitconfig");
    assert_eq!(record.kind, Kind::Unrestored);
    assert_eq!(record.generation, 2);
    let copy = record.copy(Path::new(STATE));
    assert_eq!(
        found(&fs, copy.to_str().unwrap()),
        Found::File(b"theirs\n".to_vec(), 0o444)
    );
}
