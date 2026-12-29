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
use gripsack_engine::lock::driver::LockCaps;
use gripsack_engine::port::{FsRead, MemLocks, MemNet, MemSpool, Name, NetSettings};
use gripsack_manifest::diag::{Code, Sources};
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
        mirrors: &world.mirrors,
        limits: FetchLimits::default(),
        time: Duration::from_secs(60),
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
        mirrors: &world.mirrors,
        limits: FetchLimits::default(),
        time: Duration::from_secs(60),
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
    assert_eq!(codes(&err), [Code::AmbiguousAsset]);
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 2. Network download failure (E0305) leaves both files byte-identical.
    let err = run_add(&world, &MemNet::new(), None, &[("github:o/missing", None)]).unwrap_err();
    assert_eq!(codes(&err), [Code::DownloadFailed]);
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 3. Removing a referenced tool (E0705) leaves both files byte-identical.
    let err = run_remove(&world, &MemNet::new(), &["helper"]).unwrap_err();
    assert_eq!(codes(&err), [Code::ToolStillReferenced]);
    assert_eq!(manifest_text(&world), before_toml);
    assert_eq!(world.lock().unwrap(), before_lock);

    // 4. Removing an unknown tool (E0704) leaves both files byte-identical.
    let err = run_remove(&world, &MemNet::new(), &["nope"]).unwrap_err();
    assert_eq!(codes(&err), [Code::UnknownToolToRemove]);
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
    assert_eq!(codes(&err), [Code::FilesSource]);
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
        };
        let _ = run_add(&cut_world, &net_extra, None, &[("github:o/extra", None)]);
        let surviving = cut_world.fs.kill();
        let after_cut = World {
            fs: std::sync::Arc::new(surviving),
            spawn: gripsack_engine::port::MemSpawn::new(),
            helper: gripsack_engine::port::MemSpawn::new(),
            mirrors: Vec::new(),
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
