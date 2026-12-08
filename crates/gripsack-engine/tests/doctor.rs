//! Spec: docs/spec/store.md
//!
//! `grip doctor` on a `MemFs`: a whole state directory has no finding and
//! the check writes nothing; each kind of damage is found (a corrupt object,
//! `E0601`; an object a generation or a record names and the store lacks,
//! `E0508`; a manifest or a root that cannot be read; a directory open to
//! others); what a killed process left is listed and not removed; and
//! `--repair` removes a corrupt object as `gc` does and keeps the only copy
//! of a file of the user's.

mod support;

use gripsack_engine::port::{Fs, MemFs, MemLocks, Permissions};
use gripsack_engine::store::verify::{self, Checkup, Finding, Kept, Left};
use gripsack_engine::store::{Area, Sha256};
use std::path::{Path, PathBuf};
use support::deploy::*;
use support::gc::{held, publish, record, root};

fn check(fs: &MemFs, store: bool) -> Checkup {
    verify::verify(
        fs,
        Path::new(STATE),
        Path::new(HOME),
        store,
        &MemLocks::new(),
    )
    .unwrap()
    .unwrap()
}

/// A home with two generations, a file the second took over, and a tool.
fn home_with_generations() -> MemFs {
    let fs = world();
    write(&fs, &home(".gitconfig"), b"theirs\n", 0o640);
    apply(&fs, &Plan::new().link("~/.bashrc", b"one\n")).unwrap();
    take_over(
        &fs,
        &Plan::new()
            .link("~/.bashrc", b"two\n")
            .copy("~/.gitconfig", b"ours\n", false),
    )
    .unwrap();
    fs.settled()
}

/// Make the file `leaf` of the object `object` hold `bytes`, as a process
/// that wrote into the store would.
fn tamper(fs: &MemFs, area: &str, object: &Sha256, leaf: &str, bytes: &[u8]) {
    let path = format!("{STATE}/{area}/{object}");
    fs.set_dir_mode(&dir(fs, &path).unwrap(), Permissions::new(0o755))
        .unwrap();
    write(fs, &format!("{path}/{leaf}"), bytes, 0o444);
}

#[test]
fn a_whole_state_directory_has_no_finding_and_is_not_written() {
    let fs = home_with_generations();
    let effects = fs.effects();
    let checkup = check(&fs, true);
    assert_eq!(fs.effects(), effects, "doctor wrote");
    assert_eq!(checkup.findings, Vec::new());
    assert_eq!(checkup.left, Vec::new());
    assert_eq!(checkup.generations, 2);
    assert!(checkup.hashed >= 3, "{checkup:?}");
    // No state directory: nothing to check, and none is made.
    let empty = MemFs::new();
    assert!(
        verify::verify(
            &empty,
            Path::new(STATE),
            Path::new(HOME),
            true,
            &MemLocks::new()
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(empty.effects(), 0);
}

#[test]
fn a_changed_object_is_found_only_when_the_store_is_hashed() {
    let fs = home_with_generations();
    let tool = publish(&fs, Area::Shared, "tool", b"#!/bin/sh\n");
    tamper(&fs, "store", &tool, "tool", b"#!/bin/sh\nexit 1\n");
    assert_eq!(check(&fs, false).findings, Vec::new());
    let findings = check(&fs, true).findings;
    let [Finding::Corrupt { object, area, .. }] = findings.as_slice() else {
        panic!("{findings:?}");
    };
    assert_eq!((*object, *area), (tool, Area::Shared));
}

#[test]
fn what_the_store_lacks_and_what_cannot_be_read_are_found() {
    let fs = home_with_generations();
    // A generation's object goes.
    let copy = Plan::new()
        .copy("~/.gitconfig", b"ours\n", false)
        .planned()
        .generation
        .slot("~/.gitconfig")
        .unwrap()
        .object;
    let object = dir(&fs, &format!("{STATE}/private/{copy}")).unwrap();
    fs.set_dir_mode(&object, Permissions::new(0o755)).unwrap();
    fs.remove_tree(
        &dir(&fs, &format!("{STATE}/private")).unwrap(),
        &name(&copy.to_string()),
    )
    .unwrap();
    // A record whose object is not there, a root that is not one, and a
    // project root that names an object the store lacks.
    let gone = Sha256::of(b"gone");
    record(&fs, "~/.profile", gone);
    root(&fs, "environments", "work", "not a root\n");
    // `write` makes a directory as a user would; this one is grip's.
    fs.set_dir_mode(
        &dir(&fs, &format!("{STATE}/roots/environments")).unwrap(),
        Permissions::new(0o700),
    )
    .unwrap();
    root(
        &fs,
        "projects",
        "p",
        &format!("workspace /ws\nenvironment default\n{gone}\n"),
    );
    // `generations/1` has lost its manifest; `private/` is open to others.
    remove(&fs, &format!("{STATE}/generations/1/manifest"));
    fs.set_dir_mode(
        &dir(&fs, &format!("{STATE}/private")).unwrap(),
        Permissions::new(0o755),
    )
    .unwrap();

    let checkup = check(&fs, false);
    let mut findings = checkup.findings.clone();
    findings.sort_by_key(|finding| format!("{finding:?}"));
    assert_eq!(findings.len(), 5, "{findings:?}");
    assert!(findings.contains(&Finding::Missing {
        generation: 2,
        object: copy
    }));
    assert!(findings.contains(&Finding::Lost {
        destination: "~/.profile".into(),
        object: gone
    }));
    assert!(findings.contains(&Finding::Manifest {
        generation: 1,
        why: "it is missing".into()
    }));
    assert!(findings.contains(&Finding::Mode {
        dir: PathBuf::from("private"),
        mode: Permissions::new(0o755),
        shared: false
    }));
    assert!(findings.iter().any(|finding| matches!(
        finding,
        Finding::Root { path, .. } if path.ends_with("roots/environments/work")
    )));
    assert_eq!(checkup.unheld.len(), 1);
    assert_eq!(checkup.unheld[0].objects, vec![gone]);
}

#[test]
fn what_a_killed_process_left_is_listed_and_kept() {
    let fs = home_with_generations();
    write(&fs, &format!("{STATE}/staging/7/x"), b"half\n", 0o600);
    write(
        &fs,
        &format!("{STATE}/roots/projects/p.new3"),
        b"wor",
        0o600,
    );
    write(
        &fs,
        &temporary_of(&home(".gitconfig")),
        b"mid-write\n",
        0o600,
    );
    let effects = fs.effects();
    let left = check(&fs, false).left;
    assert_eq!(fs.effects(), effects);
    assert!(
        left.contains(&Left::Staging(PathBuf::from("staging/7"))),
        "{left:?}"
    );
    assert!(left.contains(&Left::Unfinished(PathBuf::from("roots/projects/p.new3"))));
    assert!(left.contains(&Left::Beside {
        destination: "~/.gitconfig".into(),
        path: PathBuf::from(temporary_of(&home(".gitconfig"))),
    }));
    assert_eq!(left.len(), 3, "{left:?}");
}

#[test]
fn repair_removes_a_corrupt_object_and_keeps_what_nothing_would_put_back() {
    let fs = home_with_generations();
    // A loose object, and the link of the first generation's `~/.bashrc`:
    // both are removed.
    let tool = publish(&fs, Area::Shared, "tool", b"#!/bin/sh\n");
    tamper(&fs, "store", &tool, "tool", b"#!/bin/sh\nexit 1\n");
    let old = link_object(&fs, 1);
    tamper(&fs, "store", &old, ".bashrc", b"changed\n");
    // The file the second generation displaced, damaged: it is still the
    // only copy of what the user had.
    let theirs = records_of_displaced(&fs);
    tamper(&fs, "private", &theirs, ".gitconfig", b"damaged\n");
    // The current generation's link: an apply of the same workspace stages
    // nothing, so nothing would put it back.
    let current = link_object(&fs, 2);
    tamper(&fs, "store", &current, ".bashrc", b"changed\n");
    write(&fs, &format!("{STATE}/staging/7"), b"half\n", 0o600);

    let state = state(&fs).unwrap();
    let repaired = verify::repair(&fs, &state, Path::new(HOME), &MemLocks::new(), |_, _, _| {
        None
    })
    .unwrap();
    let mut removed = repaired.removed.clone();
    removed.sort_by_key(|(object, _)| *object);
    let mut want = vec![(tool, Area::Shared), (old, Area::Shared)];
    want.sort_by_key(|(object, _)| *object);
    assert_eq!(removed, want);
    let mut kept = repaired.kept.clone();
    kept.sort_by_key(|(object, ..)| *object);
    let mut want = vec![
        (theirs, Area::Private, Kept::Theirs),
        (current, Area::Shared, Kept::Deployed(2)),
    ];
    want.sort_by_key(|(object, ..)| *object);
    assert_eq!(kept, want);
    assert_eq!(repaired.swept, vec![PathBuf::from("staging/7")]);
    assert!(!held(&fs, &tool) && !held(&fs, &old));
    assert!(held(&fs, &theirs) && held(&fs, &current));
    assert_eq!(
        names(&fs, &format!("{STATE}/staging")),
        Vec::<String>::new()
    );
    // Checked again: the kept ones, and generation 1 can no longer be
    // reached.
    let findings = check(&fs, true).findings;
    assert_eq!(findings.len(), 3, "{findings:?}");
    assert!(findings.contains(&Finding::Missing {
        generation: 1,
        object: old
    }));
}

/// The object of `~/.bashrc` in generation `number`.
fn link_object(fs: &MemFs, number: u64) -> Sha256 {
    let bytes = match found(fs, &format!("{STATE}/generations/{number}/manifest")) {
        Found::File(bytes, _) => bytes,
        other => panic!("{other:?}"),
    };
    let generation = gripsack_engine::deploy::generation::Generation::decode(&bytes).unwrap();
    generation.slot("~/.bashrc").unwrap().object
}

/// The object the second generation records as displaced at `~/.gitconfig`.
fn records_of_displaced(fs: &MemFs) -> Sha256 {
    let bytes = match found(fs, &format!("{STATE}/generations/2/manifest")) {
        Found::File(bytes, _) => bytes,
        other => panic!("{other:?}"),
    };
    let generation = gripsack_engine::deploy::generation::Generation::decode(&bytes).unwrap();
    generation
        .slot("~/.gitconfig")
        .and_then(|slot| slot.displaced)
        .unwrap()
        .object
}
