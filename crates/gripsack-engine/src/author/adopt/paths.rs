//! Spec: docs/spec/authoring.md
//!
//! The path asked for, as a path below `$HOME`.

use crate::port::FsRead;
use crate::workspace;
use std::path::{Component, Path, PathBuf};

pub(super) fn resolve_target_path(raw: &Path, start: &Path, home: &Path) -> PathBuf {
    let expanded = if let Ok(rest) = raw.strip_prefix("~") {
        if rest.as_os_str().is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        }
    } else if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        start.join(raw)
    };
    normalize_lexical(&expanded)
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

/// Strip `$HOME/` (or its physical path) from `abs_path`, returning the
/// `/`-separated relative path strictly below `$HOME`.
pub(super) fn strip_under_home<F: FsRead>(fs: &F, abs_path: &Path, home: &Path) -> Option<String> {
    let rel = abs_path.strip_prefix(home).ok().or_else(|| {
        let phys_home = workspace::physical_path(fs, home)?;
        abs_path.strip_prefix(&phys_home).ok()
    })?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(p) => parts.push(p.to_str()?),
            Component::RootDir
            | Component::CurDir
            | Component::ParentDir
            | Component::Prefix(_) => {
                return None;
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
