//! Spec: docs/spec/manifest.md
//!
//! Spanned tree to model: one hand-written function per table (D-0004). Each
//! takes the keys it knows out of the table; what is left is an unknown key.
//! Lowering keeps going after an error and never guesses a value to continue:
//! an entry with an error is left out, and a `Manifest` is returned only when
//! there was none.

mod check;
mod defaults;
mod environments;
mod files;
mod home;
mod hooks;
mod mirrors;
mod patch;
mod removals;
mod tools;
mod value;

pub(crate) use check::nothing_removed;
pub(crate) use tools::git_ref;

use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Span, Spanned};
use crate::model::{Manifest, Map};
use crate::names::{Invalid, ProjectName, ToolName};
use crate::syntax::{Node, Table, Value};
use std::collections::BTreeMap;

/// What lowering collects besides the model.
pub(crate) struct Lower {
    out: Vec<Diagnostic>,
    /// Every tool name of the file with the place it was first declared.
    declared: BTreeMap<String, Span>,
    /// Every `tool = "NAME"` of the file.
    references: Vec<Spanned<ToolName>>,
    /// Every `tool = "NAME"` referenced by a launcher inside a tool (`#611`),
    /// by the span of the declaring tool, for per-environment scope checks.
    launcher_refs: BTreeMap<Span, Vec<Spanned<ToolName>>>,
    /// Those of the tool being read.
    launching: Vec<Spanned<ToolName>>,
    /// Where the destination of each `[files]` entry is written, by the span
    /// of the entry's value.
    destinations: BTreeMap<Span, Span>,
}

impl Lower {
    fn report(&mut self, diagnostic: Diagnostic) {
        self.out.push(diagnostic);
    }

    /// How many diagnostics there are: an entry is kept when lowering it
    /// added none.
    fn mark(&self) -> usize {
        self.out.len()
    }

    fn clean_since(&self, mark: usize) -> bool {
        self.out.len() == mark
    }

    /// `E0103`: `what` must be `expected`.
    fn wrong_type(&mut self, node: &Node, what: &str, expected: &str) {
        self.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("{what} must be {expected}, found {}", node.value.kind()),
            )
            .at(node.span),
        );
    }

    fn string(&mut self, node: Node, what: &str) -> Option<Spanned<String>> {
        match node.value {
            Value::String(text) => Some(Spanned::new(text, node.span)),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_)
            | Value::Table(_) => {
                self.wrong_type(&node, what, "a string");
                None
            }
        }
    }

    fn table(&mut self, node: Node, what: &str) -> Option<Table> {
        match node.value {
            Value::Table(table) => Some(table),
            Value::String(_)
            | Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_) => {
                self.wrong_type(&node, what, "a table");
                None
            }
        }
    }

    fn boolean(&mut self, node: Node, what: &str) -> Option<Spanned<bool>> {
        match node.value {
            Value::Boolean(value) => Some(Spanned::new(value, node.span)),
            Value::String(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_)
            | Value::Table(_) => {
                self.wrong_type(&node, what, "a boolean (`true` or `false`)");
                None
            }
        }
    }

    /// An array of strings, or nothing when it is not one.
    fn strings(&mut self, node: Node, what: &str) -> Option<Vec<Spanned<String>>> {
        let Value::Array(items) = node.value else {
            self.wrong_type(&node, what, "an array of strings");
            return None;
        };
        let mark = self.mark();
        let strings: Vec<_> = items
            .into_iter()
            .filter_map(|item| self.string(item, &format!("an entry of {what}")))
            .collect();
        self.clean_since(mark).then_some(strings)
    }

    /// `E0102` for every key still in `table`.
    fn unknown(&mut self, table: Table, place: &str, takes: &str) {
        let candidates: Vec<&str> = takes
            .split('`')
            .skip(1)
            .step_by(2)
            .map(|token| {
                let inner = token
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(token);
                inner.split('.').next().unwrap_or(inner)
            })
            .filter(|token| !token.is_empty())
            .collect();
        for entry in table.into_entries() {
            let help = match crate::diag::did_you_mean(&entry.key.value, candidates.iter().copied())
            {
                Some(suggestion) => {
                    format!("did you mean `{suggestion}`?; {place} takes {takes}")
                }
                None => format!("{place} takes {takes}"),
            };
            self.report(
                Diagnostic::new(
                    Code::File(FileCode::UnknownKey),
                    format!("unknown key `{}` in {place}", entry.key.value),
                )
                .at(entry.key.span)
                .help(help),
            );
        }
    }
}

/// "`TEXT` is not a valid WHAT: WHY", at the text.
fn invalid(code: Code, what: &str, text: &Spanned<String>, why: Invalid) -> Diagnostic {
    Diagnostic::new(
        code,
        format!("`{}` is not a valid {what}: {}", text.value, why.0),
    )
    .at(text.span)
}

const TOP_LEVEL: &str = "`schema`, `name`, `tool_paths`, `[tools]`, `[env]`, `[defaults]`, `[environments.NAME]`, `[files]`, `[hooks]`, `[home]` and `[mirrors]`";

/// Lowers the document and runs the cross-checks.
pub(crate) fn manifest(mut root: Table) -> Result<Manifest, Vec<Diagnostic>> {
    let mut lower = Lower {
        out: Vec::new(),
        declared: BTreeMap::new(),
        references: Vec::new(),
        launcher_refs: BTreeMap::new(),
        launching: Vec::new(),
        destinations: BTreeMap::new(),
    };
    let l = &mut lower;

    if let Some(entry) = root.take("schema") {
        schema(l, entry.value);
    }
    let name = root
        .take("name")
        .and_then(|entry| project_name(l, entry.value));
    let tool_paths = root
        .take("tool_paths")
        .and_then(|entry| l.boolean(entry.value, "`tool_paths`"));
    let defaults = defaults::lower(l, root.take("defaults").map(|entry| entry.value));
    let tools = match root.take("tools").and_then(|e| l.table(e.value, "`tools`")) {
        Some(table) => {
            let table = removals::refuse(l, table, "`[tools]`");
            tools::lower(l, table)
        }
        None => Map::new(),
    };
    let env = match root.take("env").and_then(|e| l.table(e.value, "`env`")) {
        Some(table) => {
            let table = removals::refuse(l, table, "`[env]`");
            value::variables(l, table, "`[env]`", value::Of::Environment)
        }
        None => Map::new(),
    };
    let (files, files_exclude) = match root.take("files").and_then(|e| l.table(e.value, "`files`"))
    {
        Some(table) => {
            let table = removals::refuse(l, table, "`[files]`");
            files::lower_top(l, table, "`[files]`")
        }
        None => (Map::new(), Vec::new()),
    };
    let hooks = match root.take("hooks").and_then(|e| l.table(e.value, "`hooks`")) {
        Some(table) => {
            let table = removals::refuse(l, table, "`[hooks]`");
            hooks::lower(l, table, "`[hooks]`")
        }
        None => Map::new(),
    };
    let mirrors = match root
        .take("mirrors")
        .and_then(|e| l.table(e.value, "`mirrors`"))
    {
        Some(table) => {
            let table = removals::refuse(l, table, "`[mirrors]`");
            mirrors::lower(l, table, "`[mirrors]`")
        }
        None => Map::new(),
    };
    let home = home::lower(l, root.take("home").map(|entry| entry.value));
    let environments = environments::lower(l, root.take("environments").map(|entry| entry.value));
    l.unknown(root, "the file", TOP_LEVEL);

    let manifest = Manifest {
        name,
        tool_paths,
        defaults,
        tools,
        env,
        environments,
        files,
        files_exclude,
        mirrors,
        hooks,
        home,
        trees: BTreeMap::new(),
    };
    check::references(l);
    check::launcher_tools(l, &manifest);
    check::env_tools(l, &manifest);
    check::destinations(l, &manifest);
    check::activate_in_clashes(l, &manifest);
    check::hook_env_inputs(l, &manifest);
    check::removals(l, &manifest);

    if lower.out.is_empty() {
        Ok(manifest)
    } else {
        Err(lower.out)
    }
}

/// Top-level `name`: optional project prompt name for `GRIPSACK_SHELL` (`#690`).
fn project_name(l: &mut Lower, node: Node) -> Option<Spanned<ProjectName>> {
    let text = l.string(node, "`name`")?;
    match ProjectName::new(&text.value) {
        Ok(name) => Some(Spanned::new(name, text.span)),
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "project name",
                &text,
                why,
            ));
            None
        }
    }
}

/// `schema`, if present, is `1`.
fn schema(l: &mut Lower, node: Node) {
    match node.value {
        Value::Integer(Some(1)) => {}
        Value::Integer(_) => l.report(
            Diagnostic::new(
                Code::Declaration(DeclarationCode::UnsupportedSchema),
                "this file needs a newer grip: it states a `schema` other than 1",
            )
            .at(node.span)
            .help("update with `grip self-update`"),
        ),
        Value::String(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_)
        | Value::Array(_)
        | Value::Table(_) => l.wrong_type(&node, "`schema`", "the integer 1"),
    }
}
