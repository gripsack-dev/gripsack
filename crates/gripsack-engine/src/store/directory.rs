//! Spec: docs/spec/store.md
//!
//! A directory of the workspace as an object of the store: a `path:` tool
//! and a whole-directory link (#612) are taken by one walk and one writer.
//! No link is followed, and a link in the tree resolves inside it.

use super::object::{self, Staged};
use super::tree::{self, Node};
use super::{Home, Sha256};
use crate::port::{Fs, FsRead, Name, ObjectKind, Permissions};
use gripsack_manifest::home;
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::{self, Glob, RelPath};
use gripsack_manifest::snapshot;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};

const PRIVATE: Permissions = Permissions::new(0o700);
const FILE: Permissions = Permissions::new(0o600);
const STORE_FILE: Permissions = Permissions::new(0o444);
const STORE_EXEC: Permissions = Permissions::new(0o555);

/// Why a directory cannot be taken.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    /// `E0106`: a name that cannot be shown.
    #[error("{0}")]
    Invalid(String),
    /// `E0303`: a link that leaves the tree or leads nowhere in it.
    #[error("{0}")]
    Unsafe(String),
    /// `E0507`: the state directory is inside it, or it is inside that.
    #[error("it holds the state directory, or is inside it")]
    Inside,
    /// `E0506`: a socket, a device or a FIFO, by its path in the tree.
    #[error("`{0}` is neither a file, a link nor a directory")]
    Special(String),
    /// A component of its path in the workspace is a link, by its path from
    /// the workspace.
    #[error("`{}` is a link", .0.display())]
    Linked(PathBuf),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl Refused {
    /// The code a command that uses the directory refuses with.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unsafe(_) => "E0303",
            Self::Invalid(_) | Self::Inside | Self::Special(_) | Self::Linked(_) | Self::Io(_) => {
                "E0404"
            }
        }
    }
}

/// What one path of a taken directory holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File { bytes: Vec<u8>, executable: bool },
    Link { target: String },
    EmptyDir,
}

/// One path of a taken directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub rel: String,
    pub kind: Kind,
}

/// A directory of the workspace to take.
pub struct Directory<'a, D> {
    /// The workspace, held.
    pub workspace: &'a D,
    /// Its path without a link in it.
    pub path: &'a Path,
    pub rel: &'a RelPath,
    pub exclude: &'a [Glob],
}

/// Open the directory `rel` of `workspace`. No component may be a link.
pub fn open<F: FsRead>(fs: &F, workspace: &F::Dir, rel: &RelPath) -> Result<F::Dir, Refused> {
    let mut held: Option<F::Dir> = None;
    let mut above = PathBuf::new();
    for part in rel.as_str().split('/') {
        let current = held.as_ref().unwrap_or(workspace);
        let name = Name::new(part).map_err(io::Error::from)?;
        above.push(part);
        match fs.metadata(current, &name)?.kind {
            ObjectKind::Dir => held = Some(fs.open_dir(current, &name)?),
            ObjectKind::Symlink => return Err(Refused::Linked(above)),
            ObjectKind::File | ObjectKind::Other => {
                return Err(Refused::Io(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    "not a directory",
                )));
            }
        }
    }
    held.ok_or_else(|| Refused::Io(io::Error::from(io::ErrorKind::NotFound)))
}

/// The tree digest of the directory and, with `capture`, what it holds.
pub fn read<F: FsRead>(
    fs: &F,
    from: &Directory<'_, F::Dir>,
    state: &Path,
    capture: bool,
) -> Result<(Sha256, Vec<Entry>), Refused> {
    let source_root = from.path.join(from.rel.as_str());
    if source_root.starts_with(state) || state.starts_with(&source_root) {
        return Err(Refused::Inside);
    }
    let root = open(fs, from.workspace, from.rel)?;
    let mut walk = Walk {
        fs,
        source_root: &source_root,
        state,
        exclude: from.exclude,
        capture,
        tree_entries: Vec::new(),
        payload: Vec::new(),
        kept: Kept::default(),
    };
    walk.kept.dirs.insert(String::new());
    walk.dir(&root, "")?;
    links_resolve(&walk.kept)?;
    Ok((tree::digest_of(walk.tree_entries), walk.payload))
}

/// `entries` as a tree under `staging/`.
pub fn stage<F: Fs>(fs: &F, home: &Home<F::Dir>, entries: &[Entry]) -> io::Result<Staged<F::Dir>> {
    let staged = object::stage(home, fs)?;
    match write(fs, staged.root(), entries) {
        Ok(()) => Ok(staged),
        Err(error) => {
            object::abandon(staged, home, fs);
            Err(error)
        }
    }
}

/// The manifest with what the directory of each `path:` tool holds now: its
/// content is part of what the file declares, so an edited directory is a
/// changed declaration. One that cannot be read answers no pin, and is
/// refused when the tool is locked.
pub fn observed<F: FsRead>(fs: &F, workspace: &F::Dir, manifest: Manifest) -> Manifest {
    let trees = snapshot::directories(&manifest)
        .into_iter()
        .map(|rel| {
            let digest = open(fs, workspace, rel)
                .ok()
                .and_then(|dir| tree::digest(fs, &dir).ok())
                .map(|digest| names::Sha256::from_bytes(*digest.as_bytes()));
            (rel.clone(), digest)
        })
        .collect();
    snapshot::seen(manifest, trees)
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
struct Walk<'a, F> {
    fs: &'a F,
    source_root: &'a Path,
    state: &'a Path,
    exclude: &'a [Glob],
    capture: bool,
    tree_entries: Vec<tree::Entry>,
    payload: Vec<Entry>,
    kept: Kept,
}

impl<F: FsRead> Walk<'_, F> {
    fn invalid(&self, why: String) -> Refused {
        Refused::Invalid(why)
    }

    fn unsafe_tree(&self, why: String) -> Refused {
        Refused::Unsafe(why)
    }

    fn dir(&mut self, dir: &F::Dir, prefix: &str) -> Result<(), Refused> {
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
                return Err(Refused::Inside);
            }
            let meta = fs.metadata(dir, &name)?;
            match meta.kind {
                ObjectKind::Dir => self.subdir(dir, &name, rel)?,
                ObjectKind::File => self.file(dir, &name, rel)?,
                ObjectKind::Symlink => self.link(dir, &name, rel)?,
                ObjectKind::Other => {
                    return Err(Refused::Special(rel));
                }
            }
        }
        Ok(())
    }

    /// A directory, recorded as an entry of its own only when empty.
    fn subdir(&mut self, dir: &F::Dir, name: &Name, rel: String) -> Result<(), Refused> {
        let sub = self.fs.open_dir(dir, name)?;
        let before = self.tree_entries.len();
        self.dir(&sub, &rel)?;
        self.kept.dirs.insert(rel.clone());
        if self.tree_entries.len() == before {
            self.tree_entries.push(tree::Entry {
                path: rel.as_bytes().to_vec(),
                node: Node::EmptyDir,
            });
            if self.capture {
                self.payload.push(Entry {
                    rel,
                    kind: Kind::EmptyDir,
                });
            }
        }
        Ok(())
    }

    fn file(&mut self, dir: &F::Dir, name: &Name, rel: String) -> Result<(), Refused> {
        let fs = self.fs;
        let (file, meta) = fs.open_file_with_metadata(dir, name)?;
        let executable = meta.permissions.bits() & 0o111 != 0;
        let content = if self.capture {
            let bytes = fs.read_file(&file)?;
            let content = Sha256::of(&bytes);
            self.payload.push(Entry {
                rel: rel.clone(),
                kind: Kind::File { bytes, executable },
            });
            content
        } else {
            Sha256::of_file(fs, &file)?
        };
        self.tree_entries.push(tree::Entry {
            path: rel.as_bytes().to_vec(),
            node: Node::File {
                executable,
                content,
            },
        });
        self.kept.files.insert(rel);
        Ok(())
    }

    fn link(&mut self, dir: &F::Dir, name: &Name, rel: String) -> Result<(), Refused> {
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
        self.tree_entries.push(tree::Entry {
            path: rel.as_bytes().to_vec(),
            node: Node::Link {
                target: target.as_bytes().to_vec(),
            },
        });
        if self.capture {
            self.payload.push(Entry {
                rel,
                kind: Kind::Link {
                    target: target.to_owned(),
                },
            });
        }
        Ok(())
    }
}

/// Verify every kept symlink resolves within the filtered tree without
/// escaping, cycling, or targeting an absent/excluded entry (#612).
fn links_resolve(kept: &Kept) -> Result<(), Refused> {
    for (start_rel, start_target) in &kept.links {
        let resolved =
            resolve_link(start_rel, start_target, &kept.links).map_err(Refused::Unsafe)?;
        if !kept.files.contains(&resolved) && !kept.dirs.contains(&resolved) {
            return Err(Refused::Unsafe(format!(
                "symlink `{start_rel}` -> `{start_target}` does not resolve inside the directory"
            )));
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

/// Populate `root` with the filtered files, symlinks, and empty directories of
/// a whole-directory source tree (#612).
pub(crate) fn write<F: Fs>(fs: &F, root: &F::Dir, entries: &[Entry]) -> io::Result<()> {
    let mut dirs: BTreeMap<String, F::Dir> = BTreeMap::new();
    for entry in entries {
        let parts: Vec<&str> = entry.rel.split('/').collect();
        let Some((leaf, parents)) = parts.split_last() else {
            continue;
        };
        let parent = staged_parent(fs, root, &mut dirs, parents)?;
        let leaf_name = Name::new(leaf)?;
        match &entry.kind {
            Kind::EmptyDir => private_dir(fs, parent, &leaf_name)?,
            Kind::File { bytes, executable } => {
                let mut file = fs.create_file(parent, &leaf_name, FILE)?;
                fs.write(&mut file, bytes)?;
                fs.set_mode(&file, if *executable { STORE_EXEC } else { STORE_FILE })?;
            }
            Kind::Link { target } => {
                fs.symlink(parent, &leaf_name, Path::new(target.as_str()))?;
            }
        }
    }
    Ok(())
}

/// The directory `parents` below `root`, made and held in `dirs`.
fn staged_parent<'a, F: Fs>(
    fs: &F,
    root: &'a F::Dir,
    dirs: &'a mut BTreeMap<String, F::Dir>,
    parents: &[&str],
) -> io::Result<&'a F::Dir> {
    let missing = || io::Error::other("missing staged parent dir");
    let mut cur_path = String::new();
    for part in parents {
        let next_path = if cur_path.is_empty() {
            (*part).to_owned()
        } else {
            format!("{cur_path}/{part}")
        };
        if !dirs.contains_key(&next_path) {
            let parent = if cur_path.is_empty() {
                root
            } else {
                dirs.get(&cur_path).ok_or_else(missing)?
            };
            let name = Name::new(part)?;
            private_dir(fs, parent, &name)?;
            let opened = fs.open_dir(parent, &name)?;
            dirs.insert(next_path.clone(), opened);
        }
        cur_path = next_path;
    }
    if cur_path.is_empty() {
        Ok(root)
    } else {
        dirs.get(&cur_path).ok_or_else(missing)
    }
}

/// The private directory `name` of `parent`, unless it is there.
fn private_dir<F: Fs>(fs: &F, parent: &F::Dir, name: &Name) -> io::Result<()> {
    match fs.create_dir(parent, name, PRIVATE) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err),
    }
}
