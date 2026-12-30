//! Spec: docs/spec/deploy.md
//!
//! What stage publishes: the objects a plan asks for, and their bodies.

use super::super::observe::one;
use crate::port::Name;
use crate::store::tree::Node;
use crate::store::{Area, Sha256};
use std::path::PathBuf;

/// One entry of a filtered whole-directory tree staged into `store/` (#612).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WholeEntryKind {
    File { bytes: Vec<u8>, executable: bool },
    Link { target: String },
    EmptyDir,
}

/// One path and payload inside a whole-directory tree (#612).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeEntry {
    pub rel: String,
    pub kind: WholeEntryKind,
}

/// The content of an object of one entry, an external link's descriptor, or a
/// whole-directory tree (#612).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    File {
        bytes: Vec<u8>,
        executable: bool,
    },
    Link {
        target: PathBuf,
    },
    /// The descriptor of an external link (#613): a tree of two regular
    /// files, `kind` holding [`EXTERNAL_KIND`] and `target` the target's
    /// text, never a link and never a byte of the target.
    External {
        target: String,
    },
    /// A filtered workspace directory published as one shared read-only store
    /// tree (`{ link = "dir/", whole = true }`, #612).
    Tree {
        digest: Sha256,
        entries: Vec<WholeEntry>,
    },
}

impl Body {
    pub(super) fn node(&self) -> Node {
        match self {
            Body::File { bytes, executable } => Node::File {
                executable: *executable,
                content: Sha256::of(bytes),
            },
            Body::Link { target } => Node::Link {
                target: target.as_os_str().as_encoded_bytes().to_vec(),
            },
            Body::External { target } => Node::File {
                executable: false,
                content: Sha256::of(target.as_bytes()),
            },
            Body::Tree { .. } => Node::EmptyDir,
        }
    }
}

/// The `kind` of an external link's descriptor.
pub const EXTERNAL_KIND: &[u8] = b"external-link-v1";

/// The digest of the descriptor of an external link to `target`: two
/// entries, which no object of one entry has (#613).
#[tauten::pure]
pub fn external_descriptor(target: &str) -> Sha256 {
    let file = |path: &str, bytes: &[u8]| crate::store::tree::Entry {
        path: path.as_bytes().to_vec(),
        node: Node::File {
            executable: false,
            content: Sha256::of(bytes),
        },
    };
    crate::store::tree::digest_of(vec![
        file("kind", EXTERNAL_KIND),
        file("target", target.as_bytes()),
    ])
}

/// An object stage publishes: the tree of one entry `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publish {
    pub area: Area,
    pub name: Name,
    pub body: Body,
}

impl Publish {
    pub fn digest(&self) -> Sha256 {
        match &self.body {
            Body::External { target } => external_descriptor(target),
            Body::Tree { digest, .. } => *digest,
            Body::File { .. } | Body::Link { .. } => one(&self.name, self.body.node()),
        }
    }

    /// Where it is, below the state directory.
    pub fn path(&self) -> String {
        self.path_with_tree(self.digest())
    }

    pub(super) fn path_with_tree(&self, tree: Sha256) -> String {
        let root = match self.area {
            Area::Shared => "store",
            Area::Private => "private",
        };
        if matches!(self.body, Body::External { .. } | Body::Tree { .. }) {
            return format!("{root}/{tree}");
        }
        entry_path(root, tree, &self.name)
    }
}

#[tauten::pure]
pub(super) fn entry_path(root: &str, tree: Sha256, name: &Name) -> String {
    format!("{root}/{tree}/{}", name.as_os_str().to_string_lossy())
}

/// Kind of an entry copied out of a tool tree (`#711`), for `plan --json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCopyKind {
    File,
    Executable,
    Symlink,
}

impl ToolCopyKind {
    pub fn word(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Executable => "executable",
            Self::Symlink => "symlink",
        }
    }
}

/// Provenance of a destination copied out of a tool tree (`#711`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCopyOrigin {
    pub kind: ToolCopyKind,
    /// Relative path inside the tool's tree.
    pub source: String,
    pub tool: String,
}
