//! Spec: docs/spec/store.md

use super::*;
use crate::port::{FsRead, MemDir, MemFs, MemSpool, Name, ObjectKind};
use std::io::{Cursor, Write};

/// A sandbox with a sentinel next to the payload directory `out`.
struct Sandbox {
    fs: MemFs,
    root: MemDir,
    out: MemDir,
}

impl Sandbox {
    fn new() -> Self {
        let fs = MemFs::new();
        let root = fs.root().unwrap();
        let sentinel = Name::new("sentinel").unwrap();
        let mut file = fs
            .create_file(&root, &sentinel, Permissions::new(0o600))
            .unwrap();
        fs.write(&mut file, b"outside").unwrap();
        fs.create_dir(&root, &Name::new("out").unwrap(), Permissions::new(0o755))
            .unwrap();
        let out = fs.open_dir(&root, &Name::new("out").unwrap()).unwrap();
        Self { fs, root, out }
    }

    fn unpack(&self, bytes: &[u8], name: &str, limits: FetchLimits) -> Result<(), UnpackError> {
        unpack(
            &self.fs,
            &self.out,
            &MemSpool::new(),
            &mut Cursor::new(bytes.to_vec()),
            name,
            limits,
        )
        .map(drop)
    }

    /// Resolve `path` below the payload directory without following links.
    fn at(&self, path: &str) -> Option<(MemDir, Name)> {
        let mut parts: Vec<&str> = path.split('/').collect();
        let last = Name::new(parts.pop()?).unwrap();
        let mut dir = self
            .fs
            .open_dir(&self.root, &Name::new("out").unwrap())
            .unwrap();
        for part in parts {
            dir = self.fs.open_dir(&dir, &Name::new(part).unwrap()).ok()?;
        }
        Some((dir, last))
    }

    fn read(&self, path: &str) -> Vec<u8> {
        let (dir, name) = self.at(path).unwrap();
        self.fs.read(&dir, &name).unwrap()
    }

    fn mode(&self, path: &str) -> u32 {
        let (dir, name) = self.at(path).unwrap();
        self.fs.metadata(&dir, &name).unwrap().permissions.bits()
    }

    fn exists(&self, path: &str) -> bool {
        self.at(path)
            .is_some_and(|(dir, name)| self.fs.metadata(&dir, &name).is_ok())
    }

    fn payload_is_empty(&self) -> bool {
        self.fs.read_dir(&self.out).unwrap().is_empty()
    }

    /// The sandbox root holds exactly the sentinel and the payload directory.
    fn nothing_escaped(&self) -> bool {
        let names: Vec<String> = self
            .fs
            .read_dir(&self.root)
            .unwrap()
            .iter()
            .map(|name| name.as_os_str().to_string_lossy().into_owned())
            .collect();
        names == ["out", "sentinel"]
            && self
                .fs
                .read(&self.root, &Name::new("sentinel").unwrap())
                .unwrap()
                == b"outside"
    }
}

fn tar_entries(names: &[&str]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    for name in names {
        let mut header = ::tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        let bytes = name.as_bytes();
        header.as_old_mut().name[..bytes.len()].copy_from_slice(bytes);
        header.set_cksum();
        builder.append(&header, &b"x"[..]).unwrap();
    }
    builder.into_inner().unwrap()
}

#[test]
fn tar_with_missing_body_or_padding_is_still_refused() {
    let bytes = tar_entries(&["doc"]);
    // A Cursor permits a successful seek to the next header even beyond
    // EOF. A one-byte member needs both its byte and the following padding.
    for (len, expected) in [
        (512, "tar entry size changed during extraction"),
        (513, "unexpected EOF during skip"),
    ] {
        let err = Sandbox::new()
            .unpack(&bytes[..len], "one.tar", FetchLimits::default())
            .unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
    }
}

#[test]
fn short_reads_deliver_the_tar_body_once() {
    struct Short {
        bytes: Cursor<Vec<u8>>,
        body_end: u64,
        body_read: u64,
    }
    impl Seek for Short {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.bytes.seek(pos)
        }
    }
    impl Read for Short {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let start = self.bytes.position();
            let limit = out.len().min(37);
            let n = self.bytes.read(&mut out[..limit])?;
            self.body_read += self
                .bytes
                .position()
                .min(self.body_end)
                .saturating_sub(start.max(512));
            Ok(n)
        }
    }
    let data = vec![b'z'; 8193];
    let mut tar = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o755);
    tar.append_data(&mut header, "tool", &data[..]).unwrap();
    let mut input = Short {
        bytes: Cursor::new(tar.into_inner().unwrap()),
        body_end: 512 + data.len() as u64,
        body_read: 0,
    };
    let s = Sandbox::new();
    assert_eq!(
        unpack(
            &s.fs,
            &s.out,
            &MemSpool::new(),
            &mut input,
            "one.tar",
            FetchLimits::default()
        )
        .unwrap(),
        Payload::Archive
    );
    assert_eq!(s.read("tool"), data);
    assert_eq!(s.mode("tool"), 0o755);
    assert_eq!(input.body_read, data.len() as u64);
}

/// The header of a 64-bit little-endian `ET_EXEC` for x86_64 with no
/// program headers: the least a file needs to be an ELF executable.
fn elf_executable() -> Vec<u8> {
    let mut bytes = vec![0u8; 0x40];
    bytes[0..4].copy_from_slice(b"\x7fELF");
    bytes[4] = 2;
    bytes[5] = 1;
    bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
    bytes[0x18..0x20].copy_from_slice(&0x400u64.to_le_bytes());
    bytes[0x20..0x28].copy_from_slice(&0x40u64.to_le_bytes());
    bytes[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
    bytes
}

#[test]
fn bare_and_compressed_binaries_preserve_executability() {
    let sandbox = Sandbox::new();
    let binary = &elf_executable();
    sandbox
        .unpack(binary, "bare", FetchLimits::default())
        .unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(binary).unwrap();
    sandbox
        .unpack(
            &encoder.finish().unwrap(),
            "tool.gz",
            FetchLimits::default(),
        )
        .unwrap();
    assert_eq!(&sandbox.read("tool"), binary);
    assert_eq!(sandbox.mode("tool"), 0o755);
    assert_eq!(sandbox.mode("bare"), 0o755);
    // A script is executable too; the magic of an ELF file alone, or of a
    // program for another system, is not (docs/spec/select.md, `TREE-5`).
    for (name, bytes, mode) in [
        ("script", &b"#!/bin/sh\n"[..], 0o755),
        ("magic", b"\x7fELF fake binary", 0o644),
        ("macho", b"\xcf\xfa\xed\xfe\x07\x00\x00\x01", 0o644),
    ] {
        sandbox.unpack(bytes, name, FetchLimits::default()).unwrap();
        assert_eq!(sandbox.mode(name), mode, "{name}");
    }
}

#[test]
fn a_bare_non_executable_payload_is_not_executable() {
    let sandbox = Sandbox::new();
    sandbox
        .unpack(b"just text", "notes.txt", FetchLimits::default())
        .unwrap();
    assert_eq!(sandbox.mode("notes.txt"), 0o644);
}

#[test]
fn a_bare_name_cannot_be_a_path() {
    let sandbox = Sandbox::new();
    let result = sandbox.unpack(b"x", "a/b", FetchLimits::default());
    assert!(matches!(result, Err(UnpackError::UnsafeArchive { .. })));
    assert!(sandbox.payload_is_empty());
}

#[test]
fn xz_tar_extracts_without_a_payload_buffer() {
    let sandbox = Sandbox::new();
    let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 6);
    encoder.write_all(&tar_entries(&["dir/file"])).unwrap();
    sandbox
        .unpack(
            &encoder.finish().unwrap(),
            "archive.tar.xz",
            FetchLimits::default(),
        )
        .unwrap();
    assert_eq!(sandbox.read("dir/file"), b"x");
}

#[test]
fn traversal_is_rejected_before_tar_materialization() {
    let sandbox = Sandbox::new();
    let result = sandbox.unpack(
        &tar_entries(&["ok", "../escape"]),
        "archive.tar",
        FetchLimits::default(),
    );
    assert!(matches!(result, Err(UnpackError::UnsafeArchive { .. })));
    assert!(sandbox.nothing_escaped());
    assert!(!sandbox.exists("ok"));
}

#[test]
fn absolute_tar_entries_are_rejected() {
    let sandbox = Sandbox::new();
    let result = sandbox.unpack(
        &tar_entries(&["/etc/passwd"]),
        "archive.tar",
        FetchLimits::default(),
    );
    assert!(matches!(result, Err(UnpackError::UnsafeArchive { .. })));
    assert!(sandbox.payload_is_empty());
}

#[test]
fn setuid_setgid_and_sticky_bits_are_dropped() {
    let mut builder = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o4755);
    header.set_cksum();
    builder.append_data(&mut header, "suid", &b"x"[..]).unwrap();
    let tar = builder.into_inner().unwrap();
    let sandbox = Sandbox::new();
    sandbox
        .unpack(&tar, "a.tar", FetchLimits::default())
        .unwrap();
    assert_eq!(sandbox.mode("suid"), 0o755);

    let mut writer = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(
            "suid",
            ::zip::write::SimpleFileOptions::default()
                .compression_method(::zip::CompressionMethod::Stored)
                .unix_permissions(0o6755),
        )
        .unwrap();
    writer.write_all(b"x").unwrap();
    let zip = writer.finish().unwrap().into_inner();
    let sandbox = Sandbox::new();
    sandbox
        .unpack(&zip, "a.zip", FetchLimits::default())
        .unwrap();
    assert_eq!(sandbox.mode("suid"), 0o755);
}

#[test]
fn decompressed_limit_is_checked_on_actual_bytes() {
    let sandbox = Sandbox::new();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&vec![0; 256 * 1024]).unwrap();
    let limits = FetchLimits {
        expanded_bytes: std::num::NonZeroU64::new(1024).unwrap(),
        ..FetchLimits::default()
    };
    let result = sandbox.unpack(&encoder.finish().unwrap(), "data.gz", limits);
    assert!(matches!(result, Err(UnpackError::PayloadTooLarge { .. })));
    assert!(sandbox.payload_is_empty());
}

fn zip_bytes(names: &[&str]) -> Vec<u8> {
    let mut writer = ::zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in names {
        writer
            .start_file(
                *name,
                ::zip::write::SimpleFileOptions::default()
                    .compression_method(::zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(b"payload").unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn zip_utf8_and_cp437_names_retain_safe_relative_paths() {
    let sandbox = Sandbox::new();
    let mut bytes = zip_bytes(&["utf8/café", "cp437/cafX"]);
    // Both local and central-directory names use the same one-byte CP437 é.
    for offset in 0..=bytes.len() - 10 {
        if &bytes[offset..offset + 10] == b"cp437/cafX" {
            bytes[offset + 9] = 0x82;
        }
    }
    sandbox
        .unpack(&bytes, "archive.zip", FetchLimits::default())
        .unwrap();
    for name in ["utf8/café", "cp437/café"] {
        assert_eq!(sandbox.read(name), b"payload");
    }
}

#[test]
fn malformed_zip_names_are_rejected_before_materialization() {
    for name in [b"../escape123", b"/absolute123", b"dir\\escape12"] {
        let sandbox = Sandbox::new();
        let mut bytes = zip_bytes(&["ok", "unsafe-nameX"]);
        // Patch both headers so the ZIP writer cannot sanitize the fixture.
        for offset in 0..=bytes.len() - name.len() {
            if &bytes[offset..offset + name.len()] == b"unsafe-nameX" {
                bytes[offset..offset + name.len()].copy_from_slice(name);
            }
        }
        assert!(matches!(
            sandbox.unpack(&bytes, "archive.zip", FetchLimits::default()),
            Err(UnpackError::UnsafeArchive { .. })
        ));
        assert!(sandbox.payload_is_empty());
        assert!(sandbox.nothing_escaped());
    }
}

#[test]
fn zip_entry_budget_precedes_directory_allocation() {
    let sandbox = Sandbox::new();
    let limits = FetchLimits {
        archive_entries: std::num::NonZeroUsize::new(1).unwrap(),
        ..FetchLimits::default()
    };
    let result = sandbox.unpack(&zip_bytes(&["one", "two"]), "archive.zip", limits);
    assert!(matches!(result, Err(UnpackError::TooManyEntries { .. })));
    assert!(!sandbox.exists("one"));
}

#[test]
fn zip_crc_cannot_be_bypassed_by_raw_stream_decoding() {
    let sandbox = Sandbox::new();
    let mut bytes = zip_bytes(&["file"]);
    let central = bytes
        .windows(4)
        .position(|bytes| bytes == b"PK\x01\x02")
        .unwrap();
    bytes[central + 16..central + 20].fill(0);
    assert!(matches!(
        sandbox.unpack(&bytes, "archive.zip", FetchLimits::default()),
        Err(UnpackError::UnsafeArchive { .. })
    ));
}

#[test]
fn aggregate_tar_path_metadata_is_bounded_before_extraction() {
    let sandbox = Sandbox::new();
    let names: Vec<String> = (0..64)
        .map(|index| format!("directory/file-{index}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let limits = FetchLimits {
        decoder_bytes: std::num::NonZeroU64::new(8192).unwrap(),
        ..FetchLimits::default()
    };
    assert!(matches!(
        sandbox.unpack(&tar_entries(&names), "archive.tar", limits),
        Err(UnpackError::PayloadTooLarge { .. })
    ));
    assert!(sandbox.payload_is_empty());
}

fn tar_symlink(builder: &mut ::tar::Builder<Vec<u8>>, name: &str, target: &str) {
    let mut header = ::tar::Header::new_gnu();
    header.set_entry_type(::tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    header.set_link_name(target).unwrap();
    header.set_cksum();
    builder.append_data(&mut header, name, &[][..]).unwrap();
}

fn tar_dir(builder: &mut ::tar::Builder<Vec<u8>>, name: &str) {
    let mut dir = ::tar::Header::new_gnu();
    dir.set_entry_type(::tar::EntryType::Directory);
    dir.set_size(0);
    dir.set_mode(0o755);
    dir.set_cksum();
    builder.append_data(&mut dir, name, &[][..]).unwrap();
}

#[test]
fn tar_composed_links_cannot_escape_the_payload_root_in_either_order() {
    for reverse in [false, true] {
        let sandbox = Sandbox::new();
        let mut builder = ::tar::Builder::new(Vec::new());
        tar_dir(&mut builder, "d");
        let mut links = [("d/up", ".."), ("leak", "d/up/../sentinel")];
        if reverse {
            links.reverse();
        }
        for (name, target) in links {
            tar_symlink(&mut builder, name, target);
        }
        let archive = builder.into_inner().unwrap();
        let result = sandbox.unpack(&archive, "links.tar", FetchLimits::default());
        assert!(
            matches!(result, Err(UnpackError::UnsafeArchive { .. })),
            "{result:?}"
        );
        assert!(
            sandbox.payload_is_empty(),
            "graph admission must precede any payload writes"
        );
        assert!(sandbox.nothing_escaped());
    }
}

#[test]
fn zip_composed_links_cannot_escape_the_payload_root_in_either_order() {
    for reverse in [false, true] {
        let sandbox = Sandbox::new();
        let mut writer = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = ::zip::write::SimpleFileOptions::default()
            .compression_method(::zip::CompressionMethod::Stored);
        writer.add_directory("d/", options).unwrap();
        let mut links = [("d/up", ".."), ("leak", "d/up/../sentinel")];
        if reverse {
            links.reverse();
        }
        for (name, target) in links {
            writer.add_symlink(name, target, options).unwrap();
        }
        let archive = writer.finish().unwrap().into_inner();
        let result = sandbox.unpack(&archive, "links.zip", FetchLimits::default());
        assert!(
            matches!(result, Err(UnpackError::UnsafeArchive { .. })),
            "{result:?}"
        );
        assert!(
            sandbox.payload_is_empty(),
            "graph admission must precede any payload writes"
        );
        assert!(sandbox.nothing_escaped());
    }
}

#[test]
fn forward_and_composed_internal_links_are_created_as_links_in_tar_and_zip() {
    let mut tar = ::tar::Builder::new(Vec::new());
    tar_dir(&mut tar, "d");
    tar_symlink(&mut tar, "inside", "d/up/item");
    tar_symlink(&mut tar, "d/up", "..");
    let mut header = ::tar::Header::new_gnu();
    header.set_size(7);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "item", &b"payload"[..])
        .unwrap();
    let tar_bytes = tar.into_inner().unwrap();

    let mut zip = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Stored);
    zip.add_directory("d/", options).unwrap();
    zip.add_symlink("inside", "d/up/item", options).unwrap();
    zip.add_symlink("d/up", "..", options).unwrap();
    zip.start_file("item", options).unwrap();
    zip.write_all(b"payload").unwrap();
    let zip_bytes = zip.finish().unwrap().into_inner();

    for (name, bytes) in [("safe.tar", tar_bytes), ("safe.zip", zip_bytes)] {
        let sandbox = Sandbox::new();
        sandbox
            .unpack(&bytes, name, FetchLimits::default())
            .unwrap();
        assert_eq!(sandbox.read("item"), b"payload");
        let (dir, link) = sandbox.at("inside").unwrap();
        let meta = sandbox.fs.metadata(&dir, &link).unwrap();
        assert_eq!(meta.kind, ObjectKind::Symlink);
        assert_eq!(
            sandbox.fs.read_link(&dir, &link).unwrap(),
            Path::new("d/up/item")
        );
        let (dir, link) = sandbox.at("d/up").unwrap();
        assert_eq!(sandbox.fs.read_link(&dir, &link).unwrap(), Path::new(".."));
    }
}

#[test]
fn tar_hardlink_before_its_file_is_a_copy_of_the_target() {
    let mut tar = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_entry_type(::tar::EntryType::Link);
    header.set_link_name("target").unwrap();
    header.set_size(0);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "early", &[][..]).unwrap();
    let mut header = ::tar::Header::new_gnu();
    header.set_size(7);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, "target", &b"payload"[..])
        .unwrap();
    let sandbox = Sandbox::new();
    sandbox
        .unpack(
            &tar.into_inner().unwrap(),
            "hard.tar",
            FetchLimits::default(),
        )
        .unwrap();
    assert_eq!(sandbox.read("early"), b"payload");
    assert_eq!(sandbox.mode("early"), 0o755);
}

#[test]
fn a_hard_link_to_a_missing_or_non_regular_target_is_rejected() {
    let mut tar = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_entry_type(::tar::EntryType::Link);
    header.set_link_name("absent").unwrap();
    header.set_size(0);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "early", &[][..]).unwrap();
    let sandbox = Sandbox::new();
    assert!(matches!(
        sandbox.unpack(
            &tar.into_inner().unwrap(),
            "hard.tar",
            FetchLimits::default()
        ),
        Err(UnpackError::UnsafeArchive { .. })
    ));
    assert!(sandbox.payload_is_empty());
}

#[test]
fn both_conda_formats_preserve_a_link_to_another_packages_file() {
    let mut files = ::tar::Builder::new(Vec::new());
    tar_symlink(&mut files, "lib/libgomp.so.1", "libgomp.so.1.0.0");
    let files = files.into_inner().unwrap();
    let mut legacy = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    legacy.write_all(&files).unwrap();

    let mut modern = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
    let info = tar_entries(&["info/index.json"]);
    let stored = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Stored);
    for (name, tar) in [("info-p.tar.zst", &info), ("pkg-p.tar.zst", &files)] {
        modern.start_file(name, stored).unwrap();
        zstd::stream::copy_encode(tar.as_slice(), &mut modern, 1).unwrap();
    }

    for (name, bytes) in [
        ("p.tar.bz2", legacy.finish().unwrap()),
        ("p.conda", modern.finish().unwrap().into_inner()),
    ] {
        let sandbox = Sandbox::new();
        unpack_conda(
            &sandbox.fs,
            &sandbox.out,
            &MemSpool::new(),
            &mut Cursor::new(bytes),
            name,
            FetchLimits::default(),
        )
        .unwrap();
        let (dir, link) = sandbox.at("lib/libgomp.so.1").unwrap();
        assert_eq!(
            sandbox.fs.read_link(&dir, &link).unwrap(),
            Path::new("libgomp.so.1.0.0"),
            "{name}"
        );
    }
}

#[test]
fn conda_still_requires_a_hard_link_to_name_a_local_regular_file() {
    let mut tar = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_entry_type(::tar::EntryType::Link);
    header.set_size(0);
    header.set_mode(0o644);
    tar.append_link(&mut header, "early", "absent").unwrap();
    let sandbox = Sandbox::new();
    let result = tar::extract(
        &paths::Root::new(&sandbox.fs, &sandbox.out),
        &mut [Cursor::new(tar.into_inner().unwrap())],
        FetchLimits::default(),
        links::Scope::CondaPackage,
        &mut paths::TreeRecorder::default(),
    );
    assert!(matches!(result, Err(UnpackError::UnsafeArchive { .. })));
    assert!(sandbox.payload_is_empty());
}

#[test]
fn conda_admission_continues_past_an_unknown_target_component() {
    for target in ["missing/../../outside", "missing/../file/child"] {
        let mut tar = ::tar::Builder::new(Vec::new());
        tar_symlink(&mut tar, "link", target);
        let info = tar_entries(&["file"]);
        let sandbox = Sandbox::new();
        let result = tar::extract(
            &paths::Root::new(&sandbox.fs, &sandbox.out),
            &mut [Cursor::new(tar.into_inner().unwrap()), Cursor::new(info)],
            FetchLimits::default(),
            links::Scope::CondaPackage,
            &mut paths::TreeRecorder::default(),
        );
        assert!(
            matches!(result, Err(UnpackError::UnsafeArchive { .. })),
            "{target}: {result:?}"
        );
        assert!(sandbox.payload_is_empty());
    }
}

#[test]
fn an_archive_cannot_write_through_a_link_it_created_earlier() {
    // A symlink named `d` followed by `d/file`: the graph rejects nesting
    // beneath a non-directory before anything is written.
    let mut tar = ::tar::Builder::new(Vec::new());
    tar_symlink(&mut tar, "d", ".");
    let mut header = ::tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "d/file", &b"x"[..]).unwrap();
    let sandbox = Sandbox::new();
    assert!(matches!(
        sandbox.unpack(&tar.into_inner().unwrap(), "t.tar", FetchLimits::default()),
        Err(UnpackError::UnsafeArchive { .. })
    ));
    assert!(sandbox.payload_is_empty());
    assert!(sandbox.nothing_escaped());
}

#[test]
fn an_existing_symlink_ancestor_is_refused_by_the_capability_walk() {
    let sandbox = Sandbox::new();
    sandbox
        .fs
        .symlink(&sandbox.out, &Name::new("d").unwrap(), Path::new(".."))
        .unwrap();
    let result = sandbox.unpack(&tar_entries(&["d/file"]), "t.tar", FetchLimits::default());
    assert!(matches!(result, Err(UnpackError::UnsafeArchive { .. })));
    assert!(sandbox.nothing_escaped());
}

#[test]
fn an_existing_name_is_never_replaced() {
    let sandbox = Sandbox::new();
    sandbox
        .unpack(&tar_entries(&["file"]), "a.tar", FetchLimits::default())
        .unwrap();
    let result = sandbox.unpack(&tar_entries(&["file"]), "b.tar", FetchLimits::default());
    assert!(matches!(result, Err(UnpackError::UnsafeArchive { .. })));
}

#[test]
fn link_cycles_and_dangling_targets_reject_before_archive_materialization() {
    let mut zip = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = ::zip::write::SimpleFileOptions::default()
        .compression_method(::zip::CompressionMethod::Stored);
    zip.add_symlink("a", "b", options).unwrap();
    zip.add_symlink("b", "a", options).unwrap();
    let zip_bytes = zip.finish().unwrap().into_inner();
    let sandbox = Sandbox::new();
    assert!(matches!(
        sandbox.unpack(&zip_bytes, "cycle.zip", FetchLimits::default()),
        Err(UnpackError::UnsafeArchive { .. })
    ));
    assert!(sandbox.payload_is_empty());

    let mut tar = ::tar::Builder::new(Vec::new());
    tar_symlink(&mut tar, "dangling", "absent");
    let sandbox = Sandbox::new();
    assert!(matches!(
        sandbox.unpack(
            &tar.into_inner().unwrap(),
            "dangling.tar",
            FetchLimits::default()
        ),
        Err(UnpackError::UnsafeArchive { .. })
    ));
    assert!(sandbox.payload_is_empty());
}

#[test]
fn device_entries_are_unsupported() {
    let mut tar = ::tar::Builder::new(Vec::new());
    let mut header = ::tar::Header::new_gnu();
    header.set_entry_type(::tar::EntryType::Fifo);
    header.set_size(0);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "pipe", &[][..]).unwrap();
    let sandbox = Sandbox::new();
    assert!(matches!(
        sandbox.unpack(&tar.into_inner().unwrap(), "t.tar", FetchLimits::default()),
        Err(UnpackError::UnsafeArchive { .. })
    ));
}

/// Hostile bytes of every kind return within bounds: an error, never a panic.
/// claim: STORE-4
#[test]
fn garbage_returns_an_error_or_a_payload() {
    for bytes in [
        &b""[..],
        b"PK\x03\x04 not really a zip",
        b"\x1f\x8b not gzip",
        b"\xfd7zXZ\x00 not xz",
        &[0u8; 512][..],
    ] {
        let sandbox = Sandbox::new();
        let _ = sandbox.unpack(bytes, "x.bin", FetchLimits::default());
        assert!(sandbox.nothing_escaped());
    }
}
