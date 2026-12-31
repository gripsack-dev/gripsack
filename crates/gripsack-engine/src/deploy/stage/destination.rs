//! Spec: docs/spec/deploy.md
//!
//! The slot and the object of one destination of the plan.

use super::super::DeployError;
use super::super::generation::{Mode, Slot};
use super::super::observe::block_digest;
use super::locate::located;
use super::patch::patch_keys;
use super::plan::{Payloads, Scan};
use super::publish::{Body, Publish, ToolCopyKind, ToolCopyOrigin, entry_path};
use super::source::{
    Opened, absent_object, entry, external, files, mode, open_source, tool_object, tool_path,
    tool_path_with_rel,
};
use super::whole::{read_whole_tree, whole_object};
use crate::port::{FsRead, Name, ObjectKind};
use crate::store::{Area, Sha256};
use gripsack_kernel::deploy as kernel;
use gripsack_manifest::home::{self, Content, DestinationPlan, HomePlan};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// Expand a `{ tool = "NAME", as = "copy" }` entry into one or more ordinary
/// `Mode::Copy` slots (`#711`): single file/symlink or recursively expanded
/// directory tree with `exclude` filtering and case-fold clash detection (`E0129`).
pub(super) fn tool_copy_slots<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    at: &DestinationPlan,
    scan: &mut Scan<'_, F::Dir>,
    state: &Path,
    workspace: &Path,
) -> Result<Vec<(Slot, Option<Publish>, ToolCopyOrigin)>, DeployError> {
    let Content::Tool {
        tool,
        path,
        exclude,
    } = &at.content
    else {
        return Ok(Vec::new());
    };
    let dest_root = at.destination.as_str();
    let (resolved, rel_base) =
        tool_path_with_rel(fs, plan, tool, path, state, workspace).map_err(|error| {
            DeployError::ToolCopySource {
                tool: tool.to_string(),
                why: error.to_string(),
            }
        })?;
    let Some((dir, leaf_name, kind)) = located(fs, &resolved)? else {
        return Err(DeployError::ToolCopySource {
            tool: tool.to_string(),
            why: format!("`{}` does not exist in tool `{tool}`", rel_base),
        });
    };

    let stage_one = |source_path: &Path,
                     dest: String,
                     rel_in_tool: String,
                     scan: &mut Scan<'_, F::Dir>|
     -> Result<(Slot, Option<Publish>, ToolCopyOrigin), DeployError> {
        let final_name = dest
            .rsplit('/')
            .next()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, dest.clone()))?;
        let name = Name::new(final_name).map_err(io::Error::from)?;
        let mut slot = Slot {
            destination: dest,
            mode: Mode::Copy,
            object: Sha256::of(b""),
            exec: false,
            private: false,
            displaced: None,
            command: false,
            source: None,
            external_target: None,
            keys: None,
        };
        let opened = open_source(fs, source_path, &mut scan.previous)?;
        let copy_kind = match &opened {
            Opened::Link(_) => ToolCopyKind::Symlink,
            Opened::File {
                executable: true, ..
            } => ToolCopyKind::Executable,
            Opened::File {
                executable: false, ..
            } => ToolCopyKind::File,
        };
        let body = entry(fs, opened, &name, &mut slot, &mut scan.payloads)?;
        let publish = body.map(|body| Publish {
            area: Area::Private,
            name,
            body,
        });
        let origin = ToolCopyOrigin {
            kind: copy_kind,
            source: rel_in_tool,
            tool: tool.to_string(),
        };
        Ok((slot, publish, origin))
    };

    match kind {
        ObjectKind::File | ObjectKind::Symlink => {
            let one = stage_one(&resolved, dest_root.to_owned(), rel_base, scan)?;
            Ok(vec![one])
        }
        ObjectKind::Dir => {
            let sub_dir = fs.open_dir(&dir, &leaf_name)?;
            let mut all = Vec::new();
            files(fs, &sub_dir, "", &mut all)?;
            all.sort();
            let mut folded: BTreeMap<String, String> = BTreeMap::new();
            let mut kept = Vec::new();
            for below in all {
                if home::is_excluded(exclude, &below) {
                    continue;
                }
                let dest = format!("{dest_root}/{below}");
                let key = dest.to_ascii_lowercase();
                if let Some(previous) = folded.insert(key, below.clone()) {
                    return Err(DeployError::ToolCopyClash {
                        tool: tool.to_string(),
                        first: previous,
                        second: below,
                    });
                }
                kept.push((below, dest));
            }
            if kept.is_empty() {
                return Err(DeployError::ToolCopySource {
                    tool: tool.to_string(),
                    why: format!("`{dest_root}` matched no files in tool `{tool}`"),
                });
            }
            let mut out = Vec::with_capacity(kept.len());
            for (below, dest) in kept {
                let source_path = resolved.join(&below);
                let rel_in_tool = if rel_base.is_empty() {
                    below
                } else {
                    format!("{rel_base}/{below}")
                };
                out.push(stage_one(&source_path, dest, rel_in_tool, scan)?);
            }
            Ok(out)
        }
        ObjectKind::Other => Err(DeployError::NotAFile(dest_root.to_owned())),
    }
}

/// One destination of the plan, and what it publishes.
pub(super) fn destination<F: FsRead>(
    fs: &F,
    plan: &HomePlan,
    at: &DestinationPlan,
    scan: &mut Scan<'_, F::Dir>,
    state: &Path,
    home: &Path,
    workspace: &Path,
) -> Result<(Slot, Option<Publish>), DeployError> {
    let text = at.destination.as_str();
    let final_name = text
        .rsplit('/')
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, text.to_owned()))?;
    let name = Name::new(final_name).map_err(io::Error::from)?;
    let mode = mode(at.mode);
    let mut slot = Slot {
        destination: text.to_owned(),
        mode,
        object: Sha256::of(b""),
        exec: false,
        private: at.private,
        displaced: None,
        // In a command directory a command is a plain link slot, served
        // at its path, as a 1.0 reader serves it too (#610).
        command: at.command && plan.bin.is_none(),
        source: None,
        external_target: None,
        keys: None,
    };
    let source_path = match &at.content {
        Content::Absent => {
            slot.object = absent_object();
            return Ok((slot, None));
        }
        Content::Patch { format, keys } => {
            let keys = patch_keys(fs, workspace, *format, keys)?;
            slot.object = keys.object();
            slot.keys = Some(keys);
            return Ok((slot, None));
        }
        Content::File { path, .. } => workspace.join(path.as_str()),
        Content::WholeTree { path, exclude } => {
            let capture = matches!(scan.payloads, Payloads::Capture(_));
            let (tree_digest, entries) =
                read_whole_tree(fs, workspace, state, text, path, exclude, capture)?;
            slot.mode = Mode::Whole;
            slot.object = whole_object(tree_digest);
            slot.source = Some(
                state
                    .join("store")
                    .join(tree_digest.to_string())
                    .to_string_lossy()
                    .into_owned(),
            );
            let publish = capture.then_some(Publish {
                area: Area::Shared,
                name,
                body: Body::Tree {
                    digest: tree_digest,
                    entries,
                },
            });
            return Ok((slot, publish));
        }
        Content::Tool { tool, path, .. } => tool_path(fs, plan, tool, path, state, workspace)?,
        Content::External { target } => {
            let target = match target.under_home() {
                Some(rest) => home.join(rest).to_string_lossy().into_owned(),
                None => target.as_str().to_owned(),
            };
            external(&at.destination, &target, home, state)?;
            let publish = Publish {
                area: Area::Shared,
                name,
                body: Body::External {
                    target: target.clone(),
                },
            };
            slot.object = publish.digest();
            slot.source = Some(
                state
                    .join(publish.path_with_tree(slot.object))
                    .to_string_lossy()
                    .into_owned(),
            );
            slot.external_target = Some(target);
            return Ok((slot, Some(publish)));
        }
        Content::Launcher {
            command, launcher, ..
        } => {
            let verify = matches!(scan.payloads, Payloads::Capture(_));
            let (bytes, digest) = crate::store::launcher::build_script(
                fs,
                command,
                launcher,
                &plan.tools,
                state,
                workspace,
                verify,
            )
            .map_err(|why| DeployError::Launcher {
                command: command.to_string(),
                why,
            })?;
            slot.object = digest;
            slot.exec = true;
            slot.source = Some(
                state
                    .join(entry_path("store", digest, &name))
                    .to_string_lossy()
                    .into_owned(),
            );
            let publish = matches!(scan.payloads, Payloads::Capture(_)).then_some(Publish {
                area: Area::Shared,
                name,
                body: Body::File {
                    bytes,
                    executable: true,
                },
            });
            return Ok((slot, publish));
        }
    };
    let tool_link = matches!(at.content, Content::Tool { .. }) && mode == Mode::Link;
    if tool_link {
        slot.object = tool_object(&source_path);
        slot.source = Some(source_path.to_string_lossy().into_owned());
        return Ok((slot, None));
    }
    let opened = open_source(fs, &source_path, &mut scan.previous)?;
    let publish = match mode {
        // `Content::Absent` and `Content::Patch` have returned: neither has a
        // source the store keeps.
        Mode::Absent | Mode::Patch => return Ok((slot, None)),
        Mode::Link | Mode::Whole | Mode::Copy | Mode::Seed => {
            let body = entry(fs, opened, &name, &mut slot, &mut scan.payloads)?;
            if mode.is_link() {
                slot.source = Some(
                    state
                        .join(entry_path("store", slot.object, &name))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            let Some(body) = body else {
                return Ok((slot, None));
            };
            Publish {
                area: if mode.is_link() {
                    Area::Shared
                } else {
                    Area::Private
                },
                name,
                body,
            }
        }
        Mode::Block => {
            let Opened::File { file, .. } = opened else {
                return Err(DeployError::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("the block of `{text}` comes from a link"),
                )));
            };
            let bytes = fs.read_file(&file)?;
            slot.object = block_digest(&bytes);
            let publish = Publish {
                area: Area::Private,
                name,
                body: Body::File {
                    bytes,
                    executable: false,
                },
            };
            slot.source = Some(publish.path());
            publish
        }
    };
    // `deploy::area` is canonical (PRIV-2): only a link is shared.
    debug_assert!(
        (publish.area == Area::Shared)
            == matches!(kernel::area(mode.kernel()), kernel::Area::Shared)
    );
    Ok((slot, Some(publish)))
}
