//! Spec: docs/spec/select.md
//!
//! The tree rule as the lock driver applies it to what a download unpacks
//! to: what a bare download is stored as and exposes, and which files of an
//! archive are commands.

mod support;

use gripsack_engine::port::MemNet;
use gripsack_engine::store::Sha256;
use gripsack_manifest::diag::FileId;
use gripsack_manifest::lock::{self, LockedTool};
use support::world::{
    Elf, GNU_LOADER, Listed, RELEASES, STATIC, World, asset_url, elf, gnu, gz, releases,
};
use support::{Item, tarball};

const URL: &str = "https://example.org/dist/tool-1.2.0-linux-amd64";

/// Lock the one `url:` tool `tool` whose download is `body`, and return
/// its block and the mode its one file has in the store.
fn locked(url: &str, body: &[u8]) -> (LockedTool, World) {
    let world = World::new(&format!("[tools]\ntool = \"url:{url}\"\n"));
    world.lock_with(&MemNet::new().serve(url, body)).unwrap();
    let lock = lock::read(FileId(0), &world.lock().unwrap()).unwrap();
    (lock.tools[0].clone(), world)
}

fn mode(world: &World, tool: &LockedTool, file: &str) -> Option<u32> {
    let tree = Sha256::from_bytes(*tool.platform.tree.unwrap().as_bytes());
    world.stored(&format!("{tree}/{file}"))
}

fn commands(tool: &LockedTool) -> Vec<(&str, &str)> {
    tool.platform
        .bin
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect()
}

// claim: TREE-5
#[test]
fn bare_download_kind() {
    let file = "tool-1.2.0-linux-amd64";
    let library = Elf {
        loader: None,
        pie: false,
        ..gnu(&[])
    };
    let position_independent = Elf {
        shared: true,
        pie: true,
        ..STATIC
    };
    let loaded = Elf {
        shared: true,
        loader: Some(GNU_LOADER),
        needed: &["libc.so.6"],
        ..STATIC
    };
    // A program or a script: stored executable, one command named after
    // the tool, whatever the file is called.
    for (what, body) in [
        ("a static program", elf(STATIC)),
        (
            "a static position-independent program",
            elf(position_independent),
        ),
        ("a dynamically linked program", elf(loaded)),
        ("a script", b"#!/bin/sh\necho tool\n".to_vec()),
    ] {
        let (tool, world) = locked(URL, &body);
        assert_eq!(mode(&world, &tool, file), Some(0o555), "{what}");
        assert_eq!(commands(&tool), [("tool", file)], "{what}");
        assert_eq!(tool.platform.strip, Some(0), "{what}");
    }
    // Anything else: stored plain and no command, with no `bin = []`.
    for (what, body) in [
        ("a font", b"\x00\x01\x00\x00\x00\x12\x01\x00".to_vec()),
        ("text", b"key = value\n".to_vec()),
        ("a JSON file", b"{\"key\": \"value\"}\n".to_vec()),
        ("an empty file", Vec::new()),
        ("a shared library", elf(library)),
        (
            "a Mach-O program",
            b"\xcf\xfa\xed\xfe\x07\x00\x00\x01".to_vec(),
        ),
        ("a truncated ELF header", b"\x7fELF".to_vec()),
        ("a relocatable object", {
            let mut object = elf(STATIC);
            object[16] = 1;
            object
        }),
    ] {
        let (tool, world) = locked(URL, &body);
        assert_eq!(mode(&world, &tool, file), Some(0o444), "{what}");
        assert!(commands(&tool).is_empty(), "{what}");
    }
    // A compressed bare download is the file it holds, under its own name.
    let (tool, world) = locked(&format!("{URL}.gz"), &gz(&elf(STATIC)));
    assert_eq!(mode(&world, &tool, file), Some(0o555));
    assert_eq!(commands(&tool), [("tool", file)]);

    // The same for a release asset that `asset` names: its bytes decide,
    // and its file is named after the asset.
    for (asset, body, executable) in [
        ("tool-linux-amd64", elf(STATIC), true),
        ("install.sh", b"#!/bin/sh\necho tool\n".to_vec(), true),
        (
            "Mono-Regular.ttf",
            b"\x00\x01\x00\x00\x00\x12\x01\x00".to_vec(),
            false,
        ),
        ("schema.json", b"{\"key\": \"value\"}\n".to_vec(), false),
    ] {
        let (tool, world) = locked_asset(asset, &body);
        if executable {
            assert_eq!(mode(&world, &tool, asset), Some(0o555), "{asset}");
            assert_eq!(commands(&tool), [("tool", asset)], "{asset}");
        } else {
            assert_eq!(mode(&world, &tool, asset), Some(0o444), "{asset}");
            assert!(commands(&tool).is_empty(), "{asset}");
        }
        assert_eq!(tool.platform.strip, Some(0), "{asset}");
    }
}

/// Lock the `github:` tool `tool` whose release has the one asset `asset`,
/// named by `asset = "…"`, with the bytes `body`.
fn locked_asset(asset: &str, body: &[u8]) -> (LockedTool, World) {
    let world = World::new(&format!(
        "[tools]\ntool = {{ github = \"o/r\", asset = \"{asset}\" }}\n"
    ));
    let net = MemNet::new()
        .serve(
            RELEASES,
            releases(&[Listed {
                tag: "v1.2.0",
                prerelease: false,
                assets: &[(asset, 1, None)],
            }]),
        )
        .serve(&asset_url("v1.2.0", asset), body);
    world.lock_with(&net).unwrap();
    let lock = lock::read(FileId(0), &world.lock().unwrap()).unwrap();
    (lock.tools[0].clone(), world)
}

#[test]
fn an_archive_exposes_the_programs_and_scripts_of_one_tier() {
    let program: &'static [u8] = elf(STATIC).leak();
    let library: &'static [u8] = elf(Elf {
        loader: None,
        pie: false,
        ..gnu(&[])
    })
    .leak();
    // `bin/` wins over the root; a library and a file without an
    // executable bit are no commands.
    let body = gz(&tarball(&[
        Item::File("pkg/bin/tool", program, 0o755),
        Item::File("pkg/bin/tool-helper", b"#!/bin/sh\n", 0o755),
        Item::File("pkg/bin/libtool.so", library, 0o755),
        Item::File("pkg/bin/notes.txt", b"#!/bin/sh\n", 0o644),
        Item::File("pkg/install.sh", b"#!/bin/sh\n", 0o755),
        Item::Link("pkg/bin/t", "tool"),
    ]));
    let (tool, world) = locked("https://example.org/pkg.tar.gz", &body);
    assert_eq!(tool.platform.strip, Some(1));
    assert_eq!(
        commands(&tool),
        [("tool", "bin/tool"), ("tool-helper", "bin/tool-helper")]
    );
    assert_eq!(mode(&world, &tool, "bin/tool"), Some(0o555));
    assert_eq!(mode(&world, &tool, "bin/notes.txt"), Some(0o444));

    // Two top-level entries: nothing is stripped, and the root's programs
    // are the commands.
    let body = gz(&tarball(&[
        Item::File("tool", program, 0o755),
        Item::File("LICENSE", b"", 0o644),
        Item::File("doc/tool.1", b"", 0o644),
    ]));
    let (tool, _) = locked("https://example.org/flat.tar.gz", &body);
    assert_eq!(tool.platform.strip, Some(0));
    assert_eq!(commands(&tool), [("tool", "tool")]);
}
