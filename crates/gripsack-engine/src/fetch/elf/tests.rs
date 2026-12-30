//! Spec: docs/spec/store.md

use super::metadata::*;
use std::ffi::{OsStr, OsString};
use std::io::Cursor;

fn classify_bytes(bytes: &[u8]) -> Result<ExecutableMetadata, LayoutError> {
    classify(&mut Cursor::new(bytes.to_vec()))
}

#[test]
fn foreign_macho_magic_is_retained_only_for_rejection() {
    for magic in [
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
    ] {
        assert_eq!(
            classify_bytes(&magic).unwrap(),
            ExecutableMetadata {
                format: Some(ExecutableFormat::MachO),
                ..ExecutableMetadata::default()
            }
        );
    }
}

fn elf64(phdrs: &[(u32, u64, u64, u64)], dynamic: Option<&[u8]>) -> Vec<u8> {
    // (type, offset, vaddr, filesz) program headers at 0x40; optional
    // dynamic bytes appended after the table.
    let mut bytes = vec![0u8; 0x40];
    bytes[0..4].copy_from_slice(b"\x7fELF");
    bytes[4] = 2; // 64-bit
    bytes[5] = 1; // little-endian
    bytes[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    bytes[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86_64
    bytes[0x18..0x20].copy_from_slice(&0x400u64.to_le_bytes()); // e_entry
    bytes[0x20..0x28].copy_from_slice(&0x40u64.to_le_bytes());
    bytes[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
    bytes[0x38..0x3A].copy_from_slice(&(phdrs.len() as u16).to_le_bytes());
    for (kind, offset, vaddr, size) in phdrs {
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&offset.to_le_bytes());
        bytes.extend_from_slice(&vaddr.to_le_bytes());
        bytes.extend_from_slice(&vaddr.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
    }
    if let Some(segment) = dynamic {
        bytes.extend_from_slice(segment);
    }
    bytes
}

#[test]
fn static_elf_has_no_loader_or_libraries() {
    let bytes = elf64(&[(1, 0, 0x1000, 0x40)], None);
    let metadata = classify_bytes(&bytes).unwrap();
    assert_eq!(metadata.format, Some(ExecutableFormat::Elf));
    assert_eq!(metadata.arch, Some(ExecutableArch::X86_64));
    assert_eq!(metadata.endianness, Some(Endianness::Little));
    assert_eq!(metadata.object, Some(ObjectKind::SharedObject));
    assert!(metadata.has_entry_point);
    assert_eq!(metadata.interpreter, None);
    assert!(metadata.needed_libraries.is_empty());
}

#[test]
fn dynamic_elf_reports_loader_and_needed_libraries() {
    // PT_LOAD covers vaddr 0..0x1000 at offset 0; dynamic segment after it.
    // strtab at vaddr 0x800 → offset 0x800.
    let mut dynamic = Vec::new();
    dynamic.extend_from_slice(&5i64.to_le_bytes());
    dynamic.extend_from_slice(&0x800u64.to_le_bytes()); // DT_STRTAB
    dynamic.extend_from_slice(&1i64.to_le_bytes());
    dynamic.extend_from_slice(&1u64.to_le_bytes()); // DT_NEEDED offset 1
    dynamic.extend_from_slice(&15i64.to_le_bytes());
    dynamic.extend_from_slice(&11u64.to_le_bytes()); // DT_RPATH offset 11
    dynamic.extend_from_slice(&0i64.to_le_bytes());
    dynamic.extend_from_slice(&0u64.to_le_bytes()); // DT_NULL
    let dynamic_offset = 0x40 + 56 * 3;
    let mut bytes = elf64(
        &[
            (1, 0, 0, 0x1000),
            (3, 0x900, 0, 28),
            (2, dynamic_offset as u64, 0, dynamic.len() as u64),
        ],
        Some(&dynamic),
    );
    bytes.resize(0x800, 0);
    bytes.extend_from_slice(b"\0libc.so.6\0/opt/lib\0");
    bytes.resize(0x900, 0);
    bytes.extend_from_slice(b"/lib64/ld-linux-x86-64.so.2\0");
    let metadata = classify_bytes(&bytes).unwrap();
    assert_eq!(metadata.needed_libraries, vec![OsString::from("libc.so.6")]);
    assert_eq!(
        metadata.search_paths.rpaths,
        vec![OsString::from("/opt/lib")]
    );
    assert!(metadata.search_paths.runpaths.is_empty());
    let Some(Interpreter::Loader(loader)) = &metadata.interpreter else {
        panic!("expected loader: {:?}", metadata.interpreter);
    };
    assert_eq!(loader, &OsString::from("/lib64/ld-linux-x86-64.so.2"));
}

#[test]
fn elf_audit_and_filter_objects_cannot_escape_needed_inventory() {
    let name = OsString::from("outside.so");
    for (tag, expected) in [
        (
            0x6fff_fefb_i64,
            ElfLoaderExtension::DependencyAudit(name.clone()),
        ),
        (0x6fff_fefc, ElfLoaderExtension::Audit(name.clone())),
        (
            0x7fff_fffd,
            ElfLoaderExtension::AuxiliaryFilter(name.clone()),
        ),
        (0x7fff_ffff, ElfLoaderExtension::Filter(name.clone())),
    ] {
        let mut dynamic = Vec::new();
        for (tag, value) in [(5i64, 0x800u64), (tag, 1), (0, 0)] {
            dynamic.extend_from_slice(&tag.to_le_bytes());
            dynamic.extend_from_slice(&value.to_le_bytes());
        }
        let mut bytes = elf64(
            &[
                (1, 0, 0, 0x900),
                (2, 0x40 + 56 * 2, 0, dynamic.len() as u64),
            ],
            Some(&dynamic),
        );
        bytes.resize(0x800, 0);
        bytes.extend_from_slice(b"\0outside.so\0");
        let metadata = classify_bytes(&bytes).unwrap();
        assert!(metadata.needed_libraries.is_empty());
        assert_eq!(metadata.elf_loader_extensions, vec![expected]);
    }
}

#[test]
fn big_endian_and_non_entry_objects_are_reported() {
    let mut bytes = elf64(&[], None);
    bytes[5] = 2; // big-endian
    bytes[16..18].copy_from_slice(&1u16.to_be_bytes()); // ET_REL
    bytes[0x18..0x20].copy_from_slice(&0u64.to_be_bytes());
    let metadata = classify_bytes(&bytes).unwrap();
    assert_eq!(metadata.endianness, Some(Endianness::Big));
    assert_eq!(metadata.object, Some(ObjectKind::Relocatable));
    assert!(!metadata.has_entry_point);
}

#[test]
fn shebang_reports_program_and_argument() {
    let metadata = classify_bytes(b"#!/bin/sh -e\necho hi\n").unwrap();
    assert_eq!(metadata.format, Some(ExecutableFormat::Script));
    let Some(Interpreter::Shebang { program, argument }) = &metadata.interpreter else {
        panic!("expected shebang: {:?}", metadata.interpreter);
    };
    assert_eq!(program, &OsString::from("/bin/sh"));
    assert_eq!(argument.as_deref(), Some(OsStr::new("-e")));
}

#[test]
fn shebang_spacing_matches_kernel_interpreter_and_single_argument_rules() {
    let metadata = classify_bytes(b"#! \t/bin/sh \t-e  argument with spaces \t\n").unwrap();
    assert_eq!(
        metadata.interpreter,
        Some(Interpreter::Shebang {
            program: "/bin/sh".into(),
            argument: Some("-e  argument with spaces".into()),
        })
    );
    // CR is part of the interpreter name on Linux, not whitespace to erase.
    let metadata = classify_bytes(b"#!/bin/sh\r\n").unwrap();
    assert_eq!(
        metadata.interpreter,
        Some(Interpreter::Shebang {
            program: "/bin/sh\r".into(),
            argument: None
        })
    );
}

#[test]
fn truncated_and_unknown_inputs_fail_closed() {
    assert_eq!(classify_bytes(b"\x7fELF\x02"), Err(LayoutError::Truncated));
    assert_eq!(
        classify_bytes(b"plain text"),
        Err(LayoutError::UnsupportedFormat)
    );
    assert!(matches!(
        classify_bytes(b"#!"),
        Err(LayoutError::Malformed(_))
    ));
}

mod judgement {
    use super::super::*;
    use std::ffi::OsString;

    fn program() -> ExecutableMetadata {
        ExecutableMetadata {
            format: Some(ExecutableFormat::Elf),
            class: Some(WordClass::SixtyFour),
            arch: Some(ExecutableArch::X86_64),
            endianness: Some(Endianness::Little),
            object: Some(ObjectKind::Executable),
            has_entry_point: true,
            ..ExecutableMetadata::default()
        }
    }

    fn dynamic(loader: &str, needed: &[&str]) -> ExecutableMetadata {
        ExecutableMetadata {
            interpreter: Some(Interpreter::Loader(OsString::from(loader))),
            needed_libraries: needed.iter().map(OsString::from).collect(),
            ..program()
        }
    }

    #[test]
    fn loaders_name_their_abi() {
        assert_eq!(
            loader_abi("/lib64/ld-linux-x86-64.so.2".as_ref()),
            Some(Abi::Gnu)
        );
        assert_eq!(
            loader_abi("/lib/ld-musl-x86_64.so.1".as_ref()),
            Some(Abi::Musl)
        );
        assert_eq!(loader_abi("/tmp/ld.so".as_ref()), None);
    }

    #[test]
    fn a_static_image_has_no_abi_and_inert_path_tags() {
        let mut metadata = program();
        metadata.search_paths.runpaths = vec![OsString::from("/evil")];
        let facts = facts(&metadata).unwrap();
        assert_eq!(facts.abi, None);
        assert!(facts.runpaths.is_empty());
    }

    #[test]
    fn a_dynamic_image_takes_its_abi_from_the_loader() {
        let facts = facts(&dynamic("/lib64/ld-linux-x86-64.so.2", &["libc.so.6"])).unwrap();
        assert_eq!(facts.abi, Some(Abi::Gnu));
        assert_eq!(facts.needed, ["libc.so.6"]);
        let musl = self::facts(&dynamic(
            "/lib/ld-musl-x86_64.so.1",
            &["libc.musl-x86_64.so.1"],
        ));
        assert_eq!(musl.unwrap().abi, Some(Abi::Musl));
    }

    #[test]
    fn refusals_are_typed() {
        assert_eq!(
            facts(&dynamic("/tmp/ld.so", &["libc.so.6"])).unwrap_err(),
            ElfError::UnknownLoader(OsString::from("/tmp/ld.so"))
        );
        assert_eq!(
            facts(&dynamic("/lib64/ld-linux-x86-64.so.2", &["../x.so"])).unwrap_err(),
            ElfError::NeededNotAName
        );
        assert_eq!(
            facts(&dynamic("/lib64/ld-linux-x86-64.so.2", &["$ORIGIN"])).unwrap_err(),
            ElfError::NeededNotAName
        );
        let mut needs_no_loader = program();
        needs_no_loader.needed_libraries = vec![OsString::from("libc.so.6")];
        assert_eq!(facts(&needs_no_loader).unwrap_err(), ElfError::NoLoader);
        let mut audit = program();
        audit.elf_loader_extensions = vec![ElfLoaderExtension::Audit(OsString::from("x"))];
        assert_eq!(facts(&audit).unwrap_err(), ElfError::LoaderExtensions);
        let mut musl = dynamic("/lib/ld-musl-x86_64.so.1", &["libc.musl-x86_64.so.1"]);
        musl.search_paths.rpaths = vec![OsString::from("$ORIGIN/../lib")];
        assert_eq!(facts(&musl).unwrap_err(), ElfError::OriginPathsOnMusl);
    }

    #[test]
    fn headers_must_match_the_native_target() {
        assert!(header(&program(), true).is_ok());
        let mut other = program();
        other.arch = Some(ExecutableArch::Aarch64);
        assert_eq!(header(&other, true), Err(ElfError::NotNative));
        let mut big = program();
        big.endianness = Some(Endianness::Big);
        assert_eq!(header(&big, true), Err(ElfError::NotNative));
        let mut no_entry = program();
        no_entry.has_entry_point = false;
        assert_eq!(header(&no_entry, true), Err(ElfError::NotAProgram));
        let mut library = program();
        library.object = Some(ObjectKind::SharedObject);
        library.has_entry_point = false;
        assert!(header(&library, false).is_ok());
        assert_eq!(header(&program(), false), Err(ElfError::NotASharedObject));
    }

    #[test]
    fn only_origin_is_a_search_path_token() {
        let origin = Path::new("/pkg/bin");
        let entries = [OsString::from("$ORIGIN/../lib:${ORIGIN}:$ORIGIN/../lib")];
        assert_eq!(
            origin_paths(&entries, origin, false).unwrap(),
            [Path::new("/pkg/bin/../lib"), Path::new("/pkg/bin/")]
        );
        for bad in [
            "$LIB/x",
            "$PLATFORM",
            "/abs",
            "rel/dir",
            "a;b",
            "$ORIGIN/$LIB",
        ] {
            assert!(
                origin_paths(&[OsString::from(bad)], origin, false).is_err(),
                "{bad}"
            );
        }
        assert_eq!(
            origin_paths(&[OsString::from("/opt/lib")], origin, true).unwrap(),
            [Path::new("/opt/lib")]
        );
    }
}
