//! Spec: docs/spec/store.md
//!
//! ELF facts: what the bytes of a command say about how it may run.
//!
//! [`metadata`] reads a bounded stream (class, byte order, machine, object
//! kind, `PT_INTERP`, `DT_NEEDED`, `RPATH`/`RUNPATH`, `DF_1_PIE`, the symbol
//! versions needed); this module judges those
//! facts as pure functions: the platform loader names an ABI, a header must
//! match the Linux x86_64 target, search paths are expanded only for `$ORIGIN`.
//! Nothing here touches a filesystem. The 0.63 admission of a whole library
//! graph through the host filesystem was not carried: the lock-time host check
//! (`E0223`, docs/spec/lock.md) reads the same facts through `FsRead`.

mod dynamic;
pub mod metadata;
mod shebang;
#[cfg(test)]
mod tests;
mod verdef;

pub use metadata::{
    ElfLoaderExtension, Endianness, ExecutableArch, ExecutableFormat, ExecutableMetadata,
    Interpreter, LayoutError, ObjectKind, SearchPaths, WordClass, classify,
};

use gripsack_kernel::tree::Kind;
use gripsack_kernel::version;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// What a file is to the tree rule, from its bytes alone
/// (docs/spec/select.md, "Kinds"): a `Script` when it starts with `#!`, a
/// `Program` when it is an ELF `ET_EXEC` or an `ET_DYN` with `PT_INTERP` or
/// `DF_1_PIE`, a `Library` when it is any other `ET_DYN`, and `Other`
/// otherwise, which includes what cannot be read. The caller adds what the
/// mode says: in an archive only a file with an executable bit is asked.
pub fn kind(source: &mut (impl Read + Seek)) -> Kind {
    let mut start = [0u8; 2];
    let script = source.seek(SeekFrom::Start(0)).is_ok()
        && source.read_exact(&mut start).is_ok()
        && start == *b"#!";
    if script {
        return Kind::Script;
    }
    if source.seek(SeekFrom::Start(0)).is_err() {
        return Kind::Other;
    }
    let Ok(metadata) = classify(source) else {
        return Kind::Other;
    };
    match (metadata.format, metadata.object) {
        (Some(ExecutableFormat::Elf), Some(ObjectKind::Executable)) => Kind::Program,
        (Some(ExecutableFormat::Elf), Some(ObjectKind::SharedObject)) => {
            if metadata.interpreter.is_some() || metadata.pie {
                Kind::Program
            } else {
                Kind::Library
            }
        }
        _ => Kind::Other,
    }
}

/// Read the greatest `GLIBC_MAJOR.MINOR` symbol version defined in `DT_VERDEF`
/// of an ELF shared object (such as `libc.so.6`) (`#864`).
pub fn max_glibc_verdef(source: &mut (impl Read + Seek)) -> Option<(u32, u32)> {
    verdef::max_glibc_verdef(source)
}

/// The parts of the greatest `GLIBC_x.y` among the symbol versions an
/// object needs, `[2, 34]` for `GLIBC_2.34`; empty when it needs none. A
/// name that is not `GLIBC_` and numbers, such as `GLIBC_PRIVATE`, is not a
/// version of glibc's interface.
pub fn glibc_need(metadata: &ExecutableMetadata) -> Vec<u64> {
    let mut most: Vec<u64> = Vec::new();
    for name in &metadata.version_needs {
        let parts = name
            .to_str()
            .and_then(|name| name.strip_prefix("GLIBC_"))
            .and_then(|numbers| {
                numbers
                    .split('.')
                    .map(|part| {
                        part.bytes()
                            .all(|byte| byte.is_ascii_digit())
                            .then(|| part.parse::<u64>().ok())
                            .flatten()
                    })
                    .collect::<Option<Vec<u64>>>()
            });
        if let Some(parts) = parts
            && version::greater(&parts, &most)
        {
            most = parts;
        }
    }
    most
}

/// The C library an executable was linked for. Read from the bytes, never declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Abi {
    Gnu,
    Musl,
}

/// The one platform loader a dynamic executable may name for an ABI. Anything
/// else is a loader assumption we reject. (Linux x86_64 only: PLATFORM-LINUX-X64.)
pub const fn platform_loader(abi: Abi) -> &'static str {
    match abi {
        Abi::Gnu => "/lib64/ld-linux-x86-64.so.2",
        Abi::Musl => "/lib/ld-musl-x86_64.so.1",
    }
}

/// The ABI whose platform loader is `named`.
pub fn loader_abi(named: &OsStr) -> Option<Abi> {
    [Abi::Gnu, Abi::Musl]
        .into_iter()
        .find(|abi| named == platform_loader(*abi))
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ElfError {
    #[error("ELF format/class/machine/byte order differs from the native target")]
    NotNative,
    #[error("ELF object is not an executable program")]
    NotAProgram,
    #[error("runtime library is not an ELF shared object")]
    NotASharedObject,
    #[error("ELF audit/filter dependencies are outside the admitted DT_NEEDED closure")]
    LoaderExtensions,
    #[error("dynamic executable names no platform loader")]
    NoLoader,
    #[error("dynamic executable names {0:?}, which is no admitted platform loader")]
    UnknownLoader(OsString),
    #[error("this native loader cannot preserve a copied executable's origin paths")]
    OriginPathsOnMusl,
    #[error("DT_NEEDED must name a runtime library, not a path or loader token")]
    NeededNotAName,
    #[error("ELF search path is not UTF-8")]
    SearchPathNotUtf8,
    #[error("ELF search path contains an unsupported loader token or delimiter")]
    SearchPathToken,
    #[error("ELF search path {0:?} is not package-relative $ORIGIN")]
    SearchPathNotOrigin(String),
}

/// Check the ELF header against the native target. `launch` asks for a program
/// (executable, or a shared object with an entry point); otherwise a shared object
/// that is a dependency.
pub fn header(metadata: &ExecutableMetadata, launch: bool) -> Result<(), ElfError> {
    if metadata.format != Some(ExecutableFormat::Elf)
        || metadata.class != Some(WordClass::SixtyFour)
        || metadata.arch != Some(ExecutableArch::X86_64)
        || metadata.endianness != Some(Endianness::Little)
    {
        return Err(ElfError::NotNative);
    }
    if launch {
        if !matches!(
            metadata.object,
            Some(ObjectKind::Executable | ObjectKind::SharedObject)
        ) || !metadata.has_entry_point
        {
            return Err(ElfError::NotAProgram);
        }
    } else if metadata.object != Some(ObjectKind::SharedObject) {
        return Err(ElfError::NotASharedObject);
    }
    Ok(())
}

/// What a program needs of its host, as read from its ELF bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// `None` for a static image (no loader, no dependencies).
    pub abi: Option<Abi>,
    pub needed: Vec<String>,
    pub rpaths: Vec<OsString>,
    pub runpaths: Vec<OsString>,
}

/// Judge a program's metadata. A static image carries no ABI and its path tags
/// are inert. A dynamic one must name exactly one platform loader; the ABI is
/// that loader's, and `DT_NEEDED` entries must be plain library names.
pub fn facts(metadata: &ExecutableMetadata) -> Result<Facts, ElfError> {
    header(metadata, true)?;
    if !metadata.elf_loader_extensions.is_empty() {
        return Err(ElfError::LoaderExtensions);
    }
    // ET_DYN also describes static PIE. With neither a loader nor dependencies
    // path tags cannot select objects: keep them inert.
    if metadata.interpreter.is_none() && metadata.needed_libraries.is_empty() {
        return Ok(Facts {
            abi: None,
            needed: Vec::new(),
            rpaths: Vec::new(),
            runpaths: Vec::new(),
        });
    }
    let Some(Interpreter::Loader(named)) = &metadata.interpreter else {
        return Err(ElfError::NoLoader);
    };
    let abi = loader_abi(named).ok_or_else(|| ElfError::UnknownLoader(named.clone()))?;
    if abi == Abi::Musl
        && (!metadata.search_paths.rpaths.is_empty() || !metadata.search_paths.runpaths.is_empty())
    {
        return Err(ElfError::OriginPathsOnMusl);
    }
    let needed = metadata
        .needed_libraries
        .iter()
        .map(|name| {
            name.to_str()
                .filter(|name| !name.is_empty() && !name.contains(['/', '$']))
                .map(str::to_owned)
                .ok_or(ElfError::NeededNotAName)
        })
        .collect::<Result<_, _>>()?;
    Ok(Facts {
        abi: Some(abi),
        needed,
        rpaths: metadata.search_paths.rpaths.clone(),
        runpaths: metadata.search_paths.runpaths.clone(),
    })
}

/// Expand `RPATH`/`RUNPATH` entries relative to the directory `origin` of the
/// object that carries them. Only `$ORIGIN` and `${ORIGIN}` are tokens; `;`
/// and any other `$` are refused. Absolute entries are returned as written only
/// when `allow_absolute` (a Conda prefix or a declared host root), else refused.
pub fn origin_paths(
    entries: &[OsString],
    origin: &Path,
    allow_absolute: bool,
) -> Result<Vec<PathBuf>, ElfError> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.to_str().ok_or(ElfError::SearchPathNotUtf8)?;
        for entry in entry.split(':') {
            let suffix = if entry == "$ORIGIN" || entry == "${ORIGIN}" {
                Some("")
            } else {
                entry
                    .strip_prefix("$ORIGIN/")
                    .or_else(|| entry.strip_prefix("${ORIGIN}/"))
            };
            if entry.contains(';') || suffix.unwrap_or(entry).contains('$') {
                return Err(ElfError::SearchPathToken);
            }
            let candidate = match suffix {
                Some(suffix) => origin.join(suffix),
                None if allow_absolute && Path::new(entry).is_absolute() => PathBuf::from(entry),
                None => return Err(ElfError::SearchPathNotOrigin(entry.to_owned())),
            };
            if !paths.contains(&candidate) {
                paths.push(candidate);
            }
        }
    }
    Ok(paths)
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;
    use std::io::Cursor;
    use std::os::unix::ffi::OsStringExt;

    #[kani::proof]
    #[kani::unwind(17)]
    fn kani_elf_classify_no_panic() {
        let bytes: [u8; 128] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let slice = &bytes[..len];
        let _ = kind(&mut Cursor::new(slice));
        if let Ok(metadata) = classify(&mut Cursor::new(slice)) {
            let _ = glibc_need(&metadata);
            let _ = facts(&metadata);
        }
    }

    #[kani::proof]
    #[kani::unwind(17)]
    fn kani_elf_origin_paths_confined() {
        let raw: [u8; 16] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= raw.len());
        let entry = OsString::from_vec(raw[..len].to_vec());
        let entries = [entry];
        if origin_paths(&entries, Path::new("/origin"), false).is_ok() {
            let text = entries[0].to_str().expect("confined entry must be UTF-8");
            for segment in text.split(':') {
                let suffix = if segment == "$ORIGIN" || segment == "${ORIGIN}" {
                    Some("")
                } else {
                    segment
                        .strip_prefix("$ORIGIN/")
                        .or_else(|| segment.strip_prefix("${ORIGIN}/"))
                };
                let suffix = suffix.expect("confined segment must start with $ORIGIN or ${ORIGIN}");
                assert!(!segment.contains(';'));
                assert!(!suffix.contains('$'));
            }
        }
    }
}
