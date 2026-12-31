//! Spec: docs/spec/authoring.md
//!
//! Pure line-splicing editor for `gripsack.toml` (`grip add` and `grip remove`).
//! Never re-serializes the document: splices whole lines or exact value spans
//! located through [`crate::syntax::parse`], then verifies the result with
//! [`crate::read`] (`EDIT-1`, `EDIT-2`, `EDIT-3`).

use crate::model::Tool;
use crate::names::ToolName;

const SPEC_HELP: &str = "write `KIND:LOCATION[@VERSION]` or `OWNER/REPO[@VERSION]`; KIND is `github`, `conda`, `git`, `url`, `path` or `editable`";

/// A validated tool specification from the command line (`grip add`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSpec {
    /// Tool name as declared in `[tools]` or `[environments.ENV.tools]`.
    pub name: ToolName,
    /// Canonical short-form string written to `gripsack.toml`.
    pub short: String,
    /// Lowered tool validated by [`crate::read`].
    pub tool: Tool,
}

/// The result of [`add_tools`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Whether the bytes of `gripsack.toml` changed.
    pub changed: bool,
    /// Whether `-e ENV` created an environment that was not previously declared.
    pub created_env: bool,
    /// Tools that already existed in the target table with the same source and
    /// were re-pinned in place (`#800`).
    pub repinned: Vec<ToolName>,
}

/// The result of [`remove_tools`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Removed tool names, in the order requested (deduplicated).
    pub removed: Vec<ToolName>,
}

/// The result of [`add_file_rules`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Whether the bytes of `gripsack.toml` changed.
    pub changed: bool,
}

mod add;
mod document;
pub(crate) mod emit;
mod equal;
mod files;
pub(crate) mod header;
mod references;
mod release;
mod remove;
mod repin;
mod scan;
mod spec;
mod splice;
mod tables;
mod verify;

pub use add::add_tools;
pub use files::{FileValue, add_file_rules};
pub use release::{ReleaseEdit, Released, release_paths};
pub use remove::remove_tools;
pub use spec::{parse_key, parse_spec};
