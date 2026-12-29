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

use gripsack_engine::port::{Fs, FsRead, MemFs, MemLocks, Permissions};
use gripsack_engine::store::verify::{self, Checkup, Finding, Kept, Left};
use gripsack_engine::store::{Area, Sha256};
use gripsack_kernel::repair::ExchangeRefusal;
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
    let repaired = verify::repair(
        &fs,
        &state,
        Path::new(HOME),
        &MemLocks::new(),
        &MemLocks::new(),
        |_, _, _| None,
    )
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
        (
            current,
            Area::Shared,
            Kept::CannotExchange {
                generation: 2,
                reason: ExchangeRefusal::Unavailable,
            },
        ),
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

/// `#790`: `doctor --repair` must defer any corrupt object leased by a live
/// process root — including Conda packages referenced through a leased prefix's
/// `conda-meta/gripsack-packages` — while still removing corrupt objects whose
/// process root lock is no longer held.
// claim: STORE-22
#[test]
fn repair_defers_held_process_root_and_conda_package_dependencies() {
    use gripsack_engine::port::Locks;
    let fs = home_with_generations();
    let live_tool = publish(&fs, Area::Shared, "live", b"#!/bin/sh\necho live\n");
    let pkg_tree = publish(&fs, Area::Shared, "pkg", b"package-bytes\n");
    // Build a prefix object whose `conda-meta/gripsack-packages` pins `pkg_tree`.
    let prefix = publish(&fs, Area::Shared, "bin", b"placeholder\n");
    let prefix_path = format!("{STATE}/store/{prefix}");
    fs.set_dir_mode(&dir(&fs, &prefix_path).unwrap(), Permissions::new(0o755))
        .unwrap();
    write(
        &fs,
        &format!("{prefix_path}/conda-meta/gripsack-packages"),
        format!("{pkg_tree} {pkg_tree}\n").as_bytes(),
        0o444,
    );
    fs.set_dir_mode(&dir(&fs, &prefix_path).unwrap(), Permissions::new(0o555))
        .unwrap();
    let stale_tool = publish(&fs, Area::Shared, "stale", b"#!/bin/sh\necho stale\n");

    // Tamper with all three (live tool, leased conda package, stale tool).
    tamper(&fs, "store", &live_tool, "live", b"corrupted\n");
    tamper(&fs, "store", &pkg_tree, "pkg", b"corrupted\n");
    tamper(&fs, "store", &stale_tool, "stale", b"corrupted\n");

    // Write live and stale process roots.
    root(
        &fs,
        "processes",
        "live-pid",
        &format!("{live_tool}\n{prefix}\n"),
    );
    root(&fs, "processes", "dead-pid", &format!("{stale_tool}\n"));

    let processes = MemLocks::new();
    let lease = processes.shared(&name("live-pid")).unwrap();

    let st = state(&fs).unwrap();
    let repaired = verify::repair(
        &fs,
        &st,
        Path::new(HOME),
        &MemLocks::new(),
        &processes,
        |_, _, _| None,
    )
    .unwrap();
    assert_eq!(repaired.removed, vec![(stale_tool, Area::Shared)]);
    let mut deferred: Vec<Sha256> = repaired
        .kept
        .iter()
        .filter(|(_, _, why)| *why == Kept::DeferredHeldRoot)
        .map(|(obj, _, _)| *obj)
        .collect();
    deferred.sort();
    let mut want_deferred = vec![live_tool, pkg_tree];
    want_deferred.sort();
    assert_eq!(deferred, want_deferred, "{repaired:?}");
    assert!(held(&fs, &live_tool) && held(&fs, &pkg_tree));
    assert!(!held(&fs, &stale_tool));

    // Once the process exits (lock released), a retry retires both corrupt trees.
    drop(lease);
    let retried = verify::repair(
        &fs,
        &st,
        Path::new(HOME),
        &MemLocks::new(),
        &processes,
        |_, _, _| None,
    )
    .unwrap();
    let mut removed: Vec<Sha256> = retried.removed.iter().map(|(obj, _)| *obj).collect();
    removed.sort();
    assert_eq!(removed, want_deferred);
    assert!(!held(&fs, &live_tool) && !held(&fs, &pkg_tree));
}

/// `#790`: an unreadable or malformed live process root fails closed so repair
/// never retires an object a running process might depend on.
#[test]
fn repair_defers_conservatively_on_malformed_held_process_root() {
    use gripsack_engine::port::Locks;
    let fs = home_with_generations();
    let loose = publish(&fs, Area::Shared, "tool", b"#!/bin/sh\n");
    tamper(&fs, "store", &loose, "tool", b"corrupt\n");
    root(&fs, "processes", "bad-pid", "not-a-valid-root\n");

    let processes = MemLocks::new();
    let _lease = processes.shared(&name("bad-pid")).unwrap();
    let st = state(&fs).unwrap();
    let repaired = verify::repair(
        &fs,
        &st,
        Path::new(HOME),
        &MemLocks::new(),
        &processes,
        |_, _, _| None,
    )
    .unwrap();
    assert!(repaired.removed.is_empty(), "{repaired:?}");
    assert_eq!(
        repaired.kept,
        vec![(loose, Area::Shared, Kept::DeferredHeldRoot)]
    );
    assert!(held(&fs, &loose));
}

/// `#575`: an equal-manifest `grip apply` detects missing store objects of the
/// current generation, re-publishes them without allocating a new generation,
/// and leaves `plan` and `doctor` clean.
#[test]
fn equal_manifest_apply_restores_missing_current_objects() {
    let fs = world();
    let plan = Plan::new()
        .link("~/.bashrc", b"one\n")
        .copy("~/.gitconfig", b"cfg\n", false);
    apply(&fs, &plan).unwrap();
    assert_eq!(check(&fs, false).generation_numbers, vec![1]);

    // Delete the linked file's store object while `~/.bashrc` still points to
    // `current/home/.bashrc`.
    let bashrc_obj = link_object(&fs, 1);
    let obj_dir = dir(&fs, &format!("{STATE}/store/{bashrc_obj}")).unwrap();
    fs.set_dir_mode(&obj_dir, Permissions::new(0o755)).unwrap();
    fs.remove_tree(
        &dir(&fs, &format!("{STATE}/store")).unwrap(),
        &name(&bashrc_obj.to_string()),
    )
    .unwrap();
    assert!(!held(&fs, &bashrc_obj));

    let preview = gripsack_engine::deploy::stage::preview(
        &fs,
        Path::new(STATE),
        Path::new(HOME),
        &plan.planned(),
    )
    .unwrap();
    assert!(preview.same);
    assert!(preview.missing_objects);
    assert!(!preview.nothing());

    // Applying the exact same manifest restores the object without creating
    // generation 2 (`T7`, `#575`).
    let applied = apply(&fs, &plan).unwrap();
    assert!(
        matches!(
            applied,
            gripsack_engine::deploy::Applied::Converged { staged: None, .. }
        ),
        "{applied:?}"
    );
    assert_eq!(check(&fs, false).generation_numbers, vec![1]);
    assert!(held(&fs, &bashrc_obj));
    assert_eq!(check(&fs, true).findings, Vec::new());

    // A subsequent apply is a pure no-op again.
    let again = apply(&fs, &plan).unwrap();
    assert!(matches!(
        again,
        gripsack_engine::deploy::Applied::Unchanged(_)
    ));
}

/// `#489`: a missing object in an older, non-current generation never blocks
/// scoped per-object repair of corrupt current or loose objects.
#[test]
fn repair_is_scoped_per_object_with_non_current_missing_generation() {
    let fs = home_with_generations();
    // Delete generation 1's object (`Finding::Missing { generation: 1, .. }`).
    let old = link_object(&fs, 1);
    let old_dir = dir(&fs, &format!("{STATE}/store/{old}")).unwrap();
    fs.set_dir_mode(&old_dir, Permissions::new(0o755)).unwrap();
    fs.remove_tree(
        &dir(&fs, &format!("{STATE}/store")).unwrap(),
        &name(&old.to_string()),
    )
    .unwrap();
    // Corrupt generation 2's current object and a loose tool.
    let current = link_object(&fs, 2);
    tamper(&fs, "store", &current, ".bashrc", b"corrupt\n");
    let loose = publish(&fs, Area::Shared, "loose", b"loose\n");
    tamper(&fs, "store", &loose, "loose", b"corrupt\n");

    let st = state(&fs).unwrap();
    let repaired = verify::repair(
        &fs,
        &st,
        Path::new(HOME),
        &MemLocks::new(),
        &MemLocks::new(),
        |_gen, expected, area| {
            if expected == current && area == Area::Shared {
                let staged =
                    gripsack_engine::store::object::stage_beside(st.home(), area, &fs).unwrap();
                let mut f = fs
                    .create_file(staged.root(), &name(".bashrc"), Permissions::new(0o600))
                    .unwrap();
                fs.write(&mut f, b"two\n").unwrap();
                Some(gripsack_engine::store::object::seal_closed(staged, st.home(), &fs).unwrap())
            } else {
                None
            }
        },
    )
    .unwrap();
    assert_eq!(repaired.replaced, vec![(current, Area::Shared)]);
    assert_eq!(repaired.removed, vec![(loose, Area::Shared)]);
    assert_eq!(repaired.checkup.current_generation, Some(2));
    assert_eq!(repaired.checkup.generation_numbers, vec![1, 2]);
    assert_eq!(
        repaired.checkup.findings,
        vec![
            Finding::Missing {
                generation: 1,
                object: old,
            },
            Finding::Corrupt {
                object: current,
                area: Area::Shared,
                actual: repaired
                    .checkup
                    .findings
                    .iter()
                    .find_map(|f| match f {
                        Finding::Corrupt { object, actual, .. } if *object == current =>
                            Some(*actual),
                        _ => None,
                    })
                    .unwrap(),
            },
            Finding::Corrupt {
                object: loose,
                area: Area::Shared,
                actual: repaired
                    .checkup
                    .findings
                    .iter()
                    .find_map(|f| match f {
                        Finding::Corrupt { object, actual, .. } if *object == loose =>
                            Some(*actual),
                        _ => None,
                    })
                    .unwrap(),
            },
        ]
    );
    // Re-checking after repair leaves only generation 1's missing object.
    assert_eq!(
        check(&fs, true).findings,
        vec![Finding::Missing {
            generation: 1,
            object: old,
        }]
    );
}

/// Build a real Conda prefix in `fs` from one published Package object with a
/// relocated script and a regular data file, returning `(prefix_digest, package_archive)`.
fn build_recorded_prefix(fs: &MemFs) -> (Sha256, Sha256) {
    use gripsack_engine::fetch::conda::prefix::{self, Part, PrefixCaps};
    use gripsack_engine::store::object::{self, Hashed};

    let st = state(fs).unwrap();
    let home = st.home();
    let staged = object::stage(home, fs).unwrap();
    fs.create_dir(staged.root(), &name("info"), Permissions::new(0o700))
        .unwrap();
    let info = fs.open_dir(staged.root(), &name("info")).unwrap();
    let mut paths = fs
        .create_file(&info, &name("paths.json"), Permissions::new(0o600))
        .unwrap();
    fs.write(
        &mut paths,
        br#"{"paths":[{"_path":"bin/hello","prefix_placeholder":"/placeholder"}]}"#,
    )
    .unwrap();
    fs.create_dir(staged.root(), &name("bin"), Permissions::new(0o700))
        .unwrap();
    let bin = fs.open_dir(staged.root(), &name("bin")).unwrap();
    let mut script = fs
        .create_file(&bin, &name("hello"), Permissions::new(0o700))
        .unwrap();
    fs.write(&mut script, b"#!/bin/sh\necho /placeholder/data.txt\n")
        .unwrap();
    let mut data = fs
        .create_file(staged.root(), &name("data.txt"), Permissions::new(0o600))
        .unwrap();
    fs.write(&mut data, b"hello\n").unwrap();
    let sealed = object::seal(staged, None, home, fs).unwrap();
    let archive = Hashed::of(b"fake-conda-archive");
    let pkg_tree = object::publish_package(sealed, &archive, home, fs).unwrap();
    let store_path = PathBuf::from(format!("{STATE}/store"));
    let prefix = prefix::build(
        &[Part {
            name: "hello",
            archive: archive.digest(),
            tree: Some(pkg_tree),
        }],
        None,
        &PrefixCaps {
            fs,
            home,
            store: &store_path,
        },
    )
    .unwrap();
    (prefix, archive.digest())
}

// claim: STORE-24
#[test]
fn published_prefix_is_recorded() {
    use gripsack_engine::fetch::conda::prefix::{RECORD, TREE_RECORD};
    use gripsack_engine::store::tree;

    let fs = home_with_generations();
    let (prefix, _archive) = build_recorded_prefix(&fs);
    let prefix_dir = dir(&fs, &format!("{STATE}/store/{prefix}")).unwrap();
    let meta_dir = dir(&fs, &format!("{STATE}/store/{prefix}/conda-meta")).unwrap();
    let tree_bytes = fs.read(&meta_dir, &name("gripsack-tree")).unwrap();
    let recorded = Sha256::from_hex(std::str::from_utf8(&tree_bytes).unwrap().trim()).unwrap();
    let computed = tree::digest_excluding(&fs, &prefix_dir, TREE_RECORD.as_bytes()).unwrap();
    assert_eq!(recorded, computed);
    assert_eq!(
        fs.metadata(&meta_dir, &name("gripsack-tree"))
            .unwrap()
            .permissions
            .bits(),
        0o444
    );
    // `gripsack-tree` is not listed inside `gripsack-packages`.
    let pkg_bytes = fs.read(&meta_dir, &name("gripsack-packages")).unwrap();
    assert!(!String::from_utf8_lossy(&pkg_bytes).contains(TREE_RECORD));
    assert!(RECORD.ends_with("gripsack-packages"));

    let checkup = check(&fs, true);
    assert_eq!(checkup.findings, Vec::new());
    assert_eq!(checkup.prefixes_verified, 1);
    assert_eq!(checkup.prefixes, 0);
}

// claim: STORE-25
#[test]
fn finds_every_prefix_change() {
    let base = home_with_generations();
    let (prefix, _archive) = build_recorded_prefix(&base);
    let clean = check(&base, true);
    assert_eq!(clean.findings, Vec::new());
    assert_eq!(clean.prefixes_verified, 1);

    // 1. Changed byte in a relocated prefix-owned file (`bin/hello`).
    {
        let fs = base.snapshot();
        let bin = dir(&fs, &format!("{STATE}/store/{prefix}/bin")).unwrap();
        fs.set_dir_mode(&bin, Permissions::new(0o755)).unwrap();
        fs.unlink(&bin, &name("hello")).unwrap();
        let mut f = fs
            .create_file(&bin, &name("hello"), Permissions::new(0o755))
            .unwrap();
        fs.write(&mut f, b"#!/bin/sh\necho tampered\n").unwrap();
        fs.set_mode(&f, Permissions::new(0o555)).unwrap();
        fs.set_dir_mode(&bin, Permissions::new(0o555)).unwrap();
        let findings = check(&fs, true).findings;
        assert!(
            matches!(
                findings.as_slice(),
                [Finding::CorruptPrefix { object, expected: Some(_), .. }] if *object == prefix
            ),
            "changed byte: {findings:?}"
        );
    }

    // 2. Added stray file inside the prefix (e.g. `pip install`).
    {
        let fs = base.snapshot();
        let root = dir(&fs, &format!("{STATE}/store/{prefix}")).unwrap();
        fs.set_dir_mode(&root, Permissions::new(0o755)).unwrap();
        let mut f = fs
            .create_file(&root, &name("extra.py"), Permissions::new(0o644))
            .unwrap();
        fs.write(&mut f, b"print('hi')\n").unwrap();
        fs.set_mode(&f, Permissions::new(0o444)).unwrap();
        fs.set_dir_mode(&root, Permissions::new(0o555)).unwrap();
        let findings = check(&fs, true).findings;
        assert!(
            matches!(
                findings.as_slice(),
                [Finding::CorruptPrefix { object, expected: Some(_), .. }] if *object == prefix
            ),
            "added file: {findings:?}"
        );
    }

    // 3. Changed mode (executable -> non-executable) on a prefix-owned file.
    {
        let fs = base.snapshot();
        let bin = dir(&fs, &format!("{STATE}/store/{prefix}/bin")).unwrap();
        let file = fs.open_file(&bin, &name("hello")).unwrap();
        fs.set_mode(&file, Permissions::new(0o444)).unwrap();
        let findings = check(&fs, true).findings;
        assert!(
            matches!(
                findings.as_slice(),
                [Finding::CorruptPrefix { object, expected: Some(_), .. }] if *object == prefix
            ),
            "changed mode: {findings:?}"
        );
    }

    // 4. Corrupted `conda-meta/gripsack-tree` itself is reported, never skipped.
    {
        let fs = base.snapshot();
        let meta = dir(&fs, &format!("{STATE}/store/{prefix}/conda-meta")).unwrap();
        fs.set_dir_mode(&meta, Permissions::new(0o755)).unwrap();
        fs.unlink(&meta, &name("gripsack-tree")).unwrap();
        let mut f = fs
            .create_file(&meta, &name("gripsack-tree"), Permissions::new(0o644))
            .unwrap();
        fs.write(&mut f, b"not-a-digest\n").unwrap();
        fs.set_mode(&f, Permissions::new(0o444)).unwrap();
        fs.set_dir_mode(&meta, Permissions::new(0o555)).unwrap();
        let findings = check(&fs, true).findings;
        assert!(
            matches!(
                findings.as_slice(),
                [Finding::CorruptPrefix { object, expected: None, .. }] if *object == prefix
            ),
            "malformed record: {findings:?}"
        );
    }
}

// claim: STORE-26
#[test]
fn old_prefix_is_not_blessed() {
    let fs = home_with_generations();
    let (prefix, _archive) = build_recorded_prefix(&fs);
    // Simulate a legacy pre-1.7 prefix: remove `conda-meta/gripsack-tree` and
    // add a stray file that must never be blessed.
    let meta = dir(&fs, &format!("{STATE}/store/{prefix}/conda-meta")).unwrap();
    fs.set_dir_mode(&meta, Permissions::new(0o755)).unwrap();
    fs.unlink(&meta, &name("gripsack-tree")).unwrap();
    fs.set_dir_mode(&meta, Permissions::new(0o555)).unwrap();
    let root = dir(&fs, &format!("{STATE}/store/{prefix}")).unwrap();
    fs.set_dir_mode(&root, Permissions::new(0o755)).unwrap();
    write(
        &fs,
        &format!("{STATE}/store/{prefix}/stray.txt"),
        b"untracked\n",
        0o444,
    );
    fs.set_dir_mode(&root, Permissions::new(0o555)).unwrap();

    let effects = fs.effects();
    let checkup = check(&fs, true);
    assert_eq!(fs.effects(), effects, "doctor --store wrote");
    assert_eq!(checkup.findings, Vec::new());
    assert_eq!(checkup.prefixes, 1);
    assert_eq!(checkup.prefixes_verified, 0);
    assert!(fs.metadata(&meta, &name("gripsack-tree")).is_err());

    // `doctor --repair` also leaves unrecorded legacy prefixes unblessed.
    let st = state(&fs).unwrap();
    let repaired = verify::repair(
        &fs,
        &st,
        Path::new(HOME),
        &MemLocks::new(),
        &MemLocks::new(),
        |_, _, _| None,
    )
    .unwrap();
    assert_eq!(repaired.checkup.findings, Vec::new());
    assert_eq!(repaired.checkup.prefixes, 1);
    assert!(repaired.removed.is_empty() && repaired.replaced.is_empty());
    assert!(fs.metadata(&meta, &name("gripsack-tree")).is_err());
}
