//! Spec: docs/spec/manifest.md
//!
//! Ring 1: the `gripsack.toml` reader and typed model, the `gripsack.lock` codec, `resolve`,
//! the home plan, and diagnostics as data. No capability parameters exist here, so reading
//! and resolving a file cannot touch the world.
#![forbid(unsafe_code)]

pub mod diag;
pub mod document;
pub mod edit;
pub mod home;
pub mod layers;
pub mod lock;
mod lower;
pub mod model;
pub mod names;
pub mod resolve;
pub mod snapshot;
pub mod spec;
pub mod syntax;
mod value;

use diag::{FileId, Report};
use model::Manifest;

/// Reads the text of a `gripsack.toml`: the manifest with every check done,
/// or every diagnostic found, sorted by position. It takes the text and
/// nothing else, so it cannot read another file, the environment or the
/// network. `file` is only what the spans say they point into.
///
/// # Errors
///
/// Every problem found in `text`, as a report: a TOML syntax error, an unknown key, a value of the wrong type or an invalid value, or a failed cross-check between tables.
#[tauten::pure]
pub fn read(file: FileId, text: &str) -> Result<Manifest, Report> {
    let failed = |diagnostics| match Report::new(diagnostics) {
        Some(report) => report,
        // Unreachable: a failure carries at least one diagnostic.
        None => Report::one(diag::Diagnostic::new(
            diag::Code::File(diag::FileCode::TomlSyntax),
            "the file could not be read",
        )),
    };
    let tree = syntax::parse(file, text).map_err(failed)?;
    lower::manifest(tree).map_err(failed)
}
