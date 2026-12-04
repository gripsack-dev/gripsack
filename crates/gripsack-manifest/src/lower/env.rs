//! Spec: docs/spec/manifest.md
//!
//! `[env]` and `[environments.NAME.env]`: literal variables.

use super::{Lower, invalid};
use crate::diag::{Code, Diagnostic, Spanned};
use crate::model::{EnvValue, Map};
use crate::names::VarName;
use crate::syntax::Table;

pub(super) fn lower(l: &mut Lower, table: Table, place: &str) -> Map<VarName, Spanned<EnvValue>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = name(l, &entry.key, place);
        let value = l
            .string(entry.value, &format!("the variable `{}`", entry.key.value))
            .and_then(|text| value(l, text));
        if let (Some(name), Some(value)) = (name, value) {
            map.insert(name, Spanned::new(value, span));
        }
    }
    map
}

/// The name of a variable. `PATH` has its own code.
pub(super) fn name(l: &mut Lower, key: &Spanned<String>, place: &str) -> Option<VarName> {
    if key.value == "PATH" {
        l.report(
            Diagnostic::new(Code::PathInEnv, format!("`PATH` cannot be set in {place}"))
                .at(key.span)
                .note("grip composes `PATH` from the commands of the environment")
                .help("remove the line; add a directory to `PATH` in your shell profile"),
        );
        return None;
    }
    match VarName::new(&key.value) {
        Ok(name) => Some(name),
        Err(why) => {
            l.report(invalid(Code::InvalidName, "variable name", key, why));
            None
        }
    }
}

/// A literal value; a leading `~/` is kept apart, to be expanded later.
pub(super) fn value(l: &mut Lower, text: Spanned<String>) -> Option<EnvValue> {
    if text.value.contains('\0') {
        l.report(
            Diagnostic::new(
                Code::WrongType,
                "a variable's value cannot hold a NUL character",
            )
            .at(text.span),
        );
        return None;
    }
    Some(match text.value.strip_prefix("~/") {
        Some(rest) => EnvValue::UnderHome(rest.to_owned()),
        None => EnvValue::Literal(text.value),
    })
}
