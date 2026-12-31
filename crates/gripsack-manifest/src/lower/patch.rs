//! Spec: docs/spec/patch.md
//!
//! `{ patch = "PATH" }` and `{ patch = { KEY = VALUE, … } }`.

use super::{Lower, invalid};
use crate::diag::{Code, Diagnostic, FileCode, Span, Spanned};
use crate::document::{self, Format, KeyPath, shown};
use crate::model::{FileRule, PatchKeys};
use crate::names::RelPath;
use crate::syntax::{Entry, Node, Table, Value};

fn wrong(what: String, at: Span) -> Diagnostic {
    Diagnostic::new(Code::File(FileCode::WrongType), what).at(at)
}

pub(super) fn rule(
    l: &mut Lower,
    mut table: Table,
    destination: &str,
    entry: Entry,
) -> Option<FileRule> {
    let format = format(l, table.take("format"), destination, entry.key.span);
    l.unknown(
        table,
        &format!("the entry of `{destination}`"),
        "`patch` and `format`",
    );
    let format = format?;
    let span = entry.value.span;
    let keys = match entry.value.value {
        Value::String(text) => {
            let path = Spanned::new(text, span);
            let checked = RelPath::new(&path.value).map_err(|why| {
                l.report(
                    invalid(Code::File(FileCode::InvalidPath), "path", &path, why)
                        .help("write the path of a file inside the workspace that holds the keys"),
                );
            });
            PatchKeys::File(checked.ok()?)
        }
        Value::Table(table) => {
            if table.entries().is_empty() {
                l.report(
                    wrong(format!("`patch` of `{destination}` names no key"), span)
                        .help("write the keys to own, such as `{ patch = { theme = \"dark\" } }`, or remove the entry"),
                );
                return None;
            }
            let mut keys = Vec::new();
            inline(l, format, &mut Vec::new(), table, &mut keys);
            PatchKeys::Inline(keys)
        }
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_)
        | Value::Array(_) => {
            l.wrong_type(&entry.value, "`patch`", "a path or a table of keys");
            return None;
        }
    };
    Some(FileRule::Patch { format, keys })
}

/// The format named, or the one of the destination's extension.
fn format(l: &mut Lower, named: Option<Entry>, destination: &str, at: Span) -> Option<Format> {
    const FORMATS: &str = "write `format = \"json\"`, `format = \"toml\"` or `format = \"ini\"`";
    let Some(entry) = named else {
        let name = destination.rsplit('/').next().unwrap_or(destination);
        let known = Format::of_name(name);
        if known.is_none() {
            l.report(
                wrong(
                    format!("the name `{name}` does not say what format the file has"),
                    at,
                )
                .help(FORMATS),
            );
        }
        return known;
    };
    let text = l.string(entry.value, "`format`")?;
    let known = Format::of_word(&text.value);
    if known.is_none() {
        l.report(
            wrong(
                format!("`{}` is not a format of `patch`", text.value),
                text.span,
            )
            .help(FORMATS),
        );
    }
    known
}

/// The keys of an inline patch: a table is taken apart, everything else is
/// one value. A quoted key is one name, whatever dots it has.
fn inline(
    l: &mut Lower,
    format: Format,
    above: &mut KeyPath,
    table: Table,
    out: &mut Vec<(KeyPath, String)>,
) {
    for Entry { key, value } in table.into_entries() {
        above.push(key.value);
        value_of(l, format, above, key.span, value, out);
        above.pop();
    }
}

fn value_of(
    l: &mut Lower,
    format: Format,
    path: &mut KeyPath,
    at: Span,
    value: Node,
    out: &mut Vec<(KeyPath, String)>,
) {
    let span = value.span;
    if let Value::Table(table) = value.value {
        if format == Format::Ini && path.len() == 2 {
            l.report(
                wrong(format!("INI has nothing below `{}`", shown(path)), span)
                    .help("write `SECTION = { KEY = VALUE }`"),
            );
        } else if table.entries().is_empty() {
            l.report(
                wrong(format!("`{}` holds no key", shown(path)), span)
                    .help("name the keys to own; a table alone is nothing to own"),
            );
        } else {
            inline(l, format, path, table, out);
        }
        return;
    }
    let value = match document::of_toml(format, &value) {
        Ok(tree) => tree.literal(format),
        Err(why) => {
            l.report(wrong(
                format!("`{}` cannot be written: {why}", shown(path)),
                span,
            ));
            return;
        }
    };
    if let Err(why) = document::owns(format, path) {
        l.report(wrong(
            format!("`{}` cannot be a key: {why}", shown(path)),
            at,
        ));
        return;
    }
    out.push((path.clone(), value));
}
