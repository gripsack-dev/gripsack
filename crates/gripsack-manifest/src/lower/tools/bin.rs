//! Spec: docs/spec/manifest.md
//!
//! `bin`: the commands a tool exposes.

use super::launcher::launcher;
use crate::diag::{Code, Diagnostic, FileCode, LockCode, Span, Spanned};
use crate::lower::{Lower, invalid};
use crate::model::Bin;
use crate::names::{CommandName, RelPath};
use crate::syntax::{Entry, Node, Table, Value};
use std::collections::BTreeMap;

/// `bin`: names, `{ name = "path" }` aliases, and `{ name = { run = […] } }`
/// command launchers (`#611`). `[]` exposes none.
pub(super) fn bin(l: &mut Lower, node: Node, owner: &str) -> Option<Vec<Bin>> {
    let Value::Array(items) = node.value else {
        l.wrong_type(
            &node,
            "`bin`",
            "an array of names and `{ name = \"path\" }` tables",
        );
        return None;
    };
    let mut commands = Commands {
        owner,
        seen: BTreeMap::new(),
        found: Vec::new(),
    };
    for item in items {
        match item.value {
            Value::String(text) => commands.plain(l, Spanned::new(text, item.span)),
            Value::Table(table) => commands.table(l, table, item.span),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                l.wrong_type(
                    &item,
                    "an entry of `bin`",
                    "a name or a `{ name = \"path\" }` table",
                );
            }
        }
    }
    Some(commands.found)
}

/// The commands of one `bin` array as they are read.
struct Commands<'a> {
    owner: &'a str,
    /// Where each command was first declared.
    seen: BTreeMap<CommandName, Span>,
    found: Vec<Bin>,
}

impl Commands<'_> {
    /// Whether `name` is new in this `bin`; `E0215` when it is not.
    fn admit(&mut self, l: &mut Lower, name: &CommandName, span: Span) -> bool {
        if let Some(first) = self.seen.get(name).copied() {
            let owner = self.owner;
            l.report(
                Diagnostic::new(
                    Code::Lock(LockCode::CommandClash),
                    format!("`{owner}` exposes the command `{name}` more than once in `bin`"),
                )
                .at(span)
                .label(first, "first declared here")
                .help("give each exported command and launcher a distinct name"),
            );
            return false;
        }
        self.seen.insert(name.clone(), span);
        true
    }

    /// `"NAME"`.
    fn plain(&mut self, l: &mut Lower, text: Spanned<String>) {
        if let Some(name) = command(l, &text)
            && self.admit(l, &name, text.span)
        {
            self.found.push(Bin::Name(name));
        }
    }

    /// `{ NAME = "PATH" }` or `{ NAME = { run = […] } }`.
    fn table(&mut self, l: &mut Lower, table: Table, span: Span) {
        let entries = table.into_entries();
        if entries.is_empty() {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    "an alias in `bin` must name a command",
                )
                .at(span)
                .help("write `{ NAME = \"PATH\" }`, as in `{ cc = \"bin/gcc\" }`"),
            );
        }
        for entry in entries {
            self.entry(l, entry);
        }
    }

    fn entry(&mut self, l: &mut Lower, entry: Entry) {
        let key_span = entry.key.span;
        let name = command(l, &entry.key);
        match entry.value.value {
            Value::String(path_text) => {
                let path_spanned = Spanned::new(path_text, entry.value.span);
                let path = RelPath::new(&path_spanned.value)
                    .map_err(|why| {
                        l.report(invalid(Code::File(FileCode::InvalidPath), "path", &path_spanned, why).help(
                            "write the path of the executable inside the tool, as in \"bin/gcc\"",
                        ))
                    })
                    .ok();
                if let (Some(name), Some(path)) = (name, path)
                    && self.admit(l, &name, key_span)
                {
                    self.found.push(Bin::Alias { name, path });
                }
            }
            Value::Table(spec_table) => {
                if let Some(run) = launcher(l, spec_table, self.owner, &entry.key.value)
                    && let Some(name) = name
                    && self.admit(l, &name, key_span)
                {
                    self.found.push(Bin::Launcher { name, run });
                }
            }
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                l.wrong_type(
                    &entry.value,
                    &format!("the command `{}` in `bin`", entry.key.value),
                    "a path string or a `{ run = [...] }` launcher table",
                );
            }
        }
    }
}

fn command(l: &mut Lower, text: &Spanned<String>) -> Option<CommandName> {
    match CommandName::new(&text.value) {
        Ok(name) => Some(name),
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "command name",
                text,
                why,
            ));
            None
        }
    }
}
