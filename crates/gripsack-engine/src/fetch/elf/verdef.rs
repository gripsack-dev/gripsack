//! Spec: docs/spec/store.md
//!
//! The symbol versions an ELF shared object defines (`DT_VERDEF`), read for
//! the glibc a `libc.so.6` is.

use super::dynamic::{read_c_string, vaddr_to_offset};
use super::metadata::{
    Endian, MAX_DYNAMIC_BYTES, MAX_PROGRAM_HEADERS, WordClass, field, field_array, read_exact_at,
};
use std::io::{Read, Seek};

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const MAX_VERDEFS: u64 = 2048;

/// The program headers this reader needs.
struct Segments {
    /// Offset and size of `PT_DYNAMIC`, when it is within bounds.
    dynamic: Option<(u64, u64)>,
    /// The `PT_LOAD` windows: address, offset, size.
    loads: Vec<(u64, u64, u64)>,
}

/// Where the dynamic segment says the version definitions are.
struct Definitions {
    strtab_offset: u64,
    record: u64,
    count: u64,
}

/// Read the greatest `GLIBC_MAJOR.MINOR` symbol version defined in `DT_VERDEF`
/// of an ELF shared object (such as `libc.so.6`), without spawning a subprocess
/// (`#864`). Returns `None` if the stream is not an ELF with `DT_VERDEF`.
pub(super) fn max_glibc_verdef(source: &mut (impl Read + Seek)) -> Option<(u32, u32)> {
    let mut header = [0u8; 64];
    read_exact_at(source, 0, &mut header).ok()?;
    let (class, endian) = identity(&header)?;
    let segments = segments(source, &header, class, endian)?;
    let definitions = definitions(source, &segments, class, endian)?;
    greatest_glibc(source, &definitions, endian)
}

/// The class and byte order of an ELF header.
fn identity(header: &[u8; 64]) -> Option<(WordClass, Endian)> {
    if header.get(..4) != Some(b"\x7fELF".as_slice()) {
        return None;
    }
    let class = match *header.get(4)? {
        1 => WordClass::ThirtyTwo,
        2 => WordClass::SixtyFour,
        _ => return None,
    };
    let endian = match *header.get(5)? {
        1 => Endian::Little,
        2 => Endian::Big,
        _ => return None,
    };
    Some((class, endian))
}

fn segments(
    source: &mut (impl Read + Seek),
    header: &[u8; 64],
    class: WordClass,
    endian: Endian,
) -> Option<Segments> {
    let (header_offset, entry_offset, count_offset) = match class {
        WordClass::ThirtyTwo => (0x1C, 0x2A, 0x2C),
        WordClass::SixtyFour => (0x20, 0x36, 0x38),
    };
    let table_offset = match class {
        WordClass::ThirtyTwo => u64::from(endian.u32(field_array(header, header_offset).ok()?)),
        WordClass::SixtyFour => endian.u64(field_array(header, header_offset).ok()?),
    };
    let entry_size = u64::from(endian.u16(field_array(header, entry_offset).ok()?));
    let count = u64::from(endian.u16(field_array(header, count_offset).ok()?));
    if count > MAX_PROGRAM_HEADERS || (count > 0 && entry_size < 8) {
        return None;
    }
    let table_bytes = usize::try_from(count.checked_mul(entry_size)?).ok()?;
    let mut table = vec![0u8; table_bytes];
    if table_bytes > 0 {
        read_exact_at(source, table_offset, &mut table).ok()?;
    }
    let mut dynamic: Option<(u64, u64)> = None;
    let mut loads: Vec<(u64, u64, u64)> = Vec::new();
    let entry_len = usize::try_from(entry_size).ok()?;
    for index in 0..count {
        let start = usize::try_from(index.checked_mul(entry_size)?).ok()?;
        let entry = field(&table, start, entry_len).ok()?;
        let p_type = endian.u32(field_array(entry, 0).ok()?);
        let (p_offset, p_vaddr, p_filesz) = match class {
            WordClass::ThirtyTwo => (
                u64::from(endian.u32(field_array(entry, 4).ok()?)),
                u64::from(endian.u32(field_array(entry, 8).ok()?)),
                u64::from(endian.u32(field_array(entry, 16).ok()?)),
            ),
            WordClass::SixtyFour => (
                endian.u64(field_array(entry, 8).ok()?),
                endian.u64(field_array(entry, 16).ok()?),
                endian.u64(field_array(entry, 32).ok()?),
            ),
        };
        match p_type {
            PT_LOAD => loads.push((p_vaddr, p_offset, p_filesz)),
            PT_DYNAMIC if p_filesz <= MAX_DYNAMIC_BYTES => dynamic = Some((p_offset, p_filesz)),
            _ => {}
        }
    }
    Some(Segments { dynamic, loads })
}

fn definitions(
    source: &mut (impl Read + Seek),
    segments: &Segments,
    class: WordClass,
    endian: Endian,
) -> Option<Definitions> {
    const DT_NULL: i64 = 0;
    const DT_STRTAB: i64 = 5;
    const DT_VERDEF: i64 = 0x6fff_fffc;
    const DT_VERDEFNUM: i64 = 0x6fff_fffd;
    let (dyn_offset, dyn_size) = segments.dynamic?;
    let mut segment = vec![0u8; usize::try_from(dyn_size).ok()?];
    read_exact_at(source, dyn_offset, &mut segment).ok()?;
    let dyn_entry_size = match class {
        WordClass::ThirtyTwo => 8usize,
        WordClass::SixtyFour => 16usize,
    };
    let mut strtab: Option<u64> = None;
    let mut verdef: Option<u64> = None;
    let mut verdef_count = 0u64;
    for chunk in segment.chunks_exact(dyn_entry_size) {
        let tag = match class {
            WordClass::ThirtyTwo => i64::from(endian.u32(field_array(chunk, 0).ok()?)),
            WordClass::SixtyFour => endian.i64(field_array(chunk, 0).ok()?),
        };
        let value = match class {
            WordClass::ThirtyTwo => u64::from(endian.u32(field_array(chunk, 4).ok()?)),
            WordClass::SixtyFour => endian.u64(field_array(chunk, 8).ok()?),
        };
        match tag {
            DT_NULL => break,
            DT_STRTAB => strtab = Some(value),
            DT_VERDEF => verdef = Some(value),
            DT_VERDEFNUM => verdef_count = value,
            _ => {}
        }
    }
    let strtab_offset = vaddr_to_offset(&segments.loads, strtab?).ok()?;
    let record = vaddr_to_offset(&segments.loads, verdef?).ok()?;
    Some(Definitions {
        strtab_offset,
        record,
        count: verdef_count,
    })
}

/// Walk the definition records, at most [`MAX_VERDEFS`] of them.
fn greatest_glibc(
    source: &mut (impl Read + Seek),
    definitions: &Definitions,
    endian: Endian,
) -> Option<(u32, u32)> {
    let mut record = definitions.record;
    let limit = definitions.count.min(MAX_VERDEFS);
    let mut best: Option<(u32, u32)> = None;
    for _ in 0..limit {
        let mut def = [0u8; 20];
        read_exact_at(source, record, &mut def).ok()?;
        let cnt = endian.u16(field_array(&def, 6).ok()?);
        let aux_off = u64::from(endian.u32(field_array(&def, 12).ok()?));
        let next = u64::from(endian.u32(field_array(&def, 16).ok()?));
        if cnt > 0 {
            let aux_at = record.checked_add(aux_off)?;
            let mut aux = [0u8; 8];
            read_exact_at(source, aux_at, &mut aux).ok()?;
            let name_off = u64::from(endian.u32(field_array(&aux, 0).ok()?));
            let at = definitions.strtab_offset.checked_add(name_off)?;
            if let Ok(os) = read_c_string(source, at)
                && let Some(text) = os.to_str()
                && let Some(ver) = glibc_version(text)
                && best.is_none_or(|cur| ver > cur)
            {
                best = Some(ver);
            }
        }
        if next == 0 {
            break;
        }
        record = record.checked_add(next)?;
    }
    best
}

/// `GLIBC_MAJOR.MINOR`, with further numbers allowed after them.
fn glibc_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.strip_prefix("GLIBC_")?.split('.');
    let (Some(maj), Some(min)) = (parts.next(), parts.next()) else {
        return None;
    };
    let (Ok(major), Ok(minor)) = (maj.parse::<u32>(), min.parse::<u32>()) else {
        return None;
    };
    parts
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        .then_some((major, minor))
}
