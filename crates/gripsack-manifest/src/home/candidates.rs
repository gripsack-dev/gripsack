//! Spec: docs/spec/manifest.md
//!
//! What the workspace offers each destination, before tool commands.

use super::HOME_TREE;
use super::files::{merge_file_table, no_source, ruled};
use super::listing::WorkspaceListing;
use super::plan::{Content, DestinationPlan, Mode};
use super::removed::{masks, standing};
use super::stack::{HomeFile, Interner, Layers, Ruled};
use super::tree::{home_files, merge_home_tree};
use crate::diag::Diagnostic;
use crate::layers;
use crate::model::Manifest;
use crate::names::{CommandName, Destination, EnvName, ToolName};
use std::collections::BTreeSet;

/// One candidate submitted to the final `resolve_overlay` pass of `home_plan`.
pub(super) struct Candidate {
    pub(super) plan: DestinationPlan,
    pub(super) source: CandidateSource,
    pub(super) layer: u32,
}

pub(super) enum CandidateSource {
    TreeLeaf(HomeFile),
    FileRule(Ruled),
    Command {
        command: CommandName,
        tool: ToolName,
    },
}

/// Expand and merge workspace files into overlay candidates (before tool commands).
pub(super) fn file_candidates(
    m: &Manifest,
    env: Option<&EnvName>,
    listing: &WorkspaceListing,
) -> (Layers, Interner, Vec<Candidate>, Vec<Diagnostic>) {
    let layers = Layers {
        order: layers::order(m, env),
    };
    let mut interner = Interner::default();
    let mut diagnostics = Vec::new();
    let count = u32::try_from(layers.order.len()).unwrap_or(u32::MAX);

    let masks = masks(m, &layers, &mut interner);
    let files = home_files(m, &layers, listing, &mut diagnostics);
    let files = standing(&mut interner, files, &masks, |file| file.layer);
    let tree = merge_home_tree(&mut interner, files);

    let entries: Vec<(Destination, Ruled)> = (0..count)
        .flat_map(|layer| ruled(m, &layers, layer, listing, &mut diagnostics))
        .collect();
    let entries = standing(&mut interner, entries, &masks, |entry| entry.layer);
    let table = merge_file_table(&mut interner, &layers, entries, &mut diagnostics);

    let mut candidates = Vec::new();
    let mut consumed_by_mirror = BTreeSet::new();
    for (destination, entry) in &table {
        match &entry.content {
            Some(content) => {
                candidates.push(Candidate {
                    plan: DestinationPlan {
                        destination: destination.clone(),
                        mode: entry.mode,
                        private: entry.private,
                        content: content.clone(),
                        command: false,
                        layer: layers.name(entry.layer),
                        span: Some(entry.span),
                    },
                    source: CandidateSource::FileRule(entry.clone()),
                    layer: entry.layer,
                });
            }
            None => match tree.get(destination) {
                Some(file) => {
                    consumed_by_mirror.insert(destination.clone());
                    candidates.push(Candidate {
                        plan: DestinationPlan {
                            destination: destination.clone(),
                            mode: entry.mode,
                            private: entry.private,
                            content: Content::File {
                                path: file.path.clone(),
                                leaf: file.leaf,
                            },
                            command: false,
                            layer: layers.name(file.layer),
                            span: Some(entry.span),
                        },
                        source: CandidateSource::TreeLeaf(file.clone()),
                        layer: file.layer,
                    });
                }
                None => {
                    let help = match destination.under_home() {
                        Some(path) => format!(
                            "add the file `{HOME_TREE}/{path}`, or name its source: `{{ copy = \"PATH\" }}`"
                        ),
                        None => String::from(
                            "a destination outside `~` names its source: `{ copy = \"PATH\" }`",
                        ),
                    };
                    diagnostics.push(no_source(
                        entry.span,
                        format!("`{destination}` has no file under `{HOME_TREE}/`"),
                        &help,
                    ));
                }
            },
        }
    }
    for (destination, file) in &tree {
        if !consumed_by_mirror.contains(destination) {
            candidates.push(Candidate {
                plan: DestinationPlan {
                    destination: destination.clone(),
                    mode: Mode::Link,
                    private: false,
                    content: Content::File {
                        path: file.path.clone(),
                        leaf: file.leaf,
                    },
                    command: false,
                    layer: layers.name(file.layer),
                    span: None,
                },
                source: CandidateSource::TreeLeaf(file.clone()),
                layer: file.layer,
            });
        }
    }
    (layers, interner, candidates, diagnostics)
}
