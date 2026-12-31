//! Spec: docs/spec/manifest.md
//!
//! TOML to a spanned tree. The `toml` crate parses (without `serde`) and
//! refuses duplicate keys; this module turns its document into a small tree
//! of our own, in the order the file was written, from which `lower` takes
//! the keys it knows.

use crate::diag::{Code, Diagnostic, FileCode, FileId, Span, Spanned};
use toml::de::{DeTable, DeValue};

/// A table: its entries in the order written.
#[derive(Debug)]
pub struct Table {
    /// The byte range of the table, from its header or opening brace.
    pub span: Span,
    entries: Vec<Entry>,
}

/// One `key = value` pair of a table.
#[derive(Debug)]
pub struct Entry {
    /// The key, with the byte range it is written at.
    pub key: Spanned<String>,
    /// The value, with its own byte range.
    pub value: Node,
}

/// A value of the file together with where it is written.
#[derive(Debug)]
pub struct Node {
    /// The byte range of the value in the file.
    pub span: Span,
    /// The value itself.
    pub value: Value,
}

/// The kinds of value a `gripsack.toml` can hold.
#[derive(Debug)]
pub enum Value {
    /// A string, with escapes already resolved.
    String(String),
    /// `None` when the number does not fit 64 bits.
    Integer(Option<i64>),
    /// `true` or `false`.
    Boolean(bool),
    /// A float, as written.
    Float(String),
    /// A TOML date or time, as written.
    Datetime(String),
    /// An array of values, in the order written.
    Array(Vec<Node>),
    /// A table, inline or written as a header.
    Table(Table),
}

impl Value {
    /// The name of the type, as a message says it.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::String(_) => "a string",
            Value::Integer(_) => "an integer",
            Value::Boolean(_) => "a boolean",
            Value::Float(_) => "a float",
            Value::Datetime(_) => "a date or time",
            Value::Array(_) => "an array",
            Value::Table(_) => "a table",
        }
    }
}

impl Table {
    /// Takes the entry of `key` out of the table.
    pub fn take(&mut self, key: &str) -> Option<Entry> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.key.value == key)?;
        Some(self.entries.remove(index))
    }

    /// Whether the table still has an entry for `key`, without taking it.
    pub fn contains(&self, key: &str) -> bool {
        self.entries.iter().any(|entry| entry.key.value == key)
    }

    /// Takes every entry `wanted` accepts out of the table, in the order written.
    pub fn take_where(&mut self, wanted: impl Fn(&Entry) -> bool) -> Vec<Entry> {
        let (taken, left) = std::mem::take(&mut self.entries)
            .into_iter()
            .partition(wanted);
        self.entries = left;
        taken
    }

    /// The entries still in the table, in the order written.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// What no one took, in the order written.
    pub fn into_entries(self) -> Vec<Entry> {
        self.entries
    }
}

/// Parses `text`. Every syntax error and duplicate key is an `E0101`.
///
/// # Errors
///
/// The TOML syntax errors, and every duplicate key, as `E0101` diagnostics.
pub fn parse(file: FileId, text: &str) -> Result<Table, Vec<Diagnostic>> {
    let (document, errors) = DeTable::parse_recoverable(text);
    if errors.is_empty() {
        let span = Span::new(file, document.span());
        return Ok(table(file, span, document.get_ref()));
    }
    Err(errors
        .iter()
        .map(|error| {
            let diagnostic =
                Diagnostic::new(Code::File(FileCode::TomlSyntax), error.message().to_owned());
            match error.span() {
                Some(range) => diagnostic.at(Span::new(file, range)),
                None => diagnostic,
            }
        })
        .collect())
}

fn table(file: FileId, span: Span, source: &DeTable<'_>) -> Table {
    let mut entries: Vec<Entry> = source
        .iter()
        .map(|(key, value)| Entry {
            key: Spanned::new(key.get_ref().to_string(), Span::new(file, key.span())),
            value: node(file, Span::new(file, value.span()), value.get_ref()),
        })
        .collect();
    entries.sort_by_key(|entry| entry.key.span);
    Table { span, entries }
}

fn node(file: FileId, span: Span, source: &DeValue<'_>) -> Node {
    let value = match source {
        DeValue::String(text) => Value::String(text.to_string()),
        DeValue::Integer(number) => {
            Value::Integer(i64::from_str_radix(number.as_str(), number.radix()).ok())
        }
        DeValue::Boolean(flag) => Value::Boolean(*flag),
        DeValue::Float(number) => Value::Float(number.as_str().to_owned()),
        DeValue::Datetime(when) => Value::Datetime(when.to_string()),
        DeValue::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| node(file, Span::new(file, item.span()), item.get_ref()))
                .collect(),
        ),
        DeValue::Table(inner) => Value::Table(table(file, span, inner)),
    };
    Node { span, value }
}
