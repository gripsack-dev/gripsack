//! Spec: docs/spec/manifest.md
//!
//! The one reader of values (#942): `[env]`, `[environments.NAME.env]` and a
//! hook's `env`, and the forms `[files]`, `inputs` and launchers share with
//! them.

use super::{Lower, files, invalid};
use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Spanned};
use crate::model::{EnvAtom, EnvExpr, Map, ToolEntry, ValueAtom};
use crate::names::{Destination, Glob, RelPath, VarName};
use crate::syntax::{Entry, Node, Table, Value};

/// Whose variables are read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    /// An environment's.
    Environment,
    /// A hook's, which may name a deployed destination.
    Hook,
}

impl Of {
    /// The tables that are one value, for a help line.
    fn forms(self) -> &'static str {
        match self {
            Of::Environment => {
                "write a string, `{ tool = \"NAME\", path = \"…\" }`, `{ home = \"REL\" }` or `{ caller = true }`"
            }
            Of::Hook => {
                "write a string, `{ tool = \"NAME\", path = \"…\" }`, `{ home = \"REL\" }`, `{ dest = \"~/…\" }` or `{ caller = true }`"
            }
        }
    }

    fn keys(self) -> &'static [&'static str] {
        match self {
            Of::Environment => &["tool", "home", "caller"],
            Of::Hook => &["tool", "home", "dest", "caller"],
        }
    }
}

/// A table of variables.
pub(super) fn variables(
    l: &mut Lower,
    table: Table,
    place: &str,
    of: Of,
) -> Map<VarName, Spanned<EnvExpr>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = name(l, &entry.key);
        let mark = l.mark();
        let value = expression(l, entry.value, &entry.key.value, of);
        if let (Some(name), Some(value), true) = (name, value, l.clean_since(mark)) {
            if name.as_str() == "PATH" && !value.keeps_the_callers() {
                l.report(path_replaced(&entry.key, place));
                continue;
            }
            map.insert(name, Spanned::new(value, span));
        }
    }
    map
}

/// `E0123`: a command without the caller's `PATH` finds no program of the
/// system.
fn path_replaced(key: &Spanned<String>, place: &str) -> Diagnostic {
    Diagnostic::new(
        Code::Declaration(DeclarationCode::PathInEnv),
        format!("`PATH` cannot be replaced in {place}"),
    )
    .at(key.span)
    .note(
        "grip puts the commands of the environment first, and keeps the `PATH` it was started with",
    )
    .help("write `PATH = { prepend = [\"~/bin\"] }` or `PATH = { append = [\"~/bin\"] }`")
}

pub(super) fn name(l: &mut Lower, key: &Spanned<String>) -> Option<VarName> {
    VarName::new(&key.value)
        .map_err(|why| {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "variable name",
                key,
                why,
            ));
        })
        .ok()
}

/// What a layer or a hook says of the variable `var`.
fn expression(l: &mut Lower, node: Node, var: &str, of: Of) -> Option<EnvExpr> {
    match node.value {
        Value::Table(mut table) => {
            let what = format!("the variable `{var}`");
            if let Some(set) = table.take("set") {
                l.unknown(table, &what, "`set` alone");
                return replacement(l, set.value, var, of);
            }
            if table.contains("prepend") || table.contains("append") {
                let mut side = |key: &str| {
                    table.take(key).map_or(Some(Vec::new()), |entry| {
                        members(l, entry.value, &format!("`{key}` of `{var}`"), of, false)
                    })
                };
                let (prepend, append) = (side("prepend"), side("append"));
                l.unknown(table, &what, "`prepend` and `append`");
                return Some(EnvExpr::Extend {
                    prepend: prepend?,
                    append: append?,
                });
            }
            if let Some(unset) = table.take("unset") {
                l.unknown(table, &what, "`unset` alone");
                return only_true(l, unset, "delete the line to leave the variable as it is")
                    .then_some(EnvExpr::Unset);
            }
            table_atom(l, table, &what, of).map(EnvExpr::Value)
        }
        Value::String(_)
        | Value::Array(_)
        | Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_) => replacement(l, node, var, of),
    }
}

/// One value, or a colon-joined list of them.
fn replacement(l: &mut Lower, node: Node, var: &str, of: Of) -> Option<EnvExpr> {
    if matches!(node.value, Value::Array(_)) {
        return members(l, node, &format!("the variable `{var}`"), of, true).map(EnvExpr::List);
    }
    atom(l, node, &format!("the variable `{var}`"), of).map(EnvExpr::Value)
}

/// A list of values, never empty. Only one that replaces the variable may
/// name the caller's value, once.
fn members(l: &mut Lower, node: Node, what: &str, of: Of, replaces: bool) -> Option<Vec<EnvAtom>> {
    let span = node.span;
    let Value::Array(items) = node.value else {
        l.wrong_type(&node, what, "a list, as in `[\"~/bin\"]`");
        return None;
    };
    if items.is_empty() {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("{what} cannot be an empty list"),
            )
            .at(span)
            .help("write at least one string or `{ tool = \"NAME\" }` entry"),
        );
        return None;
    }
    let mark = l.mark();
    let mut callers = 0_usize;
    let mut atoms = Vec::new();
    for item in items {
        let at = item.span;
        let Some(atom) = atom(l, item, &format!("an element of {what}"), of) else {
            continue;
        };
        if atom == EnvAtom::Caller {
            callers = callers.saturating_add(1);
            if callers > 1 || !replaces {
                l.report(
                    Diagnostic::new(
                        Code::File(FileCode::WrongType),
                        format!("{what} has the caller's value already"),
                    )
                    .at(at)
                    .help("remove this `{ caller = true }`"),
                );
            }
        }
        atoms.push(atom);
    }
    l.clean_since(mark).then_some(atoms)
}

fn atom(l: &mut Lower, node: Node, what: &str, of: Of) -> Option<EnvAtom> {
    let span = node.span;
    match node.value {
        Value::String(text) => string(l, Spanned::new(text, span)).map(EnvAtom::Value),
        Value::Table(table) => table_atom(l, table, what, of),
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_)
        | Value::Array(_) => {
            l.wrong_type(
                &node,
                what,
                "a string or a table such as `{ tool = \"NAME\" }`",
            );
            None
        }
    }
}

/// A string; a leading `~/` is kept apart, to be expanded later.
fn string(l: &mut Lower, text: Spanned<String>) -> Option<ValueAtom<ToolEntry, String>> {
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
        Some(rest) => ValueAtom::Home(rest.to_owned()),
        None => ValueAtom::Literal(text.value),
    })
}

/// A table that is one value.
fn table_atom(l: &mut Lower, mut table: Table, what: &str, of: Of) -> Option<EnvAtom> {
    let (form, entry) = one_of(l, &mut table, what, of.keys(), of.forms())?;
    if form == "tool" {
        let path = tree_path(l, &mut table);
        l.unknown(table, what, "`tool` and `path`");
        let text = l.string(entry.value, "`tool`")?;
        let tool = files::tool(l, &text)?;
        return Some(EnvAtom::Value(ValueAtom::Tool(ToolEntry { tool, path })));
    }
    l.unknown(table, what, &format!("`{form}`"));
    if form == "caller" {
        return only_true(l, entry, "write a value instead").then_some(EnvAtom::Caller);
    }
    let text = l.string(entry.value, &format!("`{form}`"))?;
    if form == "home" {
        let rest = relative(l, &text, "`home` path")?;
        return Some(EnvAtom::Value(ValueAtom::Home(rest.as_str().to_owned())));
    }
    let destination = Destination::new(&text.value)
        .map_err(|why| {
            l.report(
                invalid(Code::File(FileCode::InvalidPath), "destination", &text, why)
                    .help("write a deployed destination as `\"~/PATH\"` or `\"/PATH\"`"),
            );
        })
        .ok()?;
    Some(EnvAtom::Destination(Spanned::new(destination, text.span)))
}

/// The one of `forms` that `table` has: the key that says what the table is.
pub(super) fn one_of(
    l: &mut Lower,
    table: &mut Table,
    what: &str,
    forms: &[&'static str],
    help: &str,
) -> Option<(&'static str, Entry)> {
    let mut found: Vec<(&'static str, Entry)> = forms
        .iter()
        .filter_map(|form| Some((*form, table.take(form)?)))
        .collect();
    found.sort_by_key(|(_, entry)| entry.key.span);
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(one), None) => Some(one),
        (None, _) => {
            let names: Vec<String> = forms.iter().map(|form| format!("`{form}`")).collect();
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("{what} has none of {}", names.join(", ")),
                )
                .at(table.span)
                .help(help),
            );
            None
        }
        (Some((first, _)), Some((second, extra))) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("{what} has both `{first}` and `{second}`"),
                )
                .at(extra.key.span)
                .help("keep one of the two"),
            );
            None
        }
    }
}

/// Whether a flag that can only be `true` is.
fn only_true(l: &mut Lower, flag: Entry, otherwise: &str) -> bool {
    let is_true = matches!(flag.value.value, Value::Boolean(true));
    if !is_true {
        let key = &flag.key.value;
        l.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("`{key}` can only be `true`"),
            )
            .at(flag.value.span)
            .help(format!("write `{{ {key} = true }}`, or {otherwise}")),
        );
    }
    is_true
}

/// `path = "GLOB"` beside `tool`: the part of the tool's tree.
pub(super) fn tree_path(l: &mut Lower, table: &mut Table) -> Option<Glob> {
    let entry = table.take("path")?;
    let text = l.string(entry.value, "`path`")?;
    Glob::path(&text.value)
        .map_err(|why| {
            l.report(invalid(
                Code::File(FileCode::InvalidGlob),
                "glob",
                &text,
                why,
            ));
        })
        .ok()
}

/// A path with no leading `/` and no `.` or `..`.
pub(super) fn relative(l: &mut Lower, text: &Spanned<String>, what: &str) -> Option<RelPath> {
    RelPath::new(&text.value)
        .map_err(|why| {
            l.report(
                invalid(Code::File(FileCode::InvalidPath), what, text, why)
                    .help("write a relative path with no leading `/`, `.` or `..`"),
            );
        })
        .ok()
}
