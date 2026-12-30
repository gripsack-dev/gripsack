//! Spec: docs/spec/manifest.md
//!
//! `[env]` and `[environments.NAME.env]`: literal strings, `~/…` paths,
//! `{ tool = "NAME" [, path = "GLOB"] }` references, and non-empty
//! colon-joined lists (`#539`).

use super::{Lower, files, invalid};
use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Spanned};
use crate::model::{EnvPart, EnvValue, Map};
use crate::names::{Glob, ToolName, VarName};
use crate::syntax::{Node, Table, Value};

pub(super) fn lower(l: &mut Lower, table: Table, place: &str) -> Map<VarName, Spanned<EnvValue>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = name(l, &entry.key, place);
        let mark = l.mark();
        let value = env_node(l, entry.value, &entry.key.value);
        if let (Some(name), Some(value), true) = (name, value, l.clean_since(mark)) {
            map.insert(name, Spanned::new(value, span));
        }
    }
    map
}

fn env_node(l: &mut Lower, node: Node, var: &str) -> Option<EnvValue> {
    let span = node.span;
    match node.value {
        Value::String(text) => value(l, Spanned::new(text, span)),
        Value::Table(table) => {
            let (tool, path) = tool_ref(l, table, var)?;
            Some(EnvValue::Tool { tool, path })
        }
        Value::Array(items) => {
            if items.is_empty() {
                l.report(
                    Diagnostic::new(
                        Code::File(FileCode::WrongType),
                        format!("the variable `{var}` cannot be an empty list"),
                    )
                    .at(span)
                    .help("write at least one string or `{ tool = \"NAME\" }` entry"),
                );
                return None;
            }
            let mark = l.mark();
            let parts: Vec<EnvPart> = items
                .into_iter()
                .filter_map(|item| env_part(l, item, var))
                .collect();
            l.clean_since(mark).then_some(EnvValue::List(parts))
        }
        Value::Integer(_) | Value::Boolean(_) | Value::Float | Value::Datetime => {
            l.wrong_type(
                &node,
                &format!("the variable `{var}`"),
                "a string, a `{ tool = \"NAME\" }` table, or a list of them",
            );
            None
        }
    }
}

fn env_part(l: &mut Lower, node: Node, var: &str) -> Option<EnvPart> {
    let span = node.span;
    match node.value {
        Value::String(text) => match value(l, Spanned::new(text, span))? {
            EnvValue::Literal(s) => Some(EnvPart::Literal(s)),
            EnvValue::UnderHome(s) => Some(EnvPart::UnderHome(s)),
            EnvValue::Tool { .. } | EnvValue::List(_) => None,
        },
        Value::Table(table) => {
            let (tool, path) = tool_ref(l, table, var)?;
            Some(EnvPart::Tool { tool, path })
        }
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float
        | Value::Datetime
        | Value::Array(_) => {
            l.wrong_type(
                &node,
                &format!("an element of `{var}`"),
                "a string or a `{ tool = \"NAME\" }` table",
            );
            None
        }
    }
}

/// `{ tool = "NAME" [, path = "GLOB"] }` in `[env]`.
fn tool_ref(
    l: &mut Lower,
    mut table: Table,
    var: &str,
) -> Option<(Spanned<ToolName>, Option<Glob>)> {
    let span = table.span;
    let tool_entry = table.take("tool");
    let path_entry = table.take("path");
    l.unknown(table, &format!("the variable `{var}`"), "`tool` and `path`");
    let Some(tool_entry) = tool_entry else {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("the variable `{var}` has no `tool`"),
            )
            .at(span)
            .help("write `{ tool = \"NAME\" }` or `{ tool = \"NAME\", path = \"REL\" }`"),
        );
        return None;
    };
    let tool = l
        .string(tool_entry.value, "`tool`")
        .and_then(|text| files::tool(l, &text));
    let path = path_entry
        .and_then(|entry| l.string(entry.value, "`path`"))
        .and_then(|text| {
            Glob::path(&text.value)
                .map_err(|why| {
                    l.report(invalid(
                        Code::File(FileCode::InvalidGlob),
                        "glob",
                        &text,
                        why,
                    ))
                })
                .ok()
        });
    Some((tool?, path))
}

/// The name of a variable. `PATH` has its own code.
pub(super) fn name(l: &mut Lower, key: &Spanned<String>, place: &str) -> Option<VarName> {
    if key.value == "PATH" {
        l.report(
            Diagnostic::new(
                Code::Declaration(DeclarationCode::PathInEnv),
                format!("`PATH` cannot be set in {place}"),
            )
            .at(key.span)
            .note("grip composes `PATH` from the commands of the environment")
            .help("remove the line; add a directory to `PATH` in your shell profile"),
        );
        return None;
    }
    match VarName::new(&key.value) {
        Ok(name) => Some(name),
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "variable name",
                key,
                why,
            ));
            None
        }
    }
}

/// A literal value; a leading `~/` is kept apart, to be expanded later.
pub(super) fn value(l: &mut Lower, text: Spanned<String>) -> Option<EnvValue> {
    if text.value.contains('\0') {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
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
