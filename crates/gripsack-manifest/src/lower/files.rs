//! Spec: docs/spec/manifest.md
//!
//! `[files]` and `[environments.NAME.files]`: the destinations that are not
//! plain links from `home/`.

use super::{Lower, home, invalid, value};
use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Span, Spanned};
use crate::model::{FileRule, Map, Origin, ToolMode};
use crate::names::{Destination, ExternalTarget, Glob, RelPath, ToolName};
use crate::syntax::{Table, Value};
use std::collections::BTreeMap;

const FORMS: &str = "write \"link\", \"copy\", \"seed\" or \"block\", or a table: `{ link = \"PATH\" }`, `{ copy = \"PATH\" }`, `{ seed = \"PATH\" }`, `{ block = \"PATH\" }`, `{ patch = { KEY = VALUE } }`, `{ tool = \"NAME\" }`, `{ symlink = \"/PATH\" }` or `{ absent = true }`";

pub(super) fn lower_top(
    l: &mut Lower,
    mut table: Table,
    place: &str,
) -> (Map<Destination, Spanned<FileRule>>, Vec<Spanned<Glob>>) {
    let exclude = table
        .take("exclude")
        .map(|entry| home::globs(l, entry.value, "`exclude`"))
        .unwrap_or_default();
    let files = lower_entries(l, table, place);
    (files, exclude)
}

pub(super) fn lower(
    l: &mut Lower,
    mut table: Table,
    place: &str,
) -> Map<Destination, Spanned<FileRule>> {
    if let Some(entry) = table.take("exclude") {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::UnknownKey),
                format!("unknown key `exclude` in {place}"),
            )
            .at(entry.key.span)
            .help("write `exclude` in `[files]`, or on an individual file entry"),
        );
    }
    lower_entries(l, table, place)
}

fn lower_entries(l: &mut Lower, table: Table, place: &str) -> Map<Destination, Spanned<FileRule>> {
    let mut map = Map::new();
    let mut spellings: BTreeMap<String, (String, Span)> = BTreeMap::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let destination = destination(l, &entry.key, &mut spellings, place);
        let mark = l.mark();
        let rule = match entry.value.value {
            Value::String(mode) => match mode.as_str() {
                "link" => Some(FileRule::Link(Origin::Mirror)),
                "copy" => Some(FileRule::Copy {
                    from: Origin::Mirror,
                    private: false,
                }),
                "seed" => Some(FileRule::Seed {
                    from: Origin::Mirror,
                    private: false,
                }),
                "block" => Some(FileRule::Block(Origin::Mirror)),
                _ => {
                    l.report(
                        Diagnostic::new(
                            Code::File(FileCode::WrongType),
                            format!("`{mode}` is not a file mode"),
                        )
                        .at(span)
                        .help(FORMS),
                    );
                    None
                }
            },
            Value::Table(table) => rule(l, table, &entry.key.value),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_) => {
                l.wrong_type(
                    &entry.value,
                    &format!("the entry of `{}`", entry.key.value),
                    "a string or a table",
                );
                None
            }
        };
        if let (Some(destination), Some(rule), true) = (destination, rule, l.clean_since(mark)) {
            l.destinations.insert(span, entry.key.span);
            map.insert(destination, Spanned::new(rule, span));
        }
    }
    map
}

/// A destination, given once in its table whatever the case (`E0129`).
fn destination(
    l: &mut Lower,
    key: &Spanned<String>,
    spellings: &mut BTreeMap<String, (String, Span)>,
    place: &str,
) -> Option<Destination> {
    let destination = match Destination::new(&key.value) {
        Ok(destination) => destination,
        Err(why) => {
            l.report(
                invalid(Code::File(FileCode::InvalidPath), "destination", key, why)
                    .help("write the destination as `\"~/PATH\"` or as an absolute path"),
            );
            return None;
        }
    };
    if let Some((spelling, first)) = spellings.get(&destination.folded()) {
        l.report(
            Diagnostic::new(
                Code::Declaration(DeclarationCode::DestinationClash),
                format!(
                    "`{}` and `{spelling}` in {place} differ only in case and are one destination",
                    key.value
                ),
            )
            .at(key.span)
            .label(*first, "the other spelling")
            .note(
                "the file is written on one filesystem and applied on another, which may fold case",
            )
            .help("keep one of the two lines"),
        );
        return None;
    }
    spellings.insert(destination.folded(), (key.value.clone(), key.span));
    Some(destination)
}

/// `{ link | copy | seed | block = "path", exclude = […] }`, `{ patch = … }`, `{ tool = "NAME", path = "glob" }`,
/// `{ symlink = "/PATH" }` or `{ absent = true }`.
fn rule(l: &mut Lower, mut table: Table, destination: &str) -> Option<FileRule> {
    let mut modes: Vec<_> = [
        "link", "copy", "seed", "block", "patch", "tool", "symlink", "absent",
    ]
    .iter()
    .filter_map(|mode| Some((*mode, table.take(mode)?)))
    .collect();
    modes.sort_by_key(|(_, entry)| entry.key.span);
    let mut modes = modes.into_iter();
    let (mode, entry) = match (modes.next(), modes.next()) {
        (Some(one), None) => one,
        (None, _) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("the entry of `{destination}` has none of `link`, `copy`, `seed`, `block`, `patch`, `tool`, `symlink` and `absent`"),
                )
                .at(table.span)
                .help(FORMS),
            );
            return None;
        }
        (Some((first, _)), Some((second, extra))) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("the entry of `{destination}` has both `{first}` and `{second}`"),
                )
                .at(extra.key.span)
                .help("a destination has one source: keep one of the two"),
            );
            return None;
        }
    };
    if mode == "absent" {
        return absent_rule(l, table, destination, &entry.value);
    }
    if mode == "patch" {
        return super::patch::rule(l, table, destination, entry);
    }
    let text = l.string(entry.value, &format!("`{mode}`"));
    match mode {
        "symlink" => symlink_rule(l, table, destination, text),
        "tool" => tool_rule(l, table, destination, text),
        _ => origin_rule(l, table, destination, mode, text),
    }
}

/// `{ absent = true }`.
fn absent_rule(
    l: &mut Lower,
    table: Table,
    destination: &str,
    value: &crate::syntax::Node,
) -> Option<FileRule> {
    l.unknown(table, &format!("the entry of `{destination}`"), "`absent`");
    if matches!(value.value, Value::Boolean(true)) {
        return Some(FileRule::Absent);
    }
    l.report(
        Diagnostic::new(
            Code::File(FileCode::WrongType),
            format!("`absent` of `{destination}` is not `true`"),
        )
        .at(value.span)
        .help("write `{ absent = true }`, or remove the entry"),
    );
    None
}

/// `{ symlink = "/PATH" }`.
fn symlink_rule(
    l: &mut Lower,
    table: Table,
    destination: &str,
    text: Option<Spanned<String>>,
) -> Option<FileRule> {
    l.unknown(table, &format!("the entry of `{destination}`"), "`symlink`");
    let text = text?;
    ExternalTarget::new(&text.value)
        .map_err(|why| {
            l.report(
                invalid(Code::File(FileCode::InvalidPath), "link target", &text, why).help(
                    "write the path the link names, such as `\"/opt/vendor/bin/clangd\"` or `\"~/src/tool/run\"`",
                ),
            )
        })
        .ok()
        .map(FileRule::Symlink)
}

/// `{ tool = "NAME", path = "glob", as = …, exclude = […] }`.
fn tool_rule(
    l: &mut Lower,
    mut table: Table,
    destination: &str,
    text: Option<Spanned<String>>,
) -> Option<FileRule> {
    let path = value::tree_path(l, &mut table);
    let tool_mode = match table.take("as") {
        Some(entry) => match l.string(entry.value, "`as`") {
            Some(text) => match text.value.as_str() {
                "link" => ToolMode::Link,
                "copy" => ToolMode::Copy,
                other => {
                    l.report(
                        Diagnostic::new(
                            Code::File(FileCode::WrongType),
                            format!("`{other}` is not a valid `as` mode for a tool entry"),
                        )
                        .at(text.span)
                        .help("write `as = \"link\"` or `as = \"copy\"`"),
                    );
                    ToolMode::Link
                }
            },
            None => ToolMode::Link,
        },
        None => ToolMode::Link,
    };
    let exclude = match (tool_mode, table.take("exclude")) {
        (ToolMode::Copy, Some(entry)) => home::globs(l, entry.value, "`exclude`")
            .into_iter()
            .map(|glob| glob.value)
            .collect(),
        (ToolMode::Link, Some(entry)) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::UnknownKey),
                    format!("unknown key `exclude` in the entry of `{destination}`"),
                )
                .at(entry.key.span)
                .help("`exclude` is only valid on a tool entry with `as = \"copy\"`"),
            );
            Vec::new()
        }
        (_, None) => Vec::new(),
    };
    let takes = match tool_mode {
        ToolMode::Copy => "`tool`, `path`, `as` and `exclude`",
        ToolMode::Link => "`tool`, `path` and `as`",
    };
    l.unknown(table, &format!("the entry of `{destination}`"), takes);
    Some(FileRule::Tool {
        tool: tool(l, &text?)?,
        path,
        mode: tool_mode,
        exclude,
    })
}

/// `{ link | copy | seed | block = "path", exclude = […], whole = …, private = … }`.
fn origin_rule(
    l: &mut Lower,
    mut table: Table,
    destination: &str,
    mode: &str,
    text: Option<Spanned<String>>,
) -> Option<FileRule> {
    let exclude = match (mode, table.take("exclude")) {
        ("link" | "copy" | "seed", Some(entry)) => home::globs(l, entry.value, "`exclude`")
            .into_iter()
            .map(|glob| glob.value)
            .collect(),
        (_, Some(entry)) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::UnknownKey),
                    format!("unknown key `exclude` in the entry of `{destination}`"),
                )
                .at(entry.key.span)
                .help(
                    "a block comes from one file; `exclude` is for a tree that is linked or copied",
                ),
            );
            Vec::new()
        }
        (_, None) => Vec::new(),
    };
    let whole = match (mode, table.take("whole")) {
        ("link", Some(entry)) => l.boolean(entry.value, "`whole`").map(|flag| flag.value),
        (_, Some(entry)) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::UnknownKey),
                    format!("unknown key `whole` in the entry of `{destination}`"),
                )
                .at(entry.key.span)
                .help("`whole = true` is only valid on `{ link = \"DIR/\", whole = true }`"),
            );
            Some(false)
        }
        (_, None) => Some(false),
    };
    let private = match (mode, table.take("private")) {
        ("copy" | "seed", Some(entry)) => {
            l.boolean(entry.value, "`private`").map(|flag| flag.value)
        }
        (_, Some(entry)) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::UnknownKey),
                    format!("unknown key `private` in the entry of `{destination}`"),
                )
                .at(entry.key.span)
                .help("`private = true` is for a file of its own: `{ copy = \"PATH\", private = true }` or `{ seed = \"PATH\", private = true }`"),
            );
            Some(false)
        }
        (_, None) => Some(false),
    };
    let takes = match mode {
        "link" => "`link`, `exclude` and `whole`".to_owned(),
        "copy" | "seed" => format!("`{mode}`, `exclude` and `private`"),
        _ => format!("`{mode}`"),
    };
    l.unknown(table, &format!("the entry of `{destination}`"), &takes);
    let whole = whole?;
    let private = private?;
    let text = text?;
    let raw_path = if whole {
        text.value.strip_suffix('/').unwrap_or(&text.value)
    } else {
        text.value.as_str()
    };
    let path = RelPath::new(raw_path)
        .map_err(|why| {
            l.report(
                invalid(Code::File(FileCode::InvalidPath), "path", &text, why).help(if whole {
                    "write the workspace-relative directory path (at most one trailing `/`)"
                } else {
                    "write the path of a file or tree inside the workspace"
                }),
            )
        })
        .ok()?;
    match (mode, whole) {
        ("link", true) => Some(FileRule::WholeLink { path, exclude }),
        ("link", false) => Some(FileRule::Link(Origin::Workspace { path, exclude })),
        ("copy", _) => Some(FileRule::Copy {
            from: Origin::Workspace { path, exclude },
            private,
        }),
        ("seed", _) => Some(FileRule::Seed {
            from: Origin::Workspace { path, exclude },
            private,
        }),
        ("block", _) => Some(FileRule::Block(Origin::Workspace { path, exclude })),
        // `mode` is one of the four keys taken above.
        _ => None,
    }
}

/// A `tool = "NAME"` reference; that the tool exists is checked at the end.
pub(super) fn tool(l: &mut Lower, text: &Spanned<String>) -> Option<Spanned<ToolName>> {
    match ToolName::new(&text.value) {
        Ok(name) => {
            let reference = Spanned::new(name, text.span);
            l.references.push(reference.clone());
            Some(reference)
        }
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "tool name",
                text,
                why,
            ));
            None
        }
    }
}
