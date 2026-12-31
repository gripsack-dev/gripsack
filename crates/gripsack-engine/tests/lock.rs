//! Spec: docs/spec/lock.md
//!
//! The lock driver against the fakes: a GitHub that is a `MemNet` with
//! recorded release lists and assets, a workspace and a state directory on
//! a `MemFs`. What the plan says for every input is a theorem; these are
//! the driver's own promises: what it asks, what it writes, what it leaves.

mod support;

use gripsack_engine::fetch::download::Fetch;
use gripsack_engine::fetch::github::{ListError, Repository};
use gripsack_engine::lock::driver::{Mode, Request};
use gripsack_engine::port::{
    Credentials, MemFs, MemNet, MemSpawn, Net, NetError, NetLimits, Status,
};
use gripsack_engine::store::Sha256;
use gripsack_kernel::mirror::Rule;
use gripsack_manifest::diag::{Code, FetchCode, FileId, LockCode};
use gripsack_manifest::lock::{self, Fact, Lock, Trust};
use gripsack_manifest::names::{Owner, Repo};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use support::world::{
    Listed, RELEASES, World, asset_url, codes, elf, file, gnu, gz, host, releases,
};
use support::{Item, tarball};

const MUSL: &str = "tool-x86_64-unknown-linux-musl.tar.gz";
const GNU: &str = "tool-x86_64-unknown-linux-gnu.tar.gz";

/// A release archive as most projects ship one: everything under one
/// top-level directory, the program in it.
fn archive(program: &'static [u8]) -> Vec<u8> {
    gz(&tarball(&[
        Item::Dir("tool-1.2.0", 0o755),
        Item::File("tool-1.2.0/tool", program, 0o755),
        Item::File("tool-1.2.0/README.md", b"read me\n", 0o644),
    ]))
}

fn script() -> Vec<u8> {
    archive(b"#!/bin/sh\necho tool\n")
}

/// github.com with one release `tag` of `o/r` that has the musl asset.
fn github(tag: &str, body: &[u8]) -> MemNet {
    MemNet::new()
        .serve(
            RELEASES,
            releases(&[Listed {
                tag,
                prerelease: false,
                assets: &[(MUSL, 1, Some(body))],
            }]),
        )
        .serve(&asset_url(tag, MUSL), body)
}

fn read(text: &str) -> Lock {
    lock::read(FileId(0), text).unwrap()
}

const ONE: &str = "[tools]\ntool = \"github:o/r\"\n";

#[test]
fn a_github_tool_is_locked_and_the_lock_round_trips() {
    let world = World::new(ONE);
    let body = script();
    let net = github("v1.2.0", &body);
    let outcome = world.lock_with(&net).unwrap();
    assert!(outcome.changed && outcome.written);
    let line = &outcome.resolved[0];
    assert_eq!(
        (
            line.name.as_str(),
            line.version.as_str(),
            line.detail.as_str()
        ),
        ("tool", "v1.2.0", MUSL)
    );
    assert_eq!(line.moved_from, None);
    assert_eq!(line.commands[0].as_str(), "tool");

    let text = world.lock().unwrap();
    let lock = read(&text);
    assert_eq!(lock::write(&lock), text);
    let tool = &lock.tools[0];
    assert_eq!(tool.version, "v1.2.0");
    assert_eq!(
        tool.inferred,
        [Fact::Asset, Fact::Strip, Fact::Bin, Fact::Abi]
    );
    let platform = &tool.platform;
    assert_eq!(
        platform.url.as_ref().unwrap().as_str(),
        asset_url("v1.2.0", MUSL)
    );
    assert_eq!(
        platform.sha256.unwrap().as_bytes(),
        Sha256::of(&body).as_bytes()
    );
    assert_eq!(platform.strip, Some(1));
    assert_eq!(platform.asset_id, None);
    let bin: Vec<(&str, &str)> = platform
        .bin
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect();
    assert_eq!(bin, [("tool", "tool")]);
    assert_eq!(platform.glibc, None);

    // The tree is in the store, stripped and sealed, under the digest the
    // lock names.
    let tree = Sha256::from_bytes(*platform.tree.unwrap().as_bytes());
    assert_eq!(world.stored(&format!("{tree}/tool")), Some(0o555));
    assert_eq!(world.stored(&format!("{tree}/README.md")), Some(0o444));
    assert_eq!(support::objects(&world.fs), [tree.to_string()]);
    assert!(support::staged(&world.fs).is_empty());
    assert_eq!(support::finished(&world.fs), Ok(()));

    // A settled lock: nothing is asked and nothing is written.
    let quiet = MemNet::new();
    let again = world.lock_with(&quiet).unwrap();
    assert!(!again.changed && !again.written && again.resolved.is_empty());
    assert!(quiet.requests().is_empty());
    assert_eq!(world.lock().unwrap(), text);
}

#[test]
fn check_exits_with_a_difference_until_the_lock_answers_the_file() {
    let world = World::new(ONE);
    let quiet = MemNet::new();
    let machine = host(Some((2, 39)));
    let check = |net: &MemNet| {
        world
            .ensure(net, &machine, &Request::Complete, Mode::Check)
            .unwrap()
    };
    // `lock --check` stops after the plan: it has no port to ask a server
    // with, and the filesystem sees no effect.
    let effects = world.fs.effects();
    assert_eq!(world.check().ok(), Some(false));
    assert_eq!(world.fs.effects(), effects);
    let stale = check(&quiet);
    assert!(stale.changed && !stale.written);
    assert_eq!(world.lock(), None);
    assert!(quiet.requests().is_empty());

    world.lock_with(&github("v1.2.0", &script())).unwrap();
    assert!(!check(&quiet).changed);
    assert_eq!(world.check().ok(), Some(true));

    // The declaration changes: stale again.
    world.manifest("[tools]\ntool = \"github:o/r@1\"\n");
    assert!(check(&quiet).changed);
    assert!(quiet.requests().is_empty());
}

#[test]
fn locked_refuses_a_lock_that_does_not_answer_the_file() {
    let world = World::new(ONE);
    let quiet = MemNet::new();
    let machine = host(Some((2, 39)));
    let locked = |request: &Request| world.ensure(&quiet, &machine, request, Mode::Locked);
    let report = locked(&Request::Complete).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::LockNotSettled)]);
    assert!(report.diagnostics()[0].message.contains("`tool`"));
    world.lock_with(&github("v1.2.0", &script())).unwrap();
    locked(&Request::Complete).unwrap();
    // An update moves a pin, which `--locked` forbids.
    let report = locked(&Request::UpdateAll).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::LockNotSettled)]);
    assert!(quiet.requests().is_empty());
}

const TWO: &str = "[tools]\nalpha = \"github:o/r\"\nbeta = \"github:o/r\"\n";

/// The text of the block of `name` in a lock.
fn block<'a>(text: &'a str, name: &str) -> &'a str {
    let start = text.find(&format!("[[pin]]\nname = \"{name}\"")).unwrap();
    let rest = &text[start..];
    let end = rest[1..].find("[[pin]]").map_or(rest.len(), |at| at + 1);
    rest[..end].trim_end()
}

// claim: LOCK-7
#[test]
fn kept_blocks_are_untouched() {
    let world = World::new(ONE);
    world.lock_with(&github("v1.2.0", &script())).unwrap();
    // A newer grip wrote into the block: a key and a comment this version
    // does not know, and its own spacing.
    let text = world.lock().unwrap().replace(
        "version = \"v1.2.0\"\n",
        "version   =   \"v1.2.0\"\n# kept as written\nsigned_by = \"release-bot\"\n",
    );
    world.write_lock(&text);
    let kept = block(&text, "tool").to_owned();

    // Another tool joins the file: only it is resolved.
    world.manifest("[tools]\ntool = \"github:o/r\"\nzeta = \"github:o/r\"\n");
    let net = github("v1.3.0", &script());
    let outcome = world.lock_with(&net).unwrap();
    assert_eq!(outcome.resolved.len(), 1);
    assert_eq!(outcome.resolved[0].name.as_str(), "zeta");
    let after = world.lock().unwrap();
    assert_eq!(block(&after, "tool"), kept);
    assert!(block(&after, "zeta").contains("version = \"v1.3.0\""));

    // An update of the other tool leaves it too, and so does an update of
    // this one that resolves to what the lock has.
    let machine = host(Some((2, 39)));
    let update = |net: &MemNet, name: &str| {
        world
            .ensure(
                net,
                &machine,
                &Request::Update(vec![name.to_owned()]),
                Mode::Write,
            )
            .unwrap()
    };
    update(&github("v1.4.0", &script()), "zeta");
    let after = world.lock().unwrap();
    assert_eq!(block(&after, "tool"), kept);
    assert!(block(&after, "zeta").contains("version = \"v1.4.0\""));
    let same = update(&github("v1.2.0", &script()), "tool");
    assert!(!same.changed);
    assert_eq!(block(&world.lock().unwrap(), "tool"), kept);

    // A tool that leaves the file leaves the lock, and the other stays.
    world.manifest(ONE);
    let outcome = world.lock_with(&MemNet::new()).unwrap();
    assert_eq!(outcome.dropped[0].as_str(), "zeta");
    let after = world.lock().unwrap();
    assert_eq!(block(&after, "tool"), kept);
    assert!(!after.contains("zeta"));
}

#[test]
fn update_moves_only_the_tool_it_names() {
    let world = World::new(TWO);
    world.lock_with(&github("v1.2.0", &script())).unwrap();
    let before = world.lock().unwrap();
    let machine = host(Some((2, 39)));
    let newer = github("v1.3.0", &script());
    let update = |request: &Request, mode: Mode| world.ensure(&newer, &machine, request, mode);

    // `update --check` says what would move and writes nothing.
    let alpha = Request::Update(vec![String::from("alpha")]);
    let would = update(&alpha, Mode::Check).unwrap();
    assert!(would.changed && !would.written);
    assert_eq!(world.lock().unwrap(), before);

    let moved = update(&alpha, Mode::Write).unwrap();
    assert_eq!(moved.resolved.len(), 1);
    let line = &moved.resolved[0];
    assert_eq!(
        (
            line.name.as_str(),
            line.moved_from.as_deref(),
            line.version.as_str()
        ),
        ("alpha", Some("v1.2.0"), "v1.3.0")
    );
    let after = world.lock().unwrap();
    assert!(block(&after, "alpha").contains("version = \"v1.3.0\""));
    assert_eq!(block(&after, "beta"), block(&before, "beta"));

    // Every tool moves with no name.
    update(&Request::UpdateAll, Mode::Write).unwrap();
    assert!(block(&world.lock().unwrap(), "beta").contains("version = \"v1.3.0\""));
    assert!(!update(&Request::UpdateAll, Mode::Check).unwrap().changed);

    // A name the file does not declare.
    let report = update(&Request::Update(vec![String::from("gamma")]), Mode::Write).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::UndeclaredUpdate)]);
    assert!(
        report.diagnostics()[0]
            .help
            .as_deref()
            .unwrap()
            .contains("`alpha`, `beta`")
    );
}

#[test]
fn the_greatest_version_that_starts_with_the_requirement_is_locked() {
    let body = script();
    let listed = |tag: &'static str, prerelease| Listed {
        tag,
        prerelease,
        assets: &[(MUSL, 1, None)],
    };
    let list = releases(&[
        listed("v2.0.0-rc1", true),
        listed("v1.4.9", false),
        listed("nightly", true),
        listed("v1.10.0", false),
        listed("v0.9.0", false),
    ]);
    let net = || {
        ["v2.0.0-rc1", "v1.4.9", "nightly", "v1.10.0", "v0.9.0"]
            .iter()
            .fold(MemNet::new().serve(RELEASES, list.clone()), |net, tag| {
                net.serve(&asset_url(tag, MUSL), body.clone())
            })
    };
    for (version, tag) in [
        ("", "v1.10.0"),
        ("@1", "v1.10.0"),
        ("@1.4", "v1.4.9"),
        ("@0", "v0.9.0"),
        ("@nightly", "nightly"),
        ("@v2.0.0-rc1", "v2.0.0-rc1"),
    ] {
        let world = World::new(&format!("[tools]\ntool = \"github:o/r{version}\"\n"));
        world.lock_with(&net()).unwrap();
        assert_eq!(
            read(&world.lock().unwrap()).tools[0].version,
            tag,
            "{version}"
        );
    }
    for version in ["@3", "@1.5", "@weekly"] {
        let world = World::new(&format!("[tools]\ntool = \"github:o/r{version}\"\n"));
        let report = world.lock_with(&net()).unwrap_err();
        assert_eq!(
            codes(&report),
            [Code::Lock(LockCode::NoRelease)],
            "{version}"
        );
        assert_eq!(world.lock(), None);
    }
}

#[test]
fn the_asset_rule_picks_refuses_and_is_overridden() {
    let body = script();
    let serve = |assets: &[(&str, u64, Option<&[u8]>)]| {
        assets.iter().fold(
            MemNet::new().serve(
                RELEASES,
                releases(&[Listed {
                    tag: "v1.2.0",
                    prerelease: false,
                    assets,
                }]),
            ),
            |net, (name, _, _)| net.serve(&asset_url("v1.2.0", name), body.clone()),
        )
    };
    let both: &[(&str, u64, Option<&[u8]>)] = &[
        (GNU, 1, None),
        (MUSL, 2, None),
        ("tool-aarch64-apple-darwin.tar.gz", 3, None),
        ("checksums.txt", 4, None),
    ];
    let asset = |world: &World| {
        let lock = read(&world.lock().unwrap());
        let url = lock.tools[0].platform.url.clone().unwrap();
        url.as_str().rsplit('/').next().unwrap().to_owned()
    };

    // musl unless the file prefers glibc.
    let world = World::new(ONE);
    world.lock_with(&serve(both)).unwrap();
    assert_eq!(asset(&world), MUSL);
    let world = World::new(&format!("[defaults]\nlibc = \"gnu\"\n{ONE}"));
    world.lock_with(&serve(both)).unwrap();
    assert_eq!(asset(&world), GNU);

    // A named asset is taken as it is, and is not an inferred fact.
    let named = "[tools]\ntool = { github = \"o/r\", asset = \"*-gnu.tar.gz\" }\n";
    let world = World::new(named);
    world.lock_with(&serve(both)).unwrap();
    assert_eq!(asset(&world), GNU);
    assert_eq!(
        read(&world.lock().unwrap()).tools[0].inferred,
        [Fact::Strip, Fact::Bin, Fact::Abi]
    );

    let refused = |manifest: &str, assets: &[(&str, u64, Option<&[u8]>)]| {
        let world = World::new(manifest);
        let report = world.lock_with(&serve(assets)).unwrap_err();
        assert_eq!(world.lock(), None);
        report
    };
    // Two the rule cannot rank.
    let report = refused(
        ONE,
        &[
            ("tool-cli-x86_64-linux-musl.tar.gz", 1, None),
            ("tool-lsp-x86_64-linux-musl.tar.gz", 2, None),
        ],
    );
    assert_eq!(codes(&report), [Code::Lock(LockCode::AmbiguousAsset)]);
    assert!(
        report.diagnostics()[0]
            .help
            .as_deref()
            .unwrap()
            .contains("asset = \"tool-cli-")
    );
    // Nothing for Linux x86_64.
    let report = refused(ONE, &[("tool-aarch64-apple-darwin.tar.gz", 1, None)]);
    assert_eq!(codes(&report), [Code::Lock(LockCode::NoAsset)]);
    // A pattern that matches none, and one that matches two.
    let none = "[tools]\ntool = { github = \"o/r\", asset = \"*.zip\" }\n";
    assert_eq!(
        codes(&refused(none, both)),
        [Code::Lock(LockCode::AssetNotMatched)]
    );
    let two = "[tools]\ntool = { github = \"o/r\", asset = \"tool-x86_64-*\" }\n";
    assert_eq!(
        codes(&refused(two, both)),
        [Code::Lock(LockCode::AssetNotMatched)]
    );
}

#[test]
fn a_download_the_release_lists_another_digest_for_is_refused() {
    let world = World::new(ONE);
    let body = script();
    let net = MemNet::new()
        .serve(
            RELEASES,
            releases(&[Listed {
                tag: "v1.2.0",
                prerelease: false,
                assets: &[(MUSL, 1, Some(b"what the release lists"))],
            }]),
        )
        .serve(&asset_url("v1.2.0", MUSL), body);
    let report = world.lock_with(&net).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadDigest)]);
    assert_eq!(world.lock(), None);
    assert!(support::objects(&world.fs).is_empty());
    assert!(support::staged(&world.fs).is_empty());
}

#[test]
fn a_failed_request_is_a_diagnostic_and_writes_nothing() {
    let world = World::new(ONE);
    // The list cannot be had.
    let report = world
        .lock_with(&MemNet::new().status(RELEASES, 403))
        .unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadFailed)]);
    // The list is not one.
    let report = world
        .lock_with(&MemNet::new().serve(RELEASES, "{\"message\": \"rate limit\"}"))
        .unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadFailed)]);
    // The asset cannot be had.
    let net = MemNet::new().serve(
        RELEASES,
        releases(&[Listed {
            tag: "v1.2.0",
            prerelease: false,
            assets: &[(MUSL, 1, None)],
        }]),
    );
    let report = world.lock_with(&net).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadFailed)]);
    assert!(report.diagnostics()[0].message.contains("404"));
    // One tool fails and the other would have locked: nothing is written.
    let world = World::new("[tools]\ntool = \"github:o/r\"\nconda-tool = \"conda:python\"\n");
    let report = world.lock_with(&github("v1.2.0", &script())).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::CondaHelper)]);
    assert_eq!(world.lock(), None);
    // A request that fails on the way.
    let world = World::new(ONE);
    let net = github("v1.2.0", &script());
    net.fail_next(NetError::TimedOut);
    assert_eq!(
        codes(&world.lock_with(&net).unwrap_err()),
        [Code::Fetch(FetchCode::DownloadFailed)]
    );
}

// claim: LOCK-12
#[test]
fn stated_glibc_is_host_independent() {
    let old: &'static [u8] = elf(gnu(&["GLIBC_2.2.5", "GLIBC_2.17", "GLIBC_PRIVATE"])).leak();
    let new: &'static [u8] = elf(gnu(&["GLIBC_2.2.5", "GLIBC_2.34"])).leak();
    let stated = "[defaults]\nlibc = \"gnu\"\nglibc = \"2.28\"\n[tools]\ntool = \"github:o/r\"\n";
    let serve = |program: &'static [u8]| {
        let body = archive(program);
        MemNet::new()
            .serve(
                RELEASES,
                releases(&[Listed {
                    tag: "v1.2.0",
                    prerelease: false,
                    assets: &[
                        (GNU, 1, None),
                        (MUSL, 3, None),
                        ("tool-x86_64-pc-windows-msvc.zip", 2, None),
                    ],
                }]),
            )
            .serve(&asset_url("v1.2.0", GNU), body)
    };
    // A laptop, an old server, and a machine with no glibc at all.
    let machines = [Some((2, 39)), Some((2, 17)), None];

    // A download within the stated glibc: every machine writes the same
    // lock, and no machine's glibc is in it.
    let locks: Vec<String> = machines
        .iter()
        .map(|glibc| {
            let world = World::new(stated);
            world
                .ensure(&serve(old), &host(*glibc), &Request::Complete, Mode::Write)
                .unwrap();
            world.lock().unwrap()
        })
        .collect();
    assert_eq!(locks[0], locks[1]);
    assert_eq!(locks[0], locks[2]);
    assert!(locks[0].contains("glibc = \"2.17\""), "{}", locks[0]);
    assert!(!locks[0].contains("2.39") && !locks[0].contains("2.28"));

    // A download that needs more is refused on every machine, also on the
    // one that could run it.
    for glibc in machines {
        let world = World::new(stated);
        let report = world
            .ensure(&serve(new), &host(glibc), &Request::Complete, Mode::Write)
            .unwrap_err();
        assert_eq!(
            codes(&report),
            [Code::Lock(LockCode::GlibcTooNew)],
            "{glibc:?}"
        );
        let diagnostic = &report.diagnostics()[0];
        assert!(diagnostic.message.contains("glibc 2.34"), "{diagnostic:?}");
        assert!(diagnostic.message.contains("2.28"), "{diagnostic:?}");
        // The other candidates are listed, so the file can name one; the
        // asset for another system is not one.
        assert_eq!(
            diagnostic.notes,
            [format!(
                "`{GNU}` was chosen; the other candidates of release `v1.2.0`: `{MUSL}`"
            )],
            "{diagnostic:?}"
        );
        assert_eq!(world.lock(), None);
        assert!(support::objects(&world.fs).is_empty());
        assert!(support::staged(&world.fs).is_empty());
    }

    // A tool's own `glibc` is the one stated for it.
    let own = "[defaults]\nlibc = \"gnu\"\nglibc = \"2.28\"\n[tools]\ntool = { github = \"o/r\", glibc = \"2.34\" }\n";
    let world = World::new(own);
    world
        .ensure(
            &serve(new),
            &host(Some((2, 17))),
            &Request::Complete,
            Mode::Write,
        )
        .unwrap();
    assert!(world.lock().unwrap().contains("glibc = \"2.34\""));

    // The same from a layer: an environment's tool states its own glibc
    // above `[defaults] glibc`, and locks on a machine that has less.
    let layer = "[defaults]\nlibc = \"gnu\"\nglibc = \"2.28\"\n[environments.work.tools]\ntool = { github = \"o/r\", glibc = \"2.39\" }\n";
    let world = World::new(layer);
    world
        .ensure(
            &serve(new),
            &host(Some((2, 17))),
            &Request::Complete,
            Mode::Write,
        )
        .unwrap();
    assert!(world.lock().unwrap().contains("glibc = \"2.34\""));

    // Nothing stated: the machine that locks decides, with `E0223`.
    let plain = "[defaults]\nlibc = \"gnu\"\n[tools]\ntool = \"github:o/r\"\n";
    let world = World::new(plain);
    let lock = |glibc| world.ensure(&serve(new), &host(glibc), &Request::Complete, Mode::Write);
    for glibc in [Some((2, 28)), None] {
        let report = lock(glibc).unwrap_err();
        assert_eq!(
            codes(&report),
            [Code::Lock(LockCode::AssetCannotRun)],
            "{glibc:?}"
        );
    }
    // As numbers: 2.9 is older than 2.34.
    assert_eq!(
        codes(&lock(Some((2, 9))).unwrap_err()),
        [Code::Lock(LockCode::AssetCannotRun)]
    );
    lock(Some((2, 34))).unwrap();
}

#[test]
fn a_program_the_host_cannot_run_is_refused_with_the_other_candidates() {
    let musl = elf(support::world::Elf {
        loader: Some(support::world::MUSL_LOADER),
        needed: &["libc.musl-x86_64.so.1"],
        ..gnu(&[])
    })
    .leak();
    let body = archive(musl);
    let net = || {
        MemNet::new()
            .serve(
                RELEASES,
                releases(&[Listed {
                    tag: "v1.2.0",
                    prerelease: false,
                    assets: &[(MUSL, 1, None), (GNU, 2, None)],
                }]),
            )
            .serve(&asset_url("v1.2.0", MUSL), body.clone())
    };
    // A dynamically linked musl program on a glibc host.
    let world = World::new(ONE);
    let report = world.lock_with(&net()).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::AssetCannotRun)]);
    assert!(
        report.diagnostics()[0]
            .notes
            .iter()
            .any(|note| note.contains(GNU))
    );
    // On a musl host it runs.
    world
        .ensure(&net(), &host(None), &Request::Complete, Mode::Write)
        .unwrap();

    // A library the host does not have, and then has.
    let needs = elf(support::world::Elf {
        needed: &["libc.so.6", "libstdc++.so.6", "libtool.so.1"],
        ..gnu(&["GLIBC_2.17"])
    })
    .leak();
    let body = gz(&tarball(&[
        Item::File("bin/tool", needs, 0o755),
        Item::File("lib/libtool.so.1", b"\x7fELF", 0o644),
    ]));
    let net = || {
        MemNet::new()
            .serve(
                RELEASES,
                releases(&[Listed {
                    tag: "v1.2.0",
                    prerelease: false,
                    assets: &[(GNU, 2, None)],
                }]),
            )
            .serve(&asset_url("v1.2.0", GNU), body.clone())
    };
    let world = World::new(ONE);
    let report = world.lock_with(&net()).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::AssetCannotRun)]);
    assert!(report.diagnostics()[0].message.contains("libstdc++.so.6"));
    file(&world.fs, "/usr/lib/libstdc++.so.6", b"", 0o644);
    world.lock_with(&net()).unwrap();
    let lock = read(&world.lock().unwrap());
    let platform = &lock.tools[0].platform;
    // What the tree brings and what glibc is are not host libraries.
    assert_eq!(platform.host_libraries, ["libstdc++.so.6"]);
    assert_eq!(platform.glibc.unwrap().to_string(), "2.17");
    assert_eq!(platform.strip, Some(0));
    assert_eq!(platform.bin.values().next().unwrap().as_str(), "bin/tool");

    // A program for another machine.
    let arm = elf(support::world::Elf {
        machine: 183,
        ..support::world::STATIC
    })
    .leak();
    let world = World::new(ONE);
    let report = world
        .lock_with(&github("v1.2.0", &archive(arm)))
        .unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::AssetCannotRun)]);
}

// claim: MACH-7
#[test]
fn layers_do_not_enter_the_lock() {
    let body = script();
    let lock_of = |manifest: &str| {
        let world = World::new(manifest);
        world.lock_with(&github("v1.2.0", &body)).unwrap();
        world.lock().unwrap()
    };
    // The tool in the default layer, in an environment, and in an
    // environment that another extends: one lock.
    let default = lock_of("[tools]\ntool = \"github:o/r\"\n");
    let layer = lock_of("[environments.work.tools]\ntool = \"github:o/r\"\n");
    let extended = lock_of(
        "[environments.base.tools]\ntool = \"github:o/r\"\n[environments.work]\nextends = [\"base\"]\n",
    );
    assert_eq!(default, layer);
    assert_eq!(default, extended);

    // Moving a locked tool between layers resolves nothing and leaves the
    // lock as it is.
    let world = World::new("[tools]\ntool = \"github:o/r\"\n");
    world.lock_with(&github("v1.2.0", &body)).unwrap();
    world.manifest("[environments.work.tools]\ntool = \"github:o/r\"\n");
    let quiet = MemNet::new();
    let outcome = world.lock_with(&quiet).unwrap();
    assert!(!outcome.changed && quiet.requests().is_empty());
    assert_eq!(world.lock().unwrap(), default);
}

#[test]
fn a_mirror_routes_the_requests_and_never_enters_the_lock() {
    let body = script();
    let direct = World::new(ONE);
    direct.lock_with(&github("v1.2.0", &body)).unwrap();

    let rules = || {
        vec![
            Rule {
                from: b"https://github.com/".to_vec(),
                to: b"https://mirror.corp.example/github/".to_vec(),
            },
            Rule {
                from: b"https://api.github.com/".to_vec(),
                to: b"https://mirror.corp.example/api/".to_vec(),
            },
        ]
    };
    let mut world = World::new(ONE);
    world.mirrors = rules();
    let list = "https://mirror.corp.example/api/repos/o/r/releases?per_page=100&page=1";
    let asset = format!("https://mirror.corp.example/github/o/r/releases/download/v1.2.0/{MUSL}");
    let net = MemNet::new()
        .token("https://api.github.com/")
        .serve(
            list,
            releases(&[Listed {
                tag: "v1.2.0",
                prerelease: false,
                assets: &[(MUSL, 1, Some(&body))],
            }]),
        )
        .serve(&asset, body.clone());
    world.lock_with(&net).unwrap();
    assert_eq!(net.requests(), [list.to_owned(), asset.clone()]);
    // A mirror never receives a token.
    assert!(net.authorized().is_empty());
    assert_eq!(world.lock(), direct.lock());

    // A mirror that does not serve what locking reads: `E0305` names the
    // rule, and says to lock where upstream answers. Nothing falls back
    // to upstream.
    let help = "lock where upstream is reachable, and use `--locked` here";
    let silent = MemNet::new().serve(RELEASES, releases(&[]));
    let fresh = World {
        mirrors: rules(),
        ..World::new(ONE)
    };
    let report = fresh.lock_with(&silent).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadFailed)]);
    let diagnostic = &report.diagnostics()[0];
    assert!(
        diagnostic.message.contains(
            "asked through the mirror rule `\"https://api.github.com/\" = \"https://mirror.corp.example/api/\"`"
        ),
        "{diagnostic:?}"
    );
    assert_eq!(diagnostic.help.as_deref(), Some(help));
    assert_eq!(silent.requests(), [list]);

    // The list answers and the asset does not.
    let half = MemNet::new().serve(
        list,
        releases(&[Listed {
            tag: "v1.2.0",
            prerelease: false,
            assets: &[(MUSL, 1, Some(&body))],
        }]),
    );
    let report = fresh.lock_with(&half).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadFailed)]);
    let diagnostic = &report.diagnostics()[0];
    assert!(
        diagnostic.message.contains(&asset)
            && diagnostic.message.contains(
                "asked through the mirror rule `\"https://github.com/\" = \"https://mirror.corp.example/github/\"`"
            ),
        "{diagnostic:?}"
    );
    assert_eq!(diagnostic.help.as_deref(), Some(help));

    // The mirror serves other bytes than the release lists: `E0301`, with
    // the rule, and nothing reaches the store.
    let other = MemNet::new()
        .serve(
            list,
            releases(&[Listed {
                tag: "v1.2.0",
                prerelease: false,
                assets: &[(MUSL, 1, Some(&body))],
            }]),
        )
        .serve(&asset, archive(b"#!/bin/sh\necho other\n"));
    let report = fresh.lock_with(&other).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadDigest)]);
    assert!(
        report.diagnostics()[0]
            .message
            .ends_with("`\"https://github.com/\" = \"https://mirror.corp.example/github/\"`"),
        "{:?}",
        report.diagnostics()[0]
    );
    assert!(support::objects(&fresh.fs).is_empty());
    assert_eq!(fresh.lock(), None);
}

#[test]
fn a_tool_on_another_github_is_listed_and_fetched_from_that_hosts_api() {
    let manifest = "[tools]\ntool = { github = \"o/r\", host = \"ghe.corp.example\" }\n";
    let world = World::new(manifest);
    let body = script();
    let list = "https://ghe.corp.example/api/v3/repos/o/r/releases?per_page=100&page=1";
    let route = "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/4711";
    let net = MemNet::new()
        .token("https://api.github.com/")
        .token("https://ghe.corp.example/api/v3/")
        .serve(
            list,
            releases(&[Listed {
                tag: "v1.2.0",
                prerelease: false,
                assets: &[(MUSL, 4711, Some(&body))],
            }]),
        )
        .serve(route, body.clone());
    world.lock_with(&net).unwrap();
    // Both requests go to the host's API with the host's token, the asset
    // asked for as bytes; github.com is not asked.
    assert_eq!(net.requests(), [list, route]);
    assert_eq!(net.asked_for_bytes(), [route]);
    assert_eq!(
        net.authorized(),
        [(list.to_owned(), 1), (route.to_owned(), 1)]
    );
    let text = world.lock().unwrap();
    assert!(text.contains("host = \"ghe.corp.example\""), "{text}");
    let lock = read(&text);
    let platform = &lock.tools[0].platform;
    assert_eq!(platform.asset_id, Some(4711));
    assert_eq!(
        platform.url.as_ref().unwrap().as_str(),
        format!("https://ghe.corp.example/o/r/releases/download/v1.2.0/{MUSL}")
    );

    // From the lock, the asset is fetched from the same route and checked
    // against the same digests.
    let fs = MemFs::new();
    let home = support::home(&fs).unwrap();
    let sha256 = Sha256::from_bytes(*platform.sha256.unwrap().as_bytes());
    let tree = Sha256::from_bytes(*platform.tree.unwrap().as_bytes());
    let again = MemNet::new()
        .token("https://ghe.corp.example/api/v3/")
        .serve(route, body);
    let fetched = support::fetch_stripped_in(
        &fs,
        &again,
        &home,
        &Fetch::asset(route, platform.url.as_ref().unwrap().as_str(), sha256),
        platform.strip.unwrap(),
        Some(&tree),
    );
    assert_eq!(fetched.unwrap(), tree);
    assert_eq!(again.asked_for_bytes(), [route]);
    assert_eq!(again.authorized(), [(route.to_owned(), 0)]);
    assert_eq!(support::finished(&fs), Ok(()));
}

// claim: NET-6
#[test]
fn a_refused_request_says_which_token_it_carried_or_what_to_set() {
    use gripsack_engine::env::EnvError;
    use gripsack_engine::port::TokenHost;
    const UNSET: &str =
        "no token was sent: GH_HOST is unset; set GH_HOST=ghe.corp.example and GH_ENTERPRISE_TOKEN";
    const OTHER: &str = "no token was sent: GH_HOST is other.corp.example; set GH_HOST=ghe.corp.example and GH_ENTERPRISE_TOKEN";
    const TOKEN: &str = "no token was sent: set GH_ENTERPRISE_TOKEN";
    const CARRIED: &str = "the token from GH_ENTERPRISE_TOKEN was refused: check that it is valid and may read the repository";
    let manifest = "[tools]\ntool = { github = \"o/r\", host = \"ghe.corp.example\" }\n";
    let world = World::new(manifest);
    let body = script();
    let api = "https://ghe.corp.example/api/v3/";
    let list = "https://ghe.corp.example/api/v3/repos/o/r/releases?per_page=100&page=1";
    let route = "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/4711";
    let listed = || {
        releases(&[Listed {
            tag: "v1.2.0",
            prerelease: false,
            assets: &[(MUSL, 4711, None)],
        }])
    };
    let named = |host: &str| TokenHost::Named(host.to_owned());
    let help = |net: &MemNet| {
        let report = world.lock_with(net).unwrap_err();
        assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadFailed)]);
        report.diagnostics()[0].help.clone().unwrap()
    };

    // The release list of a private host without a token: 404, or 401.
    assert_eq!(help(&MemNet::new()), UNSET);
    assert_eq!(help(&MemNet::new().status(list, 401)), UNSET);
    let other = MemNet::new()
        .gh_host(named("other.corp.example"))
        .token("https://other.corp.example/api/v3/")
        .token("https://api.github.com/");
    assert_eq!(help(&other), OTHER);
    assert!(other.authorized().is_empty());
    assert_eq!(
        help(&MemNet::new().gh_host(named("ghe.corp.example"))),
        TOKEN
    );
    // The same for the asset, when the list could be read.
    let asset = MemNet::new().serve(list, listed()).status(route, 404);
    assert_eq!(help(&asset), UNSET);
    // A request that carried a token names its variable.
    let wrong = MemNet::new()
        .gh_host(named("ghe.corp.example"))
        .token(api)
        .status(list, 401);
    assert_eq!(help(&wrong), CARRIED);
    let asset = MemNet::new()
        .gh_host(named("ghe.corp.example"))
        .token(api)
        .serve(list, listed())
        .status(route, 403);
    assert_eq!(help(&asset), CARRIED);
    // A server that did not answer says nothing about a token.
    let silent = MemNet::new();
    silent.fail_next(NetError::TimedOut);
    assert!(!help(&silent).contains("token was sent"));
    // github.com: the variable of a token that was sent, and no word about
    // `GH_HOST` when none was.
    let public = World::new(ONE);
    let report = public
        .lock_with(
            &MemNet::new()
                .token("https://api.github.com/")
                .status(RELEASES, 403),
        )
        .unwrap_err();
    assert_eq!(
        report.diagnostics()[0].help.as_deref(),
        Some(
            "the token from GH_TOKEN was refused: check that it is valid and may read the repository"
        )
    );
    let report = public
        .lock_with(&MemNet::new().status(RELEASES, 403))
        .unwrap_err();
    assert!(
        !report.diagnostics()[0]
            .help
            .as_deref()
            .unwrap()
            .contains("GH_HOST")
    );

    // From the lock, on a machine that fetches the asset.
    world
        .lock_with(
            &MemNet::new()
                .serve(list, listed())
                .serve(route, body.clone()),
        )
        .unwrap();
    let lock = world.lock().unwrap();
    let said = |net: &MemNet| {
        let fs = MemFs::new();
        let (prepared, _) = prepare_in(&fs, manifest, &lock, net);
        let error = prepared.unwrap_err();
        assert_eq!(error.code(), Some("E0305"), "{error}");
        assert!(support::objects(&fs).is_empty());
        match error {
            EnvError::Fetch { help, .. } => help,
            other => panic!("{other}"),
        }
    };
    assert_eq!(said(&MemNet::new()).as_deref(), Some(UNSET));
    assert_eq!(
        said(&MemNet::new().gh_host(named("other.corp.example"))).as_deref(),
        Some(OTHER)
    );
    assert_eq!(
        said(&MemNet::new().gh_host(named("ghe.corp.example"))).as_deref(),
        Some(TOKEN)
    );
    let wrong = MemNet::new()
        .gh_host(named("ghe.corp.example"))
        .token(api)
        .status(route, 401);
    assert_eq!(said(&wrong).as_deref(), Some(CARRIED));
    let silent = MemNet::new();
    silent.fail_next(NetError::TimedOut);
    assert_eq!(said(&silent), None);
}

#[test]
fn a_url_tool_is_downloaded_and_inferred_like_an_asset() {
    let url = "https://example.org/dist/tool-1.2.0-linux-amd64.tar.gz";
    let world = World::new(&format!("[tools]\ntool = \"url:{url}\"\n"));
    let body = script();
    let net = MemNet::new().serve(url, body.clone());
    let outcome = world.lock_with(&net).unwrap();
    assert_eq!(outcome.resolved[0].version, "");
    let text = world.lock().unwrap();
    let lock = read(&text);
    assert_eq!(lock::write(&lock), text);
    let tool = &lock.tools[0];
    assert_eq!(tool.version, "");
    assert_eq!(tool.inferred, [Fact::Strip, Fact::Bin, Fact::Abi]);
    assert_eq!(tool.platform.url.as_ref().unwrap().as_str(), url);
    assert_eq!(tool.platform.strip, Some(1));
    assert_eq!(tool.platform.bin.values().next().unwrap().as_str(), "tool");
    assert_eq!(
        tool.platform.sha256.unwrap().as_bytes(),
        Sha256::of(&body).as_bytes()
    );
}

#[test]
fn a_stated_bin_replaces_the_inferred_commands() {
    let body = gz(&tarball(&[
        Item::File("tool-1.2.0/bin/tool", b"#!/bin/sh\n", 0o755),
        Item::File("tool-1.2.0/bin/tool-server", b"#!/bin/sh\n", 0o755),
        Item::File("tool-1.2.0/libexec/helper", b"#!/bin/sh\n", 0o755),
    ]));
    let bins = |world: &World| -> Vec<(String, String)> {
        read(&world.lock().unwrap()).tools[0]
            .platform
            .bin
            .iter()
            .map(|(name, path)| (name.to_string(), path.to_string()))
            .collect()
    };
    let pair = |name: &str, path: &str| (name.to_owned(), path.to_owned());

    let world = World::new(ONE);
    world.lock_with(&github("v1.2.0", &body)).unwrap();
    assert_eq!(
        bins(&world),
        [
            pair("tool", "bin/tool"),
            pair("tool-server", "bin/tool-server")
        ]
    );

    let stated =
        "[tools]\ntool = { github = \"o/r\", bin = [\"tool\", { help = \"libexec/helper\" }] }\n";
    let world = World::new(stated);
    world.lock_with(&github("v1.2.0", &body)).unwrap();
    assert_eq!(
        bins(&world),
        [pair("help", "libexec/helper"), pair("tool", "bin/tool")]
    );
    assert_eq!(
        read(&world.lock().unwrap()).tools[0].inferred,
        [Fact::Asset, Fact::Strip, Fact::Abi]
    );

    let none = "[tools]\ntool = { github = \"o/r\", bin = [] }\n";
    let world = World::new(none);
    world.lock_with(&github("v1.2.0", &body)).unwrap();
    assert!(bins(&world).is_empty());

    let missing = "[tools]\ntool = { github = \"o/r\", bin = [\"tol\"] }\n";
    let world = World::new(missing);
    let report = world.lock_with(&github("v1.2.0", &body)).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::BinNotInTree)]);
    assert!(
        report.diagnostics()[0]
            .notes
            .iter()
            .any(|note| note.contains("`tool` (`bin/tool`)"))
    );
    assert!(support::staged(&world.fs).is_empty());
}

#[test]
fn a_git_tool_is_pinned_to_its_commit_and_a_path_tool_to_its_commands() {
    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
    let manifest = "[tools]\nrepo = { git = \"https://example.org/o/repo.git\", bin = [\"hello\"] }\nscripts = { path = \"tools/scripts\", bin = [\"hello\", { hi = \"hello\" }] }\n";
    let mut world = World::new(manifest);
    file(&world.fs, "/ws/tools/scripts/hello", b"#!/bin/sh\n", 0o755);
    // A `git` that makes a checkout where it is started: its own directory
    // and one script.
    let fs = Arc::clone(&world.fs);
    world.spawn = MemSpawn::new().program("git", move |launch| {
        let at = launch.dir.to_str().unwrap();
        match launch.args.first().and_then(|step| step.to_str()) {
            Some("init") => file(&fs, &format!("{at}/.git/HEAD"), b"ref\n", 0o644),
            Some("checkout") => file(&fs, &format!("{at}/bin/hello"), b"#!/bin/sh\n", 0o755),
            _ => {}
        }
        Status {
            code: Some(0),
            stdout: format!("{COMMIT}\tHEAD\n").into_bytes(),
            stderr: Vec::new(),
        }
    });
    let outcome = world.lock_with(&MemNet::new()).unwrap();
    assert_eq!(outcome.resolved.len(), 2);
    let launches = world.spawn.launches();
    // No revision in the file: the remote's HEAD is asked, then fetched.
    assert_eq!(launches[0].args[0], "ls-remote");
    assert!(
        launches
            .iter()
            .any(|launch| launch.args.contains(&COMMIT.into()))
    );

    let text = world.lock().unwrap();
    let lock = read(&text);
    assert_eq!(lock::write(&lock), text);
    let repo = &lock.tools[0];
    assert_eq!(repo.version, COMMIT);
    assert!(text.contains(&format!("rev = \"{COMMIT}\"")), "{text}");
    assert_eq!(repo.platform.strip, None);
    assert_eq!(
        repo.platform.bin.values().next().unwrap().as_str(),
        "bin/hello"
    );
    // git's own directory is not part of the tree.
    let tree = Sha256::from_bytes(*repo.platform.tree.unwrap().as_bytes());
    assert_eq!(world.stored(&format!("{tree}/bin/hello")), Some(0o555));
    assert_eq!(world.stored(&format!("{tree}/.git/HEAD")), None);

    // A directory of the workspace: its commands, and its tree in the store.
    let scripts = &lock.tools[1];
    assert_eq!(scripts.version, "");
    let taken = Sha256::from_bytes(*scripts.platform.tree.unwrap().as_bytes());
    assert_eq!(world.stored(&format!("{taken}/hello")), Some(0o555));
    let mut held = [tree.to_string(), taken.to_string()];
    held.sort();
    assert_eq!(support::objects(&world.fs), held);
    assert!(support::staged(&world.fs).is_empty());
    let bin: Vec<(&str, &str)> = scripts
        .platform
        .bin
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect();
    assert_eq!(bin, [("hello", "hello"), ("hi", "hello")]);

    // A full commit in the file is fetched as it is.
    let pinned = format!("[tools]\nrepo = \"git:https://example.org/o/repo.git@{COMMIT}\"\n");
    world.manifest(&pinned);
    world.lock_with(&MemNet::new()).unwrap();
    let after = world.spawn.launches();
    assert!(
        after[launches.len()..]
            .iter()
            .all(|launch| launch.args[0] != "ls-remote")
    );

    // `bin` names what the tree does not have.
    world.manifest("[tools]\nscripts = { path = \"tools/scripts\", bin = [\"absent\"] }\n");
    let report = world.lock_with(&MemNet::new()).unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::BinNotInTree)]);
}

// The lock's `strip` is applied when the tree is fetched again: the tree
// digest is of the stripped tree (docs/spec/store.md, "Strip").
#[test]
fn a_locked_tree_is_fetched_again_with_its_strip() {
    let world = World::new(ONE);
    let body = script();
    world.lock_with(&github("v1.2.0", &body)).unwrap();
    let lock = read(&world.lock().unwrap());
    let platform = &lock.tools[0].platform;
    assert_eq!(platform.strip, Some(1));
    let url = platform.url.as_ref().unwrap().as_str();
    let sha256 = Sha256::from_bytes(*platform.sha256.unwrap().as_bytes());
    let tree = Sha256::from_bytes(*platform.tree.unwrap().as_bytes());

    // A second machine with an empty store.
    let fs = MemFs::new();
    let home = support::home(&fs).unwrap();
    let net = MemNet::new().serve(url, body);
    let request = Fetch::direct(url, sha256);
    let fetched = support::fetch_stripped_in(&fs, &net, &home, &request, 1, Some(&tree));
    assert_eq!(fetched.unwrap(), tree);
    assert_eq!(support::mode(&fs, &format!("{tree}/tool")), 0o555);
    assert_eq!(support::finished(&fs), Ok(()));
    assert!(support::staged(&fs).is_empty());

    // Without the strip the tree is another one, and is refused.
    let fs = MemFs::new();
    let home = support::home(&fs).unwrap();
    let unstripped = support::fetch_stripped_in(&fs, &net, &home, &request, 0, Some(&tree));
    assert_eq!(unstripped.unwrap_err().code(), Some("E0302"));
    assert!(support::objects(&fs).is_empty() && support::staged(&fs).is_empty());

    // An archive that is not one top-level directory cannot be stripped.
    let flat = tarball(&[
        Item::File("tool", b"#!/bin/sh\n", 0o755),
        Item::File("README", b"", 0o644),
    ]);
    let net = MemNet::new().serve(support::URL, flat.clone());
    let refused = support::fetch_stripped_in(&fs, &net, &home, &support::request(&flat), 1, None);
    assert!(refused.is_err());
    assert!(support::objects(&fs).is_empty() && support::staged(&fs).is_empty());
}

/// Prepare the default environment of `manifest` from `lock` on a machine
/// with an empty state directory, and return where its command `tool`
/// points and the tree the lock names.
fn prepared_from(manifest: &str, lock: &str, net: &MemNet) -> (String, Sha256) {
    use gripsack_engine::port::{FsRead, Name};
    let fs = MemFs::new();
    let (prepared, digest) = prepare_in(&fs, manifest, lock, net);
    let tree = Sha256::from_bytes(*read(lock).tools[0].platform.tree.unwrap().as_bytes());
    assert_eq!(prepared.unwrap().objects, [tree]);
    let bin = ["state", "envs", &digest, "bin"]
        .iter()
        .fold(fs.root().unwrap(), |dir, part| {
            fs.open_dir(&dir, &Name::new(*part).unwrap()).unwrap()
        });
    let link = fs.read_link(&bin, &Name::new("tool").unwrap()).unwrap();
    (link.to_str().unwrap().to_owned(), tree)
}

/// What preparing the default environment of `manifest` from `lock` comes
/// to on a machine whose state directory is the empty `fs`, and the
/// environment's digest.
fn prepare_in(
    fs: &MemFs,
    manifest: &str,
    lock: &str,
    net: &MemNet,
) -> (
    Result<gripsack_engine::env::Prepared, gripsack_engine::env::EnvError>,
    String,
) {
    use gripsack_engine::env::{Downloads, SyncCaps, open_state, prepare};
    use gripsack_engine::port::{MemLocks, MemSpool};
    use gripsack_manifest::resolve::{HostFacts, resolve};
    let state = open_state(fs, std::path::Path::new("/state")).unwrap();
    let caps = SyncCaps {
        progress: Default::default(),
        fs,
        net,
        spool: &MemSpool::new(),
        locks: &MemLocks::new(),
        spawn: &MemSpawn::new(),
        helper: gripsack_engine::fetch::conda::helper::HelperProcess(&MemSpawn::new()),
        host: &gripsack_engine::port::Host::default(),
        network: &gripsack_engine::port::NetSettings::default(),
        state: &state,
        workspace: std::path::Path::new("/ws"),
        downloads: Downloads {
            mirrors: &[],
            limits: gripsack_engine::fetch::limits::FetchLimits::default(),
            time: std::time::Duration::from_secs(60),
        },
    };
    let lock = read(lock);
    let manifest = support::env::manifest(manifest);
    let env = resolve(&manifest, &lock, None, &HostFacts::default()).unwrap();
    (prepare(&env, &caps), env.digest.to_string())
}

// What `grip lock` writes is what `grip sync` reads: an archive with one
// top-level directory is locked with `strip = 1`, and the environment's
// fetch applies it, so the tree it publishes is the one the lock names.
#[test]
fn an_environment_is_prepared_from_a_lock_with_strip() {
    let world = World::new(ONE);
    let body = script();
    world.lock_with(&github("v1.2.0", &body)).unwrap();
    let lock = world.lock().unwrap();
    assert!(lock.contains("strip = 1"), "{lock}");
    let net = MemNet::new().serve(&asset_url("v1.2.0", MUSL), body.clone());
    let (link, tree) = prepared_from(ONE, &lock, &net);
    assert_eq!(link, format!("/state/store/{tree}/tool"));
    assert_eq!(net.requests(), [asset_url("v1.2.0", MUSL)]);

    // A tool on another GitHub: the bytes come from that host's API, by
    // the asset's id, and the tree is the same.
    let manifest = "[tools]\ntool = { github = \"o/r\", host = \"ghe.corp.example\" }\n";
    let world = World::new(manifest);
    let list = "https://ghe.corp.example/api/v3/repos/o/r/releases?per_page=100&page=1";
    let route = "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/4711";
    let listed = releases(&[Listed {
        tag: "v1.2.0",
        prerelease: false,
        assets: &[(MUSL, 4711, None)],
    }]);
    world
        .lock_with(&MemNet::new().serve(list, listed).serve(route, body.clone()))
        .unwrap();
    let net = MemNet::new()
        .token("https://ghe.corp.example/api/v3/")
        .serve(route, body);
    let (link, other) = prepared_from(manifest, &world.lock().unwrap(), &net);
    assert_eq!(link, format!("/state/store/{other}/tool"));
    assert_eq!(other, tree);
    assert_eq!(net.asked_for_bytes(), [route]);
    assert_eq!(net.authorized(), [(route.to_owned(), 0)]);
}

/// A `MemNet` whose answer to page `n` of `o/r` arrives after `delay(n)`, so
/// the pages answer in an order the test chooses.
struct Paced<F: Fn(usize) -> Duration + Sync> {
    inner: MemNet,
    delay: F,
    asked: Mutex<Vec<usize>>,
}

impl<F: Fn(usize) -> Duration + Sync> Net for Paced<F> {
    type Body = Cursor<Vec<u8>>;

    fn get(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<Self::Body, NetError> {
        let page = url
            .rsplit_once("page=")
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .unwrap_or(0);
        self.asked.lock().unwrap().push(page);
        std::thread::sleep((self.delay)(page));
        self.inner.get(url, token, mirrors, limits)
    }

    fn get_bytes(
        &self,
        url: &str,
        token: Option<usize>,
        mirrors: &[Rule],
        limits: NetLimits,
    ) -> Result<Self::Body, NetError> {
        self.inner.get_bytes(url, token, mirrors, limits)
    }

    fn tokens(&self) -> &[String] {
        self.inner.tokens()
    }

    fn credentials(&self) -> &Credentials {
        self.inner.credentials()
    }
}

fn page_url(page: usize) -> String {
    format!("https://api.github.com/repos/o/r/releases?per_page=100&page={page}")
}

/// The tags `r{first}` to `r{first + count - 1}` as one page's answer.
fn page_of(first: usize, count: usize) -> String {
    let tags: Vec<String> = (first..first + count).map(|n| format!("r{n}")).collect();
    let listed: Vec<Listed<'_>> = tags
        .iter()
        .map(|tag| Listed {
            tag,
            prerelease: false,
            assets: &[],
        })
        .collect();
    releases(&listed)
}

/// `full` full pages and one of `last` releases, newest first, answered by
/// page `n` after `delay(n)`. `changes` replaces answers: a status or a body.
fn history<F: Fn(usize) -> Duration + Sync>(
    full: usize,
    last: usize,
    delay: F,
    changes: &[(usize, Result<&str, u16>)],
) -> Paced<F> {
    let mut inner = MemNet::new();
    for page in 1..=full {
        inner = inner.serve(&page_url(page), page_of((page - 1) * 100, 100));
    }
    inner = inner.serve(&page_url(full + 1), page_of(full * 100, last));
    for (page, change) in changes {
        inner = match change {
            Ok(body) => inner.serve(&page_url(*page), *body),
            Err(code) => inner.status(&page_url(*page), *code),
        };
    }
    Paced {
        inner,
        delay,
        asked: Mutex::new(Vec::new()),
    }
}

fn listing<N: Net>(net: &N, width: usize) -> Result<Vec<String>, ListError> {
    let (owner, repo) = (Owner::new("o").unwrap(), Repo::new("r").unwrap());
    let repository = Repository {
        host: None,
        owner: &owner,
        repo: &repo,
    };
    let limits = NetLimits {
        bytes: 1 << 20,
        time: Duration::from_secs(5),
    };
    repository
        .list(net, &[], limits, width)
        .map(|found| found.into_iter().map(|release| release.tag).collect())
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// claim: LOCK-23
#[test]
fn pages_answered_out_of_order_list_the_releases_the_serial_reading_lists() {
    let expected: Vec<String> = (0..407).map(|n| format!("r{n}")).collect();
    // Later pages answer first.
    let net = history(4, 7, |page| ms(60 / page as u64), &[]);
    for width in [1, 2, 3, 4, 9] {
        assert_eq!(listing(&net, width).unwrap(), expected, "width {width}");
    }
    // Earlier pages answer first.
    let net = history(4, 7, |page| ms(3 * page as u64), &[]);
    assert_eq!(listing(&net, 4).unwrap(), expected);
}

// claim: LOCK-23
#[test]
fn the_last_page_is_listed_whatever_the_width() {
    // A last page of one release, and a history of whole pages, which ends
    // on an empty page.
    let one = history(2, 1, |_| Duration::ZERO, &[]);
    let whole = history(3, 0, |_| Duration::ZERO, &[]);
    for width in [1, 2, 3, 4, 8] {
        let tags = listing(&one, width).unwrap();
        assert_eq!(tags.len(), 201, "width {width}");
        assert_eq!(tags.last().map(String::as_str), Some("r200"));
        assert_eq!(listing(&whole, width).unwrap().len(), 300, "width {width}");
    }
}

// claim: LOCK-23
#[test]
fn a_history_is_read_to_ten_pages_and_no_further() {
    let net = history(12, 0, |_| Duration::ZERO, &[]);
    for width in [1, 4, 16] {
        net.asked.lock().unwrap().clear();
        assert_eq!(listing(&net, width).unwrap().len(), 1000, "width {width}");
        let mut asked = net.asked.lock().unwrap().clone();
        asked.sort_unstable();
        assert_eq!(asked, (1..=10).collect::<Vec<_>>(), "width {width}");
    }
}

// claim: LOCK-23
#[test]
fn the_error_of_the_lowest_page_is_the_one_reported() {
    let slow_second = |page| ms(if page == 2 { 40 } else { 0 });
    for width in [1, 2, 4] {
        // Page 3 fails at once, page 2 later: page 2's error is reported.
        let net = history(5, 1, slow_second, &[(2, Err(502)), (3, Err(503))]);
        match listing(&net, width).unwrap_err() {
            ListError::Request { url, source, .. } => {
                assert_eq!(url, page_url(2), "width {width}");
                assert!(matches!(source, NetError::Status { code: 502, .. }));
            }
            other @ ListError::Answer { .. } => panic!("{other}"),
        }
        // A page that is not a list is the answer's error, in page order.
        let net = history(5, 1, slow_second, &[(2, Ok("{}")), (4, Err(500))]);
        match listing(&net, width).unwrap_err() {
            ListError::Answer { url, .. } => assert_eq!(url, page_url(2), "width {width}"),
            other @ ListError::Request { .. } => panic!("{other}"),
        }
    }
    // The serial reading never asks for what follows a short page, so a
    // failure there is not the list's failure.
    for width in [1, 2, 4, 8] {
        let net = history(2, 5, |_| Duration::ZERO, &[(5, Err(500))]);
        assert_eq!(listing(&net, width).unwrap().len(), 205, "width {width}");
    }
}

// claim: LOCK-23
#[test]
fn a_lookup_wastes_fewer_requests_than_its_width() {
    for (full, last, width) in [
        (0, 5, 4),
        (1, 5, 4),
        (2, 5, 4),
        (5, 1, 3),
        (3, 0, 2),
        (2, 5, 1),
    ] {
        let net = history(full, last, |_| Duration::ZERO, &[]);
        listing(&net, width).unwrap();
        let asked = net.asked.lock().unwrap().len();
        let pages = full + 1;
        assert!(asked >= pages, "{full} {last} {width}");
        assert!(asked < pages + width, "{full} {last} {width}: {asked}");
    }
}

/// github.com with the releases `v1.2.0` and `v1.3.0` of `o/r`.
fn two_releases(body: &[u8]) -> MemNet {
    let listed = |tag| Listed {
        tag,
        prerelease: false,
        assets: &[(MUSL, 1, None)],
    };
    MemNet::new()
        .serve(RELEASES, releases(&[listed("v1.3.0"), listed("v1.2.0")]))
        .serve(&asset_url("v1.2.0", MUSL), body)
        .serve(&asset_url("v1.3.0", MUSL), body)
}

const VERSIONS: &str = "[environments.old.tools]\ntool = \"github:o/r@1.2\"\n\n[environments.new.tools]\ntool = \"github:o/r@1.3\"\n";

fn versions(world: &World) -> Vec<String> {
    let mut versions: Vec<String> = read(&world.lock().unwrap())
        .tools
        .iter()
        .map(|tool| tool.version.clone())
        .collect();
    versions.sort();
    versions
}

// claim: LOCK-26
#[test]
fn two_environments_bind_two_versions_of_one_tool() {
    let world = World::new(VERSIONS);
    let net = two_releases(&script());
    let outcome = world.lock_with(&net).unwrap();
    assert_eq!(outcome.resolved.len(), 2);
    assert_eq!(versions(&world), ["v1.2.0", "v1.3.0"]);
    let locked = world.lock().unwrap();
    assert_eq!(world.check().ok(), Some(true));

    // One declaration changes: its pin is replaced, which is not a tool that
    // left the file, and the other's block is not touched.
    let kept = |text: &str, version: &str| {
        text.split("[[pin]]")
            .find(|block| block.contains(&format!("version = \"{version}\"")))
            .unwrap()
            .trim_end()
            .to_owned()
    };
    world.manifest(&VERSIONS.replace("@1.2", "@1"));
    let outcome = world.lock_with(&net).unwrap();
    assert_eq!(outcome.resolved.len(), 1);
    assert!(outcome.dropped.is_empty(), "{:?}", outcome.dropped);
    assert_eq!(versions(&world), ["v1.3.0", "v1.3.0"]);
    let after = world.lock().unwrap();
    let new = kept(&locked, "v1.3.0");
    assert!(after.contains(&new));

    // Declared alike, the two environments share a pin.
    world.manifest(&VERSIONS.replace("@1.2", "@1.3"));
    let outcome = world.lock_with(&MemNet::new()).unwrap();
    assert_eq!(outcome.dropped.len(), 1);
    assert_eq!(kept(&world.lock().unwrap(), "v1.3.0"), new);
    assert_eq!(versions(&world), ["v1.3.0"]);
}

// claim: LOCK-30
#[test]
fn another_platforms_tables_survive_every_command() {
    const OTHER: &str = "[pin.linux-aarch64]\nversion = \"v1.2.0\"   # another grip's\nanything = { it = [\"likes\"] }\n\n[[pin.linux-aarch64.part]]\npath = \"x\"";
    let world = World::new(TWO);
    world.lock_with(&github("v1.2.0", &script())).unwrap();
    let text = world.lock().unwrap();
    let alpha = block(&text, "alpha").to_owned();
    world.write_lock(&text.replace(&alpha, &format!("{alpha}\n\n{OTHER}")));
    let machine = host(Some((2, 39)));
    for (tag, request) in [
        ("v1.3.0", Request::UpdateAll),
        ("v1.4.0", Request::Update(vec!["alpha".to_owned()])),
    ] {
        world
            .ensure(&github(tag, &script()), &machine, &request, Mode::Write)
            .unwrap();
        let after = world.lock().unwrap();
        let alpha = block(&after, "alpha");
        assert!(alpha.contains(&format!("version = \"{tag}\"")), "{alpha}");
        assert!(alpha.ends_with(OTHER), "{alpha}");
        assert!(!block(&after, "beta").contains("aarch64"));
    }
    // It leaves with the declaration it answers.
    world.manifest("[tools]\nbeta = \"github:o/r\"\n");
    world.lock_with(&MemNet::new()).unwrap();
    assert!(!world.lock().unwrap().contains("aarch64"));
}

// claim: LOCK-29
#[test]
fn a_lock_of_version_1_is_written_as_version_2_without_a_request() {
    let world = World::new(ONE);
    world.lock_with(&github("v1.2.0", &script())).unwrap();
    let new = world.lock().unwrap();
    // The same pin as grip 1.x wrote it: what was found beside the source.
    let facts = "version = \"v1.2.0\"\ninferred = [\"asset\", \"strip\", \"bin\", \"abi\"]\n";
    let old = new
        .replace("version = 2\n", "version = 1\n")
        .replace("[[pin]]", "[[tool]]")
        .replace(facts, "")
        .replace("trust_grade = \"upstream_digest\"\n", "")
        .replace(
            "\n[pin.linux-x86_64]",
            &format!("{facts}\n[tool.linux-x86_64]"),
        );
    assert_ne!(old, new);
    world.write_lock(&old);

    // It answers the file as it is.
    let machine = host(Some((2, 39)));
    let quiet = MemNet::new();
    assert_eq!(world.check().ok(), Some(true));
    world
        .ensure(&quiet, &machine, &Request::Complete, Mode::Locked)
        .unwrap();
    assert_eq!(world.lock().unwrap(), old);

    let outcome = world.lock_with(&quiet).unwrap();
    assert!(outcome.written && outcome.resolved.is_empty());
    assert!(quiet.requests().is_empty());
    // Version 1 did not say who vouched for the bytes.
    let unknown = new.replace("\"upstream_digest\"", "\"mirror_tofu\"");
    assert_eq!(world.lock().unwrap(), unknown);
    // The next update learns it.
    world
        .ensure(
            &github("v1.2.0", &script()),
            &machine,
            &Request::UpdateAll,
            Mode::Write,
        )
        .unwrap();
    assert_eq!(world.lock().unwrap(), new);
}

// claim: LOCK-27
#[test]
fn a_pin_says_who_vouches_for_its_bytes() {
    let body = script();
    let sum = Sha256::of(&body).to_string();
    let beside = format!("{MUSL}.sha256");
    // The grade when the release lists `digest` for the asset and holds
    // `checksum` as the file beside it.
    let locked = |digest: bool, checksum: Option<&str>| {
        let listed = digest.then_some(body.as_slice());
        let mut assets = vec![(MUSL, 1, listed)];
        if checksum.is_some() {
            assets.push((beside.as_str(), 2, None));
        }
        let list = releases(&[Listed {
            tag: "v1.2.0",
            prerelease: false,
            assets: &assets,
        }]);
        let mut net = MemNet::new()
            .serve(RELEASES, list)
            .serve(&asset_url("v1.2.0", MUSL), body.clone());
        if let Some(text) = checksum {
            net = net.serve(&asset_url("v1.2.0", &beside), text.as_bytes());
        }
        let world = World::new(ONE);
        world.lock_with(&net).map(|outcome| {
            let trust = read(&world.lock().unwrap()).tools[0].trust;
            assert_eq!(outcome.resolved[0].trust, trust);
            trust.unwrap()
        })
    };
    assert_eq!(locked(false, None).unwrap(), Trust::MirrorTofu);
    assert_eq!(locked(true, None).unwrap(), Trust::UpstreamDigest);
    for stated in [
        format!("{sum}\n"),
        format!("{sum}  {MUSL}\n"),
        format!("{}  other.tar.gz\n{sum} *./dist/{MUSL}\n", "0".repeat(64)),
        format!("SHA256 ({MUSL}) = {}\n", sum.to_uppercase()),
    ] {
        assert_eq!(
            locked(true, Some(&stated)).unwrap(),
            Trust::Attested,
            "{stated}"
        );
        assert_eq!(locked(false, Some(&stated)).unwrap(), Trust::Attested);
    }
    // A checksum file that says nothing about the asset is no evidence.
    for silent in ["", "see the website\n", &format!("{sum}  other.tar.gz\n")] {
        assert_eq!(locked(true, Some(silent)).unwrap(), Trust::UpstreamDigest);
        assert_eq!(locked(false, Some(silent)).unwrap(), Trust::MirrorTofu);
    }
    // One that states another digest refuses the download.
    let other = "0".repeat(64);
    let report = locked(true, Some(&other)).unwrap_err();
    assert_eq!(codes(&report), [Code::Fetch(FetchCode::DownloadDigest)]);
    assert!(report.diagnostics()[0].message.contains(&other));
}

// claim: LOCK-28
#[test]
fn only_the_tools_in_use_have_to_run_on_this_machine() {
    // The program needs a library this machine does not have.
    let program = elf(support::world::Elf {
        needed: &["libc.so.6", "libdesktop.so.1"],
        ..gnu(&["GLIBC_2.17"])
    })
    .leak();
    let body = archive(program);
    let mut world = World::new("[environments.desktop.tools]\ntool = \"github:o/r\"\n");
    let outcome = world.lock_with(&github("v1.2.0", &body)).unwrap();
    assert_eq!(outcome.resolved.len(), 1);
    assert_eq!(
        read(&world.lock().unwrap()).tools[0]
            .platform
            .host_libraries,
        ["libdesktop.so.1"]
    );
    // In the environment that is in use, the machine is asked.
    let locked = world.lock().unwrap();
    world.environment = Some(gripsack_manifest::names::EnvName::new("desktop").unwrap());
    let report = world
        .ensure(
            &github("v1.3.0", &body),
            &host(Some((2, 39))),
            &Request::UpdateAll,
            Mode::Write,
        )
        .unwrap_err();
    assert_eq!(codes(&report), [Code::Lock(LockCode::AssetCannotRun)]);
    assert!(report.diagnostics()[0].message.contains("libdesktop.so.1"));
    assert_eq!(world.lock().unwrap(), locked);
}

// claim: LOCK-31
#[test]
fn an_edited_path_tool_is_a_changed_declaration_and_an_editable_one_is_not() {
    let world = World::new(
        "[tools]\ntaken = { path = \"taken\", bin = [\"hello\"] }\nlive = { editable = \"live\", bin = [\"hi\"] }\n",
    );
    file(&world.fs, "/ws/taken/bin/hello", b"one\n", 0o755);
    file(&world.fs, "/ws/live/bin/hi", b"one\n", 0o755);
    world.lock_with(&MemNet::new()).unwrap();
    let pins = |world: &World| read(&world.lock().unwrap()).tools;
    let tree = |world: &World| {
        let taken = pins(world)
            .into_iter()
            .find(|tool| tool.name.as_str() == "taken")
            .unwrap();
        assert_eq!(taken.trust, None);
        taken.platform.tree.unwrap().to_string()
    };
    let first = tree(&world);
    assert_eq!(support::objects(&world.fs), std::slice::from_ref(&first));
    let live = pins(&world)
        .into_iter()
        .find(|tool| tool.name.as_str() == "live")
        .unwrap();
    assert_eq!(live.platform.tree, None);

    // What a live directory holds is not declared.
    file(&world.fs, "/ws/live/bin/hi", b"two\n", 0o755);
    assert!(world.check().unwrap());

    // What a `path:` directory holds is: bytes, the executable bit, a name.
    file(&world.fs, "/ws/taken/bin/hello", b"two\n", 0o755);
    assert!(!world.check().unwrap());
    let locked = world.lock().unwrap();
    let refused = world.ensure(
        &MemNet::new(),
        &host(Some((2, 39))),
        &Request::Complete,
        Mode::Locked,
    );
    assert_eq!(
        codes(&refused.unwrap_err()),
        [Code::Lock(LockCode::LockNotSettled)]
    );
    assert_eq!(world.lock().unwrap(), locked);
    world.lock_with(&MemNet::new()).unwrap();
    let second = tree(&world);
    assert_ne!(first, second);
    let mut held = [first.clone(), second];
    held.sort();
    assert_eq!(support::objects(&world.fs), held);

    // The old bytes answer the old pin again, and a time or an owner that
    // moved is no change.
    file(&world.fs, "/ws/taken/bin/hello", b"one\n", 0o755);
    world.lock_with(&MemNet::new()).unwrap();
    assert_eq!(tree(&world), first);
    file(&world.fs, "/ws/taken/bin/hello", b"one\n", 0o755);
    assert!(world.check().unwrap());
}

#[test]
fn a_directory_that_cannot_be_taken_is_refused_and_nothing_is_staged() {
    use gripsack_engine::port::Fs;
    let world = World::new("[tools]\nt = { path = \"d\", bin = [] }\n");
    let missing = world.lock_with(&MemNet::new()).unwrap_err();
    assert_eq!(
        codes(&missing),
        [Code::Workspace(
            gripsack_manifest::diag::WorkspaceCode::NoWorkspace
        )]
    );
    file(&world.fs, "/ws/d/a", b"a", 0o644);
    let d = support::world::dir(&world.fs, "/ws/d");
    world
        .fs
        .symlink(
            &d,
            &gripsack_engine::port::Name::new("out").unwrap(),
            std::path::Path::new("../secret"),
        )
        .unwrap();
    let escaping = world.lock_with(&MemNet::new()).unwrap_err();
    assert_eq!(codes(&escaping), [Code::Fetch(FetchCode::UnsafeArchive)]);
    assert!(world.lock().is_none());
    assert!(support::staged(&world.fs).is_empty());
    // The live kind takes it as it is.
    world.manifest("[tools]\nt = { editable = \"d\", bin = [] }\n");
    world.lock_with(&MemNet::new()).unwrap();
    assert_eq!(support::objects(&world.fs), Vec::<String>::new());
}
