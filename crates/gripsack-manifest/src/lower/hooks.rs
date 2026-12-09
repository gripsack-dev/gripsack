//! Spec: docs/spec/manifest.md
//!
//! `[hooks]` and `[environments.NAME.hooks]`: `name = "script"`, or
//! `{ run = "script", env = { … }, watch = ["glob", …] }`.

use super::{Lower, env, files, home, invalid};
use crate::diag::{Code, Diagnostic, Spanned};
use crate::model::{Hook, HookValue, Map};
use crate::names::{Glob, HookName, RelPath};
use crate::syntax::{Node, Table, Value};

pub(super) fn lower(l: &mut Lower, table: Table, place: &str) -> Map<HookName, Spanned<Hook>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = HookName::new(&entry.key.value)
            .map_err(|why| l.report(invalid(Code::InvalidName, "hook name", &entry.key, why)))
            .ok();
        let mark = l.mark();
        let hook = match entry.value.value {
            Value::String(text) => script(l, &Spanned::new(text, span)).map(|run| Hook {
                run,
                env: Map::new(),
                watch: Vec::new(),
            }),
            Value::Table(table) => long(l, table, &entry.key.value, place),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                l.wrong_type(
                    &entry.value,
                    &format!("the hook `{}`", entry.key.value),
                    "a script path or a `{ run = \"script\" }` table",
                );
                None
            }
        };
        if let (Some(name), Some(hook), true) = (name, hook, l.clean_since(mark)) {
            map.insert(name, Spanned::new(hook, span));
        }
    }
    map
}

fn script(l: &mut Lower, text: &Spanned<String>) -> Option<RelPath> {
    RelPath::new(&text.value)
        .map_err(|why| {
            l.report(
                invalid(Code::InvalidPath, "script path", text, why).help(
                    "write the path of a script inside the workspace, as in \"hooks/NAME.sh\"",
                ),
            )
        })
        .ok()
}

fn long(l: &mut Lower, mut table: Table, hook: &str, place: &str) -> Option<Hook> {
    let span = table.span;
    let run = table.take("run");
    let variables = table.take("env");
    let watch = table
        .take("watch")
        .map(|entry| watched(l, entry.value))
        .unwrap_or_default();
    l.unknown(
        table,
        &format!("the hook `{hook}`"),
        "`run`, `env` and `watch`",
    );
    let mut map = Map::new();
    if let Some(variables) = variables.and_then(|entry| l.table(entry.value, "`env`")) {
        for entry in variables.into_entries() {
            let span = entry.value.span;
            let name = env::name(l, &entry.key, &format!("the hook `{hook}` of {place}"));
            let value = match entry.value.value {
                Value::String(text) => {
                    env::value(l, Spanned::new(text, span)).map(HookValue::Literal)
                }
                Value::Table(table) => tool_value(l, table, &entry.key.value),
                Value::Integer(_)
                | Value::Boolean(_)
                | Value::Float
                | Value::Datetime
                | Value::Array(_) => {
                    l.wrong_type(
                        &entry.value,
                        &format!("the variable `{}`", entry.key.value),
                        "a string or a `{ tool = \"NAME\", path = \"…\" }` table",
                    );
                    None
                }
            };
            if let (Some(name), Some(value)) = (name, value) {
                map.insert(name, Spanned::new(value, span));
            }
        }
    }
    let Some(run) = run else {
        l.report(
            Diagnostic::new(Code::WrongType, format!("the hook `{hook}` has no `run`"))
                .at(span)
                .help("name its script, as in `{ run = \"hooks/NAME.sh\" }`"),
        );
        return None;
    };
    let run = l.string(run.value, "`run`")?;
    Some(Hook {
        run: script(l, &run)?,
        env: map,
        watch,
    })
}

/// `watch`: globs over the workspace. The walk never enters a `.git`
/// directory, so a pattern whose literal part names one could never match.
fn watched(l: &mut Lower, node: Node) -> Vec<Spanned<Glob>> {
    let mut kept = Vec::new();
    for glob in home::globs(l, node, "`watch`") {
        let through_git = glob
            .value
            .as_str()
            .split('/')
            .take_while(|part| !part.contains(['*', '?']))
            .any(|part| part == ".git");
        if through_git {
            l.report(
                Diagnostic::new(
                    Code::InvalidGlob,
                    format!("the glob `{}` reaches into a `.git` directory", glob.value),
                )
                .at(glob.span)
                .help("watch the files of the workspace that the hook reads; `.git` is never searched"),
            );
        } else {
            kept.push(glob);
        }
    }
    kept
}

/// `{ tool = "NAME", path = "…" }` as a hook variable.
fn tool_value(l: &mut Lower, mut table: Table, variable: &str) -> Option<HookValue> {
    let span = table.span;
    let tool = table.take("tool");
    let path = table
        .take("path")
        .and_then(|entry| l.string(entry.value, "`path`"))
        .and_then(|text| {
            Glob::path(&text.value)
                .map_err(|why| l.report(invalid(Code::InvalidGlob, "glob", &text, why)))
                .ok()
        });
    l.unknown(
        table,
        &format!("the variable `{variable}`"),
        "`tool` and `path`",
    );
    let Some(tool) = tool else {
        l.report(
            Diagnostic::new(
                Code::WrongType,
                format!("the variable `{variable}` names no `tool`"),
            )
            .at(span)
            .help("write a string, or `{ tool = \"NAME\", path = \"…\" }`"),
        );
        return None;
    };
    let text = l.string(tool.value, "`tool`")?;
    Some(HookValue::Tool {
        tool: files::tool(l, &text)?,
        path,
    })
}
