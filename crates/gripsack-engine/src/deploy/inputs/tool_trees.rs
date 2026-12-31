//! Spec: docs/spec/deploy.md
//!
//! Tool trees as hooks see them: resolved, listed and hashed once.

use super::{push_framed, split_components};
use crate::port::{FsRead, ObjectKind};
use crate::store::{Sha256, tree};
use crate::workspace;
use gripsack_kernel::inputs;
use gripsack_manifest::home::{HomePlan, ToolPath};
use gripsack_manifest::model::Source;
use gripsack_manifest::names::{Glob, ToolName};
use gripsack_manifest::resolve::ResolvedTool;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// One file or symlink inside a tool's tree, with its content/link digest and exec bit.
#[derive(Debug, Clone)]
struct ToolEntry {
    rel: String,
    parts: Vec<Vec<u8>>,
    digest: Sha256,
    exec: bool,
}

/// Caches live `editable:` tool tree digests and walked tool entry lists across hooks.
#[derive(Debug, Default)]
pub struct ToolCache {
    tree_digests: BTreeMap<ToolName, Sha256>,
    entries: BTreeMap<ToolName, Vec<ToolEntry>>,
}

/// Resolved path and host-independent identity for a `{ tool [, path] }` reference.
#[derive(Debug, Clone)]
pub struct ResolvedToolRef {
    /// Absolute host path projected into `hook.env` or `hook.program`.
    pub host_path: PathBuf,
    /// Host-independent tree digest of the tool (store digest, or live workspace tree digest for `editable:` tools).
    pub tree_digest: Sha256,
    /// Relative path inside the tool (`""` for the whole tree).
    pub rel_path: String,
}

impl ToolCache {
    fn find_tool<'a>(plan: &'a HomePlan, name: &ToolName) -> io::Result<&'a ResolvedTool> {
        plan.tools
            .iter()
            .find(|resolved| resolved.name == *name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no tool `{name}`")))
    }

    fn tool_root(tool: &ResolvedTool, state: &Path, workspace: &Path) -> io::Result<PathBuf> {
        if let Some(tree) = tool.tree {
            return Ok(state.join("store").join(tree.to_string()));
        }
        match &tool.locked.source {
            Source::Editable(path) => Ok(workspace.join(path.as_str())),
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("tool `{}` has no tree", tool.name),
            )),
        }
    }

    /// Host-independent tree digest of `tool`: its store tree digest, or for a
    /// `editable:` tool the confined live workspace tree digest.
    pub fn tree_digest<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<Sha256> {
        if let Some(&cached) = self.tree_digests.get(name) {
            return Ok(cached);
        }
        let tool = Self::find_tool(plan, name)?;
        let sha = match tool.tree {
            Some(tree) => Sha256::from_bytes(*tree.as_bytes()),
            None => {
                let root = Self::tool_root(tool, state, workspace)?;
                let mut reached = workspace::reach(fs, &root)?;
                let dir = reached
                    .dirs
                    .pop()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                tree::digest(fs, &dir)?
            }
        };
        self.tree_digests.insert(name.clone(), sha);
        Ok(sha)
    }

    /// List and hash every entry in a tool's tree once, sorted ascending by relative path.
    fn tool_entries<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<&[ToolEntry]> {
        if !self.entries.contains_key(name) {
            let tool = Self::find_tool(plan, name)?;
            let root = Self::tool_root(tool, state, workspace)?;
            let mut reached = workspace::reach(fs, &root)?;
            let dir = reached
                .dirs
                .pop()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let mut list = Vec::new();
            walk_tool_dir(fs, &dir, "", &mut list)?;
            list.sort_by(|a, b| a.rel.cmp(&b.rel));
            self.entries.insert(name.clone(), list);
        }
        Ok(self.entries.get(name).map_or(&[], Vec::as_slice))
    }

    /// Resolve a single `{ tool [, path] }` reference (for `hook.env` or `Interpreter::Environment`),
    /// returning both its host path and its host-independent `(tree_digest, rel_path)`.
    pub fn resolve_one<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        path: &ToolPath,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<ResolvedToolRef> {
        let tool = Self::find_tool(plan, name)?;
        let root = Self::tool_root(tool, state, workspace)?;
        let tree_digest = self.tree_digest(fs, plan, name, state, workspace)?;
        match path {
            ToolPath::Root => Ok(ResolvedToolRef {
                host_path: root,
                tree_digest,
                rel_path: String::new(),
            }),
            ToolPath::Path(rel) => Ok(ResolvedToolRef {
                host_path: root.join(rel.as_str()),
                tree_digest,
                rel_path: rel.as_str().to_owned(),
            }),
            ToolPath::Glob(glob) => {
                let pattern = vec![split_components(glob.as_str())];
                let entries = self.tool_entries(fs, plan, name, state, workspace)?;
                let candidates: Vec<Vec<Vec<u8>>> =
                    entries.iter().map(|entry| entry.parts.clone()).collect();
                let matched = inputs::select_paths(&pattern, &candidates);
                match matched.as_slice() {
                    [idx] => {
                        let entry = entries
                            .get(*idx)
                            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                        Ok(ResolvedToolRef {
                            host_path: root.join(&entry.rel),
                            tree_digest,
                            rel_path: entry.rel.clone(),
                        })
                    }
                    _ => Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "`{glob}` matches {} entries of tool `{name}`, not one",
                            matched.len()
                        ),
                    )),
                }
            }
        }
    }

    /// Build the fingerprint for a `{ tool [, path] }` selector in `hook.inputs`.
    pub(super) fn tool_input_fingerprint<F: FsRead>(
        &mut self,
        fs: &F,
        plan: &HomePlan,
        name: &ToolName,
        path: Option<&Glob>,
        state: &Path,
        workspace: &Path,
    ) -> io::Result<Vec<u8>> {
        match path {
            None => {
                let sha = self.tree_digest(fs, plan, name, state, workspace)?;
                let mut fp = Vec::with_capacity(33);
                fp.push(0x01);
                fp.extend_from_slice(sha.as_bytes());
                Ok(fp)
            }
            Some(glob) => {
                let pattern = vec![split_components(glob.as_str())];
                let entries = self.tool_entries(fs, plan, name, state, workspace)?;
                let candidates: Vec<Vec<Vec<u8>>> =
                    entries.iter().map(|entry| entry.parts.clone()).collect();
                let matched = inputs::select_paths(&pattern, &candidates);
                let mut fp = Vec::new();
                fp.push(0x02);
                let count = u64::try_from(matched.len()).unwrap_or(u64::MAX);
                fp.extend_from_slice(&count.to_le_bytes());
                for idx in matched {
                    if let Some(entry) = entries.get(idx) {
                        push_framed(&mut fp, entry.rel.as_bytes());
                        fp.extend_from_slice(entry.digest.as_bytes());
                        fp.push(u8::from(entry.exec));
                    }
                }
                Ok(fp)
            }
        }
    }
}

fn walk_tool_dir<F: FsRead>(
    fs: &F,
    dir: &F::Dir,
    prefix: &str,
    out: &mut Vec<ToolEntry>,
) -> io::Result<()> {
    for name in fs.read_dir(dir)? {
        let Some(text) = name.as_os_str().to_str() else {
            continue;
        };
        let rel = if prefix.is_empty() {
            text.to_owned()
        } else {
            format!("{prefix}/{text}")
        };
        let meta = fs.metadata(dir, &name)?;
        match meta.kind {
            ObjectKind::Dir => {
                walk_tool_dir(fs, &fs.open_dir(dir, &name)?, &rel, out)?;
            }
            ObjectKind::File => {
                let (file, _) = fs.open_file_with_metadata(dir, &name)?;
                let digest = Sha256::of_file(fs, &file)?;
                out.push(ToolEntry {
                    parts: split_components(&rel),
                    rel,
                    digest,
                    exec: meta.permissions.bits() & 0o111 != 0,
                });
            }
            ObjectKind::Symlink => {
                let target = fs.read_link(dir, &name)?;
                let mut buf = b"link\0".to_vec();
                buf.extend_from_slice(target.as_os_str().as_encoded_bytes());
                out.push(ToolEntry {
                    parts: split_components(&rel),
                    rel,
                    digest: Sha256::of(&buf),
                    exec: false,
                });
            }
            ObjectKind::Other => {}
        }
    }
    Ok(())
}
