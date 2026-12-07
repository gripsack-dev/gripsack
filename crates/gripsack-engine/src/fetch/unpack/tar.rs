//! Spec: docs/spec/store.md

use super::{
    UnpackError,
    budget::Budget,
    links::{Graph, Kind, Scope},
    paths::{self, Root},
};
use crate::fetch::limits::FetchLimits;
use crate::port::{Fs, Permissions};
use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy)]
enum Pass {
    Files,
    HardLinks,
    Symlinks,
}

pub(super) fn length<R: Seek>(file: &mut R) -> std::io::Result<u64> {
    let end = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    Ok(end)
}

pub(super) fn extract<S: Fs, R: Read + Seek>(
    root: &Root<'_, S>,
    files: &mut [R],
    limits: FetchLimits,
    scope: Scope,
) -> Result<(), UnpackError> {
    let mut graph = Graph::new(limits);
    for file in &mut *files {
        admit(file, limits, &mut graph)?;
    }
    graph.validate(scope)?;
    let mut budget = Budget::new(limits);
    // Plan all members together: the two tars of a modern Conda package
    // share one root, including each other's links and regular files.
    for pass in [Pass::Files, Pass::HardLinks, Pass::Symlinks] {
        for file in &mut *files {
            materialize(root, file, pass, &mut budget)?;
        }
    }
    Ok(())
}

fn admit<R: Read + Seek>(
    file: &mut R,
    limits: FetchLimits,
    graph: &mut Graph,
) -> Result<(), UnpackError> {
    if length(file)? > limits.expanded_bytes.get() {
        return Err(UnpackError::PayloadTooLarge {
            what: "expanded tar stream".into(),
            limit: limits.expanded_bytes.get(),
        });
    }
    // Admit raw GNU/PAX bodies before the normal iterator allocates them.
    file.seek(SeekFrom::Start(0))?;
    for (index, entry) in ::tar::Archive::new(&mut *file)
        .entries_with_seek()?
        .raw(true)
        .enumerate()
    {
        let entry = entry?;
        if index >= limits.archive_entries.get() {
            return Err(UnpackError::TooManyEntries {
                limit: limits.archive_entries.get(),
            });
        }
        let kind = entry.header().entry_type().as_byte();
        if matches!(kind, b'g' | b'x' | b'L' | b'K')
            && entry.size() > limits.decoder_bytes.get().min(64 * 1024)
        {
            return Err(UnpackError::PayloadTooLarge {
                what: "tar metadata".into(),
                limit: limits.decoder_bytes.get().min(64 * 1024),
            });
        }
        if kind == b'S' {
            return Err(paths::violation(
                &entry.path()?,
                "GNU sparse entries are unsupported",
            ));
        }
    }
    file.seek(SeekFrom::Start(0))?;
    for entry in ::tar::Archive::new(&mut *file).entries_with_seek()? {
        let entry = entry?;
        let kind = entry.header().entry_type().as_byte();
        if matches!(kind, b'g' | b'x' | b'L' | b'K') {
            continue;
        }
        let path = paths::relative(&entry.path()?)?;
        if path.as_os_str().is_empty() && kind == b'5' {
            continue;
        }
        if entry.size() > limits.expanded_bytes.get() {
            return Err(UnpackError::PayloadTooLarge {
                what: "tar entry".into(),
                limit: limits.expanded_bytes.get(),
            });
        }
        let node = match kind {
            0 | b'0' | b'7' => Kind::Regular,
            b'5' => Kind::Directory { explicit: true },
            b'1' | b'2' => {
                let target = entry
                    .link_name()?
                    .ok_or_else(|| paths::violation(&path, "link has no target"))?
                    .into_owned();
                if kind == b'1' {
                    Kind::HardLink(target)
                } else {
                    Kind::Symlink(target)
                }
            }
            _ => return Err(paths::violation(&path, "special tar entry is unsupported")),
        };
        graph.insert(path, node)?;
    }
    Ok(())
}

fn materialize<S: Fs, R: Read + Seek>(
    root: &Root<'_, S>,
    file: &mut R,
    pass: Pass,
    budget: &mut Budget,
) -> Result<(), UnpackError> {
    file.seek(SeekFrom::Start(0))?;
    let mut archive = ::tar::Archive::new(file);
    // The streaming pass checks payload lengths *and* reads through the
    // padding. A successful seek alone wouldn't detect missing padding.
    let entries = match pass {
        Pass::Files => archive.entries()?,
        Pass::HardLinks | Pass::Symlinks => archive.entries_with_seek()?,
    };
    for entry in entries {
        let mut entry = entry?;
        let kind = entry.header().entry_type().as_byte();
        if matches!(kind, b'g' | b'x' | b'L' | b'K') {
            continue;
        }
        let path = paths::relative(&entry.path()?)?;
        if path.as_os_str().is_empty() && kind == b'5' {
            continue;
        }
        match (pass, kind) {
            (Pass::Files, b'5') => root.directories(&path)?,
            (Pass::Files, 0 | b'0' | b'7') => {
                let mut output = root.file(&path)?;
                let copied = budget.copy(&mut entry, |part| {
                    root.storage().write(&mut output, part).map_err(Into::into)
                })?;
                if copied != entry.size() {
                    return Err(paths::violation(
                        &path,
                        "tar entry size changed during extraction",
                    ));
                }
                // Mode bits above 0o777 (setuid, setgid, sticky) are dropped.
                root.storage()
                    .set_mode(&output, Permissions::new(entry.header().mode()? & 0o777))?;
            }
            (Pass::HardLinks, b'1') => {
                let target = entry
                    .link_name()?
                    .ok_or_else(|| paths::violation(&path, "hard link has no target"))?;
                let target = paths::link_target(&path, &target, true)?;
                // The port has no hard link: the payload gets its own copy.
                let (bytes, mode) = root.contents(&target)?;
                budget.bytes(bytes.len() as u64)?;
                let mut output = root.file(&path)?;
                root.storage().write(&mut output, &bytes)?;
                root.storage().set_mode(&output, mode)?;
            }
            (Pass::Symlinks, b'2') => {
                let target = entry
                    .link_name()?
                    .ok_or_else(|| paths::violation(&path, "symlink has no target"))?;
                root.symlink(&path, &target)?;
            }
            _ => {}
        }
    }
    Ok(())
}
