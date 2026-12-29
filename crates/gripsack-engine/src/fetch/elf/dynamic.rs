//! Spec: docs/spec/store.md
//!
//! ELF metadata: class, byte order, machine, object kind, entry point,
//! PT_INTERP loader, the bounded DT_NEEDED/RPATH/RUNPATH inventory, the
//! `DF_1_PIE` flag and the symbol versions of DT_VERNEED.
//! String-table addresses resolve through PT_LOAD vaddr windows with
//! checked arithmetic only.
use super::metadata::{
    ElfLoaderExtension, Endian, ExecutableArch, ExecutableFormat, ExecutableMetadata, Interpreter,
    LayoutError, MAX_DYNAMIC_BYTES, MAX_PROGRAM_HEADERS, MAX_STRING_BYTES, MAX_VERSION_NEEDS,
    ObjectKind, WordClass, field, field_array, read_exact_at, read_up_to,
};
use std::{
    ffi::OsString,
    io::{Read, Seek, SeekFrom},
    os::unix::ffi::OsStringExt,
};

fn arch(machine: u16) -> ExecutableArch {
    match machine {
        62 => ExecutableArch::X86_64,
        183 => ExecutableArch::Aarch64,
        _ => ExecutableArch::Other,
    }
}

pub(super) fn elf(
    source: &mut (impl Read + Seek),
    header: &[u8],
) -> Result<ExecutableMetadata, LayoutError> {
    if header.len() < 64 {
        return Err(LayoutError::Truncated);
    }
    let class = match header[4] {
        1 => WordClass::ThirtyTwo,
        2 => WordClass::SixtyFour,
        _ => return Err(LayoutError::Malformed("unknown ELF class")),
    };
    let endian = match header[5] {
        1 => Endian::Little,
        2 => Endian::Big,
        _ => return Err(LayoutError::Malformed("unknown ELF byte order")),
    };
    let object = match endian.u16(field_array(header, 16)?) {
        1 => ObjectKind::Relocatable,
        2 => ObjectKind::Executable,
        3 => ObjectKind::SharedObject,
        4 => ObjectKind::Core,
        _ => ObjectKind::Other,
    };
    let machine = endian.u16(field_array(header, 18)?);
    let entry_point = match class {
        WordClass::ThirtyTwo => u64::from(endian.u32(field_array(header, 0x18)?)),
        WordClass::SixtyFour => endian.u64(field_array(header, 0x18)?),
    };
    let (header_offset, entry_offset, count_offset) = match class {
        WordClass::ThirtyTwo => (0x1C, 0x2A, 0x2C),
        WordClass::SixtyFour => (0x20, 0x36, 0x38),
    };
    let table_offset = match class {
        WordClass::ThirtyTwo => u64::from(endian.u32(field_array(header, header_offset)?)),
        WordClass::SixtyFour => endian.u64(field_array(header, header_offset)?),
    };
    let entry_size = u64::from(endian.u16(field_array(header, entry_offset)?));
    let count = u64::from(endian.u16(field_array(header, count_offset)?));
    if count > MAX_PROGRAM_HEADERS {
        return Err(LayoutError::Malformed("program header count exceeds bound"));
    }
    if count > 0 && entry_size < 8 {
        return Err(LayoutError::Malformed("program header entry too small"));
    }
    let table_bytes = count
        .checked_mul(entry_size)
        .ok_or(LayoutError::OutOfBounds)?;
    let mut table = vec![0u8; usize::try_from(table_bytes).map_err(|_| LayoutError::OutOfBounds)?];
    if table_bytes > 0 {
        read_exact_at(source, table_offset, &mut table)?;
    }
    let mut metadata = ExecutableMetadata {
        format: Some(ExecutableFormat::Elf),
        class: Some(class),
        arch: Some(arch(machine)),
        endianness: Some(endian.as_endianness()),
        object: Some(object),
        has_entry_point: entry_point != 0,
        ..ExecutableMetadata::default()
    };
    let mut dynamic: Option<(u64, u64)> = None;
    // PT_LOAD virtual-address windows, for dynstr vaddr → file offset mapping.
    let mut loads: Vec<(u64, u64, u64)> = Vec::new();
    for index in 0..count {
        let start = usize::try_from(index * entry_size).map_err(|_| LayoutError::OutOfBounds)?;
        let entry = field(&table, start, entry_size as usize)?;
        let p_type = endian.u32(field_array(entry, 0)?);
        let (p_offset, p_vaddr, p_filesz) = match class {
            WordClass::ThirtyTwo => (
                u64::from(endian.u32(field_array(entry, 4)?)),
                u64::from(endian.u32(field_array(entry, 8)?)),
                u64::from(endian.u32(field_array(entry, 16)?)),
            ),
            WordClass::SixtyFour => (
                endian.u64(field_array(entry, 8)?),
                endian.u64(field_array(entry, 16)?),
                endian.u64(field_array(entry, 32)?),
            ),
        };
        const PT_INTERP: u32 = 3;
        const PT_DYNAMIC: u32 = 2;
        const PT_LOAD: u32 = 1;
        match p_type {
            PT_INTERP => {
                let mut bytes = vec![
                    0u8;
                    usize::try_from(p_filesz.min(MAX_STRING_BYTES))
                        .map_err(|_| LayoutError::OutOfBounds)?
                ];
                read_exact_at(source, p_offset, &mut bytes)?;
                let end = bytes
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(bytes.len());
                metadata.interpreter = Some(Interpreter::Loader(OsString::from_vec(
                    bytes[..end].to_vec(),
                )));
            }
            PT_DYNAMIC => {
                if p_filesz > MAX_DYNAMIC_BYTES {
                    return Err(LayoutError::Malformed("dynamic segment exceeds bound"));
                }
                dynamic = Some((p_offset, p_filesz));
            }
            PT_LOAD => loads.push((p_vaddr, p_offset, p_filesz)),
            _ => {}
        }
    }
    if let Some((offset, size)) = dynamic {
        dynamic_entries(source, offset, size, class, endian, &loads, &mut metadata)?;
    }
    Ok(metadata)
}

fn dynamic_entries(
    source: &mut (impl Read + Seek),
    offset: u64,
    size: u64,
    class: WordClass,
    endian: Endian,
    loads: &[(u64, u64, u64)],
    metadata: &mut ExecutableMetadata,
) -> Result<(), LayoutError> {
    let mut segment = vec![0u8; usize::try_from(size).map_err(|_| LayoutError::OutOfBounds)?];
    read_exact_at(source, offset, &mut segment)?;
    let entry_size = match class {
        WordClass::ThirtyTwo => 8usize,
        WordClass::SixtyFour => 16usize,
    };
    const DT_NULL: i64 = 0;
    const DT_NEEDED: i64 = 1;
    const DT_STRTAB: i64 = 5;
    const DT_RPATH: i64 = 15;
    const DT_RUNPATH: i64 = 29;
    const DT_DEPAUDIT: i64 = 0x6fff_fefb;
    const DT_AUDIT: i64 = 0x6fff_fefc;
    const DT_AUXILIARY: i64 = 0x7fff_fffd;
    const DT_FILTER: i64 = 0x7fff_ffff;
    const DT_FLAGS_1: i64 = 0x6fff_fffb;
    const DT_VERNEED: i64 = 0x6fff_fffe;
    const DT_VERNEEDNUM: i64 = 0x6fff_ffff;
    const DF_1_PIE: u64 = 0x0800_0000;
    #[derive(Clone, Copy)]
    enum WantedTag {
        Needed,
        Rpath,
        Runpath,
        Audit,
        DepAudit,
        Auxiliary,
        Filter,
    }
    let mut strtab: Option<u64> = None;
    let mut verneed: Option<u64> = None;
    let mut verneed_count = 0u64;
    let mut wanted: Vec<(WantedTag, u64)> = Vec::new();
    for chunk in segment.chunks_exact(entry_size) {
        let tag = endian.i64(field_array(chunk, 0)?);
        let value = match class {
            WordClass::ThirtyTwo => u64::from(endian.u32(field_array(chunk, 4)?)),
            WordClass::SixtyFour => endian.u64(field_array(chunk, 8)?),
        };
        match tag {
            DT_NULL => break,
            DT_STRTAB => strtab = Some(value),
            DT_FLAGS_1 => metadata.pie = value & DF_1_PIE != 0,
            DT_VERNEED => verneed = Some(value),
            DT_VERNEEDNUM => verneed_count = value,
            DT_NEEDED => wanted.push((WantedTag::Needed, value)),
            DT_RPATH => wanted.push((WantedTag::Rpath, value)),
            DT_RUNPATH => wanted.push((WantedTag::Runpath, value)),
            DT_DEPAUDIT => wanted.push((WantedTag::DepAudit, value)),
            DT_AUDIT => wanted.push((WantedTag::Audit, value)),
            DT_AUXILIARY => wanted.push((WantedTag::Auxiliary, value)),
            DT_FILTER => wanted.push((WantedTag::Filter, value)),
            _ => {}
        }
    }
    let Some(strtab_vaddr) = strtab else {
        if wanted.is_empty() {
            return Ok(());
        }
        return Err(LayoutError::Malformed(
            "dynamic strings without a string table",
        ));
    };
    let strtab_offset = vaddr_to_offset(loads, strtab_vaddr)?;
    for (tag, name_offset) in wanted {
        let at = strtab_offset
            .checked_add(name_offset)
            .ok_or(LayoutError::OutOfBounds)?;
        let name = read_c_string(source, at)?;
        match tag {
            WantedTag::Needed => metadata.needed_libraries.push(name),
            WantedTag::Rpath => metadata.rpaths.push(name),
            WantedTag::Runpath => metadata.runpaths.push(name),
            WantedTag::Audit => metadata
                .elf_loader_extensions
                .push(ElfLoaderExtension::Audit(name)),
            WantedTag::DepAudit => metadata
                .elf_loader_extensions
                .push(ElfLoaderExtension::DependencyAudit(name)),
            WantedTag::Auxiliary => metadata
                .elf_loader_extensions
                .push(ElfLoaderExtension::AuxiliaryFilter(name)),
            WantedTag::Filter => metadata
                .elf_loader_extensions
                .push(ElfLoaderExtension::Filter(name)),
        }
    }
    if let Some(vaddr) = verneed {
        let table = vaddr_to_offset(loads, vaddr)?;
        metadata.version_needs =
            version_needs(source, table, verneed_count, strtab_offset, endian)?;
    }
    Ok(())
}

/// The names of `DT_VERNEED`: `count` records, one per library, each with a
/// chain of the versions needed of it. Both record kinds are 16 bytes in
/// either class. A chain that does not end is cut at the bound, never
/// followed for ever.
fn version_needs(
    source: &mut (impl Read + Seek),
    table: u64,
    count: u64,
    strtab: u64,
    endian: Endian,
) -> Result<Vec<OsString>, LayoutError> {
    const TOO_MANY: LayoutError = LayoutError::Malformed("symbol versions exceed bound");
    let mut names = Vec::new();
    let mut record = table;
    let mut records = 0u64;
    while records < count {
        records = records.saturating_add(1);
        let mut need = [0u8; 16];
        read_exact_at(source, record, &mut need)?;
        let versions = endian.u16(field_array(&need, 2)?);
        let first = u64::from(endian.u32(field_array(&need, 8)?));
        let next = u64::from(endian.u32(field_array(&need, 12)?));
        let mut entry = record.checked_add(first).ok_or(LayoutError::OutOfBounds)?;
        for _ in 0..versions {
            if names.len() >= MAX_VERSION_NEEDS {
                return Err(TOO_MANY);
            }
            let mut aux = [0u8; 16];
            read_exact_at(source, entry, &mut aux)?;
            let name = u64::from(endian.u32(field_array(&aux, 8)?));
            let following = u64::from(endian.u32(field_array(&aux, 12)?));
            let at = strtab.checked_add(name).ok_or(LayoutError::OutOfBounds)?;
            names.push(read_c_string(source, at)?);
            if following == 0 {
                break;
            }
            entry = entry
                .checked_add(following)
                .ok_or(LayoutError::OutOfBounds)?;
        }
        if next == 0 {
            break;
        }
        if records >= MAX_VERSION_NEEDS as u64 {
            return Err(TOO_MANY);
        }
        record = record.checked_add(next).ok_or(LayoutError::OutOfBounds)?;
    }
    Ok(names)
}

fn vaddr_to_offset(loads: &[(u64, u64, u64)], vaddr: u64) -> Result<u64, LayoutError> {
    for &(segment_vaddr, segment_offset, segment_size) in loads {
        let end = segment_vaddr
            .checked_add(segment_size)
            .ok_or(LayoutError::OutOfBounds)?;
        if vaddr >= segment_vaddr && vaddr < end {
            return segment_offset
                .checked_add(vaddr - segment_vaddr)
                .ok_or(LayoutError::OutOfBounds);
        }
    }
    Err(LayoutError::OutOfBounds)
}

fn read_c_string(source: &mut (impl Read + Seek), offset: u64) -> Result<OsString, LayoutError> {
    let mut bytes = vec![0u8; MAX_STRING_BYTES as usize];
    source
        .seek(SeekFrom::Start(offset))
        .map_err(|error| LayoutError::Io(error.kind()))?;
    let read = read_up_to(source, &mut bytes)?;
    let bytes = &bytes[..read];
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(LayoutError::Malformed("unterminated string table entry"))?;
    Ok(OsString::from_vec(bytes[..end].to_vec()))
}

/// Read the greatest `GLIBC_MAJOR.MINOR` symbol version defined in `DT_VERDEF`
/// of an ELF shared object (such as `libc.so.6`), without spawning a subprocess
/// (`#864`). Returns `None` if the stream is not an ELF with `DT_VERDEF`.
pub(super) fn max_glibc_verdef(source: &mut (impl Read + Seek)) -> Option<(u32, u32)> {
    const PT_LOAD: u32 = 1;
    const PT_DYNAMIC: u32 = 2;
    const DT_NULL: i64 = 0;
    const DT_STRTAB: i64 = 5;
    const DT_VERDEF: i64 = 0x6fff_fffc;
    const DT_VERDEFNUM: i64 = 0x6fff_fffd;
    const MAX_VERDEFS: u64 = 2048;

    let mut header = [0u8; 64];
    read_exact_at(source, 0, &mut header).ok()?;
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
    let (header_offset, entry_offset, count_offset) = match class {
        WordClass::ThirtyTwo => (0x1C, 0x2A, 0x2C),
        WordClass::SixtyFour => (0x20, 0x36, 0x38),
    };
    let table_offset = match class {
        WordClass::ThirtyTwo => u64::from(endian.u32(field_array(&header, header_offset).ok()?)),
        WordClass::SixtyFour => endian.u64(field_array(&header, header_offset).ok()?),
    };
    let entry_size = u64::from(endian.u16(field_array(&header, entry_offset).ok()?));
    let count = u64::from(endian.u16(field_array(&header, count_offset).ok()?));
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
    let (dyn_offset, dyn_size) = dynamic?;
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
    let strtab_offset = vaddr_to_offset(&loads, strtab?).ok()?;
    let mut record = vaddr_to_offset(&loads, verdef?).ok()?;
    let limit = verdef_count.min(MAX_VERDEFS);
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
            let at = strtab_offset.checked_add(name_off)?;
            if let Ok(os) = read_c_string(source, at)
                && let Some(text) = os.to_str()
                && let Some(rest) = text.strip_prefix("GLIBC_")
            {
                let mut parts = rest.split('.');
                if let (Some(maj), Some(min)) = (parts.next(), parts.next())
                    && let (Ok(major), Ok(minor)) = (maj.parse::<u32>(), min.parse::<u32>())
                    && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                {
                    let ver = (major, minor);
                    if best.is_none_or(|cur| ver > cur) {
                        best = Some(ver);
                    }
                }
            }
        }
        if next == 0 {
            break;
        }
        record = record.checked_add(next)?;
    }
    best
}
