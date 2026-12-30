//! Spec: docs/spec/deploy.md
//!
//! The single confined walk of the workspace for all hooks' globs.

use super::split_components;
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::Sha256;
use crate::workspace;
use gripsack_kernel::glob;
use gripsack_kernel::inputs;
use gripsack_manifest::home::{HookPlan, ResolvedHookInput};
use gripsack_manifest::names::Glob;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Shared single-pass workspace file digest cache for all hooks of one plan.
#[derive(Debug, Default)]
pub struct WorkspaceCache {
    files: BTreeMap<String, Sha256>,
    paths: Vec<String>,
    candidates: Vec<Vec<Vec<u8>>>,
}

impl WorkspaceCache {
    /// Walk the workspace once for all workspace globs across `hooks`.
    /// When no hook has a workspace glob, performs zero filesystem IO.
    ///
    /// # Errors
    ///
    /// Refuses matched links, links on a literal directory prefix, special
    /// files, non-UTF-8 names reached by a glob, or files that change mid-read.
    pub fn scan<F: FsRead>(
        fs: &F,
        workspace: &Path,
        state: &Path,
        hooks: &[HookPlan],
    ) -> io::Result<Self> {
        let mut patterns: Vec<Vec<Vec<u8>>> = Vec::new();
        for hook in hooks {
            for input in &hook.inputs {
                if let ResolvedHookInput::Workspace(glob) = input {
                    patterns.push(split_components(glob.as_str()));
                }
            }
        }
        Self::scan_globs(fs, workspace, state, &patterns)
    }

    /// Walk the workspace once for `patterns`. Exposed for unit testing over `MemFs`.
    ///
    /// # Errors
    ///
    /// Same refusals as [`Self::scan`].
    pub fn scan_globs<F: FsRead>(
        fs: &F,
        workspace: &Path,
        state: &Path,
        patterns: &[Vec<Vec<u8>>],
    ) -> io::Result<Self> {
        if patterns.is_empty() {
            return Ok(Self::default());
        }
        let mut reached = workspace::reach(fs, workspace)?;
        let resolved = reached.path();
        let root = reached
            .dirs
            .pop()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let state = workspace::reach(fs, state)
            .ok()
            .map(|state| state.path())
            .and_then(|state| {
                state
                    .strip_prefix(&resolved)
                    .ok()
                    .and_then(|rest| rest.to_str().map(str::to_owned))
            });
        let walk = Walk { patterns, state };
        let mut files = BTreeMap::new();
        walk.visit(fs, &root, "", &mut files)?;
        let paths: Vec<String> = files.keys().cloned().collect();
        let candidates: Vec<Vec<Vec<u8>>> = paths.iter().map(|p| split_components(p)).collect();
        Ok(Self {
            files,
            paths,
            candidates,
        })
    }

    /// Select the matched `(path, sha256)` pairs for one hook's workspace globs
    /// via Ring 0 `inputs::select_paths`.
    pub fn select(&self, globs: &[&Glob]) -> Vec<(&str, Sha256)> {
        if globs.is_empty() || self.candidates.is_empty() {
            return Vec::new();
        }
        let patterns: Vec<Vec<Vec<u8>>> = globs
            .iter()
            .map(|glob| split_components(glob.as_str()))
            .collect();
        inputs::select_paths(&patterns, &self.candidates)
            .into_iter()
            .filter_map(|idx| {
                let path = self.paths.get(idx)?;
                let sha = self.files.get(path)?;
                Some((path.as_str(), *sha))
            })
            .collect()
    }
}

struct Walk<'a> {
    patterns: &'a [Vec<Vec<u8>>],
    /// The state directory's path from the workspace, when it lies inside.
    state: Option<String>,
}

impl Walk<'_> {
    fn matches(&self, parts: &[Vec<u8>]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| glob::path(pattern, parts))
    }

    fn below(&self, parts: &[Vec<u8>]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| glob::can_enter_below(pattern, parts))
    }

    fn literal(&self, parts: &[Vec<u8>]) -> bool {
        self.patterns
            .iter()
            .any(|pattern| glob::requires_literal_dir(pattern, parts))
    }

    fn visit<F: FsRead>(
        &self,
        fs: &F,
        dir: &F::Dir,
        prefix: &str,
        found: &mut BTreeMap<String, Sha256>,
    ) -> io::Result<()> {
        for name in fs.read_dir(dir)? {
            let text = name.as_os_str().to_string_lossy();
            let path = if prefix.is_empty() {
                text.clone().into_owned()
            } else {
                format!("{prefix}/{text}")
            };
            let parts = split_components(&path);
            let hit = self.matches(&parts);
            let under = self.below(&parts);
            let literal_dir = self.literal(&parts);
            if !hit && !under && !literal_dir {
                continue;
            }
            if name.as_os_str().to_str().is_none() {
                return Err(refused(&path, "has a name that is not UTF-8"));
            }
            match fs.metadata(dir, &name)?.kind {
                ObjectKind::Dir => {
                    if under && text != ".git" && self.state.as_deref() != Some(path.as_str()) {
                        self.visit(fs, &fs.open_dir(dir, &name)?, &path, found)?;
                    }
                }
                ObjectKind::File => {
                    if hit {
                        found.insert(path.clone(), read_stable(fs, dir, &name, &path)?);
                    }
                }
                ObjectKind::Symlink => {
                    if hit {
                        return Err(refused(&path, "is a link; name the file it points to"));
                    }
                    if literal_dir {
                        return Err(refused(
                            &path,
                            "is a link, and a hook input path goes through it",
                        ));
                    }
                }
                ObjectKind::Other => {
                    if hit {
                        return Err(refused(&path, "is not a regular file"));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The SHA-256 of the file `name`, refused when it changes while read.
fn read_stable<F: FsRead>(fs: &F, dir: &F::Dir, name: &Name, path: &str) -> io::Result<Sha256> {
    let (file, opened) = fs.open_file_with_metadata(dir, name)?;
    let bytes = fs.read_file(&file)?;
    let after = fs.metadata(dir, name)?;
    let same = u64::try_from(bytes.len()).is_ok_and(|len| len == opened.len)
        && after.kind == ObjectKind::File
        && after.object == opened.object
        && after.len == opened.len;
    if !same {
        return Err(refused(path, "changed while it was read; apply again"));
    }
    Ok(Sha256::of(&bytes))
}

fn refused(path: &str, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the input `{path}` {why}"),
    )
}
