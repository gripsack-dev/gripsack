//! Spec: docs/spec/deploy.md
//!
//! A hook's watched inputs (#608): the workspace files its `watch` globs
//! match, hashed into its digest, so an edit to one makes the hook due.
//!
//! - One walk from the workspace's root for all the hook's globs. A
//!   directory is entered only when some glob can match below it; a `.git`
//!   directory, the state directory and a directory link never are.
//! - A matched link or special file, a link where a glob's literal part
//!   needs a directory, a name that is not UTF-8, and a file that changes
//!   while it is read are errors, not partial answers. No match at all is an
//!   empty set.
//! - The digest is over the hook's own digest, then each matched path and the
//!   SHA-256 of its bytes, ascending by path. Bytes, never times: a touch that
//!   keeps them changes nothing.
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::Sha256;
use crate::workspace;
use gripsack_kernel::glob;
use gripsack_manifest::home;
use gripsack_manifest::names::Glob;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Names the digest's format; a change to it is a new name.
const DOMAIN: &[u8] = b"gripsack-hook-watch-v1\0";

/// The digest of a hook whose own digest is `base` and that watches
/// `watch` in the workspace at `workspace`; `base` when `watch` is empty,
/// which is the 1.0 identity.
///
/// # Errors
///
/// What the port refuses, and the refusals of the module's header.
pub fn digest<F: FsRead>(
    fs: &F,
    workspace: &Path,
    state: &Path,
    watch: &[Glob],
    base: &Sha256,
) -> io::Result<Sha256> {
    if watch.is_empty() {
        return Ok(*base);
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
    let walk = Walk {
        patterns: watch
            .iter()
            .map(|glob| glob.as_str().split('/').collect())
            .collect(),
        globs: watch,
        state,
    };
    let mut found = BTreeMap::new();
    walk.visit(fs, &root, "", &mut found)?;
    let mut bytes = DOMAIN.to_vec();
    bytes.extend_from_slice(base.as_bytes());
    for (path, sha) in &found {
        let len =
            u64::try_from(path.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(path.as_bytes());
        bytes.extend_from_slice(sha.as_bytes());
    }
    Ok(Sha256::of(&bytes))
}

struct Walk<'a> {
    /// Each glob split into its components.
    patterns: Vec<Vec<&'a str>>,
    globs: &'a [Glob],
    /// The state directory's path from the workspace, when it lies inside.
    state: Option<String>,
}

impl Walk<'_> {
    /// Some glob matches `path`.
    fn matches(&self, path: &str) -> bool {
        self.globs.iter().any(|glob| home::matches(glob, path))
    }

    /// Some glob can match a path below the directory `parts`.
    fn below(&self, parts: &[&str]) -> bool {
        self.patterns.iter().any(|pattern| below(pattern, parts))
    }

    /// Some glob names every component of `parts` literally and continues
    /// below them, so it needs the last of them to be a directory.
    fn literal(&self, parts: &[&str]) -> bool {
        self.patterns.iter().any(|pattern| literal(pattern, parts))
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
            let parts: Vec<&str> = path.split('/').collect();
            let (hit, under) = (self.matches(&path), self.below(&parts));
            if !hit && !under {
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
                        found.insert(path.clone(), read(fs, dir, &name, &path)?);
                    }
                }
                ObjectKind::Symlink => {
                    if hit {
                        return Err(refused(&path, "is a link; watch the file it names"));
                    }
                    if self.literal(&parts) {
                        return Err(refused(
                            &path,
                            "is a link, and a watched path goes through it",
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
fn read<F: FsRead>(fs: &F, dir: &F::Dir, name: &Name, path: &str) -> io::Result<Sha256> {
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
        format!("the watched input `{path}` {why}"),
    )
}

/// Whether `pattern` can match some path strictly below the directory
/// `parts`.
fn below(pattern: &[&str], parts: &[&str]) -> bool {
    match (pattern.split_first(), parts.split_first()) {
        (Some((&"**", _)), _) => true,
        (Some(_), None) => true,
        (None, _) => false,
        (Some((first, rest)), Some((part, more))) => {
            glob::matches(first.as_bytes(), part.as_bytes()) && below(rest, more)
        }
    }
}

/// Whether `pattern`'s components up to the last of `parts` are all
/// literal, equal to `parts`, and the pattern continues below them.
fn literal(pattern: &[&str], parts: &[&str]) -> bool {
    pattern.len() > parts.len()
        && pattern
            .iter()
            .zip(parts)
            .all(|(first, part)| !first.contains(['*', '?']) && first == part)
}

#[cfg(test)]
mod tests {
    use super::{below, literal};

    #[test]
    fn below_follows_the_literal_part_and_opens_at_a_wildcard() {
        assert!(below(&["inputs", "*.json"], &["inputs"]));
        assert!(!below(&["inputs", "*.json"], &["other"]));
        assert!(!below(&["inputs", "*.json"], &["inputs", "deeper"]));
        assert!(below(&["inputs", "**"], &["inputs", "a", "b"]));
        assert!(below(&["**", "x"], &["anything"]));
        assert!(!below(&["file"], &["file"]));
    }

    #[test]
    fn literal_needs_every_component_literal_and_more_after() {
        assert!(literal(&["inputs", "fragments", "**"], &["inputs"]));
        assert!(!literal(&["inputs", "*"], &["inputs", "x"]));
        assert!(!literal(&["in*", "x"], &["inputs"]));
        assert!(!literal(&["inputs"], &["inputs"]));
    }
}
