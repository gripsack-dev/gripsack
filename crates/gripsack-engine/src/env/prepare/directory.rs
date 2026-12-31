//! Spec: docs/spec/env.md
//!
//! `envs/DIGEST`: what it holds, and how it gets its name.

use super::{BIN, SyncCaps, TOOLS};
use crate::port::{Fs, Name, Permissions};
use crate::session::{ResolvedVar, session};
use crate::store::object;
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{CommandName, ToolName};
use gripsack_manifest::resolve::{EnvDigest, ResolvedEnv, StorePath};
use std::io;
use std::path::{Path, PathBuf};

const DIRECTORY: Permissions = Permissions::new(0o700);
const FILE: Permissions = Permissions::new(0o600);

/// Each `editable:` tool of `env` with the directory it names in `workspace`,
/// ascending by tool.
#[tauten::pure]
pub(crate) fn working_trees<'e>(
    env: &'e ResolvedEnv,
    workspace: &Path,
) -> Vec<(&'e ToolName, PathBuf)> {
    let mut trees: Vec<(&ToolName, PathBuf)> = env
        .tools
        .iter()
        .filter_map(|tool| match &tool.locked.source {
            Source::Editable(path) => Some((&tool.name, workspace.join(path.as_str()))),
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_) => None,
        })
        .collect();
    trees.sort();
    trees
}

/// The name of `env`'s directory: for the workspace too, when the
/// environment has an `editable:` tool.
#[tauten::pure]
pub(super) fn env_digest(env: &ResolvedEnv, trees: &[(&ToolName, PathBuf)]) -> EnvDigest {
    env.digest.with_trees(
        trees
            .iter()
            .map(|(tool, directory)| (*tool, directory.as_os_str().as_encoded_bytes())),
    )
}

/// What the link of a command names: its program in the tool's object in
/// the store, or in the tool's working tree. None for a tool that has
/// neither.
fn program(at: &StorePath, store: &Path, trees: &[(&ToolName, PathBuf)]) -> Option<PathBuf> {
    let root = match at.tree {
        Some(tree) => store.join(tree.to_string()),
        None => trees
            .iter()
            .find(|(tool, _)| **tool == at.tool)
            .map(|(_, directory)| directory.clone())?,
    };
    Some(root.join(at.path.as_str()))
}

fn write_file<F: Fs>(fs: &F, dir: &F::Dir, name: &str, text: &str) -> io::Result<()> {
    let mut file = fs.create_file(dir, &Name::new(name)?, FILE)?;
    fs.write(&mut file, text.as_bytes())?;
    fs.set_mode(&file, FILE)?;
    fs.sync_file(&file)
}

/// Fill `root` with what `envs/DIGEST` holds.
fn fill<F: Fs>(
    fs: &F,
    root: &F::Dir,
    env: &ResolvedEnv,
    launchers: &[(CommandName, PathBuf)],
    vars: &[(String, ResolvedVar)],
    store: &Path,
    trees: &[(&ToolName, PathBuf)],
) -> io::Result<()> {
    let bin = Name::new(BIN)?;
    fs.create_dir(root, &bin, DIRECTORY)?;
    let bin = fs.open_dir(root, &bin)?;
    fs.set_dir_mode(&bin, DIRECTORY)?;
    for (command, at) in env.commands.iter() {
        let Some(target) = program(at, store, trees) else {
            continue;
        };
        fs.symlink(&bin, &Name::new(command.as_str())?, &target)?;
    }
    for (command, target) in launchers {
        fs.symlink(&bin, &Name::new(command.as_str())?, target)?;
    }
    fs.sync_dir(&bin)?;
    if env.tool_paths {
        let tools_name = Name::new(TOOLS)?;
        fs.create_dir(root, &tools_name, DIRECTORY)?;
        let tools_dir = fs.open_dir(root, &tools_name)?;
        fs.set_dir_mode(&tools_dir, DIRECTORY)?;
        for tool in &env.tools {
            let target = match tool.tree {
                Some(tree) => store.join(tree.to_string()),
                None => match trees.iter().find(|(name, _)| **name == tool.name) {
                    Some((_, dir)) => dir.clone(),
                    None => continue,
                },
            };
            fs.symlink(&tools_dir, &Name::new(tool.name.as_str())?, &target)?;
        }
        fs.sync_dir(&tools_dir)?;
    }
    for (name, text) in session(vars) {
        write_file(fs, root, name, &text)?;
    }
    fs.sync_dir(root)
}

/// Make `envs/DIGEST` unless it is there: built under `staging/`, then
/// renamed, so the name never holds half a directory.
pub(super) fn build<F: Fs, N, P, L, S>(
    env: &ResolvedEnv,
    launchers: &[(CommandName, PathBuf)],
    vars: &[(String, ResolvedVar)],
    trees: &[(&ToolName, PathBuf)],
    name: &Name,
    caps: &SyncCaps<'_, F, N, P, L, S>,
) -> io::Result<()> {
    let (fs, state) = (caps.fs, caps.state);
    match fs.metadata(state.envs(), name) {
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let staged = object::stage(state.home(), fs)?;
    let store = state.path().join("store");
    if let Err(error) = caps.progress.task(env.label()).during("link", || {
        fill(fs, staged.root(), env, launchers, vars, &store, trees)
    }) {
        object::abandon(staged, state.home(), fs);
        return Err(error);
    }
    match fs.rename_noreplace(state.home().staging(), staged.name(), state.envs(), name) {
        Ok(()) => fs.sync_dir(state.envs()),
        Err(error) => {
            object::abandon(staged, state.home(), fs);
            // Someone else prepared the same environment meanwhile.
            if error.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}
