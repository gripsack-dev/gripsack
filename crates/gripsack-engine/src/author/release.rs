//! Spec: docs/spec/authoring.md
//!
//! The workspace side of `grip release`: what it takes out of the workspace
//! is found and checked before the home changes ([`prepare`]), and taken out
//! after ([`Prepared::write`]). A command cut short between the two finishes
//! when it is run again.

use super::paths::{resolve_target_path, strip_under_home};
use crate::deploy::observe::{block_digest, span};
use crate::deploy::stage;
use crate::lock::driver;
use crate::port::{Fs, FsRead, Name, ObjectKind};
use crate::workspace::{self, Workspace};
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic, Report, Sources, WorkspaceCode};
use gripsack_manifest::edit::{self, ReleaseEdit};
use gripsack_manifest::names::{EnvName, RelPath};
use std::io;
use std::path::{Path, PathBuf};

/// What is asked, and where it is.
pub struct ReleaseRequest<'a> {
    pub start: &'a Path,
    pub paths: &'a [PathBuf],
    pub home: &'a Path,
    pub state: &'a Path,
    /// The environment of the current generation.
    pub env: Option<&'a EnvName>,
    /// The destinations of the current generation.
    pub managed: &'a [String],
}

/// A release the workspace allows.
#[derive(Debug)]
pub struct Prepared {
    /// The paths asked for, as destinations.
    asked: Vec<String>,
    edit: ReleaseEdit,
}

/// Whether `destination` is `asked` or lies below it.
fn at_or_below(destination: &str, asked: &str) -> bool {
    destination
        .strip_prefix(asked)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn refused(what: String, help: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Code::Command(CommandCode::ReleaseRefused), what).help(help)
}

/// What releasing `req.paths` takes out of the workspace. It writes nothing.
///
/// # Errors
///
/// `E0709` for a path that is not managed, and for a file under `home/` whose
/// content is not what its destination has; what [`edit::release_paths`]
/// refuses.
pub fn prepare<F: FsRead>(
    fs: &F,
    ws: &Workspace<F::Dir>,
    req: &ReleaseRequest<'_>,
    sources: &mut Sources,
) -> Result<Prepared, Report> {
    let asked: Vec<String> = req
        .paths
        .iter()
        .map(|raw| {
            let path = resolve_target_path(raw, req.start, req.home);
            match strip_under_home(fs, &path, req.home) {
                Some(rel) => format!("~/{rel}"),
                None => path.display().to_string(),
            }
        })
        .collect();
    let loaded = driver::load(fs, ws, req.start, sources)?;
    let listing = stage::listing(fs, &ws.path, &loaded.manifest).map_err(|error| {
        Report::one(Diagnostic::new(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            format!("cannot read workspace files: {error}"),
        ))
    })?;
    let covers = |destination: &str| asked.iter().any(|path| at_or_below(destination, path));
    let edit = edit::release_paths(
        loaded.manifest_file,
        &loaded.manifest_text,
        &loaded.lock,
        req.env,
        &listing,
        &|destination| covers(destination.as_str()),
    )?;

    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    for path in &asked {
        let known = req.managed.iter().map(String::as_str);
        let given = edit.released.iter().map(|gone| gone.destination.as_str());
        if !known.chain(given).any(|there| at_or_below(there, path)) {
            diagnostics.push(refused(
                format!("`{path}` is not managed by gripsack"),
                "`grip status PATH` says who has a path",
            ));
        }
    }
    for gone in &edit.released {
        let Some(file) = &gone.file else {
            continue;
        };
        let destination = gone.destination.as_str();
        if !same(fs, req, &ws.path.join(file.as_str()), destination) {
            diagnostics.push(refused(
                format!("`{file}` has other content than `{destination}`, and releasing would remove it"),
                format!(
                    "run `grip apply` to use the workspace's, or `grip adopt {destination}` to keep yours, then release it; or move `{file}` out of the workspace's `home/`"
                ),
            ));
        }
    }
    match Report::in_order(diagnostics) {
        Some(report) => Err(report),
        None => Ok(Prepared { asked, edit }),
    }
}

/// A link or the bytes of a file.
#[derive(PartialEq, Eq)]
enum Leaf {
    Link(PathBuf),
    File(Vec<u8>),
}

fn leaf<F: FsRead>(fs: &F, path: &Path) -> io::Result<Option<Leaf>> {
    let Some((dir, name, kind)) = stage::located(fs, path)? else {
        return Ok(None);
    };
    Ok(match kind {
        ObjectKind::File => Some(Leaf::File(fs.read(&dir, &name)?)),
        ObjectKind::Symlink => Some(Leaf::Link(fs.read_link(&dir, &name)?)),
        ObjectKind::Dir | ObjectKind::Other => None,
    })
}

/// The links of a deployment: the destination's, and the generation's.
const OURS: usize = 2;

/// Whether the workspace's file at `path` is what `destination` shows, or the
/// lines of the block there. What cannot be read is not.
fn same<F: FsRead>(fs: &F, req: &ReleaseRequest<'_>, path: &Path, destination: &str) -> bool {
    let mut at = match destination.strip_prefix("~/") {
        Some(rel) => req.home.join(rel),
        None => PathBuf::from(destination),
    };
    let Ok(Some(mut shown)) = leaf(fs, &at) else {
        return false;
    };
    for _ in 0..OURS {
        let Leaf::Link(target) = &shown else {
            break;
        };
        let next = at.parent().map(|dir| dir.join(target)).unwrap_or_default();
        if !next.starts_with(req.state) {
            break;
        }
        let Ok(Some(further)) = leaf(fs, &next) else {
            return false;
        };
        at = next;
        shown = further;
    }
    let Ok(Some(held)) = leaf(fs, path) else {
        return false;
    };
    if held == shown {
        return true;
    }
    match (&held, &shown) {
        (Leaf::File(lines), Leaf::File(text)) => span(text)
            .ok()
            .flatten()
            .is_some_and(|block| block_digest(&block) == block_digest(lines)),
        (Leaf::File(_) | Leaf::Link(_), Leaf::File(_) | Leaf::Link(_)) => false,
    }
}

impl Prepared {
    /// Whether the release is of `destination`.
    pub fn covers(&self, destination: &str) -> bool {
        self.asked.iter().any(|path| at_or_below(destination, path))
    }

    /// Whether `gripsack.toml` changes.
    pub fn edits_manifest(&self) -> bool {
        self.edit.changed
    }

    /// The files that leave the workspace.
    pub fn files(&self) -> impl Iterator<Item = &RelPath> {
        self.edit
            .released
            .iter()
            .filter_map(|gone| gone.file.as_ref())
    }

    /// Takes them out of the workspace: the entries first, so no entry is
    /// ever without its file.
    ///
    /// # Errors
    ///
    /// `E0404` when the workspace cannot be written.
    pub fn write<F: Fs>(&self, fs: &F, ws: &Workspace<F::Dir>) -> Result<(), Report> {
        if self.edit.changed {
            super::write_manifest(fs, &ws.dir, &ws.path, &self.edit.text)?;
        }
        for file in self.files() {
            unlink(fs, &ws.path.join(file.as_str()))
                .map_err(|error| super::write_error(&ws.path, file.as_str(), &error))?;
        }
        Ok(())
    }
}

fn unlink<F: Fs>(fs: &F, path: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let name = Name::new(name)?;
    let Some(dir) = workspace::reach(fs, parent)?.dirs.pop() else {
        return Err(io::ErrorKind::NotFound.into());
    };
    match fs.unlink(&dir, &name) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        Ok(()) | Err(_) => {}
    }
    fs.sync_dir(&dir)
}
