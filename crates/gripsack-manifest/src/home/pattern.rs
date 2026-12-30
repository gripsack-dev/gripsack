//! Spec: docs/spec/manifest.md
//!
//! Globs over paths: `exclude` and the part of a tool's tree.

use super::plan::ToolPath;
use crate::names::{Glob, RelPath};
use gripsack_kernel::glob;

/// Whether `path` matches `glob`: component by component, `*` and `?`
/// within one, and a component `**` for any number of them.
#[tauten::pure]
pub fn matches(glob: &Glob, path: &str) -> bool {
    let pattern: Vec<Vec<u8>> = glob
        .as_str()
        .split('/')
        .map(|part| part.as_bytes().to_vec())
        .collect();
    let parts: Vec<Vec<u8>> = path
        .split('/')
        .map(|part| part.as_bytes().to_vec())
        .collect();
    glob::path(&pattern, &parts)
}

/// Whether `path` or a directory above it matches one of `globs`: what an
/// `exclude` leaves out, a directory with everything below it.
#[tauten::pure]
pub fn is_excluded(globs: &[Glob], path: &str) -> bool {
    excluded(globs, path)
}

/// Whether `path` or a directory above it matches one of `globs`: what an
/// `exclude` leaves out, a directory with everything below it.
pub(super) fn excluded<'g>(globs: impl IntoIterator<Item = &'g Glob>, path: &str) -> bool {
    let prefixes: Vec<&str> = path
        .match_indices('/')
        .filter_map(|(at, _)| path.get(..at))
        .chain(std::iter::once(path))
        .collect();
    globs
        .into_iter()
        .any(|glob| prefixes.iter().any(|prefix| matches(glob, prefix)))
}

/// A glob without `*` and `?` names one path.
pub(super) fn tool_path(path: Option<&Glob>) -> ToolPath {
    match path {
        None => ToolPath::Root,
        Some(glob) if glob.as_str().contains(['*', '?']) => ToolPath::Glob(glob.clone()),
        Some(glob) => match RelPath::new(glob.as_str()) {
            Ok(path) => ToolPath::Path(path),
            Err(_) => ToolPath::Glob(glob.clone()),
        },
    }
}
