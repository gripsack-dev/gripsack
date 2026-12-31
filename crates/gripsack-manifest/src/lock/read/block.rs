//! Spec: docs/spec/lock.md
//!
//! One `[[pin]]` block being read, and the values taken from it.

use super::{Format, Reader};
use crate::diag::{Code, Diagnostic, LockCode, Span, Spanned};
use crate::names::Invalid;
use crate::syntax::{Node, Table, Value};

/// One block being read: its name for the messages, and where it is.
pub(super) struct Block<'a> {
    pub(super) reader: &'a mut Reader,
    pub(super) format: Format,
    pub(super) name: String,
    pub(super) span: Span,
}

impl Block<'_> {
    pub(super) fn help(&self) -> String {
        format!(
            "remove the `[[{}]]` block of `{}`, then run `grip lock`",
            self.format.array(),
            self.name
        )
    }

    pub(super) fn refuse(&mut self, message: String, span: Span) {
        let help = self.help();
        self.reader.report(
            Diagnostic::new(Code::Lock(LockCode::IncompleteLockEntry), message)
                .at(span)
                .help(help),
        );
    }

    /// `E0202`: the block has no `key`.
    pub(super) fn missing(&mut self, key: &str) {
        self.refuse(
            format!("the lock entry of `{}` has no `{key}`", self.name),
            self.span,
        );
    }

    pub(super) fn wrong_type(&mut self, node: &Node, key: &str, expected: &str) {
        self.refuse(
            format!(
                "`{key}` in the lock entry of `{}` must be {expected}, found {}",
                self.name,
                node.value.kind()
            ),
            node.span,
        );
    }

    pub(super) fn invalid(&mut self, what: &str, text: &Spanned<String>, why: Invalid) {
        self.refuse(
            format!("`{}` is not a valid {what}: {}", text.value, why.0),
            text.span,
        );
    }

    pub(super) fn string(&mut self, table: &mut Table, key: &str) -> Option<Spanned<String>> {
        let node = table.take(key)?.value;
        self.text(node, key)
    }

    pub(super) fn text(&mut self, node: Node, key: &str) -> Option<Spanned<String>> {
        match node.value {
            Value::String(text) => Some(Spanned::new(text, node.span)),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_)
            | Value::Table(_) => {
                self.wrong_type(&node, key, "a string");
                None
            }
        }
    }

    /// A string that must be there.
    pub(super) fn required(&mut self, table: &mut Table, key: &str) -> Option<Spanned<String>> {
        let mark = self.reader.out.len();
        let found = self.string(table, key);
        if found.is_none() && self.reader.out.len() == mark {
            self.missing(key);
        }
        found
    }

    /// A string checked by the constructor of its type.
    pub(super) fn checked<T>(
        &mut self,
        text: Option<Spanned<String>>,
        what: &str,
        new: impl FnOnce(&str) -> Result<T, Invalid>,
    ) -> Option<T> {
        let text = text?;
        match new(&text.value) {
            Ok(value) => Some(value),
            Err(why) => {
                self.invalid(what, &text, why);
                None
            }
        }
    }

    pub(super) fn number(&mut self, table: &mut Table, key: &str) -> Option<Spanned<u64>> {
        let node = table.take(key)?.value;
        match node.value {
            Value::Integer(Some(number)) if number >= 0 => {
                Some(Spanned::new(number.unsigned_abs(), node.span))
            }
            Value::Integer(_) => {
                self.refuse(
                    format!(
                        "`{key}` in the lock entry of `{}` must be a whole number from 0 up",
                        self.name
                    ),
                    node.span,
                );
                None
            }
            Value::String(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_)
            | Value::Table(_) => {
                self.wrong_type(&node, key, "a whole number");
                None
            }
        }
    }

    pub(super) fn strings(&mut self, table: &mut Table, key: &str) -> Option<Vec<Spanned<String>>> {
        let node = table.take(key)?.value;
        let Value::Array(items) = node.value else {
            self.wrong_type(&node, key, "an array of strings");
            return None;
        };
        let mut strings = Vec::new();
        for item in items {
            match item.value {
                Value::String(text) => strings.push(Spanned::new(text, item.span)),
                Value::Integer(_)
                | Value::Boolean(_)
                | Value::Float(_)
                | Value::Datetime(_)
                | Value::Array(_)
                | Value::Table(_) => {
                    self.wrong_type(&item, key, "an array of strings");
                    return None;
                }
            }
        }
        Some(strings)
    }

    pub(super) fn table(&mut self, table: &mut Table, key: &str) -> Option<Table> {
        let node = table.take(key)?.value;
        match node.value {
            Value::Table(inner) => Some(inner),
            Value::String(_)
            | Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_) => {
                self.wrong_type(&node, key, "a table");
                None
            }
        }
    }
}
