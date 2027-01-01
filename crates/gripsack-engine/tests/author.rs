//! Spec: docs/spec/authoring.md
//!
//! Engine driver tests for `author::add` and `author::remove` over `MemFs` and
//! `MemNet`: all-or-nothing refusals, `#800` in-place re-pin with `{ tool, path }`
//! verification, and crash cuts (`EDIT-4`).

mod support;

use gripsack_engine::author;
use gripsack_engine::env;
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::lock::driver::{DownloadPolicy, LockCaps};
use gripsack_engine::port::{FsRead, MemLocks, MemNet, MemSpool, Name, NetSettings};
use gripsack_manifest::diag::{Code, CommandCode, DeclarationCode, FetchCode, LockCode, Sources};
use gripsack_manifest::edit::parse_spec;
use std::path::Path;
use std::time::Duration;
use support::world::{
    Listed, RELEASES, STATE, WORKSPACE, World, asset_url, codes, gz, host, releases,
};
use support::{Item, tarball};

const MUSL: &str = "tool-x86_64-unknown-linux-musl.tar.gz";

fn archive_with(files: &[(&'static str, &'static [u8], u32)]) -> Vec<u8> {
    let mut items = vec![Item::Dir("tool-1.0", 0o755)];
    for &(path, bytes, mode) in files {
        items.push(Item::File(path, bytes, mode));
    }
    gz(&tarball(&items))
}

fn manifest_text(world: &World) -> String {
    let ws = support::world::dir(&world.fs, WORKSPACE);
    String::from_utf8(
        world
            .fs
            .read(&ws, &Name::new("gripsack.toml").unwrap())
            .unwrap(),
    )
    .unwrap()
}

fn run_add(
    world: &World,
    net: &MemNet,
    env_name: Option<&gripsack_manifest::names::EnvName>,
    raw_specs: &[(&str, Option<&str>)],
) -> Result<author::AddOutcome, gripsack_manifest::diag::Report> {
    let specs: Vec<_> = raw_specs
        .iter()
        .map(|(raw, name)| parse_spec(raw, *name).unwrap())
        .collect();
    let fs = &*world.fs;
    let state = env::open_state(fs, Path::new(STATE)).unwrap();
    let h = host(Some((2, 39)));
    let caps = LockCaps {
        progress: Default::default(),
        fs,
        net,
        spawn: &world.spawn,
        helper: HelperProcess(&world.helper),
        spool: &MemSpool::new(),
        locks: &MemLocks::new(),
        host: &h,
        network: &NetSettings::default(),
        state: &state,
        environment: env_name,
        downloads: DownloadPolicy {
            mirrors: &world.mirrors,
            limits: FetchLimits::default(),
            time: Duration::from_secs(60),
        },
    };
    author::add(
        &world.workspace(),
        Path::new(WORKSPACE),
        env_name,
        &specs,
        &caps,
        &mut Sources::new(),
    )
}

fn run_remove(
    world: &World,
    net: &MemNet,
    names: &[&str],
) -> Result<author::RemoveOutcome, gripsack_manifest::diag::Report> {
    let fs = &*world.fs;
    let state = env::open_state(fs, Path::new(STATE)).unwrap();
    let h = host(Some((2, 39)));
    let caps = LockCaps {
        progress: Default::default(),
        fs,
        net,
        spawn: &world.spawn,
        helper: HelperProcess(&world.helper),
        spool: &MemSpool::new(),
        locks: &MemLocks::new(),
        host: &h,
        network: &NetSettings::default(),
        state: &state,
        environment: None,
        downloads: DownloadPolicy {
            mirrors: &world.mirrors,
            limits: FetchLimits::default(),
            time: Duration::from_secs(60),
        },
    };
    let names: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
    author::remove(
        &world.workspace(),
        Path::new(WORKSPACE),
        &names,
        &caps,
        &mut Sources::new(),
    )
}

// claim: EDIT-4
#[test]
fn refusal_writes_nothing() {
    let v1 = archive_with(&[
        ("tool-1.0/tool", b"#!/bin/sh\necho v1\n", 0o755),
        ("tool-1.0/libhelper.so.1", b"so1", 0o644),
    ]);
    let v2_broken = archive_with(&[
        ("tool-1.0/tool", b"#!/bin/sh\necho v2\n", 0o755),
        ("tool-1.0/libhelper.so.2", b"so2", 0o644),
    ]);
    let v2_ok = archive_with(&[
        ("tool-1.0/tool", b"#!/bin/sh\necho v2\n", 0o755),
        ("tool-1.0/libhelper.so.1", b"so1-v2", 0o644),
    ]);

    let initial_manifest = "\
# project manifest
[tools]
helper = \"github:o/r@1.0\"

[env]
HELPER_LIB = { tool = \"helper\", path = \"libhelper.so.1\" }
";
    let world = World::new(initial_manifest);
    let net_v1 = MemNet::new()
        .serve(
            RELEASES,
            releases(&[Listed {
                tag: "v1.0.0",
                prerelease: false,
                assets: &[(MUSL, 1, Some(&v1))],
            }]),
        )
        .serve(&asset_url("v1.0.0", MUSL), v1.as_slice());
    world.lock_with(&net_v1).unwrap();
    let before_toml = manifest_text(&world);
    let before_lock = world.lock().unwrap();

    // 1. Ambiguous asset (E0211) on a new tool leaves both files byte-identical.
    let ambig_releases = releases(&[Listed {
        tag: "v1.0.0",
        prerelease: false,
        assets: &[
            ("dup-a-x86_64-unknown-linux-musl.tar.gz", 1, Some(&v1)),
            ("dup-b-x86_64-unknown-linux-musl.tar.gz", 2, Some(&v1)),
        ],
    }]);
    let net_ambig = MemNet::new().serve(
        "https://api.github.com/repos/o/ambig/releases?per_page=100&page=1",
        ambig_releases,
    );
    let err = run_add(&world, &net_ambig, None, &[("github:o/ambig", None)]).unwrap_err();
    assert_eq!(codes(&err), [Code::Lock(LockCode::AmbiguousAsset)]);
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 2. Network download failure (E0305) leaves both files byte-identical.
    let err = run_add(&world, &MemNet::new(), None, &[("github:o/missing", None)]).unwrap_err();
    assert_eq!(codes(&err), [Code::Fetch(FetchCode::DownloadFailed)]);
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 3. Removing a referenced tool (E0705) leaves both files byte-identical.
    let err = run_remove(&world, &MemNet::new(), &["helper"]).unwrap_err();
    assert_eq!(
        codes(&err),
        [Code::Command(CommandCode::ToolStillReferenced)]
    );
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 4. Removing an unknown tool (E0704) leaves both files byte-identical.
    let err = run_remove(&world, &MemNet::new(), &["nope"]).unwrap_err();
    assert_eq!(
        codes(&err),
        [Code::Command(CommandCode::UnknownToolToRemove)]
    );
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 5. `#800` in-place re-pin whose new archive breaks `{ tool = "helper", path = "libhelper.so.1" }`
    //    refuses with `E0126` and leaves BOTH `gripsack.toml` and `gripsack.lock` byte-identical!
    let net_v2_broken = MemNet::new()
        .serve(
            RELEASES,
            releases(&[
                Listed {
                    tag: "v2.0.0",
                    prerelease: false,
                    assets: &[(MUSL, 2, Some(&v2_broken))],
                },
                Listed {
                    tag: "v1.0.0",
                    prerelease: false,
                    assets: &[(MUSL, 1, Some(&v1))],
                },
            ]),
        )
        .serve(&asset_url("v2.0.0", MUSL), v2_broken.as_slice());
    let err = run_add(
        &world,
        &net_v2_broken,
        None,
        &[("github:o/r@2.0", Some("helper"))],
    )
    .unwrap_err();
    assert_eq!(
        codes(&err),
        [Code::Declaration(DeclarationCode::FilesSource)]
    );
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 6. `#800` in-place re-pin whose new archive still satisfies `{ tool, path }` succeeds!
    let net_v2_ok = MemNet::new()
        .serve(
            RELEASES,
            releases(&[
                Listed {
                    tag: "v2.0.0",
                    prerelease: false,
                    assets: &[(MUSL, 2, Some(&v2_ok))],
                },
                Listed {
                    tag: "v1.0.0",
                    prerelease: false,
                    assets: &[(MUSL, 1, Some(&v1))],
                },
            ]),
        )
        .serve(&asset_url("v2.0.0", MUSL), v2_ok.as_slice());
    let repinned = run_add(
        &world,
        &net_v2_ok,
        None,
        &[("github:o/r@2.0", Some("helper"))],
    )
    .unwrap();
    assert_eq!(repinned.repinned.len(), 1);
    assert_eq!(repinned.resolved[0].moved_from.as_deref(), Some("v1.0.0"));
    assert_eq!(repinned.resolved[0].version, "v2.0.0");
    assert!(manifest_text(&world).contains("helper = \"github:o/r@2.0\""));
    assert!(world.lock().unwrap().contains("version = \"v2.0.0\""));

    // 7. Kill cuts across every write effect of `author::add`: neither file is
    //    ever half-written; before the manifest rename both are byte-identical,
    //    and after it `gripsack.toml` is complete and `grip lock` settles it.
    let base_manifest = manifest_text(&world);
    let base_lock = world.lock().unwrap();
    let probe_snap = world.fs.snapshot();
    let probe_world = World {
        fs: std::sync::Arc::new(probe_snap),
        spawn: gripsack_engine::port::MemSpawn::new(),
        helper: gripsack_engine::port::MemSpawn::new(),
        mirrors: Vec::new(),
        environment: None,
    };
    let v_extra = archive_with(&[("tool-1.0/extra", b"#!/bin/sh\necho extra\n", 0o755)]);
    let net_extra = MemNet::new()
        .serve(
            "https://api.github.com/repos/o/extra/releases?per_page=100&page=1",
            releases(&[Listed {
                tag: "v1.0.0",
                prerelease: false,
                assets: &[(MUSL, 3, Some(&v_extra))],
            }]),
        )
        .serve(
            &format!("https://github.com/o/extra/releases/download/v1.0.0/{MUSL}"),
            v_extra.as_slice(),
        );
    let before_effects = probe_world.fs.effects();
    run_add(&probe_world, &net_extra, None, &[("github:o/extra", None)]).unwrap();
    let total_effects = probe_world.fs.effects();
    let after_manifest = manifest_text(&probe_world);
    let after_lock = probe_world.lock().unwrap();
    for cut in before_effects..total_effects {
        let snap = world.fs.snapshot();
        snap.crash_at(cut);
        let cut_world = World {
            fs: std::sync::Arc::new(snap),
            spawn: gripsack_engine::port::MemSpawn::new(),
            helper: gripsack_engine::port::MemSpawn::new(),
            mirrors: Vec::new(),
            environment: None,
        };
        let _ = run_add(&cut_world, &net_extra, None, &[("github:o/extra", None)]);
        let surviving = cut_world.fs.kill();
        let after_cut = World {
            fs: std::sync::Arc::new(surviving),
            spawn: gripsack_engine::port::MemSpawn::new(),
            helper: gripsack_engine::port::MemSpawn::new(),
            mirrors: Vec::new(),
            environment: None,
        };
        let m = manifest_text(&after_cut);
        let l = after_cut.lock().unwrap();
        assert!(
            m == base_manifest || m == after_manifest,
            "cut {cut}: manifest was neither old nor new: {m}"
        );
        assert!(
            l == base_lock || l == after_lock,
            "cut {cut}: lock was neither old nor new"
        );
        if m == base_manifest {
            assert_eq!(l, base_lock, "cut {cut}: lock changed before manifest");
        }
        // Recovery: `grip lock` always settles after any kill cut.
        after_cut.lock_with(&net_extra).unwrap();
        assert!(after_cut.check().unwrap(), "cut {cut}: lock did not settle");
    }
}

#[test]
fn add_then_remove_round_trips_both_files_byte_for_byte() {
    let body_a = archive_with(&[("tool-1.0/alpha", b"#!/bin/sh\necho a\n", 0o755)]);
    let body_b = archive_with(&[("tool-1.0/beta", b"#!/bin/sh\necho b\n", 0o755)]);
    let net = MemNet::new()
        .serve(
            "https://api.github.com/repos/o/alpha/releases?per_page=100&page=1",
            releases(&[Listed {
                tag: "v1.0.0",
                prerelease: false,
                assets: &[(MUSL, 1, Some(&body_a))],
            }]),
        )
        .serve(
            &format!("https://github.com/o/alpha/releases/download/v1.0.0/{MUSL}"),
            body_a.as_slice(),
        )
        .serve(
            "https://api.github.com/repos/o/beta/releases?per_page=100&page=1",
            releases(&[Listed {
                tag: "v1.0.0",
                prerelease: false,
                assets: &[(MUSL, 2, Some(&body_b))],
            }]),
        )
        .serve(
            &format!("https://github.com/o/beta/releases/download/v1.0.0/{MUSL}"),
            body_b.as_slice(),
        );

    let initial = "# keep\n[tools]\nalpha = \"github:o/alpha\"\n";
    let world = World::new(initial);
    world.lock_with(&net).unwrap();
    let lock_before = world.lock().unwrap();

    let added = run_add(&world, &net, None, &[("github:o/beta", None)]).unwrap();
    assert_eq!(added.resolved.len(), 1);
    assert!(manifest_text(&world).contains("beta = \"github:o/beta\""));
    assert!(world.lock().unwrap().contains("name = \"beta\""));

    let removed = run_remove(&world, &net, &["beta"]).unwrap();
    assert_eq!(removed.removed.len(), 1);
    assert_eq!(manifest_text(&world), initial);
    assert_eq!(world.lock().unwrap(), lock_before);
}

// claim: ADOPT-4
#[test]
fn adopt_table_and_kill_cuts() {
    use gripsack_engine::author::adopt::{self, AdoptRequest};
    use gripsack_engine::port::{Fs, MemLocks};
    use gripsack_engine::workspace::{Kind, Workspace};

    let world = World::new("[tools]\n");
    let home_ws = Workspace {
        dir: support::world::dir(&world.fs, WORKSPACE),
        path: std::path::PathBuf::from(WORKSPACE),
        kind: Kind::Home,
    };
    let h = host(Some((2, 39)));
    // Populate $HOME with regular files, a private file, a symlink, and a directory.
    support::world::file(
        &world.fs,
        "/home/u/.config/app/a.toml",
        b"alpha = 1\n",
        0o644,
    );
    support::world::file(
        &world.fs,
        "/home/u/.config/app/run.sh",
        b"#!/bin/sh\n",
        0o755,
    );
    support::world::file(&world.fs, "/home/u/.secret", b"top-secret\n", 0o600);
    let u_dir = support::world::dir(&world.fs, "/home/u");
    world
        .fs
        .symlink(&u_dir, &Name::new(".ext").unwrap(), Path::new("/opt/tool"))
        .unwrap();

    // 1. Outside ~ is refused with E0707.
    let err = adopt::adopt(
        &*world.fs,
        &home_ws,
        &h,
        None,
        None::<&MemLocks>,
        &AdoptRequest {
            start: Path::new("/home/u"),
            raw_path: Path::new("/etc/hosts"),
            env: None,
            mode: None,
        },
        &mut Sources::new(),
    )
    .unwrap_err();
    assert_eq!(codes(&err), [Code::Command(CommandCode::AdoptRefused)]);

    // 2. Private file without --copy is refused with E0707, with --copy help.
    let err = adopt::adopt(
        &*world.fs,
        &home_ws,
        &h,
        None,
        None::<&MemLocks>,
        &AdoptRequest {
            start: Path::new("/home/u"),
            raw_path: Path::new("~/.secret"),
            env: None,
            mode: None,
        },
        &mut Sources::new(),
    )
    .unwrap_err();
    assert_eq!(codes(&err), [Code::Command(CommandCode::AdoptRefused)]);
    assert!(
        err.diagnostics()[0]
            .help
            .as_deref()
            .unwrap()
            .contains("--copy")
    );

    // 3. Symlink with absolute target is refused with E0707 suggesting `{ symlink = "/opt/tool" }`.
    let err = adopt::adopt(
        &*world.fs,
        &home_ws,
        &h,
        None,
        None::<&MemLocks>,
        &AdoptRequest {
            start: Path::new("/home/u"),
            raw_path: Path::new("~/.ext"),
            env: None,
            mode: None,
        },
        &mut Sources::new(),
    )
    .unwrap_err();
    assert_eq!(codes(&err), [Code::Command(CommandCode::AdoptRefused)]);
    assert!(
        err.diagnostics()[0]
            .help
            .as_deref()
            .unwrap()
            .contains(r#"symlink = "/opt/tool""#)
    );

    // 4. Adopting a directory copies files and preserves executable bit; kill cuts leave
    //    every workspace file whole or absent and never modify $HOME.
    let probe_snap = world.fs.snapshot();
    let probe_ws = Workspace {
        dir: support::world::dir(&probe_snap, WORKSPACE),
        path: std::path::PathBuf::from(WORKSPACE),
        kind: Kind::Home,
    };
    let before_effects = probe_snap.effects();
    let outcome = adopt::adopt(
        &probe_snap,
        &probe_ws,
        &h,
        None,
        None::<&MemLocks>,
        &AdoptRequest {
            start: Path::new("/home/u"),
            raw_path: Path::new("~/.config/app"),
            env: None,
            mode: None,
        },
        &mut Sources::new(),
    )
    .unwrap();
    assert_eq!((outcome.copied, outcome.will_link), (2, 2));
    let total_effects = probe_snap.effects();

    for cut in before_effects..total_effects {
        let snap = world.fs.snapshot();
        snap.crash_at(cut);
        let ws_cut = Workspace {
            dir: support::world::dir(&snap, WORKSPACE),
            path: std::path::PathBuf::from(WORKSPACE),
            kind: Kind::Home,
        };
        let _ = adopt::adopt(
            &snap,
            &ws_cut,
            &h,
            None,
            None::<&MemLocks>,
            &AdoptRequest {
                start: Path::new("/home/u"),
                raw_path: Path::new("~/.config/app"),
                env: None,
                mode: None,
            },
            &mut Sources::new(),
        );
        let survived = snap.kill();
        // $HOME files are untouched.
        let app_dir = support::world::dir(&survived, "/home/u/.config/app");
        assert_eq!(
            survived
                .read(&app_dir, &Name::new("a.toml").unwrap())
                .unwrap(),
            b"alpha = 1\n"
        );
        // Each workspace file is either absent or whole.
        if let Ok(ws_app) = survived
            .root()
            .and_then(|r| survived.open_dir(&r, &Name::new("ws").unwrap()))
            .and_then(|d| survived.open_dir(&d, &Name::new("home").unwrap()))
            .and_then(|d| survived.open_dir(&d, &Name::new(".config").unwrap()))
            .and_then(|d| survived.open_dir(&d, &Name::new("app").unwrap()))
        {
            if let Ok(bytes) = survived.read(&ws_app, &Name::new("a.toml").unwrap()) {
                assert_eq!(bytes, b"alpha = 1\n", "cut {cut}: partial a.toml");
            }
            if let Ok(bytes) = survived.read(&ws_app, &Name::new("run.sh").unwrap()) {
                assert_eq!(bytes, b"#!/bin/sh\n", "cut {cut}: partial run.sh");
            }
        }
    }

    // 5. Private file with `--copy` copies into `home/.secret` and writes `"~/.secret" = "copy"`.
    let copy_out = adopt::adopt(
        &*world.fs,
        &home_ws,
        &h,
        None,
        None::<&MemLocks>,
        &AdoptRequest {
            start: Path::new("/home/u"),
            raw_path: Path::new("~/.secret"),
            env: None,
            mode: Some(adopt::AdoptMode::Copy),
        },
        &mut Sources::new(),
    )
    .unwrap();
    assert_eq!(
        (copy_out.copied, copy_out.will_copy, copy_out.wrote_manifest),
        (1, 1, true)
    );
    assert!(manifest_text(&world).contains("\"~/.secret\" = \"copy\""));

    // 6. Conflicting workspace file for an unapplied path refuses with E0708 and overwrites nothing.
    support::world::file(
        &world.fs,
        &format!("{WORKSPACE}/home/.bashrc"),
        b"# mine\n",
        0o644,
    );
    support::world::file(&world.fs, "/home/u/.bashrc", b"# different\n", 0o644);
    let err = adopt::adopt(
        &*world.fs,
        &home_ws,
        &h,
        None,
        None::<&MemLocks>,
        &AdoptRequest {
            start: Path::new("/home/u"),
            raw_path: Path::new("~/.bashrc"),
            env: None,
            mode: None,
        },
        &mut Sources::new(),
    )
    .unwrap_err();
    assert_eq!(codes(&err), [Code::Command(CommandCode::AdoptConflict)]);
    let ws_home = support::world::dir(&world.fs, &format!("{WORKSPACE}/home"));
    assert_eq!(
        world
            .fs
            .read(&ws_home, &Name::new(".bashrc").unwrap())
            .unwrap(),
        b"# mine\n"
    );
}

/// Killed anywhere, `adopt` in a mode that needs an entry ends as if it had
/// not been, once it is run again.
// claim: ADOPT-4
#[test]
fn an_adopt_cut_short_is_finished_by_the_next() {
    use gripsack_engine::author::adopt::{self, AdoptMode, AdoptRequest};
    use gripsack_engine::port::{MemFs, MemLocks};
    use gripsack_engine::workspace::{Kind, Workspace};

    let run = |fs: &MemFs, path: &str, mode: &AdoptMode| {
        let ws = Workspace {
            dir: support::world::dir(fs, WORKSPACE),
            path: std::path::PathBuf::from(WORKSPACE),
            kind: Kind::Home,
        };
        adopt::adopt(
            fs,
            &ws,
            &host(Some((2, 39))),
            None,
            None::<&MemLocks>,
            &AdoptRequest {
                start: Path::new("/home/u"),
                raw_path: Path::new(path),
                env: None,
                mode: Some(mode.clone()),
            },
            &mut Sources::new(),
        )
    };
    let read = |fs: &MemFs, path: &str| {
        let (parent, leaf) = path.rsplit_once('/').unwrap();
        let dir = support::world::dir(fs, parent);
        String::from_utf8(fs.read(&dir, &Name::new(leaf).unwrap()).unwrap()).unwrap()
    };

    let world = World::new("[tools]\n");
    support::world::file(&world.fs, "/home/u/.s.toml", b"a = 1\nb = 2\n", 0o644);
    let keys = vec![vec!["b".to_owned()]];
    for (mode, source, content) in [
        (AdoptMode::Copy, "home/.s.toml", "a = 1\nb = 2\n"),
        (AdoptMode::Seed, "home/.s.toml", "a = 1\nb = 2\n"),
        (AdoptMode::Patch(keys), "files/.s.toml", "b = 2\n"),
    ] {
        let whole = world.fs.snapshot();
        let before = whole.effects();
        run(&whole, "~/.s.toml", &mode).unwrap();
        let after = whole.effects();
        let manifest = read(&whole, &format!("{WORKSPACE}/gripsack.toml"));
        assert!(manifest.contains("~/.s.toml"), "{manifest}");
        assert!(after > before);
        for cut in before..after {
            let fs = world.fs.snapshot();
            fs.crash_at(cut);
            run(&fs, "~/.s.toml", &mode).unwrap_err();
            let fs = fs.kill();
            run(&fs, "~/.s.toml", &mode).unwrap_or_else(|why| panic!("{mode:?} {cut}: {why:?}"));
            assert_eq!(
                read(&fs, &format!("{WORKSPACE}/gripsack.toml")),
                manifest,
                "{mode:?} at {cut}"
            );
            assert_eq!(read(&fs, &format!("{WORKSPACE}/{source}")), content);
            assert_eq!(read(&fs, "/home/u/.s.toml"), "a = 1\nb = 2\n");
        }
    }
}
