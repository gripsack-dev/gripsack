//! Spec: docs/spec/env.md
//!
//! One entry of a tool's tree on disk, as `{ tool = "NAME", path = "GLOB" }`
//! names it.

use crate::port::{FsRead, Name, ObjectKind};
use crate::workspace::reach;
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{Glob, ToolName};
use gripsack_manifest::resolve::ResolvedTool;
use std::io;
use std::path::{Path, PathBuf};

/// Walk every file, symlink, and directory below `dir`, recording paths relative to it.
fn walk_entries<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    out: &mut Vec<String>,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let rel = if prefix.is_empty() {
            text.to_owned()
        } else {
            format!("{prefix}/{text}")
        };
        match fs.metadata(dir, &name)?.kind {
            ObjectKind::Dir => {
                out.push(rel.clone());
                walk_entries(fs, &fs.open_dir(dir, &name)?, &rel, out)?;
            }
            ObjectKind::File | ObjectKind::Symlink => out.push(rel),
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// Where a tool's tree lives on disk: its store object or live `editable:` directory.
pub(crate) fn tool_root_dir(
    tool: &ResolvedTool,
    state: &Path,
    workspace: &Path,
) -> Result<PathBuf, String> {
    if let Some(tree) = tool.tree {
        return Ok(state.join("store").join(tree.to_string()));
    }
    match &tool.locked.source {
        Source::Editable(path) => Ok(workspace.join(path.as_str())),
        Source::Github { .. }
        | Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_) => Err(format!("tool `{}` has no tree", tool.name)),
    }
}

/// Resolve `{ tool = "NAME" [, path = "GLOB"] }` to `(tool_root, full_path, rel_in_tool)`.
/// A glob matches files, symlinks, or directories inside the tool's tree and
/// must match exactly one entry (`#539`, `E0126`).
pub(crate) fn resolve_tool_entry<F: FsRead>(
    fs: &F,
    tools: &[ResolvedTool],
    tool: &ToolName,
    path: Option<&Glob>,
    state: &Path,
    workspace: &Path,
) -> Result<(PathBuf, PathBuf, String), String> {
    let found = tools
        .iter()
        .find(|resolved| resolved.name == *tool)
        .ok_or_else(|| format!("tool `{tool}` is not in the environment"))?;
    let root = tool_root_dir(found, state, workspace)?;
    let Some(glob) = path else {
        return Ok((root.clone(), root, String::new()));
    };
    if !glob.as_str().contains(['*', '?']) {
        let full = root.join(glob.as_str());
        let parent = full
            .parent()
            .ok_or_else(|| format!("`{glob}` is invalid"))?;
        let leaf = full
            .file_name()
            .and_then(|n| Name::new(n).ok())
            .ok_or_else(|| format!("`{glob}` is invalid"))?;
        let exists = reach(fs, parent)
            .ok()
            .and_then(|mut reached| reached.dirs.pop())
            .is_some_and(|dir| fs.metadata(&dir, &leaf).is_ok());
        if !exists {
            return Err(format!("`{glob}` does not exist in tool `{tool}`"));
        }
        return Ok((root, full, glob.as_str().to_owned()));
    }
    let dir = reach(fs, &root)
        .map_err(|e| format!("tool `{tool}` tree cannot be read: {e}"))?
        .dirs
        .pop()
        .ok_or_else(|| format!("tool `{tool}` tree is missing"))?;
    let mut all = Vec::new();
    walk_entries(fs, &dir, "", &mut all)
        .map_err(|e| format!("tool `{tool}` tree cannot be read: {e}"))?;
    all.sort();
    let matched: Vec<&String> = all
        .iter()
        .filter(|candidate| gripsack_manifest::home::matches(glob, candidate))
        .collect();
    match matched.as_slice() {
        [one] => Ok((root.clone(), root.join(one), (*one).clone())),
        _ => Err(format!(
            "`{glob}` matches {} entries of tool `{tool}`, not one",
            matched.len()
        )),
    }
}
