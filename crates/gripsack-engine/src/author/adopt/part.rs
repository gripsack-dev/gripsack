//! Spec: docs/spec/authoring.md
//!
//! A part of a file of the user's: the lines of a block, or some keys, as
//! they are to stand in the workspace.

use super::observe::{Found, workspace_file};
use crate::deploy::generation::{Keys, digest};
use crate::deploy::observe::{block_digest, span};
use crate::port::FsRead;
use gripsack_kernel::adopt::Source;
use gripsack_kernel::block;
use gripsack_kernel::deploy::Live;
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic};
use gripsack_manifest::document::{self, Change, Format, KeyPath, shown};
use gripsack_manifest::names::{Destination, RelPath};

fn refused(what: String, help: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Code::Command(CommandCode::AdoptRefused), what).help(help)
}

/// The lines between the markers, in place of the file they are in. They are
/// written as the splice reads them, so an apply finds them unchanged.
pub(super) fn block_of<F: FsRead>(
    fs: &F,
    workspace: &F::Dir,
    path: &RelPath,
    dest: &Destination,
    found: &mut Found,
) -> Result<Source, Diagnostic> {
    let Some(file) = &mut found.file else {
        return Ok(Source::Other);
    };
    let content = span(&file.bytes).map_err(|_| {
        refused(
            format!("the Gripsack block of `{dest}` is malformed: its markers cannot be placed"),
            "repair the markers, then adopt it again",
        )
    })?;
    let Some(content) = content else {
        return Ok(Source::Other);
    };
    let lines = block_digest(&content);
    found.live = Live::Span {
        digest: digest(&lines),
    };
    file.bytes = block::normalize(&content);
    if !file.bytes.is_empty() {
        file.bytes.push(b'\n');
    }
    file.executable = false;
    Ok(match workspace_file(fs, workspace, path) {
        Ok(None) => Source::Absent,
        Ok(Some((bytes, executable))) => {
            file.executable = executable;
            if block_digest(&bytes) == lines {
                Source::Same
            } else {
                Source::Other
            }
        }
        Err(()) => Source::Other,
    })
}

/// The keys of the workspace's file and those `asked` for, with the values
/// they have in the file of the user's.
pub(super) fn keys_of<F: FsRead>(
    fs: &F,
    workspace: &F::Dir,
    (path, format): (&RelPath, Format),
    dest: &Destination,
    asked: &[KeyPath],
    found: &mut Found,
) -> Result<Source, Diagnostic> {
    let Some(file) = &mut found.file else {
        return Ok(Source::Other);
    };
    let unread = |what: &str, why: &dyn std::fmt::Display| {
        refused(
            format!("`{what}` cannot be read as {}: {why}", format.word()),
            "repair the file, then adopt it again",
        )
    };
    let live = std::str::from_utf8(&file.bytes)
        .map_err(|why| unread(dest.as_str(), &why))
        .and_then(|text| document::read(format, text).map_err(|why| unread(dest.as_str(), &why)))?;
    let (source, held, text) = match workspace_file(fs, workspace, path) {
        Ok(None) => (Source::Absent, Vec::new(), String::new()),
        Ok(Some((bytes, executable))) => {
            file.executable = executable;
            let text = String::from_utf8(bytes).map_err(|why| unread(path.as_str(), &why))?;
            let held = document::keys(format, &text).map_err(|why| unread(path.as_str(), &why))?;
            (Source::Same, held, text)
        }
        Err(()) => return Ok(Source::Other),
    };
    let mut wanted: Vec<KeyPath> = held.iter().map(|(key, _)| key.clone()).collect();
    wanted.extend(
        asked
            .iter()
            .filter(|key| !wanted.contains(key))
            .cloned()
            .collect::<Vec<_>>(),
    );
    let mut values = Vec::new();
    for key in wanted {
        let value = live
            .get(&key)
            .ok()
            .flatten()
            .ok_or_else(|| {
                refused(
                    format!("`{dest}` has no key `{}`", shown(&key)),
                    "name keys the file has; one that the patch has and the file lost is taken out of the patch by hand",
                )
            })?
            .literal(format);
        document::owns(format, &key)
            .and_then(|()| document::holds(format, &value))
            .map_err(|why| {
                refused(
                    format!(
                        "`{}` of `{dest}` cannot be a key of a patch: {why}",
                        shown(&key)
                    ),
                    "name another key",
                )
            })?;
        values.push((key, value));
    }
    let changes: Vec<Change> = values
        .iter()
        .map(|(path, value)| Change {
            path: path.clone(),
            value: Some(value.clone()),
        })
        .collect();
    let next = document::edited(format, &text, &changes).map_err(|why| {
        refused(
            format!("the keys cannot be written into `{path}`: {why}"),
            "write them there by hand",
        )
    })?;
    // What the file says is what counts: a table asked for is its values.
    let keys = document::keys(format, &next).map_err(|why| unread(path.as_str(), &why))?;
    let source = match source {
        Source::Same if keys != held => Source::Other,
        source @ (Source::Same | Source::Absent | Source::Other) => source,
    };
    found.live = Live::Span {
        digest: digest(&Keys::new(format, keys).object()),
    };
    file.bytes = next.into_bytes();
    if source_is_absent(&source) {
        file.executable = false;
    }
    Ok(source)
}

fn source_is_absent(source: &Source) -> bool {
    matches!(source, Source::Absent)
}
