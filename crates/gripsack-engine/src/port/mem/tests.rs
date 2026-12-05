//! Spec: docs/spec/architecture.md
//!
//! The MemFs model itself, one assertion per storage-model clause.
use super::*;

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

fn exists(fs: &MemFs, dir: &MemDir, at: &str) -> bool {
    fs.metadata(dir, &name(at)).is_ok()
}

/// A file `f` in root, created and written but nothing synced.
fn unsynced_file(fs: &MemFs) -> MemFile {
    let root = fs.root().unwrap();
    let mut file = fs
        .create_file(&root, &name("f"), Permissions::new(0o600))
        .unwrap();
    fs.write(&mut file, b"bytes").unwrap();
    file
}

fn all_lost(fs: &MemFs) -> MemFs {
    fs.power_loss(|_| false).0
}

#[test]
fn s2_file_sync_makes_bytes_durable_but_not_the_name() {
    let fs = MemFs::new();
    let file = unsynced_file(&fs);
    fs.sync_file(&file).unwrap();
    let after = all_lost(&fs);
    let root = after.root().unwrap();
    assert!(
        !exists(&after, &root, "f"),
        "name needs the directory barrier"
    );

    let root = fs.root().unwrap();
    fs.sync_dir(&root).unwrap();
    let after = all_lost(&fs);
    assert_eq!(after.read(&root, &name("f")).unwrap(), b"bytes");
}

#[test]
fn s2_dir_sync_alone_publishes_an_empty_file() {
    let fs = MemFs::new();
    let _file = unsynced_file(&fs);
    let root = fs.root().unwrap();
    fs.sync_dir(&root).unwrap();
    let after = all_lost(&fs);
    assert_eq!(after.read(&root, &name("f")).unwrap(), b"");
}

#[test]
fn s3_kill_keeps_the_page_cache_and_its_pending_updates() {
    let fs = MemFs::new();
    let _file = unsynced_file(&fs);
    let killed = fs.kill();
    let root = killed.root().unwrap();
    assert_eq!(killed.read(&root, &name("f")).unwrap(), b"bytes");
    assert_eq!(killed.pending_updates(), fs.pending_updates());
    // a later power loss can still drop what the dead process left unsynced
    assert!(!exists(&all_lost(&killed), &root, "f"));
}

#[test]
fn s3_power_loss_is_not_prefix_closed() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    for at in ["a", "b"] {
        fs.create_dir(&root, &name(at), Permissions::new(0o755))
            .unwrap();
    }
    // keep only the second update: `b` survives although `a` came first
    let (after, lost) = fs.power_loss(|index| index == 1);
    assert!(!exists(&after, &root, "a"));
    assert!(exists(&after, &root, "b"));
    assert_eq!(lost.iter().map(|lost| lost.effect).collect::<Vec<_>>(), [0]);
}

#[test]
fn s1_same_directory_rename_is_one_update() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    let file = unsynced_file(&fs);
    fs.sync_file(&file).unwrap();
    fs.sync_dir(&root).unwrap();
    fs.rename(&root, &name("f"), &root, &name("g")).unwrap();
    assert_eq!(fs.pending_updates(), 1);
    for keep in [false, true] {
        let (after, _) = fs.power_loss(|_| keep);
        // never both names, never neither
        assert_eq!(exists(&after, &root, "f"), !keep);
        assert_eq!(exists(&after, &root, "g"), keep);
    }
}

#[test]
fn cross_directory_rename_needs_both_barriers() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("d"), Permissions::new(0o755))
        .unwrap();
    let file = unsynced_file(&fs);
    fs.sync_file(&file).unwrap();
    fs.sync_dir(&root).unwrap();
    let d = fs.open_dir(&root, &name("d")).unwrap();
    fs.rename(&root, &name("f"), &d, &name("f")).unwrap();
    assert_eq!(fs.pending_updates(), 2);
    // the unlink half alone survives: the file is reachable nowhere
    let (after, _) = fs.power_loss(|index| index == 1);
    assert!(!exists(&after, &root, "f"));
    assert!(!exists(&after, &d, "f"));
    fs.sync_dir(&d).unwrap();
    fs.sync_dir(&root).unwrap();
    let after = all_lost(&fs);
    assert!(exists(&after, &d, "f"));
}

fn land_replacement(fs: &MemFs, dir: MemDir, at: &Name) {
    fs.inject(
        fs.operations().len(),
        ExternalWrite {
            dir,
            name: at.clone(),
            bytes: b"external".to_vec(),
            permissions: Permissions::new(0o640),
            inside: None,
        },
    );
    // A read lands the writer without staging another update.
    assert_replacement(fs, &dir, at);
}

fn assert_replacement(fs: &MemFs, dir: &MemDir, at: &Name) {
    assert_eq!(fs.read(dir, at).unwrap(), b"external");
    assert_eq!(
        fs.metadata(dir, at).unwrap().permissions,
        Permissions::new(0o640)
    );
}

#[test]
fn durable_replacement_masks_older_create_and_unlink() {
    for unlink in [false, true] {
        let fs = MemFs::new();
        let root = fs.root().unwrap();
        let at = name("f");
        fs.create_dir(&root, &name("sub"), Permissions::new(0o755))
            .unwrap();
        fs.sync_dir(&root).unwrap();
        let sub = fs.open_dir(&root, &name("sub")).unwrap();
        fs.create_file(&root, &at, Permissions::new(0o600)).unwrap();
        if unlink {
            fs.sync_dir(&root).unwrap();
            fs.unlink(&root, &at).unwrap();
        }
        // Same basename, different parent: this older create is not masked.
        fs.create_file(&sub, &at, Permissions::new(0o600)).unwrap();
        land_replacement(&fs, root, &at);

        let killed = fs.kill();
        let mut saw_sub_file = [false; 2];
        for mask in 0..(1usize << killed.pending_updates()) {
            let (after, _) = killed.power_loss(|i| mask & (1 << i) != 0);
            assert_replacement(&after, &root, &at);
            saw_sub_file[usize::from(exists(&after, &sub, "f"))] = true;
        }
        assert_eq!(saw_sub_file, [true, true]);
        fs.sync_dir(&root).unwrap();
        fs.sync_dir(&sub).unwrap();
        let after = all_lost(&fs);
        assert_replacement(&after, &root, &at);
        assert!(exists(&after, &sub, "f"));
    }
}

#[test]
fn durable_replacement_preserves_other_rename_leg() {
    for replace_source in [false, true] {
        let fs = MemFs::new();
        let root = fs.root().unwrap();
        let src = name("f");
        let dst = name("g");
        let file = unsynced_file(&fs);
        fs.sync_file(&file).unwrap();
        fs.create_file(&root, &dst, Permissions::new(0o644))
            .unwrap();
        fs.sync_dir(&root).unwrap();
        fs.rename(&root, &src, &root, &dst).unwrap();
        fs.create_file(&root, &name("other"), Permissions::new(0o600))
            .unwrap();
        let at = if replace_source { &src } else { &dst };
        land_replacement(&fs, root, at);

        let rename_survived = |after: &MemFs| {
            assert_replacement(after, &root, at);
            if replace_source {
                match after.read(&root, &dst).unwrap().as_slice() {
                    b"bytes" => true,
                    b"" => false,
                    other => panic!("unexpected rename destination: {other:?}"),
                }
            } else if exists(after, &root, "f") {
                assert_eq!(after.read(&root, &src).unwrap(), b"bytes");
                false
            } else {
                true
            }
        };
        let killed = fs.kill();
        let mut outcomes = [[false; 2]; 2];
        for mask in 0..(1usize << killed.pending_updates()) {
            let (after, _) = killed.power_loss(|i| mask & (1 << i) != 0);
            let rename = rename_survived(&after);
            let unrelated = exists(&after, &root, "other");
            outcomes[usize::from(rename)][usize::from(unrelated)] = true;
        }
        assert_eq!(outcomes, [[true; 2]; 2]);
        fs.sync_dir(&root).unwrap();
        let after = all_lost(&fs);
        assert!(rename_survived(&after));
        assert!(exists(&after, &root, "other"));
    }
}

#[test]
fn remove_tree_is_a_sequence_of_unlinks() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("t"), Permissions::new(0o755))
        .unwrap();
    let t = fs.open_dir(&root, &name("t")).unwrap();
    for at in ["x", "y"] {
        let file = fs
            .create_file(&t, &name(at), Permissions::new(0o600))
            .unwrap();
        fs.sync_file(&file).unwrap();
    }
    let fs = fs.settled();
    let effects = fs.effects();
    fs.crash_at(effects + 1);
    assert!(MemFs::is_crash(
        &fs.remove_tree(&root, &name("t")).unwrap_err()
    ));
    let killed = fs.kill();
    assert!(exists(&killed, &root, "t"));
    assert_eq!(killed.read_dir(&t).unwrap(), vec![name("y")]);
}

#[test]
fn a_crashed_process_cannot_observe_or_act() {
    let fs = MemFs::new();
    fs.crash_at(0);
    let root = MemDir { ino: ROOT };
    assert!(MemFs::is_crash(
        &fs.create_dir(&root, &name("a"), Permissions::new(0o755))
            .unwrap_err()
    ));
    assert!(fs.crashed());
    assert!(MemFs::is_crash(&fs.read_dir(&root).unwrap_err()));
    let killed = fs.kill();
    assert!(killed.read_dir(&root).unwrap().is_empty());
}

#[test]
fn an_injected_failure_has_no_effect_and_no_crash() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.fail_at(0, Errno::IO);
    let error = fs
        .create_dir(&root, &name("a"), Permissions::new(0o755))
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(Errno::IO.raw_os_error()));
    assert!(!exists(&fs, &root, "a"));
    fs.create_dir(&root, &name("a"), Permissions::new(0o755))
        .unwrap();
    assert_eq!(fs.effects(), 1);
}

#[test]
fn explore_counts_cuts_and_images() {
    let initial = MemFs::new();
    let exploration = explore(
        &initial,
        CrashKinds::Both,
        PendingBound::default(),
        |fs| {
            let root = fs.root()?;
            fs.create_dir(&root, &name("a"), Permissions::new(0o755))?;
            fs.sync_dir(&root)
        },
        |_, _| Ok(()),
    )
    .unwrap();
    // cuts 0,1,2; images: kill each, plus 1 + 2 + 1 power-loss subsets
    assert_eq!(exploration.cuts, 3);
    assert_eq!(exploration.images, 3 + 4);
}

#[test]
fn explore_reports_returned_before_durability() {
    let initial = MemFs::new();
    let error = explore(
        &initial,
        CrashKinds::PowerLoss,
        PendingBound::default(),
        |fs| {
            let root = fs.root()?;
            fs.create_dir(&root, &name("a"), Permissions::new(0o755))
        },
        |fs, point| {
            let root = fs.root().unwrap();
            if point.completed && !exists(&fs, &root, "a") {
                Err("returned, then lost".into())
            } else {
                Ok(())
            }
        },
    )
    .unwrap_err();
    let violation = error.violation().expect("a violation");
    assert!(violation.point.completed);
    let Crash::PowerLoss { lost } = &violation.point.crash else {
        panic!("a power loss");
    };
    assert_eq!(lost.len(), 1);
    assert_eq!((lost[0].effect, lost[0].pending), (0, 0));
}

/// #361: a rename across directories stages two updates under one effect.
/// With a durable source and an absent target, each of the four subsets has
/// its own witness, and replaying a witness gives the same image.
#[test]
fn a_cross_directory_rename_witness_says_which_side_survived() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("d"), Permissions::new(0o755))
        .unwrap();
    let file = unsynced_file(&fs);
    fs.sync_file(&file).unwrap();
    fs.sync_dir(&root).unwrap();
    let d = fs.open_dir(&root, &name("d")).unwrap();
    fs.rename(&root, &name("f"), &d, &name("g")).unwrap();
    let effect = fs.effects() - 1;

    let mut witnesses = Vec::new();
    for mask in 0u8..4 {
        let (after, lost) = fs.power_loss(|i| mask & (1 << i) != 0);
        assert!(lost.iter().all(|lost| lost.effect == effect));
        let (source, target) = (exists(&after, &root, "f"), exists(&after, &d, "g"));
        let text: Vec<String> = lost.iter().map(Lost::to_string).collect();
        // which side survived is readable from the witness alone
        assert_eq!(
            source,
            text.iter().any(|line| line.contains("remove \"f\"")),
            "{text:?}"
        );
        assert_eq!(
            target,
            !text.iter().any(|line| line.contains("set \"g\"")),
            "{text:?}"
        );
        // and it replays: losing exactly the named updates gives this image
        let (again, _) = fs.power_loss(|i| !lost.iter().any(|lost| lost.pending == i));
        assert_eq!(
            (exists(&again, &root, "f"), exists(&again, &d, "g")),
            (source, target)
        );
        witnesses.push(lost);
    }
    for (index, witness) in witnesses.iter().enumerate() {
        assert!(!witnesses[..index].contains(witness), "{witness:?}");
    }
}

#[test]
fn an_exchange_within_a_directory_is_one_update() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    for (at, bytes) in [("a", b"A"), ("b", b"B")] {
        let mut file = fs
            .create_file(&root, &name(at), Permissions::new(0o600))
            .unwrap();
        fs.write(&mut file, bytes).unwrap();
        fs.sync_file(&file).unwrap();
    }
    fs.sync_dir(&root).unwrap();
    fs.exchange(&root, &name("a"), &root, &name("b")).unwrap();
    assert_eq!(fs.pending_updates(), 1);
    for keep in [false, true] {
        let (after, _) = fs.power_loss(|_| keep);
        let (a, b) = if keep { (b"B", b"A") } else { (b"A", b"B") };
        assert_eq!(after.read(&root, &name("a")).unwrap(), a);
        assert_eq!(after.read(&root, &name("b")).unwrap(), b);
    }
}

#[test]
fn an_exchange_across_directories_needs_both_barriers() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("d"), Permissions::new(0o755))
        .unwrap();
    let d = fs.open_dir(&root, &name("d")).unwrap();
    for (dir, bytes) in [(&root, b"A"), (&d, b"B")] {
        let mut file = fs
            .create_file(dir, &name("f"), Permissions::new(0o600))
            .unwrap();
        fs.write(&mut file, bytes).unwrap();
        fs.sync_file(&file).unwrap();
    }
    fs.sync_dir(&d).unwrap();
    fs.sync_dir(&root).unwrap();
    fs.exchange(&root, &name("f"), &d, &name("f")).unwrap();
    assert_eq!(fs.pending_updates(), 2);
    // one side alone survives: both names hold the same object, none is lost
    let (after, lost) = fs.power_loss(|index| index == 0);
    assert_eq!(lost.len(), 1);
    assert_eq!(after.read(&root, &name("f")).unwrap(), b"A");
    assert_eq!(after.read(&d, &name("f")).unwrap(), b"A");
    fs.sync_dir(&d).unwrap();
    fs.sync_dir(&root).unwrap();
    let after = all_lost(&fs);
    assert_eq!(after.read(&root, &name("f")).unwrap(), b"B");
    assert_eq!(after.read(&d, &name("f")).unwrap(), b"A");
}

/// A toy protocol: `pending` says "`data` may be incomplete". The planted
/// bug clears `pending` before `data` is synced; the explorer must find it,
/// and must accept the same three lines in the right order.
#[test]
fn explore_finds_pending_cleared_before_sync() {
    let initial = MemFs::new();
    let root = initial.root().unwrap();
    let marker = initial
        .create_file(&root, &name("pending"), Permissions::new(0o600))
        .unwrap();
    initial.sync_file(&marker).unwrap();
    let mut data = initial
        .create_file(&root, &name("data"), Permissions::new(0o600))
        .unwrap();
    initial.sync_dir(&root).unwrap();
    initial.write(&mut data, b"payload").unwrap();
    let initial = initial.kill();

    let run = |sync_first: bool| {
        explore(
            &initial,
            CrashKinds::Both,
            PendingBound::default(),
            |fs| {
                let root = fs.root()?;
                let data = fs.open_file(&root, &name("data"))?;
                if sync_first {
                    fs.sync_file(&data)?;
                }
                fs.unlink(&root, &name("pending"))?;
                fs.sync_dir(&root)?;
                if !sync_first {
                    fs.sync_file(&data)?;
                }
                Ok(())
            },
            |fs, _| {
                let root = fs.root().unwrap();
                if exists(&fs, &root, "pending")
                    || fs.read(&root, &name("data")).unwrap() == b"payload"
                {
                    Ok(())
                } else {
                    Err("pending is clear and data is incomplete".into())
                }
            },
        )
    };
    run(true).unwrap();
    let error = run(false).unwrap_err();
    let violation = error.violation().expect("a violation");
    assert!(matches!(violation.point.crash, Crash::PowerLoss { .. }));
    assert!(violation.to_string().contains("lost: 7 byte(s) at 0"));
}

#[test]
fn a_directory_mode_is_durable_after_its_own_barrier() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("d"), Permissions::new(0o700))
        .unwrap();
    fs.sync_dir(&root).unwrap();
    let d = fs.open_dir(&root, &name("d")).unwrap();
    fs.set_dir_mode(&d, Permissions::new(0o555)).unwrap();
    let mode = |fs: &MemFs| {
        let root = fs.root().unwrap();
        fs.metadata(&root, &name("d")).unwrap().permissions.bits()
    };
    assert_eq!(mode(&fs), 0o555);
    assert_eq!(mode(&all_lost(&fs)), 0o700);
    fs.sync_dir(&d).unwrap();
    assert_eq!(mode(&all_lost(&fs)), 0o555);
}

/// As for a user who is not root: a directory without its read bit opens,
/// its entries are reached by name, and it is not listed (#547).
#[test]
fn a_directory_that_is_not_readable_is_searched_and_not_listed() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    fs.create_dir(&root, &name("d"), Permissions::new(0o755))
        .unwrap();
    let d = fs.open_dir(&root, &name("d")).unwrap();
    fs.create_dir(&d, &name("inner"), Permissions::new(0o755))
        .unwrap();
    fs.set_dir_mode(&d, Permissions::new(0o311)).unwrap();
    let d = fs.open_dir(&root, &name("d")).unwrap();
    assert_eq!(
        fs.read_dir(&d).unwrap_err().raw_os_error(),
        Some(Errno::ACCES.raw_os_error())
    );
    assert_eq!(
        fs.metadata(&d, &name("inner")).unwrap().kind,
        ObjectKind::Dir
    );
    let inner = fs.open_dir(&d, &name("inner")).unwrap();
    assert!(fs.read_dir(&inner).unwrap().is_empty());
    fs.set_dir_mode(&d, Permissions::new(0o711)).unwrap();
    assert_eq!(fs.read_dir(&d).unwrap(), [name("inner")]);
}

/// As for a user who is not root: a read-only directory keeps its entries
/// and stays under its parent.
#[test]
fn a_read_only_directory_keeps_its_entries_and_its_parent() {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    for at in ["d", "other"] {
        fs.create_dir(&root, &name(at), Permissions::new(0o700))
            .unwrap();
    }
    let d = fs.open_dir(&root, &name("d")).unwrap();
    let other = fs.open_dir(&root, &name("other")).unwrap();
    fs.create_file(&d, &name("f"), Permissions::new(0o600))
        .unwrap();
    fs.set_dir_mode(&d, Permissions::new(0o555)).unwrap();
    let refused = |result: io::Result<()>| {
        assert_eq!(
            result.unwrap_err().raw_os_error(),
            Some(Errno::ACCES.raw_os_error())
        );
    };
    refused(
        fs.create_file(&d, &name("g"), Permissions::new(0o600))
            .map(drop),
    );
    refused(fs.create_dir(&d, &name("g"), Permissions::new(0o700)));
    refused(fs.symlink(&d, &name("g"), Path::new("f")));
    refused(fs.unlink(&d, &name("f")));
    refused(fs.rename(&d, &name("f"), &d, &name("g")));
    refused(fs.rename_noreplace(&root, &name("d"), &other, &name("d")));
    // Within its parent it only changes its name.
    fs.rename_noreplace(&root, &name("d"), &root, &name("e"))
        .unwrap();
    fs.set_dir_mode(&d, Permissions::new(0o700)).unwrap();
    fs.rename_noreplace(&root, &name("e"), &other, &name("d"))
        .unwrap();
    fs.unlink(&d, &name("f")).unwrap();
}

/// The order every staged write follows (stage, write, mode, file barrier,
/// rename, directory barrier) and the two orders a release once shipped or
/// a review feared: the mode set after the file barrier, and the rename
/// before it. The explorer accepts the first and finds a torn publication
/// in each of the others. Moved from the host's `tests/persistence.rs`
/// (#571), whose other protocols were the deleted 0.63 primitives'.
#[test]
fn explore_rejects_a_publication_before_its_file_barrier() {
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Order {
        Kept,
        ModeAfterSync,
        RenameBeforeSync,
    }
    const BYTES: &[u8] = b"#!/bin/sh\nexit 0\n";
    const MODE: Permissions = Permissions::new(0o755);
    let publish = |fs: &MemFs, order: Order| -> io::Result<()> {
        let root = fs.root()?;
        let mut file = fs.create_file(&root, &name(".tmp"), Permissions::new(0o644))?;
        fs.write(&mut file, BYTES)?;
        if order != Order::ModeAfterSync {
            fs.set_mode(&file, MODE)?;
        }
        if order == Order::RenameBeforeSync {
            fs.rename(&root, &name(".tmp"), &root, &name("tool"))?;
        }
        fs.sync_file(&file)?;
        if order == Order::ModeAfterSync {
            fs.set_mode(&file, MODE)?;
        }
        if order != Order::RenameBeforeSync {
            fs.rename(&root, &name(".tmp"), &root, &name("tool"))?;
        }
        fs.sync_dir(&root)
    };
    let run = |order: Order| {
        explore(
            &MemFs::new(),
            CrashKinds::Both,
            PendingBound::default(),
            |fs| publish(fs, order),
            |fs, point| {
                let root = fs.root().unwrap();
                match (
                    fs.read(&root, &name("tool")),
                    fs.metadata(&root, &name("tool")),
                ) {
                    (Err(_), _) if !point.completed => Ok(()),
                    (Ok(bytes), Ok(meta)) if bytes == BYTES && meta.permissions == MODE => Ok(()),
                    (bytes, meta) => Err(format!("published torn: {bytes:?} {meta:?}")),
                }
            },
        )
    };
    run(Order::Kept).unwrap_or_else(|error| panic!("{error}"));
    for mutant in [Order::ModeAfterSync, Order::RenameBeforeSync] {
        let error = run(mutant).expect_err("a calibration mutant escaped the model");
        assert!(error.violation().is_some(), "{mutant:?}: {error}");
    }
}
