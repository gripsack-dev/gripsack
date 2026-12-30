//! Spec: docs/spec/store.md
//!
//! The walk that keeps a launcher's paths inside their tool tree.

use crate::port::{FsRead, Name, ObjectKind};
use crate::workspace;
use gripsack_manifest::names::{RelPath, ToolName};
use std::io;
use std::path::{Path, PathBuf};

/// Maximum symlink hops resolved within a tool tree before refusing as a loop.
const MAX_SYMLINK_HOPS: usize = 40;

/// Verify that `rel` exists within `root_path`, resolving internal symlinks
/// only while they stay beneath `root_path` (never following absolute links
/// or `..` escapes). When `require_executable` is true, the resolved target
/// must be an executable regular file; otherwise a regular file or directory
/// is accepted.
pub fn verify_entry<F: FsRead>(
    fs: &F,
    root_path: &Path,
    tool: &ToolName,
    rel: &RelPath,
    require_executable: bool,
) -> Result<PathBuf, String> {
    let mut reached = workspace::reach(fs, root_path).map_err(|error| {
        format!(
            "cannot open tree of tool `{tool}` at `{}`: {error}",
            root_path.display()
        )
    })?;
    let root_dir = reached
        .dirs
        .pop()
        .ok_or_else(|| format!("cannot open tree of tool `{tool}`"))?;

    let mut walk = Walk {
        fs,
        root_path,
        tool,
        rel,
        require_executable,
        hops: 0,
    };
    let mut queue: Vec<String> = rel.as_str().split('/').map(str::to_owned).collect();

    loop {
        match walk.along(&root_dir, &queue)? {
            Step::Found(path) => return Ok(path),
            Step::Restart(next) => queue = next,
        }
    }
}

/// Where one pass from the tool root ends.
enum Step {
    /// The entry is there and is what was asked for.
    Found(PathBuf),
    /// A link was met: walk this path from the root instead.
    Restart(Vec<String>),
}

/// What one verification is of, and the links it has followed so far.
struct Walk<'a, F> {
    fs: &'a F,
    root_path: &'a Path,
    tool: &'a ToolName,
    rel: &'a RelPath,
    require_executable: bool,
    hops: usize,
}

impl<F: FsRead> Walk<'_, F> {
    /// One pass over `queue` from `root_dir`, up to the first link.
    fn along(&mut self, root_dir: &F::Dir, queue: &[String]) -> Result<Step, String> {
        let (tool, rel) = (self.tool, self.rel);
        let mut stack: Vec<String> = Vec::new();
        let mut dirs: Vec<F::Dir> = Vec::new();

        let total = queue.len();
        for (idx, part) in queue.iter().enumerate() {
            let is_last = idx.saturating_add(1) == total;
            let current = dirs.last().unwrap_or(root_dir);
            let name = Name::new(part)
                .map_err(|error| format!("invalid path component `{part}` in `{tool}`: {error}"))?;
            let meta = self.fs.metadata(current, &name).map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    format!("`{rel}` does not exist in tool `{tool}`")
                } else {
                    format!("cannot inspect `{rel}` in tool `{tool}`: {error}")
                }
            })?;
            match meta.kind {
                ObjectKind::Dir => {
                    if is_last {
                        return self.directory().map(Step::Found);
                    }
                    let next = self.fs.open_dir(current, &name).map_err(|error| {
                        format!("cannot enter `{part}` in tool `{tool}`: {error}")
                    })?;
                    stack.push(part.clone());
                    dirs.push(next);
                }
                ObjectKind::File => {
                    let executable = meta.permissions.bits() & 0o111 != 0;
                    return self.file(part, is_last, executable).map(Step::Found);
                }
                ObjectKind::Symlink => {
                    let mut next_path = self.follow(current, &name, part, &stack)?;
                    if let Some(rest) = queue.get(idx.saturating_add(1)..) {
                        next_path.extend(rest.iter().cloned());
                    }
                    if next_path.is_empty() {
                        return self.tool_root().map(Step::Found);
                    }
                    return Ok(Step::Restart(next_path));
                }
                ObjectKind::Other => {
                    return Err(format!(
                        "`{rel}` in tool `{tool}` is a special file, not a regular file or directory"
                    ));
                }
            }
        }
        Err(format!("`{rel}` does not exist in tool `{tool}`"))
    }

    fn accepted(&self) -> PathBuf {
        self.root_path.join(self.rel.as_str())
    }

    /// The path ends at a directory.
    fn directory(&self) -> Result<PathBuf, String> {
        let (tool, rel) = (self.tool, self.rel);
        if self.require_executable {
            return Err(format!(
                "launcher program `{rel}` in tool `{tool}` is a directory, not an executable file"
            ));
        }
        Ok(self.accepted())
    }

    /// The walk reached a file, at the component `part`.
    fn file(&self, part: &str, is_last: bool, executable: bool) -> Result<PathBuf, String> {
        let (tool, rel) = (self.tool, self.rel);
        if !is_last {
            return Err(format!(
                "`{part}` in `{rel}` of tool `{tool}` is a file, not a directory"
            ));
        }
        if self.require_executable && !executable {
            return Err(format!(
                "launcher program `{rel}` in tool `{tool}` is not executable"
            ));
        }
        Ok(self.accepted())
    }

    /// The links resolve to the tool root itself.
    fn tool_root(&self) -> Result<PathBuf, String> {
        let (tool, rel) = (self.tool, self.rel);
        if self.require_executable {
            return Err(format!(
                "launcher program `{rel}` in tool `{tool}` resolves to the tool root directory, not an executable file"
            ));
        }
        Ok(self.accepted())
    }

    /// The path, from the root, that the link `name` in the directory
    /// `stack` points to.
    fn follow(
        &mut self,
        current: &F::Dir,
        name: &Name,
        part: &str,
        stack: &[String],
    ) -> Result<Vec<String>, String> {
        let (tool, rel) = (self.tool, self.rel);
        self.hops = self.hops.saturating_add(1);
        if self.hops > MAX_SYMLINK_HOPS {
            return Err(format!(
                "symlink loop while resolving `{rel}` in tool `{tool}`"
            ));
        }
        let target = self
            .fs
            .read_link(current, name)
            .map_err(|error| format!("cannot read symlink `{part}` in tool `{tool}`: {error}"))?;
        let target_text = target
            .to_str()
            .ok_or_else(|| format!("non-UTF-8 symlink target in `{rel}` of tool `{tool}`"))?;
        if target_text.starts_with('/') {
            return Err(format!(
                "symlink `{part}` in `{rel}` of tool `{tool}` points to absolute path `{target_text}`, escaping the tool tree"
            ));
        }
        let mut next_path = stack.to_vec();
        for piece in target_text.split('/') {
            match piece {
                "" | "." => {}
                ".." => {
                    if next_path.pop().is_none() {
                        return Err(format!(
                            "symlink `{part}` in `{rel}` of tool `{tool}` escapes the tool tree"
                        ));
                    }
                }
                other => next_path.push(other.to_owned()),
            }
        }
        Ok(next_path)
    }
}
