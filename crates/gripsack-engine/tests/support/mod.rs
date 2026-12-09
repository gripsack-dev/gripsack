//! Spec: docs/spec/store.md
//!
//! What the store's tests share: a state directory on a `MemFs`, archives
//! to serve, one fetch with the fakes, and the check every crash image must
//! pass.
#![allow(dead_code, reason = "each test crate uses a different subset")]

use gripsack_engine::fetch::download::Fetch;
use gripsack_engine::fetch::limits::FetchLimits;
use gripsack_engine::fetch::{FetchCaps, fetch, fetch_stripped};
use gripsack_engine::port::{FsRead, MemDir, MemFs, MemNet, MemSpool, Name, ObjectKind};
use gripsack_engine::store::{Home, Sha256, StoreError, open_home, tree};
use std::io;
use std::time::Duration;

pub const URL: &str = "https://github.com/o/r/releases/download/v1/tool.tar";

pub fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// The state directory `state` of the root, made when it is missing.
pub fn home(fs: &MemFs) -> Result<Home<MemDir>, StoreError> {
    open_home(fs, &fs.root()?, &name("state"))
}

pub enum Item {
    File(&'static str, &'static [u8], u32),
    Link(&'static str, &'static str),
    Dir(&'static str, u32),
}

pub fn tarball(items: &[Item]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for item in items {
        let mut header = tar::Header::new_gnu();
        match *item {
            Item::File(path, bytes, mode) => {
                header.set_size(bytes.len() as u64);
                header.set_mode(mode);
                builder.append_data(&mut header, path, bytes).unwrap();
            }
            Item::Link(path, target) => {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                builder.append_link(&mut header, path, target).unwrap();
            }
            Item::Dir(path, mode) => {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(mode);
                builder.append_data(&mut header, path, io::empty()).unwrap();
            }
        }
    }
    builder.into_inner().unwrap()
}

/// A tool as releases ship one: a command, a link to it, a file beside
/// them, and modes the store does not keep.
pub fn tool() -> Vec<u8> {
    tarball(&[
        Item::File("bin/tool", b"#!/bin/sh\necho tool\n", 0o4775),
        Item::Link("bin/t", "tool"),
        Item::File("README", b"read me\n", 0o600),
    ])
}

pub fn request(body: &[u8]) -> Fetch {
    Fetch::direct(URL, Sha256::of(body))
}

/// One fetch with the fakes and the default limits.
pub fn fetch_in(
    fs: &MemFs,
    net: &MemNet,
    home: &Home<MemDir>,
    request: &Fetch,
    tree: Option<&Sha256>,
) -> Result<Sha256, StoreError> {
    let caps = FetchCaps {
        fs,
        net,
        spool: &MemSpool::new(),
        home,
        limits: FetchLimits::default(),
        time: Duration::from_secs(60),
        mirrors: &[],
    };
    fetch(request, tree, &caps)
}

/// One fetch of a tree the lock records with `strip`.
pub fn fetch_stripped_in(
    fs: &MemFs,
    net: &MemNet,
    home: &Home<MemDir>,
    request: &Fetch,
    strip: u32,
    tree: Option<&Sha256>,
) -> Result<Sha256, StoreError> {
    let caps = FetchCaps {
        fs,
        net,
        spool: &MemSpool::new(),
        home,
        limits: FetchLimits::default(),
        time: Duration::from_secs(60),
        mirrors: &[],
    };
    fetch_stripped(request, strip, tree, &caps, Default::default())
}

/// `state/DIR` without making anything; none when it is not there.
fn state_dir(fs: &MemFs, dir: &str) -> Option<MemDir> {
    let root = fs.root().unwrap();
    let state = fs.open_dir(&root, &name("state")).ok()?;
    fs.open_dir(&state, &name(dir)).ok()
}

/// The names under `store/`.
pub fn objects(fs: &MemFs) -> Vec<String> {
    names(fs, "store")
}

/// The names under `staging/`.
pub fn staged(fs: &MemFs) -> Vec<String> {
    names(fs, "staging")
}

fn names(fs: &MemFs, dir: &str) -> Vec<String> {
    let names = state_dir(fs, dir).map(|dir| fs.read_dir(&dir).unwrap());
    let text = |name: Name| name.as_os_str().to_str().unwrap().to_owned();
    names.unwrap_or_default().into_iter().map(text).collect()
}

/// The mode of `path` below `store/`, such as `DIGEST/bin/tool`.
pub fn mode(fs: &MemFs, path: &str) -> u32 {
    let mut dir = state_dir(fs, "store").unwrap();
    let mut parts: Vec<&str> = path.split('/').collect();
    let last = name(parts.pop().unwrap());
    for part in parts {
        dir = fs.open_dir(&dir, &name(part)).unwrap();
    }
    fs.metadata(&dir, &last).unwrap().permissions.bits()
}

/// Every file below `dir` is `0444` or `0555` and every directory `0555`.
fn sealed_below(fs: &MemFs, dir: &MemDir, path: &str) -> Result<(), String> {
    for entry in fs.read_dir(dir).unwrap() {
        let meta = fs.metadata(dir, &entry).unwrap();
        let bits = meta.permissions.bits();
        let at = format!("{path}/{entry:?}");
        match meta.kind {
            ObjectKind::File if bits == 0o444 || bits == 0o555 => {}
            ObjectKind::Dir if bits == 0o555 => {
                sealed_below(fs, &fs.open_dir(dir, &entry).unwrap(), &at)?;
            }
            ObjectKind::Symlink => {}
            _ => return Err(format!("{at} has mode {bits:04o}")),
        }
    }
    Ok(())
}

/// What `STORE-5` asks of a store at any moment: every name under `store/`
/// is a digest, the tree under it hashes to that digest, and it is sealed.
/// The root alone may still be on its way to `0555` (`0700`).
pub fn complete(fs: &MemFs) -> Result<(), String> {
    let Some(store) = state_dir(fs, "store") else {
        return Ok(());
    };
    for entry in fs.read_dir(&store).unwrap() {
        let text = entry.as_os_str().to_str().unwrap_or_default().to_owned();
        let digest = Sha256::from_hex(&text).ok_or(format!("store/{text} is not a digest"))?;
        let root = fs.open_dir(&store, &entry).map_err(|e| e.to_string())?;
        let actual = tree::digest(fs, &root).map_err(|e| e.to_string())?;
        if actual != digest {
            return Err(format!("store/{text} holds the tree {actual}"));
        }
        let bits = fs.metadata(&store, &entry).unwrap().permissions.bits();
        if bits != 0o555 && bits != 0o700 {
            return Err(format!("store/{text} has mode {bits:04o}"));
        }
        sealed_below(fs, &root, &text)?;
    }
    Ok(())
}

/// [`complete`], and the root of every object has its `0555` too.
pub fn finished(fs: &MemFs) -> Result<(), String> {
    complete(fs)?;
    match objects(fs).iter().find(|object| mode(fs, object) != 0o555) {
        Some(object) => Err(format!("the root of store/{object} is not 0555")),
        None => Ok(()),
    }
}

pub mod deploy;
pub mod env;
pub mod gc;
pub mod world;

/// The parts of the tests of a tool made of parts (#633): a bare font
/// and an archive, at their paths.
pub const FONT_URL: &str = "https://h.example/v2/Regular.ttf";
pub const PACKAGE_URL: &str = "https://h.example/pkg-1.0.tar";

pub fn font() -> Vec<u8> {
    b"\x00\x01\x00\x00 a font, not a program".to_vec()
}

pub fn package() -> Vec<u8> {
    tarball(&[
        Item::File("lib.typ", b"#let a = 1\n", 0o644),
        Item::File("doc/README", b"read me\n", 0o600),
    ])
}

pub fn part(path: &str, url: &str, body: &[u8]) -> gripsack_engine::fetch::parts::PartFetch {
    gripsack_engine::fetch::parts::PartFetch {
        path: path.split('/').map(name).collect(),
        fetch: Fetch::direct(url, Sha256::of(body)),
        strip: 0,
    }
}

/// The two parts, in the order given.
pub fn parts() -> Vec<gripsack_engine::fetch::parts::PartFetch> {
    vec![
        part("fonts/Regular.ttf", FONT_URL, &font()),
        part("packages/pkg", PACKAGE_URL, &package()),
    ]
}

/// One fetch of a tool made of parts with the fakes and the default limits.
pub fn parts_in(
    fs: &MemFs,
    net: &MemNet,
    home: &Home<MemDir>,
    parts: &[gripsack_engine::fetch::parts::PartFetch],
    tree: Option<&Sha256>,
) -> Result<Sha256, StoreError> {
    let caps = FetchCaps {
        fs,
        net,
        spool: &MemSpool::new(),
        home,
        limits: FetchLimits::default(),
        time: Duration::from_secs(60),
        mirrors: &[],
    };
    gripsack_engine::fetch::parts::fetch_parts(parts, tree, &caps, Default::default())
}
