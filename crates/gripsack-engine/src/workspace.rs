//! Spec: docs/spec/cli.md
//!
//! Workspace discovery and `init`. Discovery observes through `FsRead`
//! (which directories at or above the start hold a `gripsack.toml`, and
//! whether the home workspace does) and then chooses with [`choose`], a pure
//! function of what was seen. `init` writes the starter file and, with
//! `--home`, makes the directory the home workspace; it never replaces a
//! file or a home workspace that exists. [`read`] reads the two files of a
//! workspace through their readers.
//!
//! The filesystem is rooted at `/`. A directory is reached one entry at a
//! time, following links here and not in the port, so the path a workspace
//! is known by has no link in it and two spellings of one directory compare
//! equal.

use crate::port::{Fs, FsRead, Host, Name, ObjectKind, Permissions};
pub use gripsack_kernel::discover::{Choice, Kind, Scope};
use gripsack_manifest::diag::{
    Code, DeclarationCode, Diagnostic, FileCode, FileId, Report, Sources, WorkspaceCode,
};
use gripsack_manifest::lock::{self, Lock};
use gripsack_manifest::model::Manifest;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The file that makes a directory a workspace.
pub const MANIFEST: &str = "gripsack.toml";
/// The lock beside it.
pub const LOCK: &str = "gripsack.lock";
/// The tree of home files in a workspace.
pub const HOME_TREE: &str = "home";

/// What discovery saw.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Seen {
    /// For the start directory and then each directory above it, up to the
    /// root: whether it holds a `gripsack.toml`.
    pub ancestors: Vec<bool>,
    /// Whether the home workspace holds one.
    pub home: bool,
    /// The position in `ancestors` of the home workspace's directory, when
    /// the start is inside it.
    pub home_at: Option<usize>,
}

/// The workspace a command uses, from what was seen: the nearest
/// `gripsack.toml` at or above the start, else the home workspace. Under
/// [`Scope::Home`] the search is skipped, so a home command never uses a
/// project (`CLI-5`, `gripsack_kernel::discover::choose`).
pub fn choose(scope: Scope, seen: &Seen) -> Choice {
    gripsack_kernel::discover::choose(scope, &seen.ancestors, seen.home, seen.home_at)
}

/// A workspace that was found.
#[derive(Debug)]
pub struct Workspace<D> {
    /// The directory, pinned: `gripsack.toml` and `gripsack.lock` are read
    /// relative to it.
    pub dir: D,
    /// Its path from the root, without a link in it.
    pub path: PathBuf,
    pub kind: Kind,
}

/// A directory reached from the root: the handle of every directory on the
/// way, the root's first, and the name of each below the root.
pub(crate) struct Reached<D> {
    pub(crate) dirs: Vec<D>,
    pub(crate) names: Vec<Name>,
}

impl<D> Reached<D> {
    pub(crate) fn path(&self) -> PathBuf {
        let mut path = PathBuf::from("/");
        self.names.iter().for_each(|name| path.push(name.as_path()));
        path
    }
}

/// More links than any real path has: a cycle.
const LINKS: usize = 40;

fn not_a_directory() -> io::Error {
    io::Error::new(io::ErrorKind::NotADirectory, "not a directory")
}

/// The parts of `path`, to walk in order.
fn parts(path: &Path) -> Vec<OsString> {
    path.components()
        .map(|component| component.as_os_str().to_owned())
        .collect()
}

/// Opens the directory `path` names, entry by entry from the root. A link
/// is read and followed here, so the names that come back spell the
/// directory itself.
pub(crate) fn reach<F: FsRead>(fs: &F, path: &Path) -> io::Result<Reached<F::Dir>> {
    walk(fs, path, &mut None)
}

/// Reach sibling directories through one pinned chain. A link can lead
/// anywhere (including back up the chain), so only retain a parent when
/// no link was followed and the next walk has its full link budget.
pub(crate) fn reach_sibling<F: FsRead>(
    fs: &F,
    path: &Path,
    previous: &mut Option<Reached<F::Dir>>,
) -> io::Result<Option<F::Dir>> {
    let mut link = None;
    let mut reached = match (previous.take(), path.parent(), path.file_name()) {
        (Some(parent), Some(base), Some(child)) if parent.path() == base => {
            follow(fs, parent, VecDeque::from([child.to_owned()]), &mut link)?
        }
        _ => walk(fs, path, &mut link)?,
    };
    let dir = reached.dirs.pop();
    if link.is_none() && reached.names.pop().is_some() {
        *previous = Some(reached);
    }
    Ok(dir)
}

fn walk<F: FsRead>(
    fs: &F,
    path: &Path,
    after_first_link: &mut Option<usize>,
) -> io::Result<Reached<F::Dir>> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path does not start at the root",
        ));
    }
    let reached = Reached {
        dirs: vec![fs.root()?],
        names: Vec::new(),
    };
    follow(fs, reached, parts(path).into(), after_first_link)
}

fn follow<F: FsRead>(
    fs: &F,
    mut reached: Reached<F::Dir>,
    mut pending: VecDeque<OsString>,
    after_first_link: &mut Option<usize>,
) -> io::Result<Reached<F::Dir>> {
    let mut links = 0usize;
    while let Some(part) = pending.pop_front() {
        match Path::new(&part).components().next() {
            None | Some(Component::CurDir) => {}
            Some(Component::RootDir | Component::Prefix(_)) => {
                reached.dirs.truncate(1);
                reached.names.clear();
            }
            Some(Component::ParentDir) => {
                if reached.names.pop().is_some() {
                    reached.dirs.pop();
                }
            }
            Some(Component::Normal(entry)) => {
                let name = Name::new(entry)?;
                let Some(current) = reached.dirs.last() else {
                    return Err(not_a_directory());
                };
                match fs.open_dir(current, &name) {
                    Ok(dir) => {
                        reached.dirs.push(dir);
                        reached.names.push(name);
                    }
                    Err(open_err) => match fs.metadata(current, &name)?.kind {
                        ObjectKind::Symlink => {
                            // Before the first expansion, pending is exactly the
                            // suffix of the supplied path after the link.
                            after_first_link.get_or_insert(pending.len());
                            links = links.saturating_add(1);
                            if links > LINKS {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "too many links to follow",
                                ));
                            }
                            let target = fs.read_link(current, &name)?;
                            parts(&target)
                                .into_iter()
                                .rev()
                                .for_each(|part| pending.push_front(part));
                        }
                        ObjectKind::Dir => return Err(open_err),
                        ObjectKind::File | ObjectKind::Other => {
                            return Err(not_a_directory());
                        }
                    },
                }
            }
        }
    }
    Ok(reached)
}

/// Only reconstruct the link's spelling on failure, from the same walk
/// that failed: no second lookup of a possibly changed directory.
fn workspace_dir<'p, F: FsRead>(
    fs: &F,
    path: &'p Path,
) -> Result<Reached<F::Dir>, (io::Error, Option<&'p Path>)> {
    let mut tail = None;
    walk(fs, path, &mut tail).map_err(|error| (error, tail.and_then(|n| path.ancestors().nth(n))))
}

/// The directory `path` names, opened from the root with every link on the
/// way followed, and the path that spells it without a link.
pub(crate) fn directory<F: FsRead>(fs: &F, path: &Path) -> io::Result<(F::Dir, PathBuf)> {
    let mut reached = reach(fs, path)?;
    let spelled = reached.path();
    reached
        .dirs
        .pop()
        .map(|dir| (dir, spelled))
        .ok_or_else(not_a_directory)
}

/// The link-free physical path of an existing directory, read through `FsRead`.
pub fn physical_path<F: FsRead>(fs: &F, path: &Path) -> Option<PathBuf> {
    reach(fs, path).ok().map(|reached| reached.path())
}

/// Whether `dir` holds a `gripsack.toml`: a regular file of that name.
fn holds<F: FsRead>(fs: &F, dir: &F::Dir) -> io::Result<bool> {
    match fs.metadata(dir, &entry(MANIFEST)?) {
        Ok(metadata) => Ok(metadata.kind == ObjectKind::File),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Where the user's configuration lives: `$XDG_CONFIG_HOME`, else
/// `~/.config`. A value that is not an absolute path is not one.
fn config_home(host: &Host) -> Option<PathBuf> {
    let absolute = |name: &str| {
        host.var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|home| home.join(".config")))
}

/// Where the home workspace is: `${XDG_CONFIG_HOME:-~/.config}/gripsack`,
/// usually a link to a dotfiles repository. `None` when the environment
/// names no home directory.
pub fn home_location(host: &Host) -> Option<PathBuf> {
    config_home(host).map(|config| config.join("gripsack"))
}

fn no_workspace(message: String, help: &str) -> Report {
    Report::one(Diagnostic::new(Code::Workspace(WorkspaceCode::NoWorkspace), message).help(help))
}

const HOW_TO_START: &str = "run `grip init` to start a project here, or `grip init --home` to make this directory the home workspace";
const HOW_TO_START_HOME: &str = "run `grip init --home` in the directory that holds your dotfiles";
const HOME_LINK_HELP: &str = "use the existing directory's physical path for the home workspace link; if there is no home workspace yet, run `grip init --home` in your dotfiles directory";

/// Finds the workspace for a command started in `start` (the current
/// directory, or `-C DIR`; absolute). Nothing is read but directory entries:
/// the caller reads the files of the workspace it gets.
pub fn discover<F: FsRead>(
    fs: &F,
    host: &Host,
    start: &Path,
    scope: Scope,
) -> Result<Workspace<F::Dir>, Report> {
    let unreadable = |path: &Path, error: &io::Error| {
        no_workspace(
            format!(
                "no workspace found: `{}` cannot be read: {error}",
                path.display()
            ),
            "name a directory that exists with `-C DIR`",
        )
    };
    let location = home_location(host);
    let through_link = |path: &Path, link: &Path, error: &io::Error, help| {
        no_workspace(
            format!(
                "no workspace found: `{}` goes through symlink `{}` and cannot be read: {error}",
                path.display(),
                link.display()
            ),
            help,
        )
    };
    let mut missing_home = None;
    let home = match &location {
        None => None,
        Some(location) => match workspace_dir(fs, location) {
            Ok(reached) => Some(reached),
            // No such directory, or something that is not one: no home
            // workspace.
            Err((error, link))
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                missing_home = link.map(|link| (location, link, error));
                None
            }
            Err((error, link)) => {
                return Err(match link {
                    Some(link) => through_link(location, link, &error, HOME_LINK_HELP),
                    None => unreadable(location, &error),
                });
            }
        },
    };
    let mut seen = Seen::default();
    if let Some(home) = &home {
        seen.home = match home.dirs.last() {
            Some(dir) => holds(fs, dir).map_err(|error| unreadable(&home.path(), &error))?,
            None => false,
        };
    }
    // A home command does not look at the start at all.
    let mut started = match scope {
        Scope::Home => None,
        Scope::HomeOrProject if home.is_some() || missing_home.is_some() => None,
        Scope::HomeOrProject | Scope::ProjectOrHome => {
            let reached = workspace_dir(fs, start).map_err(|(error, link)| match link {
                Some(link) => through_link(
                    start,
                    link,
                    &error,
                    "use the existing workspace directory's physical path with `-C DIR`",
                ),
                None => unreadable(start, &error),
            })?;
            for dir in reached.dirs.iter().rev() {
                let found = holds(fs, dir).map_err(|error| unreadable(start, &error))?;
                seen.ancestors.push(found);
            }
            seen.home_at = home.as_ref().and_then(|home| {
                reached
                    .names
                    .starts_with(&home.names)
                    .then(|| reached.names.len().saturating_sub(home.names.len()))
            });
            Some(reached)
        }
    };
    let found = match choose(scope, &seen) {
        Choice::Ancestor(position, kind) => started.take().and_then(|mut reached| {
            let depth = reached.names.len().checked_sub(position)?;
            reached.names.truncate(depth);
            reached.dirs.truncate(depth.saturating_add(1));
            Some((reached, kind))
        }),
        Choice::Home => home.map(|reached| (reached, Kind::Home)),
        Choice::Nothing => None,
    };
    if let Some((mut reached, kind)) = found {
        let path = reached.path();
        if let Some(dir) = reached.dirs.pop() {
            return Ok(Workspace { dir, path, kind });
        }
    }
    if let Some((location, link, error)) = missing_home {
        return Err(through_link(location, link, &error, HOME_LINK_HELP));
    }
    let place = location.map_or_else(
        || String::from("no home directory is set, so there is no home workspace either"),
        |location| format!("there is no home workspace at `{}`", location.display()),
    );
    Err(match scope {
        Scope::Home | Scope::HomeOrProject => {
            no_workspace(format!("no workspace found: {place}"), HOW_TO_START_HOME)
        }
        Scope::ProjectOrHome => no_workspace(
            format!(
                "no workspace found: there is no `{MANIFEST}` in `{}` or in a directory above it, and {place}",
                start.display()
            ),
            HOW_TO_START,
        ),
    })
}

/// What `grip init` writes: a file that reads, with the one line to change.
pub const STARTER: &str = "\
# gripsack.toml: your tools, environments and dotfiles.
# `grip check` validates this file; `grip shell` starts a shell with its tools.

[tools]
# ripgrep = \"github:BurntSushi/ripgrep\"
";

/// What `init` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Initialized {
    /// The `gripsack.toml`.
    pub manifest: PathBuf,
    /// It was written now; `false` when `--home` found one and kept it.
    pub wrote_manifest: bool,
    /// With `--home`: the `home/` directory, when it was created now.
    pub home_tree: Option<PathBuf>,
    /// With `--home`: the link that makes the directory the home workspace,
    /// when it was created now.
    pub link: Option<PathBuf>,
}

fn refused(message: String, help: impl Into<String>) -> Report {
    Report::one(Diagnostic::new(Code::Workspace(WorkspaceCode::InitRefused), message).help(help))
}

fn entry(text: &str) -> io::Result<Name> {
    Name::new(text).map_err(io::Error::from)
}

/// Writes the starter file under a temporary name and gives it its name
/// only if nothing has it: a `gripsack.toml` is never replaced and never
/// half written. `Ok(false)` when one exists.
fn write_starter<F: Fs>(fs: &F, dir: &F::Dir) -> io::Result<bool> {
    let name = entry(MANIFEST)?;
    match fs.metadata(dir, &name) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let staged = entry("gripsack.toml.tmp")?;
    match fs.unlink(dir, &staged) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = fs.create_file(dir, &staged, Permissions::new(0o644))?;
    fs.write(&mut file, STARTER.as_bytes())?;
    fs.sync_file(&file)?;
    match fs.rename_noreplace(dir, &staged, dir, &name) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs.unlink(dir, &staged)?;
            return Ok(false);
        }
        Err(error) => return Err(error),
    }
    fs.sync_dir(dir)?;
    Ok(true)
}

/// Creates the directory `name` in `dir` unless it is there. `Ok(true)`
/// when it was created.
fn ensure_dir<F: Fs>(fs: &F, dir: &F::Dir, name: &Name, mode: u32) -> io::Result<bool> {
    match fs.create_dir(dir, name, Permissions::new(mode)) {
        Ok(()) => {
            fs.sync_dir(dir)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            match fs.metadata(dir, name)?.kind {
                ObjectKind::Dir | ObjectKind::Symlink => Ok(false),
                ObjectKind::File | ObjectKind::Other => Err(not_a_directory()),
            }
        }
        Err(error) => Err(error),
    }
}

/// `grip init [DIR]`: writes the starter `gripsack.toml` in `directory`
/// (absolute) and refuses when one is there (`E0405`).
///
/// With `home`, `grip init --home [DIR]`: makes the directory the home
/// workspace. A `gripsack.toml` that is there is kept, so a fresh clone of a
/// dotfiles repository needs nothing else; `home/` is created; and
/// `${XDG_CONFIG_HOME:-~/.config}/gripsack` becomes a link to the directory,
/// unless it is the directory. Another home workspace is never replaced.
pub fn init<F: Fs>(
    fs: &F,
    host: &Host,
    directory: &Path,
    home: bool,
) -> Result<Initialized, Report> {
    let failed = |what: &Path, error: &io::Error| {
        refused(
            format!("cannot initialise `{}`: {error}", what.display()),
            "name a directory that exists and that you may write to",
        )
    };
    let mut reached = reach(fs, directory).map_err(|error| failed(directory, &error))?;
    let path = reached.path();
    let Some(dir) = reached.dirs.pop() else {
        return Err(failed(directory, &not_a_directory()));
    };
    let manifest = path.join(MANIFEST);
    let mut done = Initialized {
        manifest: manifest.clone(),
        wrote_manifest: false,
        home_tree: None,
        link: None,
    };
    if !home {
        if !write_starter(fs, &dir).map_err(|error| failed(&manifest, &error))? {
            return Err(refused(
                format!("`{}` exists already", manifest.display()),
                "edit that file; `grip check` validates it",
            ));
        }
        done.wrote_manifest = true;
        return Ok(done);
    }

    // Everything that can refuse comes before the first write.
    let Some(config) = config_home(host) else {
        return Err(refused(
            String::from("there is no place for a home workspace: `HOME` is not set"),
            "set `HOME` or `XDG_CONFIG_HOME` to an absolute path",
        ));
    };
    let link = config.join("gripsack");
    let existing = match reach(fs, &link) {
        Ok(existing) => Some(existing),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed(&link, &error)),
    };
    let linked = match existing {
        Some(existing) if existing.names == reached.names => true,
        Some(existing) => {
            return Err(refused(
                format!(
                    "a home workspace exists already: `{}` is `{}`",
                    link.display(),
                    existing.path().display()
                ),
                format!(
                    "there is one home workspace; remove `{}` first if `{}` is to replace it",
                    link.display(),
                    path.display()
                ),
            ));
        }
        None => false,
    };

    done.wrote_manifest = write_starter(fs, &dir).map_err(|error| failed(&manifest, &error))?;
    let tree = entry(HOME_TREE).map_err(|error| failed(&path, &error))?;
    let home_tree = path.join(HOME_TREE);
    if ensure_dir(fs, &dir, &tree, 0o755).map_err(|error| failed(&home_tree, &error))? {
        done.home_tree = Some(home_tree);
    }
    if !linked {
        make_link(fs, &config, &path).map_err(|error| failed(&link, &error))?;
        done.link = Some(link);
    }
    Ok(done)
}

/// Makes `CONFIG/gripsack` a link to `target`, creating `CONFIG` in its
/// parent when it is missing.
fn make_link<F: Fs>(fs: &F, config: &Path, target: &Path) -> io::Result<()> {
    let missing = || io::Error::new(io::ErrorKind::NotFound, "no such directory");
    let config_dir = match reach(fs, config) {
        Ok(mut reached) => reached.dirs.pop().ok_or_else(missing)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = config.parent().ok_or_else(missing)?;
            let name = config
                .file_name()
                .ok_or_else(missing)
                .and_then(|name| Name::new(name).map_err(io::Error::from))?;
            let parent_dir = reach(fs, parent)?.dirs.pop().ok_or_else(missing)?;
            ensure_dir(fs, &parent_dir, &name, 0o700)?;
            reach(fs, config)?.dirs.pop().ok_or_else(missing)?
        }
        Err(error) => return Err(error),
    };
    fs.symlink(&config_dir, &entry("gripsack")?, target)?;
    fs.sync_dir(&config_dir)
}

/// The two files of a workspace as they were read: the manifest and the
/// lock when they could be used, and what their readers refused.
#[derive(Debug)]
pub struct Files {
    /// `None` when `gripsack.toml` is gone or was refused.
    pub manifest: Option<Manifest>,
    /// The text of `gripsack.toml` as it is on disk, when it was read.
    pub manifest_text: Option<String>,
    /// The [`FileId`] under which `manifest_text` was registered in `sources`.
    pub manifest_file: Option<FileId>,
    /// `None` when `gripsack.lock` was refused. No lock is an empty lock:
    /// nothing is pinned yet.
    pub lock: Option<Lock>,
    /// The text of `gripsack.lock` as it is on disk, when there is one.
    pub lock_text: Option<String>,
    /// What the two readers found, the manifest's first.
    pub diagnostics: Vec<Diagnostic>,
}

/// The name a diagnostic shows for a file of the workspace: the bare name
/// when the command was started in the workspace, else the whole path.
pub(crate) fn shown(found: &Path, start: &Path, file: &str) -> String {
    if found == start {
        file.to_owned()
    } else {
        found.join(file).display().to_string()
    }
}

/// The text of `file` in the workspace, `None` when there is no such file.
fn text_of<F: FsRead>(
    fs: &F,
    workspace: &Workspace<F::Dir>,
    file: &str,
) -> Result<Option<String>, Diagnostic> {
    let path = workspace.path.join(file);
    let unreadable = |error: &dyn std::fmt::Display| {
        Diagnostic::new(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            format!(
                "the workspace cannot be read: `{}`: {error}",
                path.display()
            ),
        )
        .help(format!("make `{}` a file you may read", path.display()))
    };
    let name = Name::new(file).map_err(|error| unreadable(&error))?;
    match fs.read(&workspace.dir, &name) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|error| {
            Diagnostic::new(
                Code::File(FileCode::TomlSyntax),
                format!(
                    "`{}` is not UTF-8 text: the byte at offset {} is not part of a character",
                    path.display(),
                    error.utf8_error().valid_up_to()
                ),
            )
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable(&error)),
    }
}

/// Reads `gripsack.toml` and `gripsack.lock` of `found` through their
/// readers and registers their text in `sources`, under the names a
/// diagnostic shows for a command started in `start`. Nothing is written
/// and nothing else is read.
pub fn read<F: FsRead>(
    fs: &F,
    found: &Workspace<F::Dir>,
    start: &Path,
    sources: &mut Sources,
) -> Files {
    let mut diagnostics = Vec::new();
    let mut text = |file: &str, diagnostics: &mut Vec<Diagnostic>| match text_of(fs, found, file) {
        Ok(Some(text)) => {
            let id = sources.add(shown(&found.path, start, file), text.as_str());
            Some((id, text))
        }
        Ok(None) => None,
        Err(diagnostic) => {
            diagnostics.push(diagnostic);
            None
        }
    };
    let mark = diagnostics.len();
    let manifest_raw = text(MANIFEST, &mut diagnostics);
    if manifest_raw.is_none() && diagnostics.len() == mark {
        // It was there when the workspace was found.
        diagnostics.push(
            Diagnostic::new(
                Code::Workspace(WorkspaceCode::NoWorkspace),
                format!(
                    "no workspace found: `{}` is gone",
                    found.path.join(MANIFEST).display()
                ),
            )
            .help("run the command again"),
        );
    }
    let manifest_file = manifest_raw.as_ref().map(|(id, _)| *id);
    let manifest_text = manifest_raw.as_ref().map(|(_, text)| text.clone());
    let manifest = manifest_raw.and_then(|(file, text)| {
        let parsed = gripsack_manifest::read(file, &text)
            .map_err(|report| diagnostics.extend(report.diagnostics().iter().cloned()))
            .ok()?;
        if found.kind == Kind::Home {
            let mut refused = false;
            if let Some(name) = parsed.name() {
                diagnostics.push(
                    Diagnostic::new(
                        Code::Declaration(DeclarationCode::ProjectOnlyKey),
                        "`name` is only allowed in a project workspace",
                    )
                    .at(name.span)
                    .help("remove `name` from the home workspace; home environments use their own name in `GRIPSACK_SHELL`"),
                );
                refused = true;
            }
            if let Some(span) = parsed.tool_paths_span() {
                diagnostics.push(
                    Diagnostic::new(
                        Code::Declaration(DeclarationCode::ProjectOnlyKey),
                        "`tool_paths` is only allowed in a project workspace",
                    )
                    .at(span)
                    .help("remove `tool_paths` from the home workspace; use `[files]` or `[env]` `{ tool = \"NAME\" }` in home"),
                );
                refused = true;
            }
            if refused {
                return None;
            }
        }
        Some(parsed)
    });
    let (lock, lock_text) = match text(LOCK, &mut diagnostics) {
        Some((file, text)) => (
            lock::read(file, &text)
                .map_err(|report| diagnostics.extend(report.diagnostics().iter().cloned()))
                .ok(),
            Some(text),
        ),
        None => (Some(Lock::default()), None),
    };
    Files {
        manifest,
        manifest_text,
        manifest_file,
        lock,
        lock_text,
        diagnostics,
    }
}
