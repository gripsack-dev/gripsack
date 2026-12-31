//! Spec: docs/spec/gc.md
//!
//! The live roots of every kind but the generations, and what they keep.

use super::refs::{closed, dependencies, environment, live_proc_envs, unreadable};
use super::{Dirs, RetainedProcess, RetainedProject, RootSources, optional, sha};
use crate::deploy::interpret::Record;
use crate::deploy::origins::{ORIGINS, Origins};
use crate::gc::GcError;
use crate::port::{FsRead, Locks, Name};
use crate::state::roots::{RootFile, parse_root, unfinished};
use crate::store::Sha256;
use gripsack_kernel::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

/// A directory of `roots/` and the names in it.
type Listed<D> = (D, Vec<Name>);

/// The directory `roots/KIND/` and the names in it; nothing when it is not
/// there.
fn root_dir<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    kind: &str,
) -> Result<Option<Listed<F::Dir>>, GcError> {
    let path = dirs.path.join("roots").join(kind);
    let Some(roots) = &dirs.roots else {
        return Ok(None);
    };
    let Some(dir) = optional(fs, roots, kind).map_err(|error| unreadable(path.clone(), error))?
    else {
        return Ok(None);
    };
    let names = fs.read_dir(&dir).map_err(|error| unreadable(path, error))?;
    Ok(Some((dir, names)))
}

/// A root file read and parsed, or `E0603` naming it.
fn read_root<F: FsRead>(fs: &F, dir: &F::Dir, file: &Name, at: &Path) -> Result<RootFile, GcError> {
    let bytes = fs
        .read(dir, file)
        .map_err(|error| unreadable(at.into(), error))?;
    let text = std::str::from_utf8(&bytes).map_err(|error| unreadable(at.into(), error))?;
    parse_root(text).ok_or_else(|| {
        unreadable(
            at.into(),
            "a line is none of `HEX`, `env HEX` and `workspace PATH`",
        )
    })
}

/// The objects the records of `roots/displaced/` name. A record whose
/// write was cut short (`NAME.new`) keeps what it names when it can be
/// read, and is otherwise what a crash left; any other record that cannot
/// be read is `E0603`.
fn displaced<F: FsRead>(fs: &F, dirs: &Dirs<F::Dir>) -> Result<Vec<Sha256>, GcError> {
    let mut out = Vec::new();
    let Some((dir, names)) = root_dir(fs, dirs, "displaced")? else {
        return Ok(out);
    };
    for file in names {
        let at = dirs.path.join("roots/displaced").join(file.as_path());
        let cut_short = file.as_os_str().to_string_lossy().ends_with(".new");
        let parsed = fs
            .read(&dir, &file)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<Record>(&bytes).map_err(|error| error.to_string())
            });
        match parsed {
            Ok(record) => out.push(record.object),
            Err(_) if cut_short => {}
            Err(why) => return Err(unreadable(at, why)),
        }
    }
    Ok(out)
}

/// The objects the ledger of origins names: each is the only copy of what
/// its path goes back to (`DEP-62`).
fn origins<D>(dirs: &Dirs<D>) -> Result<Vec<Sha256>, GcError> {
    match &dirs.origins {
        Ok(ledger) => Ok(ledger.iter().flat_map(Origins::objects).collect()),
        Err(error) => Err(unreadable(dirs.path.join(ORIGINS), error)),
    }
}

/// The environments `workspace/gripsack.toml` declares, `default` among
/// them; `None` when the file is gone.
///
/// # Errors
///
/// Why the file cannot be read or is refused: `gc` does not guess what a
/// workspace still needs.
fn declared<F: FsRead>(fs: &F, workspace: &Path) -> Result<Option<BTreeSet<String>>, String> {
    let path = workspace.join(crate::workspace::MANIFEST);
    let dir = match crate::workspace::reach(fs, workspace) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => return Ok(None),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("`{}`: {error}", workspace.display())),
    };
    let name = Name::new(crate::workspace::MANIFEST).map_err(|error| error.to_string())?;
    let bytes = match fs.read(&dir, &name) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("`{}` cannot be read: {error}", path.display())),
    };
    let text =
        String::from_utf8(bytes).map_err(|_| format!("`{}` is not UTF-8", path.display()))?;
    let mut sources = gripsack_manifest::diag::Sources::new();
    let file = sources.add(path.display().to_string(), text.as_str());
    let manifest = gripsack_manifest::read(file, &text)
        .map_err(|_| format!("`{}` is refused: `grip check` says why", path.display()))?;
    let mut names: BTreeSet<String> = manifest
        .environments()
        .keys()
        .map(|name| name.as_str().to_owned())
        .collect();
    names.insert(gripsack_manifest::resolve::DEFAULT.to_owned());
    Ok(Some(names))
}

/// Objects currently leased by live process roots (`roots/processes/ID` whose
/// flock is held), expanded through referenced `envs/` directories and Conda
/// prefix `conda-meta/gripsack-packages` records (`#790`).
///
/// Fails closed: if any held process root file cannot be read or parsed, or if
/// an `envs/` or Conda prefix dependency record cannot be read, returns
/// `Ok(None)` so `doctor --repair` defers retirement conservatively.
pub fn leased_by_processes<F: FsRead, L: Locks>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    processes: &L,
) -> Result<Option<BTreeSet<Sha256>>, GcError> {
    let mut named: BTreeSet<Sha256> = BTreeSet::new();
    let mut envs: BTreeSet<Sha256> = live_proc_envs(fs);
    if let Some((dir, names)) = root_dir(fs, dirs, "processes")? {
        for file in names {
            if unfinished(&file) {
                continue;
            }
            let at = dirs.path.join("roots/processes").join(file.as_path());
            let live = match processes.held(&file) {
                Ok(live) => live,
                Err(_) => return Ok(None),
            };
            if !live {
                continue;
            }
            let Ok(root) = read_root(fs, &dir, &file, &at) else {
                return Ok(None);
            };
            named.extend(root.objects);
            envs.extend(root.envs);
        }
    }
    for env in &envs {
        if environment(fs, dirs, env, &mut named).is_err() {
            return Ok(None);
        }
    }
    let mut all = named.clone();
    for object in &named {
        if dependencies(fs, dirs, object, &mut all).is_err() {
            return Ok(None);
        }
    }
    Ok(Some(all))
}

/// The roots of every kind but the generations, expanded to digests, and
/// the environments they name, plus per-root provenance for `--dry-run` (`#792`).
pub(super) fn roots<F: FsRead, L: Locks>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    processes: &L,
    ended: &mut Vec<Name>,
    forgotten: &mut Vec<Name>,
) -> Result<(Vec<Digest>, BTreeSet<Sha256>, RootSources), GcError> {
    let displaced_list = displaced(fs, dirs)?;
    let mut named: BTreeSet<Sha256> = displaced_list.iter().copied().collect();
    named.extend(origins(dirs)?);
    let envs: BTreeSet<Sha256> = live_proc_envs(fs);
    let sources = RootSources {
        displaced_files: displaced_list.len(),
        displaced_objects: closed(fs, dirs, displaced_list)?.iter().map(sha).collect(),
        ..RootSources::default()
    };
    let mut kept = Kept {
        named,
        envs,
        sources,
    };
    kept.processes(fs, dirs, processes, ended)?;
    kept.environments(fs, dirs)?;
    kept.projects(fs, dirs, forgotten)?;
    let Kept {
        mut named,
        envs,
        mut sources,
    } = kept;
    sources.projects.sort_by(|a, b| {
        (&a.workspace, a.environment.as_str()).cmp(&(&b.workspace, b.environment.as_str()))
    });
    sources.processes.sort_by(|a, b| a.name.cmp(&b.name));
    for env in &envs {
        environment(fs, dirs, env, &mut named)?;
    }
    Ok((closed(fs, dirs, named)?, envs, sources))
}

/// What the live roots read so far keep.
struct Kept {
    named: BTreeSet<Sha256>,
    envs: BTreeSet<Sha256>,
    sources: RootSources,
}

impl Kept {
    fn retain(&mut self, root: RootFile) {
        self.named.extend(root.objects);
        self.envs.extend(root.envs);
    }

    /// `roots/processes/`: a root is read only while its lock is held.
    fn processes<F: FsRead, L: Locks>(
        &mut self,
        fs: &F,
        dirs: &Dirs<F::Dir>,
        processes: &L,
        ended: &mut Vec<Name>,
    ) -> Result<(), GcError> {
        let Some((dir, names)) = root_dir(fs, dirs, "processes")? else {
            return Ok(());
        };
        for file in names {
            let at = dirs.path.join("roots/processes").join(file.as_path());
            let live = processes
                .held(&file)
                .map_err(|error| unreadable(at.clone(), error))?;
            if !live {
                ended.push(file);
                continue;
            }
            let root = read_root(fs, &dir, &file, &at)?;
            let objects = kept_by(fs, dirs, &root)?;
            self.sources.processes.push(RetainedProcess {
                name: file.as_os_str().to_string_lossy().into_owned(),
                objects,
            });
            self.retain(root);
        }
        Ok(())
    }

    /// `roots/environments/`.
    fn environments<F: FsRead>(&mut self, fs: &F, dirs: &Dirs<F::Dir>) -> Result<(), GcError> {
        let mut env_root_objs: BTreeSet<Sha256> = BTreeSet::new();
        if let Some((dir, names)) = root_dir(fs, dirs, "environments")? {
            for file in names {
                let at = dirs.path.join("roots/environments").join(file.as_path());
                let root = read_root(fs, &dir, &file, &at)?;
                self.sources.environment_roots = self.sources.environment_roots.saturating_add(1);
                env_root_objs.extend(root.objects.iter().copied());
                for env in &root.envs {
                    environment(fs, dirs, env, &mut env_root_objs)?;
                }
                self.retain(root);
            }
        }
        if !env_root_objs.is_empty() {
            self.sources.environment_objects =
                closed(fs, dirs, env_root_objs)?.iter().map(sha).collect();
        }
        Ok(())
    }

    /// `roots/projects/`: a root keeps its objects while its workspace still
    /// declares the environment.
    fn projects<F: FsRead>(
        &mut self,
        fs: &F,
        dirs: &Dirs<F::Dir>,
        forgotten: &mut Vec<Name>,
    ) -> Result<(), GcError> {
        let mut workspaces = Workspaces::new();
        let Some((dir, names)) = root_dir(fs, dirs, "projects")? else {
            return Ok(());
        };
        for file in names {
            // No writer runs while `gc` holds the store lock alone.
            if unfinished(&file) {
                forgotten.push(file);
                continue;
            }
            let at = dirs.path.join("roots/projects").join(file.as_path());
            let root = read_root(fs, &dir, &file, &at)?;
            let Some(workspace) = &root.workspace else {
                return Err(unreadable(at, "it names no `workspace PATH`"));
            };
            let Some(environment_name) = &root.environment else {
                return Err(unreadable(at, "it names no `environment NAME`"));
            };
            if !still_declared(fs, &mut workspaces, workspace, environment_name, &at)? {
                forgotten.push(file);
                continue;
            }
            let objects = kept_by(fs, dirs, &root)?;
            self.sources.projects.push(RetainedProject {
                workspace: workspace.clone(),
                environment: environment_name.clone(),
                objects,
            });
            self.retain(root);
        }
        Ok(())
    }
}

/// Everything one root file keeps, closed over what it depends on.
fn kept_by<F: FsRead>(
    fs: &F,
    dirs: &Dirs<F::Dir>,
    root: &RootFile,
) -> Result<Vec<Sha256>, GcError> {
    let mut own: BTreeSet<Sha256> = root.objects.iter().copied().collect();
    for env in &root.envs {
        environment(fs, dirs, env, &mut own)?;
    }
    Ok(closed(fs, dirs, own)?.iter().map(sha).collect())
}

/// The environments each workspace read so far declares.
type Workspaces = BTreeMap<PathBuf, Option<BTreeSet<String>>>;

/// A workspace whose `gripsack.toml` is gone, or that no longer declares the
/// environment, keeps nothing, and its root goes.
fn still_declared<F: FsRead>(
    fs: &F,
    workspaces: &mut Workspaces,
    workspace: &Path,
    environment_name: &String,
    at: &Path,
) -> Result<bool, GcError> {
    let declared = match workspaces.get(workspace) {
        Some(declared) => declared.clone(),
        None => {
            let declared =
                declared(fs, workspace).map_err(|why| unreadable(at.to_path_buf(), why))?;
            workspaces.insert(workspace.to_path_buf(), declared.clone());
            declared
        }
    };
    Ok(declared.is_some_and(|names| names.contains(environment_name)))
}
