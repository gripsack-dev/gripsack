//! Spec: docs/spec/deploy.md
//!
//! Whole-directory links (#612): the filtered source tree, and the overlap
//! guard across generations.

use super::super::DeployError;
use super::super::generation::{Generation, Mode};
use super::publish::{WholeEntry, WholeEntryKind};
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::Sha256;
use crate::store::tree::Node;
use crate::workspace;
use gripsack_kernel::deploy as kernel;
use gripsack_manifest::home;
use gripsack_manifest::names::{Glob, RelPath};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::Path;

/// The path-link identity of a `mode: "whole"` directory link (#612): in its
/// own hash domain so no live one-leaf file digest ever collides with it.
pub(super) fn whole_object(tree: Sha256) -> Sha256 {
    let mut bytes = b"gripsack-whole\0".to_vec();
    bytes.extend_from_slice(tree.as_bytes());
    Sha256::of(&bytes)
}

/// Open a workspace-relative real directory without following any symlink
/// ancestor (#612).
fn open_whole_source_dir<F: FsRead>(
    fs: &F,
    workspace: &Path,
    rel: &RelPath,
) -> Result<F::Dir, DeployError> {
    let mut reached = workspace::reach(fs, workspace)?;
    let mut dir = reached
        .dirs
        .pop()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    for part in rel.as_str().split('/') {
        let name = Name::new(part).map_err(io::Error::from)?;
        let meta = fs.metadata(&dir, &name)?;
        if meta.kind != ObjectKind::Dir {
            return Err(DeployError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{rel}` is not a real directory inside the workspace"),
            )));
        }
        dir = fs.open_dir(&dir, &name)?;
    }
    Ok(dir)
}

/// Walk, filter, validate, and hash a whole-directory source tree (#612).
/// Never follows symlinks; validates internal relative symlinks against the
/// filtered tree before returning.
pub(super) fn read_whole_tree<F: FsRead>(
    fs: &F,
    workspace: &Path,
    state: &Path,
    destination: &str,
    rel: &RelPath,
    exclude: &[Glob],
    capture: bool,
) -> Result<(Sha256, Vec<WholeEntry>), DeployError> {
    let source_path = workspace.join(rel.as_str());
    if source_path.starts_with(state) || state.starts_with(&source_path) {
        return Err(DeployError::Inside(destination.to_owned()));
    }
    let root = open_whole_source_dir(fs, workspace, rel)?;
    let mut walk = WholeWalk {
        fs,
        source_root: &source_path,
        state,
        destination,
        source_label: rel.as_str(),
        exclude,
        capture,
        tree_entries: Vec::new(),
        payload: Vec::new(),
        kept: Kept::default(),
    };
    walk.kept.dirs.insert(String::new());
    walk.dir(&root, "")?;
    verify_whole_symlinks(rel.as_str(), &walk.kept)?;
    let digest = crate::store::tree::digest_of(walk.tree_entries);
    Ok((digest, walk.payload))
}

/// What the filtered tree holds, by path from its root: what a symlink in it
/// may resolve to.
#[derive(Default)]
struct Kept {
    files: BTreeSet<String>,
    dirs: BTreeSet<String>,
    links: BTreeMap<String, String>,
}

/// The confined recursive walker of one whole-directory source.
struct WholeWalk<'a, F> {
    fs: &'a F,
    source_root: &'a Path,
    state: &'a Path,
    destination: &'a str,
    source_label: &'a str,
    exclude: &'a [Glob],
    capture: bool,
    tree_entries: Vec<crate::store::tree::Entry>,
    payload: Vec<WholeEntry>,
    kept: Kept,
}

impl<F: FsRead> WholeWalk<'_, F> {
    fn invalid(&self, why: String) -> DeployError {
        DeployError::InvalidWholePath {
            source: self.source_label.to_owned(),
            why,
        }
    }

    fn unsafe_tree(&self, why: String) -> DeployError {
        DeployError::UnsafeWholeTree {
            source: self.source_label.to_owned(),
            why,
        }
    }

    fn dir(&mut self, dir: &F::Dir, prefix: &str) -> Result<(), DeployError> {
        let fs = self.fs;
        for name in fs.read_dir(dir)? {
            let Some(text) = name.as_os_str().to_str() else {
                return Err(self.invalid(format!("entry `{name:?}` is not valid UTF-8")));
            };
            if text.is_empty() || text.chars().any(char::is_control) {
                return Err(self.invalid(format!("entry `{text:?}` contains a control character")));
            }
            let rel = if prefix.is_empty() {
                text.to_owned()
            } else {
                format!("{prefix}/{text}")
            };
            if self.exclude.iter().any(|glob| home::matches(glob, &rel)) {
                continue;
            }
            let full = self.source_root.join(&rel);
            if full.starts_with(self.state) || self.state.starts_with(&full) {
                return Err(DeployError::Inside(self.destination.to_owned()));
            }
            let meta = fs.metadata(dir, &name)?;
            match meta.kind {
                ObjectKind::Dir => self.subdir(dir, &name, rel)?,
                ObjectKind::File => self.file(dir, &name, rel)?,
                ObjectKind::Symlink => self.link(dir, &name, rel)?,
                ObjectKind::Other => {
                    return Err(DeployError::NotAFile(format!(
                        "{}/{rel}",
                        self.source_label
                    )));
                }
            }
        }
        Ok(())
    }

    /// A directory, recorded as an entry of its own only when empty.
    fn subdir(&mut self, dir: &F::Dir, name: &Name, rel: String) -> Result<(), DeployError> {
        let sub = self.fs.open_dir(dir, name)?;
        let before = self.tree_entries.len();
        self.dir(&sub, &rel)?;
        self.kept.dirs.insert(rel.clone());
        if self.tree_entries.len() == before {
            self.tree_entries.push(crate::store::tree::Entry {
                path: rel.as_bytes().to_vec(),
                node: Node::EmptyDir,
            });
            if self.capture {
                self.payload.push(WholeEntry {
                    rel,
                    kind: WholeEntryKind::EmptyDir,
                });
            }
        }
        Ok(())
    }

    fn file(&mut self, dir: &F::Dir, name: &Name, rel: String) -> Result<(), DeployError> {
        let fs = self.fs;
        let (file, meta) = fs.open_file_with_metadata(dir, name)?;
        let executable = meta.permissions.bits() & 0o111 != 0;
        let content = if self.capture {
            let bytes = fs.read_file(&file)?;
            let content = Sha256::of(&bytes);
            self.payload.push(WholeEntry {
                rel: rel.clone(),
                kind: WholeEntryKind::File { bytes, executable },
            });
            content
        } else {
            Sha256::of_file(fs, &file)?
        };
        self.tree_entries.push(crate::store::tree::Entry {
            path: rel.as_bytes().to_vec(),
            node: Node::File {
                executable,
                content,
            },
        });
        self.kept.files.insert(rel);
        Ok(())
    }

    fn link(&mut self, dir: &F::Dir, name: &Name, rel: String) -> Result<(), DeployError> {
        let raw_target = self.fs.read_link(dir, name)?;
        let Some(target) = raw_target.to_str() else {
            return Err(self.invalid(format!("symlink `{rel}` target is not valid UTF-8")));
        };
        if target.is_empty() || target.chars().any(char::is_control) {
            return Err(self.unsafe_tree(format!(
                "symlink `{rel}` has an empty or control-character target"
            )));
        }
        if target.starts_with('/') {
            return Err(self.unsafe_tree(format!(
                "symlink `{rel}` points to absolute path `{target}`"
            )));
        }
        self.kept.links.insert(rel.clone(), target.to_owned());
        self.tree_entries.push(crate::store::tree::Entry {
            path: rel.as_bytes().to_vec(),
            node: Node::Link {
                target: target.as_bytes().to_vec(),
            },
        });
        if self.capture {
            self.payload.push(WholeEntry {
                rel,
                kind: WholeEntryKind::Link {
                    target: target.to_owned(),
                },
            });
        }
        Ok(())
    }
}

/// Verify every kept symlink resolves within the filtered tree without
/// escaping, cycling, or targeting an absent/excluded entry (#612).
fn verify_whole_symlinks(source_label: &str, kept: &Kept) -> Result<(), DeployError> {
    for (start_rel, start_target) in &kept.links {
        let resolved = resolve_link(start_rel, start_target, &kept.links).map_err(|why| {
            DeployError::UnsafeWholeTree {
                source: source_label.to_owned(),
                why,
            }
        })?;
        if !kept.files.contains(&resolved) && !kept.dirs.contains(&resolved) {
            return Err(DeployError::UnsafeWholeTree {
                source: source_label.to_owned(),
                why: format!(
                    "symlink `{start_rel}` -> `{start_target}` does not resolve inside the filtered directory"
                ),
            });
        }
    }
    Ok(())
}

/// Where the link at `start_rel` ends, following the tree's links by their
/// text; the error says why it cannot be followed.
fn resolve_link(
    start_rel: &str,
    start_target: &str,
    kept_links: &BTreeMap<String, String>,
) -> Result<String, String> {
    const MAX_HOPS: usize = 40;
    let mut stack: Vec<String> = match start_rel.rsplit_once('/') {
        Some((parent, _)) => parent.split('/').map(str::to_owned).collect(),
        None => Vec::new(),
    };
    let mut pending: VecDeque<String> = start_target.split('/').map(str::to_owned).collect();
    let mut hops = 0usize;
    while let Some(part) = pending.pop_front() {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if stack.pop().is_none() {
                return Err(format!(
                    "symlink `{start_rel}` -> `{start_target}` escapes the directory"
                ));
            }
            continue;
        }
        stack.push(part);
        let current = stack.join("/");
        if let Some(next_target) = kept_links.get(&current) {
            hops = hops.saturating_add(1);
            if hops > MAX_HOPS {
                return Err(format!(
                    "symlink `{start_rel}` -> `{start_target}` forms a cycle or exceeds link depth"
                ));
            }
            if next_target.starts_with('/') {
                return Err(format!(
                    "symlink `{current}` points to absolute path `{next_target}`"
                ));
            }
            stack.pop();
            for piece in next_target.split('/').rev() {
                pending.push_front(piece.to_owned());
            }
        }
    }
    Ok(stack.join("/"))
}

/// Cross-generation whole-directory link overlap guard (`DEP-52`, `#612`):
/// calls Ring 0 `gripsack_kernel::deploy::whole_overlap` on `(from, to)` and
/// refuses with `E0518` before staging or switching `current`.
pub(crate) fn check_whole_overlap(
    from: Option<&Generation>,
    to: &Generation,
) -> Result<(), DeployError> {
    let Some(from) = from else {
        return Ok(());
    };
    let from_whole: Vec<Vec<u8>> = from
        .slots
        .iter()
        .filter(|s| s.mode == Mode::Whole)
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    let from_all: Vec<Vec<u8>> = from
        .slots
        .iter()
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    let to_whole: Vec<Vec<u8>> = to
        .slots
        .iter()
        .filter(|s| s.mode == Mode::Whole)
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    let to_all: Vec<Vec<u8>> = to
        .slots
        .iter()
        .map(|s| s.destination.as_bytes().to_vec())
        .collect();
    if !kernel::whole_overlap(&from_whole, &from_all, &to_whole, &to_all) {
        return Ok(());
    }
    for root in from.slots.iter().filter(|s| s.mode == Mode::Whole) {
        let prefix = format!("{}/", root.destination.to_ascii_lowercase());
        if let Some(child) = to
            .slots
            .iter()
            .find(|s| s.destination.to_ascii_lowercase().starts_with(&prefix))
        {
            return Err(DeployError::WholeOverlap {
                whole: root.destination.clone(),
                nested: child.destination.clone(),
                from_whole: true,
            });
        }
    }
    for root in to.slots.iter().filter(|s| s.mode == Mode::Whole) {
        let prefix = format!("{}/", root.destination.to_ascii_lowercase());
        if let Some(child) = from
            .slots
            .iter()
            .find(|s| s.destination.to_ascii_lowercase().starts_with(&prefix))
        {
            return Err(DeployError::WholeOverlap {
                whole: root.destination.clone(),
                nested: child.destination.clone(),
                from_whole: false,
            });
        }
    }
    Err(DeployError::WholeOverlap {
        whole: String::new(),
        nested: String::new(),
        from_whole: false,
    })
}
