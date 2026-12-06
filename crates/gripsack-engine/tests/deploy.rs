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

/// A `chmod` that changes the private bit of a managed copy is an edit: when
/// the source changed too, the apply is refused and nothing moves; with
/// `--take-over` the new content lands with the user's bits, and what the
/// user had is kept. A `chmod 664` on a `0644` copy is no edit at all.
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
    // The user's `0600` file is kept, and returns with its bits.
    assert!(kept(&fs, b"v1\n"));
    converged(apply(&fs, &Plan::new()).unwrap());
    assert_eq!(
        found(&fs, &home(".netrc")),
        Found::File(b"v1\n".to_vec(), 0o600)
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
        },
    );
    let plan = Plan::new().copy("/mnt/c/app.ini", b"a=1\n", false);
    converged(apply(&fs, &plan).unwrap());
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"a=1\n".to_vec(), 0o777)
    );
    // `plan` writes nothing, so it cannot probe: it finds a file that reads
    // `0777`, says so, and shows what `apply` does where no bits are kept,
    // as a difference `plan --check` cannot rule out.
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
    // Other bytes are still drift.
    write(&fs, "/mnt/c/app.ini", b"edited\n", 0o644);
    let report = converged(apply(&fs, &next).unwrap());
    assert_eq!(report.left, [Left::Drift("/mnt/c/app.ini".to_owned())]);
    assert_eq!(
        found(&fs, "/mnt/c/app.ini"),
        Found::File(b"edited\n".to_vec(), 0o777)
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
        matches!(found(&fs, &format!("{STATE}/format")), Found::File(bytes, 0o600) if bytes == b"1\n")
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
    // A format this grip does not read.
    let fs = world();
    write(&fs, &format!("{STATE}/format"), b"2\n", 0o600);
    let before = contents(&fs, STATE);
    let error = open_state(&fs, Path::new(STATE)).unwrap_err();
    assert!(error.to_string().contains("`2`"), "{error}");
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
