//! Spec: docs/spec/deploy.md
//!
//! Stage, commit and converge on a `MemFs`: what each mode writes, what is
//! displaced and put back, what an equal manifest does, rollback, hooks, a
//! destination on another filesystem, and one that keeps no permission
//! bits.

mod support;

use gripsack_engine::deploy::{Applied, Consent, DeployError, Left, Phase, Warning};
use gripsack_engine::port::{Fs, FsRead, MemSpawn, Mount, Permissions, Status};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use support::deploy::*;

fn converged(applied: Applied) -> gripsack_engine::deploy::ConvergeReport {
    match applied {
        Applied::Converged { report, .. } => report,
        other => panic!("not converged: {other:?}"),
    }
}

#[test]
fn every_mode_installs_updates_and_removes() {
    let fs = world();
    write(&fs, &home(".profile"), b"export A=1\n", 0o644);
    let first = Plan::new()
        .link("~/.bashrc", b"alias ll='ls -l'\n")
        .copy("~/.config/app/app.toml", b"x = 1\n", false)
        .copy("~/bin/run", b"#!/bin/sh\n", true)
        .block("~/.profile", b"export B=2\n");
    let report = converged(apply(&fs, &first).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(".bashrc")), stable(".bashrc"));
    assert_eq!(resolve(&fs, ".bashrc").unwrap(), b"alias ll='ls -l'\n");
    assert_eq!(
        found(&fs, &home(".config/app/app.toml")),
        Found::File(b"x = 1\n".to_vec(), 0o644)
    );
    assert_eq!(
        found(&fs, &home("bin/run")),
        Found::File(b"#!/bin/sh\n".to_vec(), 0o755)
    );
    let Found::File(profile, 0o644) = found(&fs, &home(".profile")) else {
        panic!("no profile");
    };
    let profile = String::from_utf8(profile).unwrap();
    assert!(profile.starts_with("export A=1\n"), "{profile}");
    assert!(profile.contains("export B=2\n"), "{profile}");
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
    assert!(temporaries(&fs).is_empty());

    // The next generation: the link's content moves at the switch, the copy
    // is rewritten, the block replaced, the command removed.
    let second = Plan::new()
        .link("~/.bashrc", b"alias la='ls -a'\n")
        .copy("~/.config/app/app.toml", b"x = 2\n", false)
        .block("~/.profile", b"export B=3\n");
    converged(apply(&fs, &second).unwrap());
    assert_eq!(found(&fs, &home(".bashrc")), stable(".bashrc"));
    assert_eq!(resolve(&fs, ".bashrc").unwrap(), b"alias la='ls -a'\n");
    assert_eq!(
        found(&fs, &home(".config/app/app.toml")),
        Found::File(b"x = 2\n".to_vec(), 0o644)
    );
    assert_eq!(found(&fs, &home("bin/run")), Found::Nothing);
    let Found::File(profile, _) = found(&fs, &home(".profile")) else {
        panic!("no profile");
    };
    let profile = String::from_utf8(profile).unwrap();
    assert!(
        profile.contains("export B=3\n") && !profile.contains("B=2"),
        "{profile}"
    );
    assert_eq!(profile.matches(">>> gripsack").count(), 1, "{profile}");
    assert_eq!(phase(&fs), Phase::Settled { current: Some(2) });

    // Unmanaged: the block is cut out and every byte of the user's stays.
    converged(apply(&fs, &Plan::new()).unwrap());
    assert_eq!(
        found(&fs, &home(".profile")),
        Found::File(b"export A=1\n".to_vec(), 0o644)
    );
    assert_eq!(found(&fs, &home(".bashrc")), Found::Nothing);
    assert!(temporaries(&fs).is_empty());
    assert!(records(&fs).is_empty(), "{:?}", records(&fs));
}

// claim: T7
#[test]
fn equal_manifest_is_a_no_op() {
    let fs = world();
    write(&fs, &home(".profile"), b"export A=1\n", 0o644);
    let plan = Plan::new()
        .link("~/.bashrc", b"a\n")
        .copy("~/.config/app.toml", b"x\n", false)
        .block("~/.profile", b"export B=2\n");
    converged(apply(&fs, &plan).unwrap());
    let before = fs.effects();
    assert!(matches!(apply(&fs, &plan).unwrap(), Applied::Unchanged(_)));
    assert_eq!(fs.effects(), before, "an equal apply wrote");
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
}

// claim: T7
#[test]
fn equal_manifest_repairs() {
    let fs = world();
    let runs = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&runs);
    let spawn = MemSpawn::new().program("/bin/sh", move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Status::exited(0)
    });
    let plan = Plan::new()
        .link("~/.bashrc", b"a\n")
        .copy("~/.config/app.toml", b"x\n", false)
        .hook("setup", b"echo hi\n");
    let consent = Consent::default();
    apply_with(&fs, &spawn, &plan, &consent).unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    // Nothing to do: no hook runs again.
    let (applied, ran) = apply_with(&fs, &spawn, &plan, &consent).unwrap();
    assert!(matches!(applied, Applied::Unchanged(_)));
    assert!(ran.succeeded.is_empty());

    // A wiped home with a surviving state directory: no generation, every
    // destination repaired, every hook run again (D-0038).
    remove(&fs, &home(".bashrc"));
    remove(&fs, &home(".config/app.toml"));
    let (applied, ran) = apply_with(&fs, &spawn, &plan, &consent).unwrap();
    let Applied::Converged { staged: None, .. } = applied else {
        panic!("not a repair: {applied:?}");
    };
    assert_eq!(ran.succeeded, ["setup"]);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(found(&fs, &home(".bashrc")), stable(".bashrc"));
    assert_eq!(
        found(&fs, &home(".config/app.toml")),
        Found::File(b"x\n".to_vec(), 0o644)
    );
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
    assert!(matches!(apply(&fs, &plan).unwrap(), Applied::Unchanged(_)));
}

// claim: DEP-14
#[test]
fn restore_is_exact() {
    let fs = world();
    write(&fs, &home(".gitconfig"), b"[user]\n", 0o640);
    let managed = Plan::new().copy("~/.gitconfig", b"[core]\n", false);

    // Without consent the apply is refused and nothing changes.
    let Applied::Refused(drifted) = apply(&fs, &managed).unwrap() else {
        panic!("not refused");
    };
    assert_eq!(drifted.len(), 1);
    assert_eq!(phase(&fs), Phase::Settled { current: None });
    assert_eq!(
        found(&fs, &home(".gitconfig")),
        Found::File(b"[user]\n".to_vec(), 0o640)
    );

    // Taken over: the copy keeps the bits of the file it replaced.
    converged(take_over(&fs, &managed).unwrap());
    assert_eq!(
        found(&fs, &home(".gitconfig")),
        Found::File(b"[core]\n".to_vec(), 0o640)
    );
    // No longer managed: the file is back, its bytes and all its bits.
    let report = converged(apply(&fs, &Plan::new()).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(
        found(&fs, &home(".gitconfig")),
        Found::File(b"[user]\n".to_vec(), 0o640)
    );
    assert!(temporaries(&fs).is_empty());

    // A foreign file with the source's bytes is taken without consent.
    write(&fs, &home(".vimrc"), b"set nu\n", 0o664);
    converged(apply(&fs, &Plan::new().copy("~/.vimrc", b"set nu\n", false)).unwrap());
    assert_eq!(
        found(&fs, &home(".vimrc")),
        Found::File(b"set nu\n".to_vec(), 0o664)
    );
}

/// What stands at the three destinations before any take-over: a private
/// file, a group-writable one and a link of the user's.
fn theirs() -> [(&'static str, Found); 3] {
    [
        (".secret", Found::File(b"key\n".to_vec(), 0o600)),
        (".shared", Found::File(b"group\n".to_vec(), 0o664)),
        (
            ".lnk",
            Found::Link(std::path::PathBuf::from("/etc/elsewhere")),
        ),
    ]
}

fn stands_as_theirs(fs: &gripsack_engine::port::MemFs) {
    for (rest, wanted) in theirs() {
        assert_eq!(found(fs, &home(rest)), wanted, "~/{rest}");
    }
}

/// `DEP-14` for each kind the user may have: a `0600` file, a `0664` file
/// and a symlink are taken over, then come back with their kind, their
/// bytes or target and all their bits, when the paths are no longer
/// managed and on the way back across a rollback.
// claim: DEP-14
#[test]
fn every_kind_is_restored_exactly() {
    let fs = world();
    write(&fs, &home(".secret"), b"key\n", 0o600);
    write(&fs, &home(".shared"), b"group\n", 0o664);
    fs.symlink(
        &dir(&fs, HOME).unwrap(),
        &name(".lnk"),
        std::path::Path::new("/etc/elsewhere"),
    )
    .unwrap();
    let managed = Plan::new()
        .copy("~/.secret", b"ours\n", false)
        .copy("~/.shared", b"ours\n", false)
        .link("~/.lnk", b"ours\n");

    // Generation 1 takes the three over. A copy lands with the bits of the
    // file it replaces: the private file stays private.
    converged(take_over(&fs, &managed).unwrap());
    assert_eq!(
        found(&fs, &home(".secret")),
        Found::File(b"ours\n".to_vec(), 0o600)
    );
    assert_eq!(
        found(&fs, &home(".shared")),
        Found::File(b"ours\n".to_vec(), 0o664)
    );
    assert_eq!(found(&fs, &home(".lnk")), stable(".lnk"));

    // Generation 2 manages none of them: each is back exactly.
    let report = converged(apply(&fs, &Plan::new()).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    stands_as_theirs(&fs);
    assert!(temporaries(&fs).is_empty());

    // Rolled back to 1, they are displaced again without asking; forward
    // to 2, back again, every bit with them.
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(
        found(&fs, &home(".secret")),
        Found::File(b"ours\n".to_vec(), 0o600)
    );
    assert_eq!(found(&fs, &home(".lnk")), stable(".lnk"));
    let (_, report) = rollback(&fs, Some(2)).unwrap();
    assert!(report.warnings.is_empty(), "{report:?}");
    stands_as_theirs(&fs);
    assert!(temporaries(&fs).is_empty());
}

/// `DEP-59` (#921): files that stood there with the entry's own bytes, one
/// with other bits (normalized on adoption), need no consent and come back
/// like any other displaced file, on a rollback and when the paths are no
/// longer managed. What Gripsack installed into absence still goes.
// claim: DEP-59
#[test]
fn an_equal_file_is_restored_exactly() {
    let fs = world();
    let files = [
        (".linked", 0o644),
        (".copied", 0o664),
        (".wide", 0o666),
        (".secret", 0o600),
    ];
    for (rest, perm) in files {
        write(&fs, &home(rest), b"same\n", perm);
    }
    let theirs = |fs: &gripsack_engine::port::MemFs| {
        for (rest, perm) in files {
            assert_eq!(
                found(fs, &home(rest)),
                Found::File(b"same\n".to_vec(), perm),
                "~/{rest}"
            );
        }
        assert_eq!(found(fs, &home(".new")), Found::Nothing);
        assert!(temporaries(fs).is_empty());
    };
    let other = Plan::new().link("~/.other", b"other\n");
    let managed = |content: &[u8]| {
        Plan::new()
            .link("~/.other", b"other\n")
            .link("~/.linked", content)
            .copy("~/.copied", content, false)
            .copy("~/.wide", content, false)
            .copy("~/.secret", content, false)
            .copy("~/.new", content, false)
    };
    converged(apply(&fs, &other).unwrap());

    // Generation 2 adopts them without consent; the way back restores them.
    converged(apply(&fs, &managed(b"same\n")).unwrap());
    assert_eq!(found(&fs, &home(".linked")), stable(".linked"));
    let (_, report) = rollback(&fs, Some(1)).unwrap();
    assert!(report.warnings.is_empty(), "{report:?}");
    theirs(&fs);

    // Adopted again, repeated, given new content, then no longer managed:
    // what stood there first is what returns.
    let same = managed(b"same\n");
    converged(apply(&fs, &same).unwrap());
    assert!(matches!(apply(&fs, &same).unwrap(), Applied::Unchanged(_)));
    converged(apply(&fs, &managed(b"new\n")).unwrap());
    let report = converged(apply(&fs, &other).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    theirs(&fs);
}

/// A `chmod` that changes the private bit of a managed copy is an edit: when
/// the source changed too, the apply is refused and nothing moves; with
/// `--take-over` the new content lands with the user's bits, and what the
/// user had is kept in `roots/displaced/`: nothing stood there before
/// Gripsack, so nothing does when the path is no longer managed (`DEP-62`). A `chmod 664` on a `0644` copy is no edit at all.
#[test]
fn a_private_bit_on_a_changed_copy_is_drift() {
    let fs = world();
    let first = Plan::new()
        .copy("~/.netrc", b"v1\n", false)
        .copy("~/.vimrc", b"v1\n", false);
    converged(apply(&fs, &first).unwrap());
    write(&fs, &home(".netrc"), b"v1\n", 0o600);
    write(&fs, &home(".vimrc"), b"v1\n", 0o664);
    // Neither is a difference for the generation that wrote them but the
    // private bit.
    let next = Plan::new()
        .copy("~/.netrc", b"v2\n", false)
        .copy("~/.vimrc", b"v2\n", false);
    let Applied::Refused(drifted) = apply(&fs, &next).unwrap() else {
        panic!("not refused");
    };
    assert_eq!(
        drifted
            .iter()
            .map(|drifted| drifted.destination.as_str())
            .collect::<Vec<_>>(),
        ["~/.netrc"]
    );
    assert_eq!(
        found(&fs, &home(".netrc")),
        Found::File(b"v1\n".to_vec(), 0o600)
    );
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });

    converged(take_over(&fs, &next).unwrap());
    assert_eq!(
        found(&fs, &home(".netrc")),
        Found::File(b"v2\n".to_vec(), 0o600)
    );
    assert_eq!(
        found(&fs, &home(".vimrc")),
        Found::File(b"v2\n".to_vec(), 0o664)
    );
    // The user's `0600` file is kept, with its bits.
    assert!(kept(&fs, b"v1\n"));
    converged(apply(&fs, &Plan::new()).unwrap());
    assert_eq!(found(&fs, &home(".netrc")), Found::Nothing);
    let records = support::deploy::records(&fs);
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(
        (records[0].destination.as_str(), records[0].perm),
        ("~/.netrc", 0o600)
    );
}

/// A foreign file with the source's bytes at a link destination: with
/// another private bit it is drift, and stage says that only the bits
/// differ; with `0664` instead of `0644` it is the same file and the link
/// replaces it.
#[test]
fn only_the_bits_differ_at_a_link() {
    let fs = world();
    write(&fs, &home(".bashrc"), b"alias ll='ls -l'\n", 0o600);
    let plan = Plan::new().link("~/.bashrc", b"alias ll='ls -l'\n");
    let Applied::Refused(drifted) = apply(&fs, &plan).unwrap() else {
        panic!("not refused");
    };
    assert_eq!(drifted.len(), 1);
    assert!(drifted[0].bits_only, "{drifted:?}");
    // Other bytes are not only bits.
    write(&fs, &home(".bashrc"), b"# mine\n", 0o600);
    let Applied::Refused(drifted) = apply(&fs, &plan).unwrap() else {
        panic!("not refused");
    };
    assert!(!drifted[0].bits_only, "{drifted:?}");
    // The executable bit is identity as well.
    write(&fs, &home(".bashrc"), b"alias ll='ls -l'\n", 0o755);
    let Applied::Refused(drifted) = apply(&fs, &plan).unwrap() else {
        panic!("not refused");
    };
    assert!(drifted[0].bits_only, "{drifted:?}");
    // `0664` is the same file as `0644`.
    write(&fs, &home(".bashrc"), b"alias ll='ls -l'\n", 0o664);
    let report = converged(apply(&fs, &plan).unwrap());
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(found(&fs, &home(".bashrc")), stable(".bashrc"));
}

// claim: DEP-45
#[test]
fn missing_checks_each_store_leaf() {
    use gripsack_engine::deploy::stage::missing;
    use std::path::Path;

    let fs = world();
    let generation = Plan::new()
        .link("~/a", b"a")
        .link("~/b", b"b")
        .link("~/sub/b", b"b")
        .planned()
        .generation;
    let state = Path::new(STATE);
    let a = &generation.slots[0];
    let b = &generation.slots[1];
    write(&fs, a.source.as_ref().unwrap(), b"a", 0o644);
    let object = format!("{STATE}/store/{}", b.object);
    write(&fs, &format!("{object}/other"), b"b", 0o644);
    assert_eq!(missing(&fs, state, &generation).unwrap(), Some(b.object));

    // A dangling final link is present. Even two slots naming the same
    // object must each look up the directory and its leaf.
    fs.symlink(&dir(&fs, &object).unwrap(), &name("b"), Path::new("gone"))
        .unwrap();
    let start = fs.operations().len();
    assert_eq!(missing(&fs, state, &generation).unwrap(), None);
    let operations = fs.operations();
    let scan = &operations[start..];
    assert!(scan.iter().all(|op| op.boundary.is_none()));
    let lookups = |text: &str| scan.iter().filter(|op| op.name == Some(name(text))).count();
    assert_eq!(lookups("store"), 1); // single open_dir, once (#864)
    assert_eq!(lookups(&b.object.to_string()), 2);
    assert_eq!(lookups("b"), 2);
}

// claim: DEP-45
#[test]
fn missing_follows_parent_links_in_order() {
    use gripsack_engine::deploy::stage::missing;
    use std::path::Path;

    let fs = world();
    let mut generation = Plan::new()
        .link("~/a", b"a")
        .link("~/b", b"b")
        .link("~/c", b"c")
        .planned()
        .generation;
    let state = Path::new(STATE);
    write(
        &fs,
        generation.slots[0].source.as_ref().unwrap(),
        b"a",
        0o644,
    );
    let store = dir(&fs, "/state/store").unwrap();
    let b = generation.slots[1].object;
    let c = generation.slots[2].object;
    fs.symlink(&store, &b.name().unwrap(), Path::new("../../ws"))
        .unwrap();
    fs.symlink(&store, &c.name().unwrap(), Path::new(&c.to_string()))
        .unwrap();
    assert_eq!(missing(&fs, state, &generation).unwrap(), Some(b));
    write(&fs, "/ws/b", b"b", 0o644);
    assert_eq!(
        missing(&fs, state, &generation).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput
    );

    // Use the actual source, not a path inferred from the slot digest.
    for source in ["/ws/b", "../ws/b", "store/../store/.././../ws/b"] {
        generation.slots[2].source = Some(source.into());
        assert_eq!(missing(&fs, state, &generation).unwrap(), None);
    }
}

// claim: DEP-45
#[test]
fn missing_counts_links_above_the_digest() {
    use gripsack_engine::deploy::stage::missing;
    use std::path::Path;

    let fs = world();
    let generation = Plan::new()
        .link("~/a", b"a")
        .link("~/b", b"b")
        .planned()
        .generation;
    write(
        &fs,
        generation.slots[0].source.as_ref().unwrap(),
        b"a",
        0o644,
    );
    let store = dir(&fs, "/state/store").unwrap();
    let state = dir(&fs, STATE).unwrap();
    fs.rename(&state, &name("store"), &state, &name("real"))
        .unwrap();
    fs.symlink(&state, &name("store"), Path::new("real"))
        .unwrap();
    // The first source used one link to reach the store. The second
    // would succeed if its digest got a fresh budget of 40 links there.
    let mut child = generation.slots[1].object.name().unwrap();
    for index in 1..40 {
        let next = name(&format!("link-{index}"));
        fs.symlink(&store, &child, next.as_path()).unwrap();
        child = next;
    }
    fs.symlink(&store, &child, Path::new("/ws")).unwrap();
    write(&fs, "/ws/b", b"b", 0o644);
    assert_eq!(
        missing(&fs, Path::new(STATE), &generation)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidInput
    );
}

/// `E0508`: a rollback to a generation whose objects under `private/` are
/// gone, a copy's source or what it displaced, is refused before the
/// switch, and the home is left byte for byte.
#[test]
fn a_rollback_that_needs_a_missing_private_object_is_refused() {
    let fs = world();
    write(&fs, &home(".taken"), b"theirs\n", 0o640);
    let first = Plan::new()
        .copy("~/.taken", b"ours\n", false)
        .copy("~/.app", b"one\n", false);
    converged(take_over(&fs, &first).unwrap());
    converged(apply(&fs, &Plan::new()).unwrap());
    let before = tree(&fs, HOME)
        .into_iter()
        .map(|path| (path.clone(), found(&fs, &path)))
        .collect::<Vec<_>>();
    let generation = first.planned().generation;
    // What stage stored when it took `~/.taken` over.
    let Found::File(manifest, _) = found(&fs, &format!("{STATE}/generations/1/manifest")) else {
        panic!("no manifest");
    };
    let displaced = gripsack_engine::deploy::generation::Generation::decode(&manifest)
        .unwrap()
        .slot("~/.taken")
        .and_then(|slot| slot.displaced)
        .unwrap()
        .object
        .to_string();
    let copy = generation.slot("~/.app").unwrap().object.to_string();
    for object in [displaced, copy] {
        let snapshot = fs.snapshot();
        let held = dir(&snapshot, &format!("{STATE}/private/{object}")).unwrap();
        snapshot
            .set_dir_mode(&held, Permissions::new(0o755))
            .unwrap();
        snapshot
            .remove_tree(
                &dir(&snapshot, &format!("{STATE}/private")).unwrap(),
                &name(&object),
            )
            .unwrap();
        let refused = rollback(&snapshot, Some(1));
        assert!(
            matches!(
                refused,
                Err(DeployError::MissingObject { generation: 1, .. })
            ),
            "{refused:?}"
        );
        assert_eq!(phase(&snapshot), Phase::Settled { current: Some(2) });
        let after = tree(&snapshot, HOME)
            .into_iter()
            .map(|path| (path.clone(), found(&snapshot, &path)))
            .collect::<Vec<_>>();
        assert_eq!(after, before);
    }
}

// claim: DEP-13
#[test]
fn temporaries_are_siblings() {
    let fs = world();
    write(&fs, "/mnt/vol/.keep", b"", 0o644);
    fs.mount(&dir(&fs, "/mnt/vol").unwrap(), Mount::default());
    write(&fs, "/mnt/vol/taken", b"theirs\n", 0o600);
    write(&fs, "/mnt/vol/rc", b"# mine\n", 0o644);
    let long = "n".repeat(255);
    let first = Plan::new()
        .copy("/mnt/vol/cfg/a.toml", b"a = 1\n", false)
        .copy("/mnt/vol/taken", b"ours\n", false)
        .block("/mnt/vol/rc", b"set x\n")
        .link("/mnt/vol/linked", b"l\n")
        .copy(&format!("~/{long}"), b"long\n", false);
    converged(take_over(&fs, &first).unwrap());
    assert_eq!(
        found(&fs, "/mnt/vol/cfg/a.toml"),
        Found::File(b"a = 1\n".to_vec(), 0o644)
    );
    assert_eq!(
        found(&fs, "/mnt/vol/taken"),
        Found::File(b"ours\n".to_vec(), 0o600)
    );
    assert_eq!(
        found(&fs, &home(&long)),
        Found::File(b"long\n".to_vec(), 0o644)
    );
    // Updated, then no longer managed: what was taken over comes back.
    let second = Plan::new().copy("/mnt/vol/cfg/a.toml", b"a = 2\n", false);
    converged(apply(&fs, &second).unwrap());
    assert_eq!(
        found(&fs, "/mnt/vol/cfg/a.toml"),
        Found::File(b"a = 2\n".to_vec(), 0o644)
    );
    assert_eq!(
        found(&fs, "/mnt/vol/taken"),
        Found::File(b"theirs\n".to_vec(), 0o600)
    );
    assert_eq!(
        found(&fs, "/mnt/vol/rc"),
        Found::File(b"# mine\n".to_vec(), 0o644)
    );
    assert_eq!(found(&fs, "/mnt/vol/linked"), Found::Nothing);
    assert!(
        tree(&fs, "/mnt/vol")
            .iter()
            .all(|path| !path.contains(".gripsack.") && !path.contains("gripsack-kept-"))
    );
}

// claim: PRIV-2
#[test]
fn private_objects_stay_private() {
    let fs = world();
    write(&fs, &home(".taken"), b"theirs\n", 0o644);
    write(&fs, &home(".rc"), b"# rc\n", 0o644);
    let first = Plan::new()
        .link("~/.linked", b"shared\n")
        .copy("~/.copied", b"secret\n", false)
        .block("~/.rc", b"blocked\n")
        .copy("~/.taken", b"ours\n", false);
    converged(take_over(&fs, &first).unwrap());
    let second = Plan::new().link("~/.linked", b"shared 2\n");
    converged(apply(&fs, &second).unwrap());
    rollback(&fs, None).unwrap();
    rollback(&fs, Some(2)).unwrap();
    // `store/` holds the objects of the two link entries and nothing else.
    let links: Vec<String> = [&first, &second]
        .iter()
        .map(|plan| plan.planned().generation.slots)
        .flat_map(|slots| slots.into_iter())
        .filter(|slot| slot.mode == gripsack_engine::deploy::generation::Mode::Link)
        .map(|slot| slot.object.to_string())
        .collect();
    let mut stored = names(&fs, &format!("{STATE}/store"));
    stored.sort();
    let mut wanted = links.clone();
    wanted.sort();
    wanted.dedup();
    assert_eq!(stored, wanted);
    for bytes in [&b"secret\n"[..], b"blocked\n", b"theirs\n", b"ours\n"] {
        assert!(
            kept(&fs, bytes),
            "{:?} is not under private/",
            String::from_utf8_lossy(bytes)
        );
    }
}

#[test]
fn a_copy_keeps_the_bits_it_lands_on() {
    let fs = world();
    write(&fs, &home(".a"), b"same\n", 0o664);
    write(&fs, &home(".b"), b"same\n", 0o600);
    let plan = Plan::new()
        .copy("~/.a", b"same\n", false)
        .copy("~/.b", b"same\n", false)
        .copy("~/.c", b"new\n", true);
    converged(apply(&fs, &plan).unwrap());
    assert_eq!(
        found(&fs, &home(".a")),
        Found::File(b"same\n".to_vec(), 0o664)
    );
    assert_eq!(
        found(&fs, &home(".b")),
        Found::File(b"same\n".to_vec(), 0o600)
    );
    assert_eq!(
        found(&fs, &home(".c")),
        Found::File(b"new\n".to_vec(), 0o755)
    );
    // An update keeps what it replaces, a private file stays private.
    let next = Plan::new()
        .copy("~/.a", b"other\n", false)
        .copy("~/.b", b"other\n", false)
        .copy("~/.c", b"newer\n", true);
    converged(apply(&fs, &next).unwrap());
    assert_eq!(
        found(&fs, &home(".a")),
        Found::File(b"other\n".to_vec(), 0o664)
    );
    assert_eq!(
        found(&fs, &home(".b")),
        Found::File(b"other\n".to_vec(), 0o600)
    );
    assert_eq!(
        found(&fs, &home(".c")),
        Found::File(b"newer\n".to_vec(), 0o755)
    );
    assert!(matches!(apply(&fs, &next).unwrap(), Applied::Unchanged(_)));
}

#[test]
fn a_filesystem_without_permission_bits_compares_bytes() {
    let fs = world();
    write(&fs, "/mnt/c/.keep", b"", 0o644);
    fs.mount(
        &dir(&fs, "/mnt/c").unwrap(),
        Mount {
            modes: false,
            exchange: false,
            noreplace: true,
        },
    );
    let plan = Plan::new().copy("/mnt/c/app.ini", b"a=1\n", false);
    // Before any `apply` has probed `/mnt/c`, a pre-existing `0777` file
    // leaves `plan` in doubt: `plan` writes nothing, cannot probe, and marks
    // the destination `unprobed` (`plan --check` exits 1).
    write(&fs, "/mnt/c/app.ini", b"a=1\n", 0o644);
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"a=1\n".to_vec(), 0o777)
    );
    let before = fs.effects();
    let preview = gripsack_engine::deploy::stage::preview(
        &fs,
        std::path::Path::new(STATE),
        std::path::Path::new(HOME),
        &plan.planned(),
    )
    .unwrap();
    assert_eq!(fs.effects(), before, "plan wrote");
    assert_eq!(preview.unprobed, [std::path::PathBuf::from("/mnt/c")]);
    let [decided] = preview.decided.as_slice() else {
        panic!("{preview:?}");
    };
    assert!(
        matches!(decided.action, gripsack_kernel::deploy::Action::Nothing) && decided.unprobed,
        "{decided:?}"
    );
    assert!(!preview.nothing());
    // Remove the pre-existing file so the first `apply` creates it fresh in
    // `/mnt/c` (testing that converge probes and records the verdict even on
    // the very first apply, #578).
    fs.unlink(
        &dir(&fs, "/mnt/c").unwrap(),
        &gripsack_engine::port::Name::new("app.ini").unwrap(),
    )
    .unwrap();
    converged(apply(&fs, &plan).unwrap());
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"a=1\n".to_vec(), 0o777)
    );
    // After one `apply`, `$GRIPSACK_HOME/modeless` records `/mnt/c`, so
    // `plan` still writes nothing and now settles cleanly (`plan --check` 0,
    // #578).
    let before = fs.effects();
    let preview = gripsack_engine::deploy::stage::preview(
        &fs,
        std::path::Path::new(STATE),
        std::path::Path::new(HOME),
        &plan.planned(),
    )
    .unwrap();
    assert_eq!(fs.effects(), before, "plan wrote");
    assert!(preview.unprobed.is_empty(), "{preview:?}");
    let [decided] = preview.decided.as_slice() else {
        panic!("{preview:?}");
    };
    assert!(
        matches!(decided.action, gripsack_kernel::deploy::Action::Nothing) && !decided.unprobed,
        "{decided:?}"
    );
    assert!(preview.nothing(), "{preview:?}");
    // On a filesystem that keeps bits nothing is in doubt.
    let elsewhere = Plan::new().copy("~/.app.ini", b"a=1\n", false);
    converged(apply(&fs, &elsewhere).unwrap());
    let preview = gripsack_engine::deploy::stage::preview(
        &fs,
        std::path::Path::new(STATE),
        std::path::Path::new(HOME),
        &elsewhere.planned(),
    )
    .unwrap();
    assert!(
        preview.unprobed.is_empty() && preview.nothing(),
        "{preview:?}"
    );
    converged(apply(&fs, &plan).unwrap());

    // Met: a second apply writes nothing but the probe that finds the
    // filesystem keeps no bits, beside the destination, and removes it.
    let before = fs.effects();
    assert!(matches!(apply(&fs, &plan).unwrap(), Applied::Unchanged(_)));
    let probe = ".gripsack.e3b0c44298fc1c14";
    assert!(
        fs.trace()[before..].iter().all(|event| event
            .name
            .as_ref()
            .is_none_or(|name| name.as_os_str() == probe)),
        "{:?}",
        &fs.trace()[before..]
    );
    assert_eq!(names(&fs, "/mnt/c"), [".keep", "app.ini"]);
    // An update goes through check then rename, and says so.
    let next = Plan::new().copy("/mnt/c/app.ini", b"a=2\n", false);
    let report = converged(apply(&fs, &next).unwrap());
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| matches!(warning, Warning::NoExchange { .. })),
        "{report:?}"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| matches!(warning, Warning::NoBits { .. })),
        "{report:?}"
    );
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"a=2\n".to_vec(), 0o777)
    );
    // Other bytes are still drift (and drift alone on an equal manifest
    // reports without converging, #805).
    write(&fs, "/mnt/c/app.ini", b"edited\n", 0o644);
    let Applied::Drifted { report, .. } = apply(&fs, &next).unwrap() else {
        panic!("expected Applied::Drifted");
    };
    assert_eq!(report.left, [Left::Drift("/mnt/c/app.ini".to_owned())]);
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"edited\n".to_vec(), 0o777)
    );
}

/// WSL drvfs has no `RENAME_NOREPLACE` (`EINVAL`, #589). A copy, a link and
/// a block onto an absent destination are created there by an exclusive
/// `linkat` or `symlinkat`, the temporary goes, and an object that stands
/// at the destination is never replaced.
// claim: DEP-36
#[test]
fn without_noreplace_an_absent_destination_is_created_exclusively() {
    let fs = world();
    write(&fs, "/mnt/c/.keep", b"", 0o644);
    fs.mount(
        &dir(&fs, "/mnt/c").unwrap(),
        Mount {
            noreplace: false,
            ..Mount::default()
        },
    );
    let plan = Plan::new()
        .copy("/mnt/c/app.ini", b"a=1\n", false)
        .link("/mnt/c/tool.conf", b"t=1\n")
        .block("/mnt/c/profile", b"x1\n");
    converged(apply(&fs, &plan).unwrap());
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"a=1\n".to_vec(), 0o644)
    );
    assert!(matches!(found(&fs, "/mnt/c/tool.conf"), Found::Link(_)));
    let Found::File(profile, _) = found(&fs, "/mnt/c/profile") else {
        panic!("no profile");
    };
    assert!(String::from_utf8(profile).unwrap().contains("x1\n"));
    assert_eq!(
        names(&fs, "/mnt/c"),
        [".keep", "app.ini", "profile", "tool.conf"]
    );
    assert!(matches!(apply(&fs, &plan).unwrap(), Applied::Unchanged(_)));

    // Someone else's file where a new copy goes stays, and is drift.
    write(&fs, "/mnt/c/new.ini", b"theirs\n", 0o644);
    let more = Plan::new()
        .copy("/mnt/c/app.ini", b"a=1\n", false)
        .link("/mnt/c/tool.conf", b"t=1\n")
        .block("/mnt/c/profile", b"x1\n")
        .copy("/mnt/c/new.ini", b"ours\n", false);
    let _ = apply(&fs, &more);
    assert_eq!(
        found(&fs, "/mnt/c/new.ini"),
        Found::File(b"theirs\n".to_vec(), 0o644)
    );
}

#[test]
fn rollback_is_converge_to_an_older_generation() {
    let fs = world();
    write(&fs, &home(".taken"), b"theirs\n", 0o640);
    let first = Plan::new()
        .link("~/.bashrc", b"one\n")
        .copy("~/.app", b"one\n", false);
    let second = Plan::new()
        .link("~/.bashrc", b"two\n")
        .copy("~/.taken", b"ours\n", false);
    converged(apply(&fs, &first).unwrap());
    converged(take_over(&fs, &second).unwrap());
    assert_eq!(found(&fs, &home(".app")), Found::Nothing);
    assert_eq!(
        found(&fs, &home(".taken")),
        Found::File(b"ours\n".to_vec(), 0o640)
    );

    let (settled, report) = rollback(&fs, None).unwrap();
    assert_eq!(settled.current(), Some(1));
    assert!(report.warnings.is_empty(), "{report:?}");
    assert_eq!(resolve(&fs, ".bashrc").unwrap(), b"one\n");
    assert_eq!(
        found(&fs, &home(".app")),
        Found::File(b"one\n".to_vec(), 0o644)
    );
    assert_eq!(
        found(&fs, &home(".taken")),
        Found::File(b"theirs\n".to_vec(), 0o640)
    );
    // Forward again: the same file is displaced again, without asking.
    rollback(&fs, Some(2)).unwrap();
    assert_eq!(
        found(&fs, &home(".taken")),
        Found::File(b"ours\n".to_vec(), 0o640)
    );
    assert!(matches!(
        rollback(&fs, Some(9)),
        Err(DeployError::NoSuchGeneration(9))
    ));

    // A generation whose object is gone is refused before the switch.
    let copy = first
        .planned()
        .generation
        .slot("~/.app")
        .unwrap()
        .object
        .to_string();
    let object = dir(&fs, &format!("{STATE}/private/{copy}")).unwrap();
    fs.set_dir_mode(&object, Permissions::new(0o755)).unwrap();
    fs.remove_tree(
        &dir(&fs, &format!("{STATE}/private")).unwrap(),
        &name(&copy),
    )
    .unwrap();
    assert!(matches!(
        rollback(&fs, Some(1)),
        Err(DeployError::MissingObject { generation: 1, .. })
    ));
    assert_eq!(phase(&fs), Phase::Settled { current: Some(2) });
}

#[test]
fn a_failed_hook_runs_again_and_the_generation_stands() {
    let fs = world();
    let fail = Arc::new(AtomicU32::new(1));
    let failing = Arc::clone(&fail);
    let spawn = MemSpawn::new().program("/bin/sh", move |_| {
        if failing.load(Ordering::SeqCst) == 1 {
            Status::exited(3)
        } else {
            Status::exited(0)
        }
    });
    let plan = Plan::new().link("~/.a", b"a\n").hook("setup", b"exit 3\n");
    let consent = Consent::default();
    let (applied, ran) = apply_with(&fs, &spawn, &plan, &consent).unwrap();
    assert!(matches!(applied, Applied::Converged { .. }));
    assert_eq!(ran.failed.len(), 1);
    assert_eq!(phase(&fs), Phase::Settled { current: Some(1) });
    // Nothing else to do, and the hook is due.
    fail.store(0, Ordering::SeqCst);
    let (applied, ran) = apply_with(&fs, &spawn, &plan, &consent).unwrap();
    assert!(matches!(applied, Applied::Unchanged(_)));
    assert_eq!(ran.succeeded, ["setup"]);
    let (_, ran) = apply_with(&fs, &spawn, &plan, &consent).unwrap();
    assert!(ran.succeeded.is_empty() && ran.failed.is_empty());
    let launch = spawn.launches().pop().unwrap();
    assert_eq!(launch.program, "/bin/sh");
    assert!(
        launch.args[0]
            .to_string_lossy()
            .starts_with(&format!("{STATE}/private/"))
    );
}

#[test]
fn what_cannot_be_a_destination_is_refused_at_stage() {
    let fs = world();
    write(&fs, &home(".config/dir/.keep"), b"", 0o644);
    let refused = take_over(&fs, &Plan::new().block("~/.config/dir", b"x\n"));
    assert!(
        matches!(refused, Err(DeployError::NotAFile(_))),
        "{refused:?}"
    );
    let inside = apply(&fs, &Plan::new().copy("/ws/home/x", b"x\n", false));
    assert!(matches!(inside, Err(DeployError::Inside(_))), "{inside:?}");
    let state = apply(&fs, &Plan::new().copy("/state/x", b"x\n", false));
    assert!(matches!(state, Err(DeployError::Inside(_))), "{state:?}");
    assert_eq!(phase(&fs), Phase::Settled { current: None });
    // Nothing of the probe or a temporary is left.
    assert!(temporaries(&fs).is_empty());
    let _ = fs.read_dir(&dir(&fs, HOME).unwrap()).unwrap();
}

/// Every name below the state directory, generation numbers as `N` and
/// digests as `D`, and nothing inside an object. `generations/high-water`,
/// `hooks/NAME` and a file under `roots/` appear when a prune, a hook that
/// exits 0, a `sync` or a launch first write one.
fn layout(fs: &gripsack_engine::port::MemFs) -> Vec<String> {
    let mut seen: Vec<String> = tree(fs, STATE)
        .into_iter()
        .map(|path| {
            path.strip_prefix(&format!("{STATE}/"))
                .unwrap()
                .split('/')
                .map(|part| {
                    if part.len() == 64 && part.bytes().all(|b| b.is_ascii_hexdigit()) {
                        "D".to_owned()
                    } else if part.parse::<u64>().is_ok() {
                        "N".to_owned()
                    } else {
                        part.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .filter(|path| {
            // Inside an object the store's own layout holds.
            let mut parts = path.split('/');
            !matches!(
                (parts.next(), parts.next(), parts.next()),
                (Some("store" | "private"), Some("D"), Some(_))
            )
        })
        .collect();
    seen.sort();
    seen.dedup();
    seen
}

// claim: DEP-23
#[test]
fn a_fresh_apply_has_the_state_table_layout() {
    let fs = world();
    write(&fs, &home(".taken"), b"the user's\n", 0o644);
    take_over(
        &fs,
        &Plan::new()
            .link("~/.a", b"a\n")
            .copy("~/.taken", b"ours\n", false)
            .block("~/.profile", b"x\n")
            .hook("hello", b"#!/bin/sh\nexit 0\n"),
    )
    .unwrap();
    let wanted = [
        "captures",
        "current",
        "envs",
        "format",
        "generations",
        "generations/N",
        "generations/N/bin",
        "generations/N/home",
        "generations/N/home/.a",
        "generations/N/manifest",
        "generations/N/root",
        "generations/N/session",
        "generations/N/session/env.fish",
        "generations/N/session/env.sh",
        "hooks",
        "locks",
        "origins",
        "private",
        "private/D",
        "roots",
        "roots/displaced",
        "roots/processes",
        "roots/projects",
        "staging",
        "store",
        "store/D",
    ];
    assert_eq!(layout(&fs), wanted);
    assert!(
        matches!(found(&fs, &format!("{STATE}/format")), Found::File(bytes, 0o600) if bytes == b"3\n")
    );
}

/// Everything below `path`, with what each file holds.
fn contents(fs: &gripsack_engine::port::MemFs, path: &str) -> Vec<(String, Found)> {
    tree(fs, path)
        .into_iter()
        .map(|entry| {
            let here = found(fs, &entry);
            (entry, here)
        })
        .collect()
}

// claim: DEP-24
#[test]
fn state_another_release_wrote_is_refused_and_left_as_it_was() {
    use gripsack_engine::env::{EnvError, open_state};
    use gripsack_engine::store::StoreError;
    use std::path::Path;
    let refused = |error: EnvError| matches!(error, EnvError::State(StoreError::Predates { .. }));
    // An earlier grip's state: files, and no `format`.
    for (file, bytes) in [
        ("version", &b"0.63.0\n"[..]),
        ("tools/rg/manifest.json", b"{}"),
        ("current", b"generations/3"),
    ] {
        let fs = gripsack_engine::port::MemFs::new();
        write(&fs, &format!("{STATE}/{file}"), bytes, 0o600);
        let before = contents(&fs, STATE);
        let error = open_state(&fs, Path::new(STATE)).unwrap_err();
        assert!(refused(error), "{file}");
        assert_eq!(contents(&fs, STATE), before, "{file}");
    }
    // Each surviving 1.0 layout name distinguishes damage, even among older entries.
    for entry in ["store", "generations", "roots"] {
        let fs = gripsack_engine::port::MemFs::new();
        write(&fs, &format!("{STATE}/{entry}/kept"), b"original", 0o444);
        write(&fs, &format!("{STATE}/version"), b"0.63.0\n", 0o600);
        let before = contents(&fs, STATE);
        let error = open_state(&fs, Path::new(STATE)).unwrap_err();
        assert!(
            matches!(error, EnvError::State(StoreError::DamagedState)),
            "{entry}"
        );
        assert_eq!(contents(&fs, STATE), before);
    }
    // Formats 2 and 3 are accepted (D-0116, D-0132); a future format this grip does not read is refused.
    let fs = world();
    for known in [&b"2\n"[..], b"3\n"] {
        write(&fs, &format!("{STATE}/format"), known, 0o600);
        assert!(open_state(&fs, Path::new(STATE)).is_ok());
    }
    write(&fs, &format!("{STATE}/format"), b"4\n", 0o600);
    let before = contents(&fs, STATE);
    let error = open_state(&fs, Path::new(STATE)).unwrap_err();
    assert!(error.to_string().contains("`4`"), "{error}");
    assert!(refused(error));
    let error = gripsack_engine::deploy::current(&fs, Path::new(STATE)).unwrap_err();
    assert_eq!(error.code(), "E0502");
    assert_eq!(contents(&fs, STATE), before);
    // An empty directory, or one with only the locks, is new: it is marked.
    for locks in [false, true] {
        let fs = gripsack_engine::port::MemFs::new();
        let root = fs.root().unwrap();
        let state = name(STATE.trim_start_matches('/'));
        fs.create_dir(&root, &state, Permissions::new(0o711))
            .unwrap();
        if locks {
            let state = fs.open_dir(&root, &state).unwrap();
            fs.create_dir(&state, &name("locks"), Permissions::new(0o700))
                .unwrap();
        }
        open_state(&fs, Path::new(STATE)).unwrap();
        assert_eq!(
            found(&fs, &format!("{STATE}/format")),
            Found::File(b"1\n".to_vec(), 0o600)
        );
        open_state(&fs, Path::new(STATE)).unwrap();
    }
}

// ---- external links (#613) -------------------------------------------------

mod external {
    use super::support::deploy::*;
    use gripsack_engine::deploy::stage::{self, Planned};
    use gripsack_engine::deploy::{self, Applied, Consent, DeployCaps, DeployError, lifecycle};
    use gripsack_engine::env::open_state;
    use gripsack_engine::gc::{self, GcCaps};
    use gripsack_engine::port::{
        Fs, FsRead, MemDir, MemFile, MemFs, MemLocks, MemSpawn, Metadata, Name, Permissions,
    };
    use gripsack_manifest::diag::Sources;
    use gripsack_manifest::home::{WorkspaceListing, home_plan};
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    /// The components of the targets: no command may ask the port about
    /// one of them, so none follows or reads a target.
    const SENTINELS: [&str; 3] = ["sentinel-dir", "never-read-tool", "never-read-other"];
    pub const TARGET: &str = "/opt/sentinel-dir/never-read-tool";
    pub const OTHER: &str = "/opt/sentinel-dir/never-read-other";

    /// `MemFs`, with every name it is asked about written down.
    pub struct Watched<'a> {
        pub fs: &'a MemFs,
        pub asked: Mutex<Vec<(&'static str, String)>>,
    }

    impl<'a> Watched<'a> {
        pub fn new(fs: &'a MemFs) -> Self {
            Self {
                fs,
                asked: Mutex::new(Vec::new()),
            }
        }

        fn note(&self, op: &'static str, name: &Name) {
            let text = name.as_os_str().to_string_lossy().into_owned();
            if SENTINELS.contains(&text.as_str()) {
                self.asked.lock().unwrap().push((op, text));
            }
        }

        /// What was asked about a target, by operation.
        pub fn asked(&self) -> Vec<(&'static str, String)> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl FsRead for Watched<'_> {
        type Dir = MemDir;
        type File = MemFile;
        fn root(&self) -> io::Result<MemDir> {
            self.fs.root()
        }
        fn open_dir(&self, parent: &MemDir, name: &Name) -> io::Result<MemDir> {
            self.note("open_dir", name);
            self.fs.open_dir(parent, name)
        }
        fn open_file_with_metadata(
            &self,
            parent: &MemDir,
            name: &Name,
        ) -> io::Result<(MemFile, Metadata)> {
            self.note("open_file", name);
            self.fs.open_file_with_metadata(parent, name)
        }
        fn read_file(&self, file: &MemFile) -> io::Result<Vec<u8>> {
            self.fs.read_file(file)
        }
        fn read_link(&self, parent: &MemDir, name: &Name) -> io::Result<PathBuf> {
            self.note("read_link", name);
            self.fs.read_link(parent, name)
        }
        fn metadata(&self, parent: &MemDir, name: &Name) -> io::Result<Metadata> {
            self.note("metadata", name);
            self.fs.metadata(parent, name)
        }
        fn read_dir(&self, dir: &MemDir) -> io::Result<Vec<Name>> {
            self.fs.read_dir(dir)
        }
    }

    impl Fs for Watched<'_> {
        fn scratch_nonce(&self) -> io::Result<u64> {
            self.fs.scratch_nonce()
        }
        fn create_dir(&self, parent: &MemDir, name: &Name, mode: Permissions) -> io::Result<()> {
            self.note("create_dir", name);
            self.fs.create_dir(parent, name, mode)
        }
        fn remove_dir(&self, parent: &MemDir, name: &Name) -> io::Result<()> {
            self.note("remove_dir", name);
            self.fs.remove_dir(parent, name)
        }
        fn create_file(
            &self,
            parent: &MemDir,
            name: &Name,
            mode: Permissions,
        ) -> io::Result<MemFile> {
            self.note("create_file", name);
            self.fs.create_file(parent, name, mode)
        }
        fn write(&self, file: &mut MemFile, bytes: &[u8]) -> io::Result<()> {
            self.fs.write(file, bytes)
        }
        fn set_mode(&self, file: &MemFile, mode: Permissions) -> io::Result<()> {
            self.fs.set_mode(file, mode)
        }
        fn set_dir_mode(&self, dir: &MemDir, mode: Permissions) -> io::Result<()> {
            self.fs.set_dir_mode(dir, mode)
        }
        fn sync_file(&self, file: &MemFile) -> io::Result<()> {
            self.fs.sync_file(file)
        }
        fn sync_dir(&self, dir: &MemDir) -> io::Result<()> {
            self.fs.sync_dir(dir)
        }
        fn rename(&self, a: &MemDir, from: &Name, b: &MemDir, to: &Name) -> io::Result<()> {
            self.note("rename", from);
            self.note("rename", to);
            self.fs.rename(a, from, b, to)
        }
        fn rename_noreplace(
            &self,
            a: &MemDir,
            from: &Name,
            b: &MemDir,
            to: &Name,
        ) -> io::Result<()> {
            self.note("rename", from);
            self.note("rename", to);
            self.fs.rename_noreplace(a, from, b, to)
        }
        fn exchange(&self, a: &MemDir, first: &Name, b: &MemDir, second: &Name) -> io::Result<()> {
            self.note("exchange", first);
            self.note("exchange", second);
            self.fs.exchange(a, first, b, second)
        }
        fn unlink(&self, parent: &MemDir, name: &Name) -> io::Result<()> {
            self.note("unlink", name);
            self.fs.unlink(parent, name)
        }
        fn symlink(&self, parent: &MemDir, name: &Name, target: &Path) -> io::Result<()> {
            self.note("symlink", name);
            self.fs.symlink(parent, name, target)
        }
        fn hard_link(&self, a: &MemDir, from: &Name, b: &MemDir, to: &Name) -> io::Result<()> {
            self.note("hard_link", from);
            self.note("hard_link", to);
            self.fs.hard_link(a, from, b, to)
        }
    }

    /// What `planned` gives for `[files]` with one external link.
    pub fn planned<F: FsRead>(
        fs: &F,
        destination: &str,
        target: &str,
    ) -> Result<Planned, DeployError> {
        let text = format!("[files]\n\"{destination}\" = {{ symlink = \"{target}\" }}\n");
        let mut sources = Sources::new();
        let m = gripsack_manifest::read(sources.add("gripsack.toml", &text), &text).unwrap();
        let lock_text = "version = 2\n";
        let lock =
            gripsack_manifest::lock::read(sources.add("gripsack.lock", lock_text), lock_text)
                .unwrap();
        let plan = home_plan(&m, &lock, None, &WorkspaceListing::new()).unwrap();
        stage::planned(
            fs,
            &plan,
            Path::new(STATE),
            Path::new(HOME),
            Path::new(WORKSPACE),
        )
    }

    pub fn with_caps<F: Fs<Dir = MemDir>, T>(
        fs: &F,
        run: impl FnOnce(&DeployCaps<'_, F, MemSpawn>) -> T,
    ) -> T {
        let state = open_state(fs, Path::new(STATE)).unwrap();
        let host = host();
        let spawn = MemSpawn::new();
        let caps = DeployCaps {
            fs,
            spawn: &spawn,
            state: &state,
            host: &host,
            home: Path::new(HOME),
            workspace: Path::new(WORKSPACE),
        };
        run(&caps)
    }

    pub fn applied<F: Fs<Dir = MemDir>>(
        fs: &F,
        planned: Planned,
        consent: &Consent,
    ) -> Result<Applied, DeployError> {
        with_caps(fs, |caps| {
            let locks = MemLocks::new();
            let held = lifecycle(&locks)?;
            let (settled, _) = deploy::recover(&held, &locks, caps)?;
            deploy::apply(&settled, planned, consent, caps)
        })
    }

    pub fn rolled_back<F: Fs<Dir = MemDir>>(fs: &F, to: Option<u64>) -> Result<(), DeployError> {
        with_caps(fs, |caps| {
            let locks = MemLocks::new();
            let held = lifecycle(&locks)?;
            let (settled, _) = deploy::recover(&held, &locks, caps)?;
            let converging = deploy::rollback(&settled, to, caps)?;
            deploy::converge(converging, caps).map(|_| ())
        })
    }

    pub fn collected<F: Fs<Dir = MemDir>>(fs: &F) {
        with_caps(fs, |caps| {
            let locks = MemLocks::new();
            let held = lifecycle(&locks).unwrap();
            let (settled, _) = deploy::recover(&held, &locks, caps).unwrap();
            drop(held);
            gc::collect(
                &settled,
                0,
                &GcCaps {
                    fs,
                    state: caps.state,
                    locks: &locks,
                    roots: &MemLocks::new(),
                },
            )
            .unwrap();
        });
    }

    /// The two hops: `~/REST` to the generation, the generation to its
    /// target, as text.
    pub fn hops(fs: &MemFs, rest: &str) -> (Found, Found) {
        let Found::Link(current) = found(fs, &format!("{STATE}/current")) else {
            panic!("no current");
        };
        (
            found(fs, &home(rest)),
            found(fs, &format!("{STATE}/{}/home/{rest}", current.display())),
        )
    }
}

use external::*;
use gripsack_engine::deploy::stage::{self, Planned};
use gripsack_engine::gc::verify;
use gripsack_engine::port::{MemFs, MemLocks};
use std::path::{Path, PathBuf};
/// `check`, `plan`, `apply`, an equal `apply`, a retarget, `rollback`,
/// recovery and `gc` with a dangling target: none asks the port about
/// a component of a target, so none reads or follows one.
// claim: DEP-33
#[test]
fn external_link_never_reads_target() {
    let fs = world();
    let watched = Watched::new(&fs);
    let first = planned(&watched, "~/.local/bin/clangd", TARGET).unwrap();
    let preview = stage::preview(&watched, Path::new(STATE), Path::new(HOME), &first).unwrap();
    assert!(!preview.nothing());
    applied(&watched, first.clone(), &Consent::default()).unwrap();
    assert_eq!(
        hops(&fs, ".local/bin/clangd"),
        (
            stable(".local/bin/clangd"),
            Found::Link(PathBuf::from(TARGET))
        )
    );
    let inode = |fs: &MemFs| {
        fs.metadata(&dir(fs, &home(".local/bin")).unwrap(), &name("clangd"))
            .unwrap()
            .object
    };
    let public = inode(&fs);
    // Equal: nothing to do, and the preview says so.
    let preview = stage::preview(&watched, Path::new(STATE), Path::new(HOME), &first).unwrap();
    assert!(preview.nothing(), "{preview:?}");
    assert!(matches!(
        applied(&watched, first, &Consent::default()).unwrap(),
        Applied::Unchanged(_)
    ));
    // Another target: the public link is the same inode (T4); the
    // generation's link is the new text.
    let second = planned(&watched, "~/.local/bin/clangd", OTHER).unwrap();
    applied(&watched, second, &Consent::default()).unwrap();
    assert_eq!(inode(&fs), public);
    assert_eq!(
        hops(&fs, ".local/bin/clangd").1,
        Found::Link(PathBuf::from(OTHER))
    );
    // Back to the first spelling, both targets missing.
    rolled_back(&watched, Some(1)).unwrap();
    assert_eq!(
        hops(&fs, ".local/bin/clangd").1,
        Found::Link(PathBuf::from(TARGET))
    );
    assert_eq!(inode(&fs), public);
    collected(&watched);
    assert_eq!(watched.asked(), Vec::new());
    // `doctor` looks the target up, by metadata alone.
    let checked = verify::verify(
        &watched,
        Path::new(STATE),
        Path::new(HOME),
        false,
        &MemLocks::new(),
    )
    .unwrap()
    .unwrap();
    assert!(checked.findings.is_empty(), "{checked:?}");
    assert_eq!(
        checked.dangling,
        vec![verify::Dangling {
            destination: "~/.local/bin/clangd".into(),
            target: TARGET.into(),
            why: verify::Dangles::Absent,
        }]
    );
    assert!(
        watched
            .asked()
            .iter()
            .all(|(op, _)| matches!(*op, "metadata" | "open_dir" | "read_link")),
        "{:?}",
        watched.asked()
    );
}

/// Only the exact stable link is Gripsack's: a link made straight to
/// the target, which resolves to the same bytes, is drift.
// claim: DEP-34
#[test]
fn a_direct_link_to_the_target_is_foreign() {
    let fs = world();
    write(&fs, "/opt/vendor/clangd", b"#!/bin/sh\n", 0o755);
    let symlink_at = |rest: &str, target: &str| {
        let (parent, leaf) = rest.rsplit_once('/').unwrap();
        write(&fs, &home(&format!("{parent}/.keep")), b"", 0o644);
        let parent = dir(&fs, &home(parent)).unwrap();
        let _ = fs.unlink(&parent, &name(leaf));
        fs.symlink(&parent, &name(leaf), Path::new(target)).unwrap();
    };
    symlink_at(".local/bin/clangd", "/opt/vendor/clangd");
    let plan = planned(&fs, "~/.local/bin/clangd", "/opt/vendor/clangd").unwrap();
    // Before any generation: foreign, refused without consent.
    assert!(matches!(
        applied(&fs, plan.clone(), &Consent::default()).unwrap(),
        Applied::Refused(_)
    ));
    // With consent, the link is taken over as a link and kept.
    let consent = Consent {
        all: true,
        paths: Vec::new(),
    };
    applied(&fs, plan.clone(), &consent).unwrap();
    assert_eq!(
        found(&fs, &home(".local/bin/clangd")),
        stable(".local/bin/clangd")
    );
    // Replaced by hand with the original direct link: that is what the
    // entry displaced, not the stable link, though both name the same
    // bytes.
    symlink_at(".local/bin/clangd", "/opt/vendor/clangd");
    let action = |plan: &Planned| {
        stage::preview(&fs, Path::new(STATE), Path::new(HOME), plan)
            .unwrap()
            .decided
            .into_iter()
            .map(|decided| decided.action)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        action(&plan),
        vec![gripsack_kernel::deploy::Action::Displace]
    );
    // A destination that displaced nothing: the direct link is drift.
    let fresh = planned(&fs, "~/.local/bin/clangd-fresh", "/opt/vendor/clangd").unwrap();
    applied(&fs, fresh.clone(), &Consent::default()).unwrap();
    symlink_at(".local/bin/clangd-fresh", "/opt/vendor/clangd");
    assert_eq!(action(&fresh), vec![gripsack_kernel::deploy::Action::Drift]);
    assert_eq!(
        found(&fs, "/opt/vendor/clangd"),
        Found::File(b"#!/bin/sh\n".to_vec(), 0o755)
    );
}

/// A target that is the link itself, or inside the state directory,
/// is `E0516` before anything is written.
#[test]
fn a_target_in_the_state_directory_or_at_itself_is_refused() {
    let fs = world();
    for target in [format!("{HOME}/.tool"), format!("{STATE}/store/x/bin/tool")] {
        let error = planned(&fs, "~/.tool", &target).unwrap_err();
        assert_eq!(error.code(), "E0516", "{error}");
    }
}

/// A descriptor that disagrees with its record is never served: the
/// generation is not written and `current` does not move.
#[test]
fn a_mismatched_descriptor_is_refused_before_switching() {
    let fs = world();
    let plan = planned(&fs, "~/.tool", TARGET).unwrap();
    let object = plan.generation.slots[0].object;
    // Another's object under the descriptor's name.
    write(
        &fs,
        &format!("{STATE}/store/{object}/kind"),
        b"external-link-v1",
        0o444,
    );
    write(
        &fs,
        &format!("{STATE}/store/{object}/target"),
        b"/elsewhere",
        0o444,
    );
    let error = applied(&fs, plan, &Consent::default()).unwrap_err();
    assert_eq!(error.code(), "E0509", "{error}");
    assert_eq!(found(&fs, &format!("{STATE}/current")), Found::Nothing);
    assert_eq!(found(&fs, &home(".tool")), Found::Nothing);
}

/// A command directory other than `~/.local/bin` (#610).
mod bin_directory {
    use super::converged;
    use super::support::deploy::*;
    use gripsack_engine::deploy::generation::Generation;
    use gripsack_engine::deploy::{Applied, Consent};
    use gripsack_engine::port::{Boundary, FsRead, MemFs, MemSpawn, ObjectId, Status};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    const PROGRAM: &[u8] = b"#!/bin/sh\necho tool\n";

    fn default_dir() -> Plan {
        Plan::new()
            .link("~/.bashrc", b"a\n")
            .command("~/.local/bin/tool", PROGRAM)
    }

    fn in_bin() -> Plan {
        Plan::new()
            .link("~/.bashrc", b"a\n")
            .command("~/bin/tool", PROGRAM)
            .bin("~/bin")
    }

    fn object(fs: &MemFs, parent: &str, leaf: &str) -> ObjectId {
        fs.metadata(&dir(fs, parent).unwrap(), &name(leaf))
            .unwrap()
            .object
    }

    fn generation(fs: &MemFs, number: u64) -> Generation {
        let Found::File(bytes, _) = found(fs, &format!("{STATE}/generations/{number}/manifest"))
        else {
            panic!("no generation {number}");
        };
        Generation::decode(&bytes).unwrap()
    }

    /// A program of the user's in the directory, which no plan declares.
    fn world_with_bin() -> MemFs {
        let fs = world();
        write(&fs, &home("bin/theirs"), b"#!/bin/sh\n", 0o755);
        fs.settled()
    }

    // claim: DEP-37
    #[test]
    fn moved_command_is_remove_then_add() {
        let fs = world_with_bin();
        converged(apply(&fs, &default_dir()).unwrap());
        assert_eq!(
            found(&fs, &home(".local/bin/tool")),
            Found::Link(PathBuf::from(format!("{STATE}/current/bin/tool")))
        );
        let old = object(&fs, &home(".local"), "bin");
        let new = object(&fs, HOME, "bin");
        let before = fs.trace().len();
        converged(apply(&fs, &in_bin()).unwrap());
        let trace = fs.trace();
        let effects: Vec<_> = trace[before..]
            .iter()
            .enumerate()
            .filter(|(_, event)| event.boundary != Boundary::DirSync)
            .collect();
        let last_old = effects
            .iter()
            .filter(|(_, event)| event.object == old)
            .map(|(at, _)| *at)
            .max()
            .expect("the old command was not removed");
        let first_new = effects
            .iter()
            .filter(|(_, event)| event.object == new)
            .map(|(at, _)| *at)
            .min()
            .expect("the new command was not installed");
        assert!(last_old < first_new, "{:#?}", &fs.trace()[before..]);
        assert_eq!(found(&fs, &home(".local/bin/tool")), Found::Nothing);
        // Like an explicit entry at its path: `current/home/bin/tool`.
        assert_eq!(found(&fs, &home("bin/tool")), stable("bin/tool"));
        assert_eq!(resolve(&fs, "bin/tool").as_deref(), Some(PROGRAM));
        // Nothing of the default layout is populated as a side effect.
        assert_eq!(
            names(&fs, &format!("{STATE}/generations/2/bin")),
            Vec::<String>::new()
        );
    }

    // claim: DEP-37
    #[test]
    fn bin_directory_owns_only_its_commands() {
        let fs = world_with_bin();
        converged(apply(&fs, &in_bin()).unwrap());
        // A repeated apply writes nothing.
        let before = fs.effects();
        assert!(matches!(
            apply(&fs, &in_bin()).unwrap(),
            Applied::Unchanged(_)
        ));
        assert_eq!(fs.effects(), before, "an equal apply wrote");
        // Switching back moves the links; the directory and the user's
        // program stay.
        converged(apply(&fs, &default_dir()).unwrap());
        assert_eq!(found(&fs, &home("bin/tool")), Found::Nothing);
        assert_eq!(
            found(&fs, &home(".local/bin/tool")),
            Found::Link(PathBuf::from(format!("{STATE}/current/bin/tool")))
        );
        // Rollback puts the command back in its directory, from the
        // generation alone.
        rollback(&fs, Some(1)).unwrap();
        assert_eq!(found(&fs, &home("bin/tool")), stable("bin/tool"));
        assert_eq!(found(&fs, &home(".local/bin/tool")), Found::Nothing);
        assert_eq!(generation(&fs, 1).bin.as_deref(), Some("~/bin"));
        assert_eq!(
            found(&fs, &home("bin/theirs")),
            Found::File(b"#!/bin/sh\n".to_vec(), 0o755)
        );
        // A foreign program at a command's path is drift: the apply is
        // refused and the program stays.
        let fs = world_with_bin();
        write(&fs, &home("bin/tool"), b"#!/bin/sh\necho mine\n", 0o755);
        assert!(matches!(
            apply(&fs, &in_bin()).unwrap(),
            Applied::Refused(_)
        ));
        assert_eq!(
            found(&fs, &home("bin/tool")),
            Found::File(b"#!/bin/sh\necho mine\n".to_vec(), 0o755)
        );
    }

    /// A command directory that is a link into the workspace or the state
    /// directory is refused like any destination there (`E0507`), and
    /// nothing changes.
    // claim: DEP-37
    #[test]
    fn bin_directory_alias_into_the_workspace_is_refused() {
        use gripsack_engine::deploy::DeployError;
        use gripsack_engine::port::Fs;
        for into in [WORKSPACE, STATE] {
            let fs = world();
            let home_dir = dir(&fs, HOME).unwrap();
            fs.symlink(&home_dir, &name("bin"), std::path::Path::new(into))
                .unwrap();
            let refused = apply(&fs, &in_bin());
            assert!(
                matches!(refused, Err(DeployError::Inside(_))),
                "{refused:?}"
            );
            assert_eq!(
                phase(&fs),
                gripsack_engine::deploy::Phase::Settled { current: None }
            );
            assert!(temporaries(&fs).is_empty());
        }
    }

    // claim: DEP-38
    #[test]
    fn bin_directory_does_not_move_what_was_displaced() {
        let fs = world_with_bin();
        write(
            &fs,
            &home(".local/bin/tool"),
            b"#!/bin/sh\necho old\n",
            0o755,
        );
        converged(take_over(&fs, &default_dir()).unwrap());
        assert!(
            generation(&fs, 1)
                .slot("~/.local/bin/tool")
                .unwrap()
                .displaced
                .is_some()
        );
        converged(apply(&fs, &in_bin()).unwrap());
        // What was displaced at the old path is back there; the new path
        // carries nothing of it.
        assert_eq!(
            found(&fs, &home(".local/bin/tool")),
            Found::File(b"#!/bin/sh\necho old\n".to_vec(), 0o755)
        );
        assert!(
            generation(&fs, 2)
                .slot("~/bin/tool")
                .unwrap()
                .displaced
                .is_none()
        );
        assert_eq!(found(&fs, &home("bin/tool")), stable("bin/tool"));
    }

    // claim: DEP-39
    #[test]
    fn hook_sees_commands_of_its_generation() {
        let fs = world_with_bin();
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&paths);
        let spawn = MemSpawn::new().program("/bin/sh", move |launch| {
            let path = launch
                .env
                .iter()
                .find(|(name, _)| name == "PATH")
                .map(|(_, value)| value.to_string_lossy().into_owned());
            seen.lock().unwrap().extend(path);
            Status::exited(0)
        });
        let plan = in_bin().hook("setup", b"tool\n");
        apply_with(&fs, &spawn, &plan, &Consent::default()).unwrap();
        let path = paths.lock().unwrap().pop().expect("the hook did not run");
        let commands = format!("{STATE}/generations/1/commands");
        assert!(path.starts_with(&format!("{commands}:")), "{path}");
        assert!(!path.contains(&format!("{HOME}/.local/bin")), "{path}");
        assert_eq!(
            found(&fs, &format!("{commands}/tool")),
            Found::Link(PathBuf::from(
                generation(&fs, 1)
                    .slot("~/bin/tool")
                    .unwrap()
                    .source
                    .clone()
                    .unwrap()
            ))
        );
        // Without a command directory the hook gets `~/.local/bin`, and the
        // generation has no `commands/`.
        let fs = world();
        let plan = default_dir().hook("setup", b"tool\n");
        apply_with(&fs, &spawn, &plan, &Consent::default()).unwrap();
        let path = paths.lock().unwrap().pop().expect("the hook did not run");
        assert!(path.starts_with(&format!("{HOME}/.local/bin:")), "{path}");
        assert_eq!(
            found(&fs, &format!("{STATE}/generations/1/commands")),
            Found::Nothing
        );
    }

    // claim: DEP-40
    #[test]
    fn bin_directory_absent_is_the_1_0_layout() {
        let fs = world();
        converged(apply(&fs, &default_dir().hook("setup", b"tool\n")).unwrap());
        let Found::File(bytes, _) = found(&fs, &format!("{STATE}/generations/1/manifest")) else {
            panic!("no manifest");
        };
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(!text.contains("\"bin\""), "{text}");
        let decoded = Generation::decode(&bytes).unwrap();
        assert_eq!(decoded.bin, None);
        // `rest` is 1.0's formula over the same five parts.
        let rest = (
            &decoded.env,
            &decoded.mirrors,
            &decoded.tools,
            &decoded.vars,
            &decoded.hooks,
        );
        assert_eq!(
            decoded.rest(),
            gripsack_engine::store::Sha256::of(&serde_json::to_vec(&rest).unwrap())
        );
        // A 1.0 manifest, without the field, decodes; one with it differs
        // in `rest`.
        let mut with = decoded.clone();
        with.bin = Some("~/bin".into());
        assert_ne!(with.rest(), decoded.rest());
        assert_eq!(
            Generation::decode(&with.encode()).unwrap().bin.as_deref(),
            Some("~/bin")
        );

        // With a command directory a command is a plain link slot: 1.0's
        // `served` finds it where the generation's link is.
        let fs = world();
        converged(apply(&fs, &in_bin()).unwrap());
        let slot = generation(&fs, 1).slot("~/bin/tool").unwrap().clone();
        assert!(!slot.command);
        let served = slot.served().unwrap();
        assert_eq!(served, "home/bin/tool");
        assert!(matches!(
            found(&fs, &format!("{STATE}/generations/1/{served}")),
            Found::Link(_)
        ));
        assert_eq!(
            found(&fs, &format!("{STATE}/generations/1/bin/tool")),
            Found::Nothing
        );
    }
}

/// How many objects were staged beside the store's roots in the trace
/// from `from` on.
fn staged_since(fs: &gripsack_engine::port::MemFs, from: usize) -> usize {
    fs.trace()
        .iter()
        .skip(from)
        .filter(|event| {
            event.boundary == gripsack_engine::port::Boundary::Mkdir
                && event
                    .name
                    .as_ref()
                    .is_some_and(|name| name.as_os_str().to_string_lossy().starts_with(".staged-"))
        })
        .count()
}

/// An apply that changes one file of several stages one object: the
/// objects the store already holds are looked up and named, not staged
/// again (#650, `STORE-20`), and the home is what the new plan asks for.
#[test]
fn an_edit_stages_only_the_object_that_changed() {
    let fs = world();
    let before = Plan::new()
        .link("~/.a", b"a\n")
        .link("~/.b", b"b\n")
        .copy("~/.c", b"c\n", false)
        .link("~/.d", b"d\n");
    let from = fs.trace().len();
    apply(&fs, &before).unwrap();
    assert_eq!(staged_since(&fs, from), 4);
    let after = Plan::new()
        .link("~/.a", b"a\n")
        .link("~/.b", b"b changed\n")
        .copy("~/.c", b"c\n", false)
        .link("~/.d", b"d\n");
    let target = |generation: u32, leaf: &str| match found(
        &fs,
        &format!("{STATE}/generations/{generation}/home/{leaf}"),
    ) {
        Found::Link(target) => target,
        other => panic!("{leaf} is not a link: {other:?}"),
    };
    let from = fs.trace().len();
    apply(&fs, &after).unwrap();
    assert_eq!(staged_since(&fs, from), 1);
    assert_eq!(target(2, ".a"), target(1, ".a"));
    assert_eq!(target(2, ".d"), target(1, ".d"));
    assert_ne!(target(2, ".b"), target(1, ".b"));
}

/// A first apply plans its working names in `pending` (D-0107): no file is
/// written under `captures/`, and no temporary is left.
// claim: DEP-43
#[test]
fn a_cold_first_apply_writes_no_receipt() {
    let fs = world();
    let mut plan = Plan::new();
    for index in 0..20 {
        plan = plan.link(&format!("~/.d{}/f{index}", index % 4), b"x\n");
    }
    let from = fs.trace().len();
    converged(apply(&fs, &plan).unwrap());
    let receipts = fs.trace()[from..]
        .iter()
        .filter(|event| {
            event
                .name
                .as_ref()
                .is_some_and(|name| name.as_os_str().to_string_lossy().starts_with("work-"))
        })
        .count();
    assert_eq!(receipts, 0, "{:#?}", &fs.trace()[from..]);
    assert!(names(&fs, &format!("{STATE}/captures")).is_empty());
    assert!(temporaries(&fs).is_empty());
}

#[test]
fn converge_reports_what_it_put_back_including_on_recovery() {
    use gripsack_engine::deploy::{self, Restored, RestoredKind};
    use std::path::PathBuf;

    let fs = world();
    write(&fs, &home(".gitconfig"), b"user = old\n", 0o644);
    let bin = dir(&fs, HOME).unwrap();
    fs.create_dir(&bin, &name(".local"), Permissions::new(0o755))
        .unwrap();
    let local = fs.open_dir(&bin, &name(".local")).unwrap();
    fs.create_dir(&local, &name("bin"), Permissions::new(0o755))
        .unwrap();
    let local_bin = fs.open_dir(&local, &name("bin")).unwrap();
    fs.symlink(
        &local_bin,
        &name("dolt"),
        Path::new("/missing/0.x/store/output"),
    )
    .unwrap();

    // Take over both: neither is a restore.
    let taken = converged(
        take_over(
            &fs,
            &Plan::new()
                .copy("~/.gitconfig", b"user = new\n", false)
                .link("~/.local/bin/dolt", b"new-dolt\n"),
        )
        .unwrap(),
    );
    assert!(taken.restored.is_empty(), "{taken:?}");

    // Removing both entries restores them and reports each kind, reading the
    // link target from the kept object without resolving it.
    let removed = converged(apply(&fs, &Plan::new()).unwrap());
    assert_eq!(
        removed.restored,
        vec![
            Restored {
                destination: "~/.gitconfig".to_owned(),
                kind: RestoredKind::File,
            },
            Restored {
                destination: "~/.local/bin/dolt".to_owned(),
                kind: RestoredKind::Link(PathBuf::from("/missing/0.x/store/output")),
            },
        ]
    );

    // An interrupted convergence whose restore happens during recovery reports
    // the restored destination from recovery.
    let fs = world();
    write(&fs, &home(".gitconfig"), b"user = old\n", 0o644);
    converged(
        take_over(
            &fs,
            &Plan::new().copy("~/.gitconfig", b"user = new\n", false),
        )
        .unwrap(),
    );
    let st = state(&fs).unwrap();
    let host = host();
    let spawn = MemSpawn::new();
    let caps = caps(&fs, &spawn, &st, &host);
    let locks = MemLocks::new();
    let held = deploy::lifecycle(&locks).unwrap();
    let (settled, _) = deploy::recover(&held, &locks, &caps).unwrap();
    let staged =
        match deploy::stage(&settled, Plan::new().planned(), &Consent::default(), &caps).unwrap() {
            deploy::StageOutcome::Staged(staged) => staged,
            other => panic!("expected staged generation, got {other:?}"),
        };
    let layout = deploy::layout(&fs, &st).unwrap();
    let _converging = deploy::commit::commit(staged, &fs, &layout).unwrap();
    drop(held);
    let crashed = fs.kill();
    let (_, recovered_report) = recovered(&crashed).unwrap();
    assert_eq!(
        recovered_report.restored,
        vec![Restored {
            destination: "~/.gitconfig".to_owned(),
            kind: RestoredKind::File,
        }]
    );
}

// claim: DEP-53
#[test]
fn whole_link_lifecycle_and_overlap_refusal() {
    use gripsack_engine::deploy::{self, stage};
    use gripsack_engine::port::{MemFs, MemLocks};
    use gripsack_manifest::diag::FileId;
    use gripsack_manifest::home::home_plan;
    use std::path::{Path, PathBuf};

    let fs = world();
    let ws = Path::new(WORKSPACE);
    let st_path = Path::new(STATE);
    let hm_path = Path::new(HOME);
    let current = |fs: &MemFs| deploy::current(fs, st_path).unwrap().map(|(n, _)| n);

    // Helper: plan from real gripsack.toml + workspace listing.
    let build_plan = |fs: &MemFs, toml: &str| {
        let m = gripsack_manifest::read(FileId(0), toml).unwrap();
        let lock = gripsack_manifest::lock::read(FileId(1), "version = 2\n").unwrap();
        let listing = stage::listing(fs, ws, &m).unwrap();
        let hp = home_plan(&m, &lock, None, &listing).unwrap();
        stage::planned(fs, &hp, st_path, hm_path, ws)
    };
    let apply_toml = |fs: &MemFs, toml: &str| -> Result<Applied, DeployError> {
        let planned = build_plan(fs, toml)?;
        let st = state(fs).unwrap();
        let host = host();
        let spawn = MemSpawn::new();
        let caps = caps(fs, &spawn, &st, &host);
        let locks = MemLocks::new();
        let held = deploy::lifecycle(&locks).unwrap();
        let (settled, _) = deploy::recover(&held, &locks, &caps)?;
        deploy::apply(&settled, planned, &Consent::default(), &caps)
    };

    // 1. Format stays `1` before any `whole` slot is staged.
    assert_eq!(
        found(&fs, &format!("{STATE}/format")),
        Found::File(b"1\n".to_vec(), 0o600)
    );

    // Build workspace directory with regular file, executable, empty subdir,
    // internal relative symlink, and an excluded junk file.
    write(
        &fs,
        &format!("{WORKSPACE}/plugins/sample/main.py"),
        b"v1\n",
        0o755,
    );
    write(
        &fs,
        &format!("{WORKSPACE}/plugins/sample/data.json"),
        b"{\"v\":1}\n",
        0o644,
    );
    write(
        &fs,
        &format!("{WORKSPACE}/plugins/sample/ignore.tmp"),
        b"junk\n",
        0o644,
    );
    let sample_dir = dir(&fs, &format!("{WORKSPACE}/plugins/sample")).unwrap();
    fs.create_dir(&sample_dir, &name("empty"), Permissions::new(0o755))
        .unwrap();
    fs.symlink(&sample_dir, &name("cur.json"), Path::new("data.json"))
        .unwrap();

    let whole_toml = "[files]\n\"~/.config/plugin\" = { link = \"plugins/sample/\", whole = true, exclude = [\"*.tmp\"] }\n";
    converged(apply_toml(&fs, whole_toml).unwrap());

    // Every generation of this release is of format `3` (D-0132).
    assert_eq!(
        found(&fs, &format!("{STATE}/format")),
        Found::File(b"3\n".to_vec(), 0o600)
    );
    // Public link is stable through `current/home/.config/plugin`.
    assert_eq!(
        found(&fs, &home(".config/plugin")),
        stable(".config/plugin")
    );
    // Store tree holds main.py (exec), data.json, empty/, cur.json -> data.json,
    // and NOT ignore.tmp.
    let gen1_target = match found(&fs, &format!("{STATE}/generations/1/home/.config/plugin")) {
        Found::Link(p) => p.to_string_lossy().into_owned(),
        other => panic!("expected gen1 link, got {other:?}"),
    };
    assert_eq!(
        found(&fs, &format!("{gen1_target}/main.py")),
        Found::File(b"v1\n".to_vec(), 0o555)
    );
    assert_eq!(
        found(&fs, &format!("{gen1_target}/data.json")),
        Found::File(b"{\"v\":1}\n".to_vec(), 0o444)
    );
    assert_eq!(found(&fs, &format!("{gen1_target}/empty")), Found::Dir);
    assert_eq!(
        found(&fs, &format!("{gen1_target}/cur.json")),
        Found::Link(PathBuf::from("data.json"))
    );
    assert_eq!(
        found(&fs, &format!("{gen1_target}/ignore.tmp")),
        Found::Nothing
    );

    // 2. Reject escaping, absolute, dangling, excluded-target, and cyclic symlinks (E0303).
    for (bad_name, bad_target) in [
        ("abs", "/etc/passwd"),
        ("esc", "../../outside"),
        ("dangling", "missing.txt"),
        ("excl", "ignore.tmp"),
    ] {
        fs.symlink(&sample_dir, &name(bad_name), Path::new(bad_target))
            .unwrap();
        let err = build_plan(&fs, whole_toml).unwrap_err();
        assert_eq!(err.code(), "E0303", "expected E0303 for {bad_name}: {err}");
        fs.unlink(&sample_dir, &name(bad_name)).unwrap();
    }
    fs.symlink(&sample_dir, &name("cyc_a"), Path::new("cyc_b"))
        .unwrap();
    fs.symlink(&sample_dir, &name("cyc_b"), Path::new("cyc_a"))
        .unwrap();
    let err = build_plan(&fs, whole_toml).unwrap_err();
    assert_eq!(err.code(), "E0303", "expected E0303 for cycle: {err}");
    fs.unlink(&sample_dir, &name("cyc_a")).unwrap();
    fs.unlink(&sample_dir, &name("cyc_b")).unwrap();

    // 3. Content update creates gen 2 without changing public link target.
    write(
        &fs,
        &format!("{WORKSPACE}/plugins/sample/main.py"),
        b"v2\n",
        0o755,
    );
    converged(apply_toml(&fs, whole_toml).unwrap());
    assert_eq!(current(&fs), Some(2));
    assert_eq!(
        found(&fs, &home(".config/plugin")),
        stable(".config/plugin")
    );
    let gen2_target = match found(&fs, &format!("{STATE}/generations/2/home/.config/plugin")) {
        Found::Link(p) => p.to_string_lossy().into_owned(),
        other => panic!("expected gen2 link, got {other:?}"),
    };
    assert_ne!(gen1_target, gen2_target);
    assert_eq!(
        found(&fs, &format!("{gen2_target}/main.py")),
        Found::File(b"v2\n".to_vec(), 0o555)
    );

    // 4. Delete checkout completely and roll back to gen 1 offline.
    fs.unlink(&sample_dir, &name("main.py")).unwrap();
    fs.unlink(&sample_dir, &name("data.json")).unwrap();
    fs.unlink(&sample_dir, &name("ignore.tmp")).unwrap();
    fs.unlink(&sample_dir, &name("cur.json")).unwrap();
    fs.remove_dir(&sample_dir, &name("empty")).unwrap();
    let plugins_dir = dir(&fs, &format!("{WORKSPACE}/plugins")).unwrap();
    fs.remove_dir(&plugins_dir, &name("sample")).unwrap();
    rollback(&fs, Some(1)).unwrap();
    assert_eq!(current(&fs), Some(1));
    assert_eq!(
        found(&fs, &home(".config/plugin")),
        stable(".config/plugin")
    );

    // 5. Manual retarget of public link is Drift (E0501), never silently overwritten.
    let cfg_dir = dir(&fs, &home(".config")).unwrap();
    fs.unlink(&cfg_dir, &name("plugin")).unwrap();
    fs.symlink(&cfg_dir, &name("plugin"), Path::new("/tmp/other"))
        .unwrap();
    write(
        &fs,
        &format!("{WORKSPACE}/plugins/sample/main.py"),
        b"v3\n",
        0o755,
    );
    let drifted = apply_toml(&fs, whole_toml).unwrap();
    assert!(
        matches!(drifted, Applied::Refused(ref list) if list.len() == 1 && list[0].destination == "~/.config/plugin"),
        "expected drift refusal on manual retarget, got {drifted:?}"
    );
    // Restore stable link before overlap tests.
    fs.unlink(&cfg_dir, &name("plugin")).unwrap();
    fs.symlink(
        &cfg_dir,
        &name("plugin"),
        Path::new(&format!("{STATE}/current/home/.config/plugin")),
    )
    .unwrap();

    // 6. Cross-generation overlap refused BOTH ways on apply AND rollback (E0518) before current switches:
    // (a) current = whole `~/.config/plugin` (gen 1) -> apply nested leaf `~/.CONFIG/Plugin/child`: E0518!
    write(&fs, &format!("{WORKSPACE}/leaf.txt"), b"leaf\n", 0o644);
    let nested_toml = "[files]\n\"~/.CONFIG/Plugin/child\" = { link = \"leaf.txt\" }\n";
    let err = apply_toml(&fs, nested_toml).unwrap_err();
    assert_eq!(err.code(), "E0518", "expected E0518 whole->nested: {err}");
    assert_eq!(current(&fs), Some(1));

    // (b) Transition through empty intermediate generation (gen 3), then apply nested leaf (gen 4).
    converged(apply_toml(&fs, "[files]\n").unwrap());
    assert_eq!(current(&fs), Some(3));
    converged(apply_toml(&fs, nested_toml).unwrap());
    assert_eq!(current(&fs), Some(4));

    // (c) current = nested leaf (gen 4) -> apply whole `~/.config/plugin`: E0518!
    let err = apply_toml(&fs, whole_toml).unwrap_err();
    assert_eq!(err.code(), "E0518", "expected E0518 nested->whole: {err}");
    assert_eq!(current(&fs), Some(4));

    // (d) current = nested leaf (gen 4) -> rollback directly to gen 1 (whole): E0518 before current changes!
    let err = rollback(&fs, Some(1)).unwrap_err();
    assert_eq!(
        err.code(),
        "E0518",
        "expected E0518 rollback nested->whole: {err}"
    );
    assert_eq!(current(&fs), Some(4));

    // (e) Roll back to gen 3 (intermediate), then gen 1 (whole), then rollback to gen 4 (nested): E0518!
    rollback(&fs, Some(3)).unwrap();
    rollback(&fs, Some(1)).unwrap();
    let err = rollback(&fs, Some(4)).unwrap_err();
    assert_eq!(
        err.code(),
        "E0518",
        "expected E0518 rollback whole->nested: {err}"
    );
    assert_eq!(current(&fs), Some(1));

    // 7. Missing store tree on rollback refuses with E0508 before current switches.
    let gen2_digest = gen2_target.rsplit('/').next().unwrap().to_owned();
    let store_dir = dir(&fs, &format!("{STATE}/store")).unwrap();
    let g2_dir = dir(&fs, &gen2_target).unwrap();
    fs.set_dir_mode(&g2_dir, Permissions::new(0o755)).unwrap();
    for entry in names(&fs, &gen2_target) {
        let p = format!("{gen2_target}/{entry}");
        if found(&fs, &p) == Found::Dir {
            fs.remove_dir(&g2_dir, &name(&entry)).unwrap();
        } else {
            fs.unlink(&g2_dir, &name(&entry)).unwrap();
        }
    }
    fs.remove_dir(&store_dir, &name(&gen2_digest)).unwrap();
    let err = rollback(&fs, Some(2)).unwrap_err();
    assert_eq!(
        err.code(),
        "E0508",
        "expected E0508 on missing whole tree: {err}"
    );
    assert_eq!(current(&fs), Some(1));
}

// claim: DEP-55
#[test]
fn tool_copy_equals_workspace_copy() {
    let fs = MemFs::new();

    // Populate identical tree in workspace (`ws-fonts/`) and in an `editable:` tool (`tool-fonts/`).
    for root in ["ws-fonts", "tool-fonts/extras/otf"] {
        write(
            &fs,
            &format!("{WORKSPACE}/{root}/Inter-Regular.otf"),
            b"regular-font-bytes",
            0o644,
        );
        write(
            &fs,
            &format!("{WORKSPACE}/{root}/sub/helper.sh"),
            b"#!/bin/sh\necho hi\n",
            0o755,
        );
        write(
            &fs,
            &format!("{WORKSPACE}/{root}/README.txt"),
            b"excluded\n",
            0o644,
        );
        let d = dir(&fs, &format!("{WORKSPACE}/{root}")).unwrap();
        fs.symlink(&d, &name("current.otf"), Path::new("Inter-Regular.otf"))
            .unwrap();
    }

    let ws_toml = r#"
[files]
"~/.fonts/inter" = { copy = "ws-fonts", exclude = ["*.txt"] }
"#;
    let tool_toml = r#"
[tools]
inter = { editable = "tool-fonts", bin = [] }

[files]
"~/.fonts/inter" = { tool = "inter", path = "extras/otf", as = "copy", exclude = ["*.txt"] }
"#;

    let plan_of = |toml: &str, lock_toml: &str| {
        let mut sources = gripsack_manifest::diag::Sources::new();
        let mf = sources.add("gripsack.toml", toml);
        let manifest = gripsack_manifest::read(mf, toml).expect("valid manifest");
        let lf = sources.add("gripsack.lock", lock_toml);
        let lock = gripsack_manifest::lock::read(lf, lock_toml).expect("valid lock");
        let listing = stage::listing(&fs, Path::new(WORKSPACE), &manifest).unwrap();
        let home_plan =
            gripsack_manifest::home::home_plan(&manifest, &lock, None, &listing).unwrap();
        stage::planned(
            &fs,
            &home_plan,
            Path::new(STATE),
            Path::new(HOME),
            Path::new(WORKSPACE),
        )
    };

    let ws_planned = plan_of(ws_toml, "version = 2\n").unwrap();
    let mut sources = gripsack_manifest::diag::Sources::new();
    let mf = sources.add("gripsack.toml", tool_toml);
    let m_tool = gripsack_manifest::read(mf, tool_toml).unwrap();
    let tool_name = gripsack_manifest::names::ToolName::new("inter").unwrap();
    let spec = support::env::spec_of(&m_tool, tool_name.as_str());
    let tool_lock = format!(
        "version = 2\n\n[[pin]]\nname = \"inter\"\nsource = \"editable:tool-fonts\"\nspec = \"{spec}\"\n\n[pin.linux-x86_64]\nbin = {{}}\n"
    );
    let tool_planned = plan_of(tool_toml, &tool_lock).unwrap();

    // Slots and published objects match object for object!
    assert_eq!(tool_planned.generation.slots, ws_planned.generation.slots);
    assert_eq!(tool_planned.publish, ws_planned.publish);
    assert_eq!(tool_planned.generation.slots.len(), 3);
    // Provenance map records relative paths inside the tool tree for `plan --json`.
    let reg = tool_planned
        .tool_copies
        .get("~/.fonts/inter/Inter-Regular.otf")
        .expect("origin");
    assert_eq!(reg.tool, "inter");
    assert_eq!(reg.source, "extras/otf/Inter-Regular.otf");
    assert_eq!(reg.kind, stage::ToolCopyKind::File);
    let helper = tool_planned
        .tool_copies
        .get("~/.fonts/inter/sub/helper.sh")
        .expect("helper origin");
    assert_eq!(helper.kind, stage::ToolCopyKind::Executable);
    let link = tool_planned
        .tool_copies
        .get("~/.fonts/inter/current.otf")
        .expect("link origin");
    assert_eq!(link.kind, stage::ToolCopyKind::Symlink);

    // Intra-tree case clash in a copied tool directory is refused with E0129.
    write(
        &fs,
        &format!("{WORKSPACE}/tool-fonts/extras/otf/inter-regular.otf"),
        b"clash",
        0o644,
    );
    let clash_err = plan_of(tool_toml, &tool_lock).unwrap_err();
    assert_eq!(clash_err.code(), "E0129", "expected E0129, got {clash_err}");
}

// claim: DEP-57
#[test]
fn tool_view() {
    let fs = MemFs::new();
    write(&fs, &format!("{WORKSPACE}/jdk/lib/rt.jar"), b"jar", 0o644);
    write(
        &fs,
        &format!("{WORKSPACE}/fmt/include/fmt.h"),
        b"fmt",
        0o644,
    );

    let toml = r#"
[tools]
jdk = { editable = "jdk", bin = [] }
fmt = { editable = "fmt", bin = [] }

[env]
JAVA_HOME = { tool = "jdk" }
JDK_JAR = { tool = "jdk", path = "lib/*.jar" }
PREFIXES = [{ tool = "fmt" }, { tool = "jdk", path = "lib" }]
"#;
    let mut sources = gripsack_manifest::diag::Sources::new();
    let mf = sources.add("gripsack.toml", toml);
    let manifest = gripsack_manifest::read(mf, toml).unwrap();
    let spec_of = |tool: &str| {
        let name = gripsack_manifest::names::ToolName::new(tool).unwrap();
        support::env::spec_of(&manifest, name.as_str())
    };
    let lock_toml = format!(
        "version = 2\n\n[[pin]]\nname = \"fmt\"\nsource = \"editable:fmt\"\nspec = \"{}\"\n\n[pin.linux-x86_64]\nbin = {{}}\n\n[[pin]]\nname = \"jdk\"\nsource = \"editable:jdk\"\nspec = \"{}\"\n\n[pin.linux-x86_64]\nbin = {{}}\n",
        spec_of("fmt"),
        spec_of("jdk")
    );
    let lf = sources.add("gripsack.lock", &lock_toml);
    let lock = gripsack_manifest::lock::read(lf, &lock_toml).unwrap();
    let listing = stage::listing(&fs, Path::new(WORKSPACE), &manifest).unwrap();
    let home_plan = gripsack_manifest::home::home_plan(&manifest, &lock, None, &listing).unwrap();
    let planned = stage::planned(
        &fs,
        &home_plan,
        Path::new(STATE),
        Path::new(HOME),
        Path::new(WORKSPACE),
    )
    .unwrap();
    use gripsack_engine::deploy;
    let st = state(&fs).unwrap();
    let h = host();
    let spawn = MemSpawn::new();
    let c = caps(&fs, &spawn, &st, &h);
    let locks = MemLocks::new();
    let held = deploy::lifecycle(&locks).unwrap();
    let (settled, _) = deploy::recover(&held, &locks, &c).unwrap();
    converged(deploy::apply(&settled, planned, &Consent::default(), &c).unwrap());

    // Generation 1 has `tools/jdk` and `tools/fmt` pointing to their tool trees.
    assert_eq!(
        found(&fs, &format!("{STATE}/generations/1/tools/jdk")),
        Found::Link(PathBuf::from(format!("{WORKSPACE}/jdk")))
    );
    assert_eq!(
        found(&fs, &format!("{STATE}/generations/1/tools/fmt")),
        Found::Link(PathBuf::from(format!("{WORKSPACE}/fmt")))
    );
    // Session files route through `$GRIPSACK_HOME/current/tools/NAME`.
    let Found::File(bytes, _) = found(&fs, &format!("{STATE}/generations/1/session/env.sh")) else {
        panic!("missing env.sh");
    };
    let env_sh = String::from_utf8(bytes).unwrap();
    assert!(
        env_sh.contains(&format!("export JAVA_HOME='{STATE}/current/tools/jdk'\n")),
        "{env_sh}"
    );
    assert!(
        env_sh.contains(&format!(
            "export JDK_JAR='{STATE}/current/tools/jdk/lib/rt.jar'\n"
        )),
        "{env_sh}"
    );
    assert!(
        env_sh.contains(&format!(
            "export PREFIXES='{STATE}/current/tools/fmt:{STATE}/current/tools/jdk/lib'\n"
        )),
        "{env_sh}"
    );
}

// claim: CLI-15
#[test]
fn reasons_explain_every_new_generation() {
    use gripsack_engine::deploy::generation::{FORMAT, Generation, Hook, Mode, Slot};
    use gripsack_engine::deploy::stage::{Reason, diff_reasons};
    use gripsack_engine::store::Sha256;
    use std::collections::BTreeSet;

    let sha = |b: &[u8]| Sha256::of(b);
    let base = Generation {
        format: FORMAT,
        env: None,
        mirrors: Vec::new(),
        tools: vec![("rg".into(), Some(sha(b"rg-v1")))],
        vars: vec![("EDITOR".into(), "vim".into(), false)],
        over: Vec::new(),
        hooks: vec![Hook {
            name: "setup".into(),
            digest: sha(b"hook-v1"),
            atoms: Vec::new(),
            after: Vec::new(),
            script: "private/a/setup.sh".into(),
            program: "/bin/sh".into(),
            argument: None,
            machine: true,
            over: Vec::new(),
            env: Vec::new(),
        }],
        bin: None,
        slots: vec![
            Slot {
                destination: "~/.bashrc".into(),
                mode: Mode::Link,
                object: sha(b"bashrc-v1"),
                exec: false,
                private: false,
                displaced: None,
                command: false,
                source: Some("store/bashrc/a".into()),
                external_target: None,
            },
            Slot {
                destination: "~/.local/bin/rg".into(),
                mode: Mode::Link,
                object: sha(b"rg-cmd-v1"),
                exec: true,
                private: false,
                displaced: None,
                command: true,
                source: Some(format!("/state/store/{}/bin/rg", sha(b"rg-v1"))),
                external_target: None,
            },
        ],
    };

    let empty = BTreeSet::new();
    // Equal manifests produce no reasons.
    assert!(diff_reasons(Some(&base), &base, &empty).is_empty());

    // Every kind of single-field or multi-field mutation produces at least one reason.
    let mut variants = vec![base.clone()];
    // 1. Link content change
    let mut v = base.clone();
    v.slots[0].object = sha(b"bashrc-v2");
    assert_eq!(
        diff_reasons(Some(&base), &v, &empty),
        vec![Reason::Content {
            destination: "~/.bashrc".into(),
            mode: Mode::Link,
        }]
    );
    variants.push(v);

    // 2. Command tool change -> Command reason (and tool not duplicated)
    let mut v = base.clone();
    v.tools = vec![("rg".into(), Some(sha(b"rg-v2")))];
    v.slots[1].object = sha(b"rg-cmd-v2");
    v.slots[1].source = Some(format!("/state/store/{}/bin/rg", sha(b"rg-v2")));
    assert_eq!(
        diff_reasons(Some(&base), &v, &empty),
        vec![Reason::Command {
            command: "rg".into(),
            tool: "rg".into(),
        }]
    );
    variants.push(v);

    // 3. Tool without command -> Tool reason
    let mut v = base.clone();
    v.tools.push(("python".into(), Some(sha(b"py-v1"))));
    assert_eq!(
        diff_reasons(Some(&base), &v, &empty),
        vec![Reason::Tool("python".into())]
    );
    variants.push(v);

    // 4. Hook change
    let mut v = base.clone();
    v.hooks[0].digest = sha(b"hook-v2");
    assert_eq!(
        diff_reasons(Some(&base), &v, &empty),
        vec![Reason::Hook("setup".into())]
    );
    variants.push(v);

    // 5. Env var change
    let mut v = base.clone();
    v.vars[0].1 = "hx".into();
    assert_eq!(
        diff_reasons(Some(&base), &v, &empty),
        vec![Reason::Env("EDITOR".into())]
    );
    variants.push(v);

    // 6. Environment switch
    let mut v = base.clone();
    v.env = Some("work".into());
    assert_eq!(
        diff_reasons(Some(&base), &v, &empty),
        vec![Reason::Environment {
            from: "default".into(),
            to: "work".into(),
        }]
    );
    variants.push(v);

    // 7. Mirrors change
    let mut v = base.clone();
    v.mirrors = vec![("https://a/".into(), "https://b/".into())];
    assert_eq!(diff_reasons(Some(&base), &v, &empty), vec![Reason::Mirrors]);
    variants.push(v);

    // 8. Bin dir change
    let mut v = base.clone();
    v.bin = Some("~/bin".into());
    assert_eq!(diff_reasons(Some(&base), &v, &empty), vec![Reason::Bin]);
    variants.push(v);

    // 9. Slot metadata-only change (falls back to Record)
    let mut v = base.clone();
    v.slots[0].private = true;
    assert_eq!(diff_reasons(Some(&base), &v, &empty), vec![Reason::Record]);
    variants.push(v);

    // Exhaustive pair check: reasons are empty iff `a == b`.
    for a in &variants {
        assert!(!diff_reasons(None, a, &empty).is_empty());
        for b in &variants {
            let r = diff_reasons(Some(a), b, &empty);
            assert_eq!(r.is_empty(), a == b, "a={a:?}\nb={b:?}\nreasons={r:?}");
        }
    }
}
