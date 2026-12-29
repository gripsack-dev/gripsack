//! Spec: docs/spec/env.md
//!
//! Opt-in stable project tool view (`#687`): maintains `.gripsack/tools`
//! (default) and `.gripsack/environments/ENV/tools` (named environments)
//! pointing through `$GRIPSACK_HOME/views/HASH` to the immutable prepared
//! directory `$GRIPSACK_HOME/envs/DIGEST/tools`.
//!
//! Every transition step is decided by Ring 0 [`gripsack_kernel::view::decide`]
//! (`VIEW-1`). The engine observes without following symlinks and executes the
//! authorized step.

use super::prepare::{Prepared, TOOLS};
use super::{EnvError, State, roots};
use crate::gc::inventory::{RootFile, parse_root};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use crate::store::Sha256;
use crate::workspace;
use gripsack_kernel::view::{Action, Observation, Ownership, Phase, decide};
use gripsack_manifest::resolve::DEFAULT;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

/// Subdirectory of `$GRIPSACK_HOME` holding per-(workspace, environment)
/// atomic view pointers (`views/HASH -> ../envs/DIGEST/tools`).
pub const VIEWS: &str = "views";

/// Project-local directory holding Gripsack's managed tool view links.
pub const PROJECT_DIR: &str = ".gripsack";

/// Marker file proving `.gripsack/` was created by Gripsack (so an untrusted
/// or user-owned `.gripsack/` directory is never adopted or modified).
pub const MANAGED_MARKER: &str = ".gripsack-managed";

const DIR_PRIVATE: Permissions = Permissions::new(0o700);
const DIR_PROJECT: Permissions = Permissions::new(0o755);
const MARKER_FILE: Permissions = Permissions::new(0o644);

/// Read the existing project root file for `(workspace, env)`, if any.
fn read_existing_root<F: FsRead>(
    fs: &F,
    state: &State<F::Dir>,
    target: &Name,
) -> io::Result<Option<RootFile>> {
    match fs.read(state.projects(), target) {
        Ok(bytes) => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            Ok(parse_root(text))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Inspect `$GRIPSACK_HOME/views/<HASH>` without creating `views/`.
fn read_pointer<F: FsRead>(
    fs: &F,
    state: &State<F::Dir>,
    key: &Name,
) -> io::Result<Option<PathBuf>> {
    let Ok(views_name) = Name::new(VIEWS) else {
        return Ok(None);
    };
    let state_dir = match workspace::reach(fs, state.path()) {
        Ok(mut reached) => match reached.dirs.pop() {
            Some(dir) => dir,
            None => return Ok(None),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let views_dir = match fs.open_dir(&state_dir, &views_name) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match fs.metadata(&views_dir, key) {
        Ok(meta) if meta.kind == ObjectKind::Symlink => Ok(Some(fs.read_link(&views_dir, key)?)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "state view pointer `{}` is not a symlink",
                state.path().join(VIEWS).join(key.as_path()).display()
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Extract the `envs/DIGEST` digest if a pointer target looks like `.../envs/<HEX>/tools`.
fn digest_from_pointer(target: &Path) -> Option<Sha256> {
    let parent = target.parent()?;
    let leaf = target.file_name()?.to_str()?;
    if leaf != TOOLS {
        return None;
    }
    let hex = parent.file_name()?.to_str()?;
    Sha256::from_hex(hex)
}

/// Inspect `<workspace>/.gripsack/[environments/<ENV>/]tools` without following
/// any symlink inside the project. Returns `(Ownership, conflict_path, conflict_why)`.
fn observe_project_binding<F: FsRead>(
    fs: &F,
    workspace_path: &Path,
    env_name: &str,
    expected_pointer: &Path,
) -> io::Result<(Ownership, PathBuf, String)> {
    let mut reached = workspace::reach(fs, workspace_path)?;
    let ws_dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;

    let dot_name = Name::new(PROJECT_DIR)?;
    let dot_path = workspace_path.join(PROJECT_DIR);
    let dot_dir = match fs.metadata(&ws_dir, &dot_name) {
        Ok(meta) if meta.kind == ObjectKind::Dir => {
            let dir = fs.open_dir(&ws_dir, &dot_name)?;
            // Require our ownership marker so an unmanaged `.gripsack/` is never adopted.
            let marker = Name::new(MANAGED_MARKER)?;
            match fs.metadata(&dir, &marker) {
                Ok(m) if m.kind == ObjectKind::File => dir,
                Ok(_) | Err(_) => {
                    return Ok((
                        Ownership::Conflict,
                        dot_path,
                        "directory exists and was not created by gripsack".to_owned(),
                    ));
                }
            }
        }
        Ok(_) => {
            return Ok((
                Ownership::Conflict,
                dot_path,
                "path exists and is not a gripsack-managed directory".to_owned(),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((Ownership::Absent, dot_path, String::new()));
        }
        Err(error) => return Err(error),
    };

    let (parent_dir, parent_path) = if env_name == DEFAULT {
        (dot_dir, dot_path)
    } else {
        let envs_name = Name::new("environments")?;
        let envs_path = dot_path.join("environments");
        let envs_dir = match fs.metadata(&dot_dir, &envs_name) {
            Ok(meta) if meta.kind == ObjectKind::Dir => fs.open_dir(&dot_dir, &envs_name)?,
            Ok(_) => {
                return Ok((
                    Ownership::Conflict,
                    envs_path,
                    "path exists and is not a directory".to_owned(),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Ownership::Absent, envs_path, String::new()));
            }
            Err(error) => return Err(error),
        };
        let env_seg = Name::new(env_name)?;
        let env_path = envs_path.join(env_name);
        match fs.metadata(&envs_dir, &env_seg) {
            Ok(meta) if meta.kind == ObjectKind::Dir => {
                (fs.open_dir(&envs_dir, &env_seg)?, env_path)
            }
            Ok(_) => {
                return Ok((
                    Ownership::Conflict,
                    env_path,
                    "path exists and is not a directory".to_owned(),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Ownership::Absent, env_path, String::new()));
            }
            Err(error) => return Err(error),
        }
    };

    let tools_name = Name::new(TOOLS)?;
    let tools_path = parent_path.join(TOOLS);
    match fs.metadata(&parent_dir, &tools_name) {
        Ok(meta) if meta.kind == ObjectKind::Symlink => {
            let target = fs.read_link(&parent_dir, &tools_name)?;
            if target == expected_pointer {
                Ok((Ownership::Owned, tools_path, String::new()))
            } else {
                Ok((
                    Ownership::Conflict,
                    tools_path,
                    format!(
                        "symlink points to `{}`, not `{}`",
                        target.display(),
                        expected_pointer.display()
                    ),
                ))
            }
        }
        Ok(_) => Ok((
            Ownership::Conflict,
            tools_path,
            "path exists and is not a gripsack view symlink".to_owned(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok((Ownership::Absent, tools_path, String::new()))
        }
        Err(error) => Err(error),
    }
}

/// Ensure `$GRIPSACK_HOME/views/` exists and atomically switch `views/<HASH>`
/// to `target_view` (`$GRIPSACK_HOME/envs/<DIGEST>/tools`).
fn publish_state_pointer<F: Fs>(
    fs: &F,
    state: &State<F::Dir>,
    key: &Name,
    target_view: &Path,
) -> io::Result<()> {
    let mut reached = workspace::reach(fs, state.path())?;
    let state_dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let views_name = Name::new(VIEWS)?;
    let views_dir = match fs.open_dir(&state_dir, &views_name) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs.create_dir(&state_dir, &views_name, DIR_PRIVATE) {
                Ok(()) => {
                    let dir = fs.open_dir(&state_dir, &views_name)?;
                    fs.set_dir_mode(&dir, DIR_PRIVATE)?;
                    fs.sync_dir(&dir)?;
                    fs.sync_dir(&state_dir)?;
                    dir
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    fs.open_dir(&state_dir, &views_name)?
                }
                Err(e) => return Err(e),
            }
        }
        Err(error) => return Err(error),
    };
    for number in 0..=u64::MAX {
        let tmp = Name::new(format!("{}.new{number}", key.as_os_str().to_string_lossy()))?;
        match fs.symlink(&views_dir, &tmp, target_view) {
            Ok(()) => {
                fs.rename(&views_dir, &tmp, &views_dir, key)?;
                return fs.sync_dir(&views_dir);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("views/ has no free temporary name"))
}

/// Create `.gripsack/[environments/ENV/]tools -> expected_pointer` without
/// following symlinks or overwriting any existing occupant.
fn publish_project_binding<F: Fs>(
    fs: &F,
    workspace_path: &Path,
    env_name: &str,
    expected_pointer: &Path,
) -> Result<(), EnvError> {
    let mut reached = workspace::reach(fs, workspace_path)?;
    let ws_dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;

    let dot_name = Name::new(PROJECT_DIR)?;
    let dot_path = workspace_path.join(PROJECT_DIR);
    let dot_dir = match fs.create_dir(&ws_dir, &dot_name, DIR_PROJECT) {
        Ok(()) => {
            let dir = fs.open_dir(&ws_dir, &dot_name)?;
            let marker = Name::new(MANAGED_MARKER)?;
            let mut file = fs.create_file(&dir, &marker, MARKER_FILE)?;
            fs.write(&mut file, b"gripsack-managed-v1\n")?;
            fs.sync_file(&file)?;
            fs.sync_dir(&dir)?;
            fs.sync_dir(&ws_dir)?;
            dir
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs.metadata(&ws_dir, &dot_name)?;
            if meta.kind != ObjectKind::Dir {
                return Err(EnvError::ViewConflict {
                    path: dot_path,
                    why: "path exists and is not a gripsack-managed directory".to_owned(),
                });
            }
            let dir = fs.open_dir(&ws_dir, &dot_name)?;
            let marker = Name::new(MANAGED_MARKER)?;
            if !fs
                .metadata(&dir, &marker)
                .is_ok_and(|m| m.kind == ObjectKind::File)
            {
                return Err(EnvError::ViewConflict {
                    path: dot_path,
                    why: "directory exists and was not created by gripsack".to_owned(),
                });
            }
            dir
        }
        Err(error) => return Err(error.into()),
    };

    let ensure_sub = |parent: &F::Dir, parent_path: &Path, seg: &str| -> Result<F::Dir, EnvError> {
        let seg_name = Name::new(seg)?;
        let full = parent_path.join(seg);
        match fs.create_dir(parent, &seg_name, DIR_PROJECT) {
            Ok(()) => {
                let dir = fs.open_dir(parent, &seg_name)?;
                fs.sync_dir(&dir)?;
                fs.sync_dir(parent)?;
                Ok(dir)
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs.metadata(parent, &seg_name)?;
                if meta.kind != ObjectKind::Dir {
                    return Err(EnvError::ViewConflict {
                        path: full,
                        why: "path exists and is not a directory".to_owned(),
                    });
                }
                Ok(fs.open_dir(parent, &seg_name)?)
            }
            Err(error) => Err(error.into()),
        }
    };

    let (target_dir, target_dir_path) = if env_name == DEFAULT {
        (dot_dir, dot_path)
    } else {
        let envs_dir = ensure_sub(&dot_dir, &dot_path, "environments")?;
        let envs_path = dot_path.join("environments");
        let env_dir = ensure_sub(&envs_dir, &envs_path, env_name)?;
        (env_dir, envs_path.join(env_name))
    };

    let tools_name = Name::new(TOOLS)?;
    let tools_path = target_dir_path.join(TOOLS);
    match fs.symlink(&target_dir, &tools_name, expected_pointer) {
        Ok(()) => {
            fs.sync_dir(&target_dir)?;
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs.metadata(&target_dir, &tools_name)?;
            if meta.kind == ObjectKind::Symlink
                && fs.read_link(&target_dir, &tools_name)? == expected_pointer
            {
                Ok(())
            } else {
                Err(EnvError::ViewConflict {
                    path: tools_path,
                    why: "path exists and is not a gripsack view symlink".to_owned(),
                })
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// Publish or switch the opt-in project tool view for `(workspace, prepared)`
/// while holding the shared store lock, following [`gripsack_kernel::view::decide`].
pub fn publish<F: Fs>(
    prepared: &Prepared,
    workspace_path: &Path,
    state: &State<F::Dir>,
    fs: &F,
) -> Result<(), EnvError> {
    let key = roots::project_name(workspace_path, &prepared.name)?;
    let pointer_path = state.path().join(VIEWS).join(key.as_path());
    let target_view = state
        .path()
        .join("envs")
        .join(prepared.digest.to_string())
        .join(TOOLS);

    let (ownership, conflict_path, conflict_why) =
        observe_project_binding(fs, workspace_path, &prepared.name, &pointer_path)?;

    let existing_pointer = read_pointer(fs, state, &key)?;
    let existing_root = read_existing_root(fs, state, &key)?;
    let new_digest_sha = Sha256::from_bytes(*prepared.digest.as_bytes());

    let mut old_envs: BTreeSet<Sha256> = BTreeSet::new();
    let mut old_objects: BTreeSet<Sha256> = BTreeSet::new();
    if let Some(root) = &existing_root {
        old_envs.extend(root.envs.iter().copied());
        old_objects.extend(root.objects.iter().copied());
    }
    if let Some(ptr) = &existing_pointer
        && let Some(old_digest) = digest_from_pointer(ptr)
    {
        old_envs.insert(old_digest);
    }

    let pointer_matches = existing_pointer.as_deref() == Some(target_view.as_path());
    let root_matches = existing_root.as_ref().is_some_and(|root| {
        root.envs.as_slice() == [new_digest_sha] && root.objects == prepared.objects
    });
    let has_old = old_envs.iter().any(|d| *d != new_digest_sha)
        || old_objects.iter().any(|o| !prepared.objects.contains(o));

    let mut obs = Observation {
        ownership,
        same_identity: pointer_matches && root_matches,
        has_old,
        phase: Phase::Start,
    };

    loop {
        match decide(obs) {
            Action::NoOp | Action::Done => return Ok(()),
            Action::RefuseConflict => {
                return Err(EnvError::ViewConflict {
                    path: conflict_path,
                    why: conflict_why,
                });
            }
            Action::RootUnion => {
                let extra_envs: Vec<Sha256> = old_envs.iter().copied().collect();
                let extra_objects: Vec<Sha256> = old_objects.iter().copied().collect();
                roots::record_union(
                    prepared,
                    &extra_envs,
                    &extra_objects,
                    workspace_path,
                    state,
                    fs,
                )?;
                obs.phase = Phase::UnionRooted;
            }
            Action::PublishPointer => {
                publish_state_pointer(fs, state, &key, &target_view)?;
                if obs.ownership == Ownership::Absent {
                    publish_project_binding(fs, workspace_path, &prepared.name, &pointer_path)?;
                    obs.ownership = Ownership::Owned;
                }
                obs.phase = Phase::PointerSynced;
            }
            Action::NarrowRoot => {
                roots::record(prepared, workspace_path, state, fs)?;
                return Ok(());
            }
        }
    }
}
