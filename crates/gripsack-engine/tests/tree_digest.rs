//! Spec: docs/spec/store.md
//!
//! The tree digest covers names, kinds, contents and link targets, and
//! nothing else.

mod support;

use gripsack_engine::port::{Fs, FsRead, MemDir, MemFs, Permissions};
use gripsack_engine::store::Sha256;
use gripsack_engine::store::tree::{Entry, Node, TAG, digest, digest_of, entries};
use sha2::{Digest as _, Sha256 as Hasher};
use std::collections::BTreeSet;
use std::path::Path;
use support::name;

fn file(path: &str, content: &[u8]) -> Entry {
    Entry {
        path: path.into(),
        node: Node::File {
            executable: false,
            content: Sha256::of(content),
        },
    }
}

fn command(path: &str, content: &[u8]) -> Entry {
    Entry {
        path: path.into(),
        node: Node::File {
            executable: true,
            content: Sha256::of(content),
        },
    }
}

fn link(path: &str, target: &str) -> Entry {
    Entry {
        path: path.into(),
        node: Node::Link {
            target: target.into(),
        },
    }
}

fn empty(path: &str) -> Entry {
    Entry {
        path: path.into(),
        node: Node::EmptyDir,
    }
}

fn base() -> Vec<Entry> {
    vec![
        command("bin/tool", b"tool"),
        link("bin/t", "tool"),
        file("share/doc.txt", b"doc"),
        empty("var"),
    ]
}

/// `base` with the entry at `index` replaced.
fn with(index: usize, entry: Entry) -> Vec<Entry> {
    let mut entries = base();
    entries[index] = entry;
    entries
}

/// A tree on a filesystem: `(path, mode, content)` files in the order
/// given, below directories that get the mode `dir_mode` at the end.
fn written(files: &[(&str, u32, &[u8])], dir_mode: u32) -> (MemFs, MemDir) {
    let fs = MemFs::new();
    let root = fs.root().unwrap();
    let mut directories = Vec::new();
    for (path, mode, content) in files {
        let mut dir = root;
        let mut parts: Vec<&str> = path.split('/').collect();
        let last = name(parts.pop().unwrap());
        for part in parts {
            if fs
                .create_dir(&dir, &name(part), Permissions::new(0o700))
                .is_ok()
            {
                directories.push(fs.open_dir(&dir, &name(part)).unwrap());
            }
            dir = fs.open_dir(&dir, &name(part)).unwrap();
        }
        let mut file = fs
            .create_file(&dir, &last, Permissions::new(*mode))
            .unwrap();
        fs.write(&mut file, content).unwrap();
    }
    for dir in directories {
        fs.set_dir_mode(&dir, Permissions::new(dir_mode)).unwrap();
    }
    (fs, root)
}

// claim: STORE-7
#[test]
fn properties() {
    let digest_base = digest_of(base());

    // Not with the order of the entries.
    let mut reversed = base();
    reversed.reverse();
    assert_eq!(digest_of(reversed), digest_base);
    let mut rotated = base();
    rotated.rotate_left(1);
    assert_eq!(digest_of(rotated), digest_base);

    // With any name, any kind, any content and any link target: every one
    // of these is another tree, and no two of them are the same tree.
    let variants = [
        base(),
        with(0, command("bin/tool2", b"tool")),
        with(0, command("sbin/tool", b"tool")),
        with(0, file("bin/tool", b"tool")),
        with(0, link("bin/tool", "tool")),
        with(0, empty("bin/tool")),
        with(0, command("bin/tool", b"tool!")),
        with(1, link("bin/t", "tool2")),
        with(1, link("bin/u", "tool")),
        with(1, file("bin/t", b"tool")),
        with(2, file("share/doc.txt", b"")),
        with(2, command("share/doc.txt", b"doc")),
        with(3, empty("opt")),
        with(3, file("var", b"")),
        base().into_iter().take(3).collect(),
        base().into_iter().chain([empty("tmp")]).collect(),
        // Where a path ends and a target begins is part of the digest.
        vec![link("a", "bc")],
        vec![link("ab", "c")],
        vec![file("a", b""), file("b", b"")],
        vec![file("a", b"")],
        Vec::new(),
    ];
    let digests: BTreeSet<Sha256> = variants.iter().cloned().map(digest_of).collect();
    assert_eq!(digests.len(), variants.len());

    // The form, written out once: the tag, then per entry its kind, its
    // path and what the kind adds; a length is eight bytes, little-endian.
    let mut hasher = Hasher::new();
    hasher.update(b"gripsack-tree-v1\0");
    hasher.update(b"l");
    hasher.update(1u64.to_le_bytes());
    hasher.update(b"a");
    hasher.update(2u64.to_le_bytes());
    hasher.update(b"bc");
    hasher.update(b"d");
    hasher.update(1u64.to_le_bytes());
    hasher.update(b"e");
    hasher.update(b"x");
    hasher.update(1u64.to_le_bytes());
    hasher.update(b"f");
    hasher.update(Sha256::of(b"tool").as_bytes());
    let written_out = Sha256::from_bytes(hasher.finalize().into());
    let tree = vec![command("f", b"tool"), empty("e"), link("a", "bc")];
    assert_eq!(digest_of(tree), written_out);
    assert_eq!(TAG, b"gripsack-tree-v1\0");

    // The tag keeps a tree apart from the bytes of a file.
    assert_ne!(digest_of(Vec::new()), Sha256::of(b""));
    assert_ne!(digest_of(vec![file("a", b"a")]), Sha256::of(b"a"));

    // Read from a filesystem: not with the order of creation, and of the
    // permission bits only with whether one of them is an execute bit.
    let plain: [&[(&str, u32, &[u8])]; 4] = [
        &[("bin/tool", 0o755, b"tool"), ("doc.txt", 0o644, b"doc")],
        &[("doc.txt", 0o600, b"doc"), ("bin/tool", 0o700, b"tool")],
        &[("bin/tool", 0o4511, b"tool"), ("doc.txt", 0o664, b"doc")],
        &[("doc.txt", 0o444, b"doc"), ("bin/tool", 0o010, b"tool")],
    ];
    let expected = digest_of(vec![command("bin/tool", b"tool"), file("doc.txt", b"doc")]);
    for (files, dir_mode) in plain.iter().zip([0o755, 0o700, 0o555, 0o775]) {
        let (fs, root) = written(files, dir_mode);
        assert_eq!(digest(&fs, &root).unwrap(), expected, "{files:?}");
    }
    let (fs, root) = written(
        &[("bin/tool", 0o644, b"tool"), ("doc.txt", 0o644, b"doc")],
        0o755,
    );
    assert_ne!(digest(&fs, &root).unwrap(), expected);

    // A directory is in the digest only when nothing is below it, and a
    // link is its target, never what the target names.
    let (fs, root) = written(&[("a/b/f", 0o644, b"f")], 0o755);
    fs.create_dir(&root, &name("e"), Permissions::new(0o755))
        .unwrap();
    fs.symlink(&root, &name("l"), Path::new("a/b/f")).unwrap();
    let mut found = entries(&fs, &root).unwrap();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(found, [file("a/b/f", b"f"), empty("e"), link("l", "a/b/f")]);
}
