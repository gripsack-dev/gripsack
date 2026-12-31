//! Spec: docs/spec/manifest.md
//!
//! The merged `[files]` table, a tree expanded to its files.

use super::listing::{Leaf, WholeSource, WorkspaceListing};
use super::pattern::excluded;
use super::plan::{Content, Mode, ToolPath};
use super::stack::{Interner, Layers, Ruled};
use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Span};
use crate::layers;
use crate::model::{FileRule, Manifest, Origin, PatchKeys, ToolMode};
use crate::names::{Destination, Glob, RelPath};
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, OverlayError, resolve_overlay_sorted};
use std::collections::BTreeMap;

/// Fold exact-destination `[files]` rules across layers via `resolve_overlay`,
/// surfacing same-layer duplicate destinations as `E0129`.
pub(super) fn merge_file_table(
    interner: &mut Interner,
    layers: &Layers,
    entries: Vec<(Destination, Ruled)>,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<Destination, Ruled> {
    let mut claims: Vec<OverlayClaim> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, (destination, entry))| {
            let exact = interner.path(destination.as_str());
            Some(OverlayClaim {
                path: exact.clone(),
                case_key: exact,
                layer: entry.layer,
                kind: EntryKind::FileRule { whole_dir: false },
                payload: u32::try_from(index).ok()?,
            })
        })
        .collect();
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let won = loop {
        match resolve_overlay_sorted(&claims) {
            Ok(won) => break won,
            Err(OverlayError::PathClash { first, second }) => {
                if let (Some((first_dest, first_entry)), Some((second_dest, second_entry))) = (
                    usize::try_from(first).ok().and_then(|i| entries.get(i)),
                    usize::try_from(second).ok().and_then(|i| entries.get(i)),
                ) {
                    if first_dest == second_dest {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::Declaration(DeclarationCode::DestinationClash),
                                format!(
                                    "`{second_dest}` is given twice in {}",
                                    layers.files_table(second_entry.layer)
                                ),
                            )
                            .at(second_entry.span)
                            .label(first_entry.span, "the other entry")
                            .help(
                                "keep one of the two, or leave the file out of the tree with `exclude`",
                            ),
                        );
                    } else {
                        let (outer_dest, outer_entry, inner_dest, inner_entry) =
                            if first_dest.as_str().len() <= second_dest.as_str().len() {
                                (first_dest, first_entry, second_dest, second_entry)
                            } else {
                                (second_dest, second_entry, first_dest, first_entry)
                            };
                        diagnostics.push(
                            Diagnostic::new(
                                Code::Declaration(DeclarationCode::DestinationClash),
                                format!(
                                    "`{inner_dest}` lies inside `{outer_dest}`, which is a destination itself"
                                ),
                            )
                            .at(inner_entry.span)
                            .label(outer_entry.span, "the containing destination")
                            .help(
                                "a destination is a file or a link, never a directory with destinations below it: remove one of the two",
                            ),
                        );
                    }
                }
                let before = claims.len();
                claims.retain(|claim| claim.payload != second);
                if claims.len() == before {
                    break Vec::new();
                }
            }
            Err(OverlayError::HiddenLeaf { .. }) => break Vec::new(),
        }
    };
    let mut table = BTreeMap::new();
    for entry in won {
        if let Some((destination, ruled)) = usize::try_from(entry.payload)
            .ok()
            .and_then(|i| entries.get(i))
        {
            table.insert(destination.clone(), ruled.clone());
        }
    }
    table
}

/// `E0126`: an entry whose source the workspace does not have.
pub(super) fn no_source(span: Span, what: String, help: &str) -> Diagnostic {
    Diagnostic::new(Code::Declaration(DeclarationCode::FilesSource), what)
        .at(span)
        .help(help)
}

/// The file or the files of the tree at `path`, each with its path below
/// `path` (empty for a file).
fn sources(
    listing: &WorkspaceListing,
    path: &RelPath,
    exclude: &[Glob],
) -> Vec<(String, RelPath, Leaf)> {
    if let Some(leaf) = listing.leaves.get(path.as_str().as_bytes()) {
        return vec![(String::new(), path.clone(), *leaf)];
    }
    let prefix = format!("{path}/");
    listing
        .leaves
        .range(prefix.clone().into_bytes()..)
        .take_while(|(found, _)| found.starts_with(prefix.as_bytes()))
        .filter_map(|(found, leaf)| {
            let whole = std::str::from_utf8(found).ok()?;
            let below = whole.strip_prefix(prefix.as_str())?;
            if excluded(exclude, below) {
                return None;
            }
            Some((below.to_owned(), RelPath::new(whole).ok()?, *leaf))
        })
        .collect()
}

/// One layer's `[files]` table, a tree expanded to its files.
pub(super) fn ruled(
    m: &Manifest,
    layers: &Layers,
    layer: u32,
    listing: &WorkspaceListing,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(Destination, Ruled)> {
    let name = layers.name(layer);
    let Some(table) = layers::files_of(m, name.as_ref()) else {
        return Vec::new();
    };
    let mut entries: Vec<(Destination, Ruled)> = Vec::new();
    for (destination, rule) in table.iter() {
        let span = rule.span;
        let (mode, private, origin) = match &rule.value {
            FileRule::Link(origin) => (Mode::Link, false, origin),
            FileRule::WholeLink { path, exclude } => {
                let mut combined: Vec<Glob> = m
                    .files_exclude()
                    .iter()
                    .map(|glob| glob.value.clone())
                    .collect();
                combined.extend(exclude.iter().cloned());
                match listing.whole_sources.get(path.as_str()) {
                    Some(WholeSource::Directory) => entries.push((
                        destination.clone(),
                        Ruled {
                            mode: Mode::Link,
                            private: false,
                            content: Some(Content::WholeTree {
                                path: path.clone(),
                                exclude: combined,
                            }),
                            layer,
                            span,
                        },
                    )),
                    Some(WholeSource::File) => diagnostics.push(no_source(
                        span,
                        format!("`{path}` is a file, not a directory, for whole-directory link `{destination}`"),
                        "point `link` at a workspace directory, or remove `whole = true` to link one file",
                    )),
                    Some(WholeSource::Symlink) => diagnostics.push(no_source(
                        span,
                        format!("`{path}` is a symlink or lies behind a symlink for whole-directory link `{destination}`"),
                        "`whole = true` requires a real directory inside the workspace with no symlink ancestors",
                    )),
                    Some(WholeSource::Other) => diagnostics.push(no_source(
                        span,
                        format!("`{path}` is not a real directory for whole-directory link `{destination}`"),
                        "name a real directory inside the workspace",
                    )),
                    None => diagnostics.push(no_source(
                        span,
                        format!("the workspace has no directory `{path}` for whole-directory link `{destination}`"),
                        "name an existing directory of the workspace, from its root",
                    )),
                }
                continue;
            }
            FileRule::Copy { from, private } => (Mode::Copy, *private, from),
            FileRule::Seed { from, private } => (Mode::Seed, *private, from),
            FileRule::Block(origin) => (Mode::Block, false, origin),
            FileRule::Patch { format, keys } => {
                if let PatchKeys::File(path) = keys
                    && !listing.leaves.contains_key(path.as_str().as_bytes())
                {
                    diagnostics.push(no_source(
                        span,
                        format!("the workspace has no file `{path}` for `{destination}`"),
                        "name the one file that holds the keys, or write them in the entry: `{ patch = { KEY = VALUE } }`",
                    ));
                    continue;
                }
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: Mode::Patch,
                        private: false,
                        content: Some(Content::Patch {
                            format: *format,
                            keys: keys.clone(),
                        }),
                        layer,
                        span,
                    },
                ));
                continue;
            }
            FileRule::Absent => {
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: Mode::Absent,
                        private: false,
                        content: Some(Content::Absent),
                        layer,
                        span,
                    },
                ));
                continue;
            }
            FileRule::Tool {
                tool,
                path,
                mode: tool_mode,
                exclude,
            } => {
                let deploy_mode = match tool_mode {
                    ToolMode::Link => Mode::Link,
                    ToolMode::Copy => Mode::Copy,
                };
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: deploy_mode,
                        private: false,
                        content: Some(Content::Tool {
                            tool: tool.value.clone(),
                            path: ToolPath::of(path.as_ref()),
                            exclude: exclude.clone(),
                        }),
                        layer,
                        span,
                    },
                ));
                continue;
            }
            FileRule::Symlink(target) => {
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode: Mode::Link,
                        private: false,
                        content: Some(Content::External {
                            target: target.clone(),
                        }),
                        layer,
                        span,
                    },
                ));
                continue;
            }
        };
        let (path, exclude) = match origin {
            Origin::Mirror => {
                entries.push((
                    destination.clone(),
                    Ruled {
                        mode,
                        private,
                        content: None,
                        layer,
                        span,
                    },
                ));
                continue;
            }
            Origin::Workspace { path, exclude } => (path, exclude),
        };
        let mut combined: Vec<Glob> = m
            .files_exclude()
            .iter()
            .map(|glob| glob.value.clone())
            .collect();
        combined.extend(exclude.iter().cloned());
        let found = sources(listing, path, &combined);
        if found.is_empty() {
            diagnostics.push(no_source(
                span,
                format!("the workspace has no file or tree `{path}` for `{destination}`"),
                "name a file or a directory of the workspace, from its root",
            ));
        }
        let tree = found.iter().any(|(below, _, _)| !below.is_empty());
        if tree && mode == Mode::Block {
            diagnostics.push(no_source(
                span,
                format!("`{path}` is a directory, and a block comes from one file"),
                "name the one file whose content goes between the markers",
            ));
            continue;
        }
        for (below, path, leaf) in found {
            let at = if below.is_empty() {
                Ok(destination.clone())
            } else {
                Destination::new(&format!("{destination}/{below}"))
            };
            match at {
                Ok(at) => entries.push((
                    at,
                    Ruled {
                        mode,
                        private,
                        content: Some(Content::File { path, leaf }),
                        layer,
                        span,
                    },
                )),
                Err(why) => diagnostics.push(
                    Diagnostic::new(
                        Code::File(FileCode::InvalidPath),
                        format!("`{path}` cannot be deployed: {}", why.0),
                    )
                    .at(span),
                ),
            }
        }
    }
    entries
}
