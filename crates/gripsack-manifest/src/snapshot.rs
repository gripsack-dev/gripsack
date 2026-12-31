//! Spec: docs/spec/lock.md
//!
//! What the directories of the `path:` tools hold. They are the workspace's
//! own, so what they hold is part of what the file declares: whoever reads
//! the file looks at them ([`directories`], [`seen`]), and the spec digest of
//! a `path:` tool has the answer ([`tree`]).

use crate::model::{Manifest, Source};
use crate::names::{RelPath, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// By directory: its tree, or `None` where it cannot be read.
pub type Trees = BTreeMap<RelPath, Option<Sha256>>;

/// The directory of each `path:` tool, in every layer, once.
pub fn directories(manifest: &Manifest) -> BTreeSet<&RelPath> {
    manifest
        .declared()
        .iter()
        .filter_map(|declaration| match &declaration.tool.value.source {
            Source::Path(path) => Some(path),
            Source::Github { .. }
            | Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Editable(_) => None,
        })
        .collect()
}

/// The manifest of a workspace whose directories hold `trees`.
#[must_use]
pub fn seen(manifest: Manifest, trees: Trees) -> Manifest {
    Manifest { trees, ..manifest }
}

/// What was seen at the directory `path`. `None` when nobody looked.
pub fn tree(manifest: &Manifest, path: &RelPath) -> Option<Option<Sha256>> {
    manifest.trees.get(path).copied()
}
