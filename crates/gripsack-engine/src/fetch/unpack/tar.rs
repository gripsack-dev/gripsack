//! Spec: docs/spec/store.md

use super::{
    UnpackError,
    budget::Budget,
    links::{Graph, Kind, Scope},
    paths::{self, Root, TreeRecorder},
};
use crate::fetch::limits::FetchLimits;
use crate::port::{Fs, Permissions};
use crate::store::Hasher;
use std::io::{Read, Seek, SeekFrom};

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
    recorder: &mut TreeRecorder,
) -> Result<(), UnpackError> {
    let mut graph = Graph::new(limits);
    for file in &mut *files {
        admit(file, limits, &mut graph)?;
    }
    graph.validate(scope)?;
    let mut budget = Budget::new(limits);
    // Single streaming pass over each tar member for directories and regular
    // files (hashing regular files in-flight into `recorder`), then materialize
    // HardLinks and Symlinks directly from the validated in-memory `graph`
    // without re-reading the tar stream (#860).
    for file in &mut *files {
        materialize_files(root, file, &mut budget, recorder)?;
    }
    for (path, raw_target) in graph.hard_links() {
        let target = paths::link_target(path, raw_target, true)?;
        let linked = root.hard_link(&target, path)?;
        if linked {
            if let Some((executable, content)) = recorder.file_node(&target) {
                recorder.record_file(path, executable, content);
            }
        } else {
            let (bytes, mode) = root.contents(&target)?;
            budget.bytes(bytes.len() as u64)?;
            let mut output = root.file(path)?;
            root.storage().write(&mut output, &bytes)?;
            root.storage().set_mode(&output, mode)?;
            let (executable, content) = recorder
                .file_node(&target)
                .unwrap_or_else(|| (mode.bits() & 0o111 != 0, crate::store::Sha256::of(&bytes)));
            recorder.record_file(path, executable, content);
        }
    }
    for (path, target) in graph.symlinks() {
        root.symlink(path, target)?;
        recorder.record_symlink(path, target);
    }
    Ok(())
}

fn admit_entry<R: Read>(
    entry: &::tar::Entry<'_, R>,
    limits: FetchLimits,
    graph: &mut Graph,
) -> Result<(), UnpackError> {
    let kind = entry.header().entry_type().as_byte();
    if matches!(kind, b'g' | b'x' | b'L' | b'K') {
        return Ok(());
    }
    let path = paths::relative(&entry.path()?)?;
    if path.as_os_str().is_empty() && kind == b'5' {
        return Ok(());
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
    graph.insert(path, node)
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
    // Single-pass admission when no GNU/PAX extended headers appear (#860).
    // If an extended header (`g`/`x`/`L`/`K`) is encountered, finish bounding
    // all raw metadata first and then decode extended names in a second scan.
    let mut has_extended = false;
    let mut deferred = Graph::new(limits);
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
        if matches!(kind, b'g' | b'x' | b'L' | b'K') {
            if entry.size() > limits.decoder_bytes.get().min(64 * 1024) {
                return Err(UnpackError::PayloadTooLarge {
                    what: "tar metadata".into(),
                    limit: limits.decoder_bytes.get().min(64 * 1024),
                });
            }
            has_extended = true;
            continue;
        }
        if kind == b'S' {
            return Err(paths::violation(
                &entry.path()?,
                "GNU sparse entries are unsupported",
            ));
        }
        if !has_extended {
            admit_entry(&entry, limits, &mut deferred)?;
        }
    }
    if !has_extended {
        graph.extend_from(deferred)?;
        return Ok(());
    }
    file.seek(SeekFrom::Start(0))?;
    for entry in ::tar::Archive::new(&mut *file).entries_with_seek()? {
        let entry = entry?;
        admit_entry(&entry, limits, graph)?;
    }
    Ok(())
}

fn materialize_files<S: Fs, R: Read + Seek>(
    root: &Root<'_, S>,
    file: &mut R,
    budget: &mut Budget,
    recorder: &mut TreeRecorder,
) -> Result<(), UnpackError> {
    file.seek(SeekFrom::Start(0))?;
    let mut archive = ::tar::Archive::new(file);
    // The streaming pass checks payload lengths *and* reads through the
    // padding. A successful seek alone wouldn't detect missing padding.
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type().as_byte();
        if matches!(kind, b'g' | b'x' | b'L' | b'K') {
            continue;
        }
        let path = paths::relative(&entry.path()?)?;
        if path.as_os_str().is_empty() && kind == b'5' {
            continue;
        }
        match kind {
            b'5' => {
                root.directories(&path)?;
                recorder.record_dir(&path);
            }
            0 | b'0' | b'7' => {
                let mut output = root.file(&path)?;
                let mut hasher = Hasher::new();
                let copied = budget.copy(&mut entry, |part| {
                    hasher.update(part);
                    root.storage().write(&mut output, part).map_err(Into::into)
                })?;
                if copied != entry.size() {
                    return Err(paths::violation(
                        &path,
                        "tar entry size changed during extraction",
                    ));
                }
                // Mode bits above 0o777 (setuid, setgid, sticky) are dropped.
                let mode = entry.header().mode()? & 0o777;
                root.storage().set_mode(&output, Permissions::new(mode))?;
                recorder.record_file(&path, mode & 0o111 != 0, hasher.finalize());
            }
            _ => {}
        }
    }
    Ok(())
}
