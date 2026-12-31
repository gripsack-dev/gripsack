//! Spec: docs/spec/manifest.md
//!
//! The layers of an environment and what each gives a destination.

use super::HOME_TREE;
use super::listing::Leaf;
use super::plan::{Content, Mode};
use crate::diag::Span;
use crate::names::{EnvName, RelPath};
use std::collections::BTreeMap;

/// The layers of the environment, with what the plan is folded over.
pub(super) struct Layers {
    pub(super) order: Vec<Option<EnvName>>,
}

impl Layers {
    pub(super) fn name(&self, layer: u32) -> Option<EnvName> {
        usize::try_from(layer)
            .ok()
            .and_then(|index| self.order.get(index))
            .cloned()
            .flatten()
    }

    /// The layers with their positions, first to last.
    pub(super) fn numbered(&self) -> impl Iterator<Item = (u32, Option<&EnvName>)> {
        (0u32..).zip(self.order.iter().map(Option::as_ref))
    }

    /// The position of the layer whose home tree is the directory `top`.
    pub(super) fn of_tree(&self, top: &[u8]) -> Option<u32> {
        let position = self.order.iter().position(|layer| match layer {
            None => top == HOME_TREE.as_bytes(),
            Some(name) => top
                .strip_prefix(HOME_TREE.as_bytes())
                .and_then(|rest| rest.strip_prefix(b"."))
                .is_some_and(|rest| rest == name.as_str().as_bytes()),
        })?;
        u32::try_from(position).ok()
    }

    /// How a diagnostic names a layer's `[files]` table.
    pub(super) fn files_table(&self, layer: u32) -> String {
        match self.name(layer) {
            None => String::from("`[files]`"),
            Some(name) => format!("`[environments.{name}.files]`"),
        }
    }
}

/// A file of a layer's home tree.
#[derive(Debug, Clone)]
pub(super) struct HomeFile {
    pub(super) path: RelPath,
    pub(super) leaf: Leaf,
    pub(super) layer: u32,
}

/// An entry of a layer's `[files]` table at one destination, a tree
/// already expanded.
#[derive(Debug, Clone)]
pub(super) struct Ruled {
    pub(super) mode: Mode,
    pub(super) private: bool,
    /// `None`: the file of the merged home tree.
    pub(super) content: Option<Content>,
    pub(super) layer: u32,
    pub(super) span: Span,
}

/// Deterministic path-component interner for lowering destinations into
/// `gripsack_kernel::overlay::OverlayClaim`.
#[derive(Default)]
pub(super) struct Interner {
    pub(super) ids: BTreeMap<String, u32>,
}

impl Interner {
    pub(super) fn component(&mut self, part: &str) -> u32 {
        if let Some(&id) = self.ids.get(part) {
            return id;
        }
        let id = u32::try_from(self.ids.len()).unwrap_or(u32::MAX);
        self.ids.insert(part.to_owned(), id);
        id
    }

    pub(super) fn path(&mut self, text: &str) -> Vec<u32> {
        text.split('/').map(|part| self.component(part)).collect()
    }
}
