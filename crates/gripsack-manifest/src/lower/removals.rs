//! Spec: docs/spec/machines.md
//!
//! `KEY = { remove = true }` in a table of `[environments.NAME]`: the layer
//! takes `KEY` from the layers before it (#941).

use super::Lower;
use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Spanned};
use crate::syntax::{Entry, Table, Value};

/// The key that makes a table a removal.
const REMOVE: &str = "remove";

/// Takes the removals out of `table`: the key and the value's place of each.
pub(super) fn take(l: &mut Lower, table: &mut Table) -> Vec<Spanned<String>> {
    let mut removed = Vec::new();
    for entry in table.take_where(is_removal) {
        let Value::Table(mut value) = entry.value.value else {
            continue;
        };
        let what = format!("the removal of `{}`", entry.key.value);
        let mark = l.mark();
        if let Some(flag) = value.take(REMOVE).map(|flag| flag.value)
            && !matches!(flag.value, Value::Boolean(true))
        {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    "`remove` can only be `true`",
                )
                .at(flag.span)
                .help(format!(
                    "write `{{ remove = true }}`, or delete the line to keep `{}`",
                    entry.key.value
                )),
            );
        }
        l.unknown(value, &what, "`remove` alone");
        if l.clean_since(mark) {
            removed.push(entry.key);
        }
    }
    removed
}

/// `E0135` for each removal in a top-level table: no layer comes before it.
pub(super) fn refuse(l: &mut Lower, mut table: Table, place: &str) -> Table {
    for key in take(l, &mut table) {
        l.report(
            Diagnostic::new(
                Code::Declaration(DeclarationCode::NothingRemoved),
                format!("{place} removes `{}`, and no layer comes before it", key.value),
            )
            .at(key.span)
            .note("the top-level tables are the first layer of every environment")
            .help("delete the line, or move it into the table of the environment that must not have it"),
        );
    }
    table
}

fn is_removal(entry: &Entry) -> bool {
    match &entry.value.value {
        Value::Table(table) => table.contains(REMOVE),
        Value::String(_)
        | Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_)
        | Value::Array(_) => false,
    }
}
