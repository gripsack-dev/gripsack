//! Spec: docs/spec/manifest.md
//!
//! `[home]`: `keep_generations`, `exclude` and `bin`.

use super::{Lower, invalid};
use crate::diag::{Code, Diagnostic, FileCode, Spanned};
use crate::model::HomeSettings;
use crate::names::{Destination, Glob};
use crate::syntax::{Node, Value};

pub(super) fn lower(l: &mut Lower, node: Option<Node>) -> HomeSettings {
    let mut home = HomeSettings {
        keep_generations: None,
        exclude: Vec::new(),
        bin: None,
    };
    let Some(mut table) = node.and_then(|node| l.table(node, "`home`")) else {
        return home;
    };
    if let Some(entry) = table.take("keep_generations") {
        let kept = match entry.value.value {
            Value::Integer(Some(number)) => u32::try_from(number).ok(),
            Value::Integer(None)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_)
            | Value::Table(_) => None,
        };
        match kept {
            Some(kept) => home.keep_generations = Some(Spanned::new(kept, entry.value.span)),
            None => l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!(
                        "`keep_generations` must be a whole number from 0 to {}",
                        u32::MAX
                    ),
                )
                .at(entry.value.span)
                .help("write how many generations to keep, as in `keep_generations = 5`"),
            ),
        }
    }
    if let Some(entry) = table.take("exclude") {
        home.exclude = globs(l, entry.value, "`exclude`");
    }
    if let Some(entry) = table.take("bin") {
        home.bin = bin(l, entry.value);
    }
    l.unknown(table, "`[home]`", "`keep_generations`, `exclude` and `bin`");
    home
}

/// An array of globs over relative paths.
pub(super) fn globs(l: &mut Lower, node: Node, what: &str) -> Vec<Spanned<Glob>> {
    let mut globs = Vec::new();
    for text in l.strings(node, what).unwrap_or_default() {
        match Glob::path(&text.value) {
            Ok(glob) => globs.push(Spanned::new(glob, text.span)),
            Err(why) => l.report(invalid(
                Code::File(FileCode::InvalidGlob),
                "glob",
                &text,
                why,
            )),
        }
    }
    globs
}

/// `bin`: the directory a layer links the commands into, a `Destination`
/// that names a directory (docs/spec/manifest.md, "The command directory").
pub(super) fn bin(l: &mut Lower, node: Node) -> Option<Spanned<Destination>> {
    let text = l.string(node, "`bin`")?;
    match Destination::new(&text.value) {
        Ok(directory) => Some(Spanned::new(directory, text.span)),
        Err(why) => {
            l.report(invalid(Code::File(FileCode::InvalidPath), "command directory", &text, why).help(
                "write the directory as `\"~/PATH\"` or as an absolute path, as in `bin = \"/usr/local/bin\"`",
            ));
            None
        }
    }
}
