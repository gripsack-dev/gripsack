//! Spec: docs/spec/deploy.md
//!
//! Reading what a destination comes from: a workspace file or link, or an
//! entry of a tool's tree.

use super::super::DeployError;
use super::super::generation::{Mode, Slot};
use super::super::observe::one;
use super::locate::locate;
use super::plan::{Payloads, file_tree};
use super::publish::Body;
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::Sha256;
use crate::workspace;
use gripsack_manifest::home::{self, HomePlan, ToolPath};
use gripsack_manifest::model::Source;
use gripsack_manifest::resolve::ResolvedTool;
use std::io;
use std::path::{Path, PathBuf};

pub(super) enum Opened<T> {
    File { file: T, executable: bool },
    Link(PathBuf),
}

/// Open once, whether the caller needs the bytes or just their digest.
pub(super) fn open_source<F: FsRead>(
    fs: &F,
    path: &Path,
    previous: &mut Option<(PathBuf, F::Dir)>,
) -> io::Result<Opened<F::File>> {
    let Some((dir, name, kind)) = locate(fs, path, previous.take())? else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not there", path.display()),
        ));
    };
    let body = match kind {
        ObjectKind::Symlink => Ok(Opened::Link(fs.read_link(&dir, &name)?)),
        ObjectKind::File => {
            let (file, meta) = fs.open_file_with_metadata(&dir, &name)?;
            Ok(Opened::File {
                file,
                executable: meta.permissions.bits() & 0o111 != 0,
            })
        }
        ObjectKind::Dir | ObjectKind::Other => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a file", path.display()),
        )),
    }?;
    *previous = path.parent().map(|parent| (parent.to_owned(), dir));
    Ok(body)
}

/// Where a tool's tree is: its object in the store, or an `editable:` tool's
/// working tree.
fn tool_root(tool: &ResolvedTool, state: &Path, workspace: &Path) -> io::Result<PathBuf> {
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
        | Source::Path(_) => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("tool `{}` has no tree", tool.name),
        )),
    }
}

/// Every file and link below `dir`, by its path from it.
pub(super) fn files<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    out: &mut Vec<String>,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let path = if prefix.is_empty() {
            text.to_owned()
        } else {
            format!("{prefix}/{text}")
        };
        match fs.metadata(dir, &name)?.kind {
            ObjectKind::Dir => files(fs, &fs.open_dir(dir, &name)?, &path, out)?,
            ObjectKind::File | ObjectKind::Symlink => out.push(path),
            ObjectKind::Other => {}
        }
    }
    Ok(())
}

/// The path an entry of a tool names, together with its path relative to the
/// tool's root (empty for the root itself).
pub(super) fn tool_path_with_rel<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    tool: &gripsack_manifest::names::ToolName,
    path: &ToolPath,
    state: &Path,
    workspace: &Path,
) -> io::Result<(PathBuf, String)> {
    let found = plan
        .tools
        .iter()
        .find(|resolved| resolved.name == *tool)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no tool `{tool}`")))?;
    let root = tool_root(found, state, workspace)?;
    match path {
        ToolPath::Root => Ok((root, String::new())),
        ToolPath::Path(path) => Ok((root.join(path.as_str()), path.as_str().to_owned())),
        ToolPath::Glob(glob) => {
            let mut reached = workspace::reach(fs, &root)?;
            let dir = reached
                .dirs
                .pop()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let mut all = Vec::new();
            files(fs, &dir, "", &mut all)?;
            let matched: Vec<&String> = all
                .iter()
                .filter(|path| home::matches(glob, path))
                .collect();
            match matched.as_slice() {
                [one] => Ok((root.join(one), (*one).clone())),
                _ => Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "`{glob}` matches {} entries of tool `{tool}`, not one",
                        matched.len()
                    ),
                )),
            }
        }
    }
}

/// The path an entry of a tool names: its root, an entry of it, or the one
/// entry its glob matches.
pub(super) fn tool_path<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    tool: &gripsack_manifest::names::ToolName,
    path: &ToolPath,
    state: &Path,
    workspace: &Path,
) -> io::Result<PathBuf> {
    tool_path_with_rel(fs, plan, tool, path, state, workspace).map(|(full, _)| full)
}

/// The object a `{ tool }` link names: no live file equals it.
pub(super) fn tool_object(target: &Path) -> Sha256 {
    let mut bytes = b"gripsack-tool\0".to_vec();
    bytes.extend_from_slice(target.as_os_str().as_encoded_bytes());
    Sha256::of(&bytes)
}

/// What an absent destination names: no live file and no object equals it.
pub(super) fn absent_object() -> Sha256 {
    Sha256::of(b"gripsack-absent\0")
}

pub(super) fn mode(mode: home::Mode) -> Mode {
    match mode {
        home::Mode::Link => Mode::Link,
        home::Mode::Copy => Mode::Copy,
        home::Mode::Block => Mode::Block,
        home::Mode::Patch => Mode::Patch,
        home::Mode::Seed => Mode::Seed,
        home::Mode::Absent => Mode::Absent,
    }
}

/// Identify a link or copy from one open source. Only a publishing plan
/// needs the bytes; a preview needs the opposite executable bit for copies.
pub(super) fn entry<F: FsRead>(
    fs: &F,
    opened: Opened<F::File>,
    name: &Name,
    slot: &mut Slot,
    payloads: &mut Payloads<'_>,
) -> io::Result<Option<Body>> {
    let body = match opened {
        Opened::Link(target) => Body::Link { target },
        Opened::File { file, executable } => {
            slot.exec = executable;
            if let Payloads::Preview(aliases) = payloads {
                let content = Sha256::of_file(fs, &file)?;
                slot.object = file_tree(name, content, executable);
                if matches!(slot.mode, Mode::Copy | Mode::Seed) {
                    aliases.insert(slot.object, file_tree(name, content, !executable));
                }
                return Ok(None);
            }
            Body::File {
                bytes: fs.read_file(&file)?,
                executable,
            }
        }
    };
    slot.object = one(name, body.node());
    Ok(Some(body))
}

/// `E0516`: an external link's target that is its own destination, or a
/// path under the state directory, as written: an external link is not a
/// store pin. Nothing is resolved (#613).
pub(super) fn external(
    destination: &gripsack_manifest::names::Destination,
    target: &str,
    home: &Path,
    state: &Path,
) -> Result<(), DeployError> {
    let at = match destination.under_home() {
        Some(rest) => home.join(rest),
        None => PathBuf::from(destination.as_str()),
    };
    let target_path = Path::new(target);
    if target_path == at {
        return Err(DeployError::ExternalTarget {
            destination: destination.to_string(),
            target: target.to_owned(),
            why: "it is the link itself",
        });
    }
    if target_path.starts_with(state) {
        return Err(DeployError::ExternalTarget {
            destination: destination.to_string(),
            target: target.to_owned(),
            why: "it is inside the state directory, which Gripsack manages",
        });
    }
    Ok(())
}
