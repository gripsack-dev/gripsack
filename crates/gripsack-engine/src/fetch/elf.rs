//! Spec: docs/spec/store.md
//!
//! ELF facts: what the bytes of a command say about how it may run.
//!
//! [`metadata`] reads a bounded stream (class, byte order, machine, object
//! kind, `PT_INTERP`, `DT_NEEDED`, `RPATH`/`RUNPATH`); this module judges those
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

pub use metadata::{
    ElfLoaderExtension, Endianness, ExecutableArch, ExecutableFormat, ExecutableMetadata,
    Interpreter, LayoutError, ObjectKind, WordClass, classify,
};

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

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
    if abi == Abi::Musl && (!metadata.rpaths.is_empty() || !metadata.runpaths.is_empty()) {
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
        rpaths: metadata.rpaths.clone(),
        runpaths: metadata.runpaths.clone(),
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
