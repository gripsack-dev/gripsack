//! Spec: docs/spec/cli.md
//!
//! `grip init`: the starter file and, with `--home`, the home workspace.

use super::{HOME_TREE, MANIFEST, config_home, entry, not_a_directory, reach};
use crate::port::{Fs, Host, Name, ObjectKind, Permissions};
use gripsack_manifest::diag::{Code, Diagnostic, Report, WorkspaceCode};
use std::io;
use std::path::{Path, PathBuf};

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
