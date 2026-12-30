//! Spec: docs/spec/manifest.md
//!
//! `[hooks]` and `[environments.NAME.hooks]`: `name = "script"`, or
//! `{ run = "script", env = { … }, inputs = […] }`.

use super::{Lower, env, files, invalid};
use crate::diag::{Code, Diagnostic, FileCode, Spanned};
use crate::model::{Hook, HookValue, InputSelector, Map};
use crate::names::{Destination, Glob, HookName, RelPath, VarName};
use crate::syntax::{Node, Table, Value};

pub(super) fn lower(l: &mut Lower, table: Table, place: &str) -> Map<HookName, Spanned<Hook>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = HookName::new(&entry.key.value)
            .map_err(|why| {
                l.report(invalid(
                    Code::File(FileCode::InvalidName),
                    "hook name",
                    &entry.key,
                    why,
                ))
            })
            .ok();
        let mark = l.mark();
        let hook = match entry.value.value {
            Value::String(text) => script(l, &Spanned::new(text, span)).map(|run| Hook {
                run,
                env: Map::new(),
                inputs: Vec::new(),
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
                invalid(Code::File(FileCode::InvalidPath), "script path", text, why).help(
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
    let inputs = table
        .take("inputs")
        .map(|entry| hook_inputs(l, entry.value))
        .unwrap_or_default();
    l.unknown(
        table,
        &format!("the hook `{hook}`"),
        "`run`, `env` and `inputs`",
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
                Value::Table(table) => table_value(l, table, &entry.key.value),
                Value::Integer(_)
                | Value::Boolean(_)
                | Value::Float
                | Value::Datetime
                | Value::Array(_) => {
                    l.wrong_type(
                        &entry.value,
                        &format!("the variable `{}`", entry.key.value),
                        "a string, a `{ tool = \"NAME\", path = \"…\" }` table, or a `{ dest = \"~/…\" }` table",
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
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("the hook `{hook}` has no `run`"),
            )
            .at(span)
            .help("name its script, as in `{ run = \"hooks/NAME.sh\" }`"),
        );
        return None;
    };
    let run = l.string(run.value, "`run`")?;
    Some(Hook {
        run: script(l, &run)?,
        env: map,
        inputs,
    })
}

/// `inputs`: destination globs (`~/…`, `/…`), workspace globs (`rel/…`),
/// `{ env = "NAME" }`, `{ tool = "NAME" [, path = "GLOB"] }`, or `{ hook = "NAME" }`.
fn hook_inputs(l: &mut Lower, node: Node) -> Vec<Spanned<InputSelector>> {
    let Value::Array(items) = node.value else {
        l.wrong_type(
            &node,
            "`inputs`",
            "an array of glob strings or input selector tables",
        );
        return Vec::new();
    };
    let mut kept = Vec::new();
    for item in items {
        let span = item.span;
        let selector = match item.value {
            Value::String(text) => string_input(l, &Spanned::new(text, span)),
            Value::Table(table) => table_input(l, table),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                l.wrong_type(
                    &item,
                    "an entry of `inputs`",
                    "a glob string or a table (`{ env = \"NAME\" }`, `{ tool = \"NAME\" }` or `{ hook = \"NAME\" }`)",
                );
                None
            }
        };
        if let Some(selector) = selector {
            kept.push(Spanned::new(selector, span));
        }
    }
    kept
}

fn string_input(l: &mut Lower, text: &Spanned<String>) -> Option<InputSelector> {
    if text.value.starts_with("~/") || text.value == "~" || text.value.starts_with('/') {
        return Glob::destination(&text.value)
            .map(InputSelector::Destination)
            .map_err(|why| {
                l.report(
                    invalid(Code::File(FileCode::InvalidGlob), "destination glob", text, why)
                        .help("write a destination glob such as `\"~/.config/app/**\"` or `\"/etc/app.conf\"`"),
                )
            })
            .ok();
    }
    let glob = Glob::path(&text.value)
        .map_err(|why| {
            l.report(invalid(
                Code::File(FileCode::InvalidGlob),
                "glob",
                text,
                why,
            ))
        })
        .ok()?;
    let through_git = glob
        .as_str()
        .split('/')
        .take_while(|part| !part.contains(['*', '?']))
        .any(|part| part == ".git");
    if through_git {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::InvalidGlob),
                format!("the glob `{glob}` reaches into a `.git` directory"),
            )
            .at(text.span)
            .help("name the files of the workspace that the hook reads; `.git` is never searched"),
        );
        return None;
    }
    Some(InputSelector::Workspace(glob))
}

fn table_input(l: &mut Lower, mut table: Table) -> Option<InputSelector> {
    const FORMS: &str =
        "write a glob string, `{ env = \"NAME\" }`, `{ tool = \"NAME\" }` or `{ hook = \"NAME\" }`";
    let mut kinds: Vec<_> = ["env", "tool", "hook"]
        .iter()
        .filter_map(|kind| Some((*kind, table.take(kind)?)))
        .collect();
    kinds.sort_by_key(|(_, entry)| entry.key.span);
    let mut kinds = kinds.into_iter();
    let (kind, entry) = match (kinds.next(), kinds.next()) {
        (Some(one), None) => one,
        (None, _) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    "an entry of `inputs` has none of `env`, `tool` and `hook`",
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
                    format!("an entry of `inputs` has both `{first}` and `{second}`"),
                )
                .at(extra.key.span)
                .help("each input selector names one source: keep one of the two"),
            );
            return None;
        }
    };
    match kind {
        "env" => {
            l.unknown(table, "an `{ env }` input", "`env`");
            let text = l.string(entry.value, "`env`")?;
            let var = VarName::new(&text.value)
                .map_err(|why| {
                    l.report(invalid(
                        Code::File(FileCode::InvalidName),
                        "variable name",
                        &text,
                        why,
                    ))
                })
                .ok()?;
            Some(InputSelector::Variable(var))
        }
        "tool" => {
            let path = table
                .take("path")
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
            l.unknown(table, "a `{ tool }` input", "`tool` and `path`");
            let text = l.string(entry.value, "`tool`")?;
            Some(InputSelector::Tool {
                tool: files::tool(l, &text)?,
                path,
            })
        }
        "hook" => {
            l.unknown(table, "a `{ hook }` input", "`hook`");
            let text = l.string(entry.value, "`hook`")?;
            let hook = HookName::new(&text.value)
                .map_err(|why| {
                    l.report(invalid(
                        Code::File(FileCode::InvalidName),
                        "hook name",
                        &text,
                        why,
                    ))
                })
                .ok()?;
            Some(InputSelector::Hook(hook))
        }
        _ => None,
    }
}

/// `{ tool = "NAME", path = "…" }` or `{ dest = "~/…" | "/…" }` as a hook variable.
fn table_value(l: &mut Lower, mut table: Table, variable: &str) -> Option<HookValue> {
    let span = table.span;
    let tool = table.take("tool");
    let dest = table.take("dest");
    match (tool, dest) {
        (Some(_), Some(extra)) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("the variable `{variable}` has both `tool` and `dest`"),
                )
                .at(extra.key.span)
                .help("keep one of `tool` or `dest`"),
            );
            None
        }
        (Some(tool), None) => {
            let path = table
                .take("path")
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
            l.unknown(
                table,
                &format!("the variable `{variable}`"),
                "`tool` and `path`",
            );
            let text = l.string(tool.value, "`tool`")?;
            Some(HookValue::Tool {
                tool: files::tool(l, &text)?,
                path,
            })
        }
        (None, Some(dest)) => {
            l.unknown(table, &format!("the variable `{variable}`"), "`dest`");
            let text = l.string(dest.value, "`dest`")?;
            let destination = Destination::new(&text.value)
                .map_err(|why| {
                    l.report(
                        invalid(Code::File(FileCode::InvalidPath), "destination", &text, why)
                            .help("write a deployed destination as `\"~/PATH\"` or `\"/PATH\"`"),
                    )
                })
                .ok()?;
            Some(HookValue::Destination(Spanned::new(destination, text.span)))
        }
        (None, None) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("the variable `{variable}` names neither `tool` nor `dest`"),
                )
                .at(span)
                .help(
                    "write a string, `{ tool = \"NAME\", path = \"…\" }`, or `{ dest = \"~/…\" }`",
                ),
            );
            None
        }
    }
}
