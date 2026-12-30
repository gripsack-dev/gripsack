//! Spec: docs/spec/manifest.md
//!
//! `{ run = [PROGRAM, ARG, …] }`: one command launcher (`#611`).

use crate::diag::{Code, Diagnostic, FileCode, Spanned};
use crate::lower::{Lower, invalid};
use crate::model::{LaunchArg, LaunchProgram, LaunchSpec};
use crate::names::{RelPath, ToolName};
use crate::syntax::{Node, Table, Value};

/// `{ run = [PROGRAM, ARG, …] }` for one launcher command (`#611`).
pub(super) fn launcher(
    l: &mut Lower,
    mut table: Table,
    owner: &str,
    cmd: &str,
) -> Option<LaunchSpec> {
    let span = table.span;
    let mark = l.mark();
    let run_entry = table.take("run");
    l.unknown(
        table,
        &format!("the launcher `{cmd}`"),
        "`run = [PROGRAM, ARG, ...]`",
    );
    let Some(run_entry) = run_entry else {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("the launcher `{cmd}` must state `run`"),
            )
            .at(span)
            .help("write `{ run = [{ path = \"bin/program\" }, ...] }`"),
        );
        return None;
    };
    let Value::Array(items) = run_entry.value.value else {
        l.wrong_type(
            &run_entry.value,
            &format!("`run` of launcher `{cmd}`"),
            "a non-empty array `[PROGRAM, ARG, ...]`",
        );
        return None;
    };
    let mut iter = items.into_iter();
    let Some(first) = iter.next() else {
        l.report(
            Diagnostic::new(
                Code::File(FileCode::WrongType),
                format!("`run` of launcher `{cmd}` cannot be empty"),
            )
            .at(run_entry.value.span)
            .help("start `run` with a program table `{ path = \"bin/program\" }`"),
        );
        return None;
    };
    let program = launcher_program(l, first, owner, cmd);
    let mut args = Vec::new();
    for item in iter {
        if let Some(arg) = launcher_arg(l, item, owner, cmd) {
            args.push(arg);
        }
    }
    if l.clean_since(mark) {
        Some(LaunchSpec {
            program: program?,
            args,
        })
    } else {
        None
    }
}

/// `PROGRAM` word: `{ path = REL [, tool = NAME] }`.
fn launcher_program(l: &mut Lower, node: Node, owner: &str, cmd: &str) -> Option<LaunchProgram> {
    let Value::Table(mut table) = node.value else {
        l.wrong_type(
            &node,
            &format!("the program of launcher `{cmd}`"),
            "a `{ path = \"REL\" [, tool = \"NAME\"] }` table",
        );
        return None;
    };
    let span = table.span;
    let mark = l.mark();
    let path_entry = table.take("path");
    let tool_entry = table.take("tool");
    l.unknown(
        table,
        &format!("the program of launcher `{cmd}`"),
        "`path` and optionally `tool`",
    );
    let path = match path_entry {
        Some(entry) => l
            .string(entry.value, "`path`")
            .and_then(|text| launcher_rel_path(l, &text, "program path")),
        None => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::WrongType),
                    format!("the program of launcher `{cmd}` must state `path`"),
                )
                .at(span)
                .help("write `{ path = \"bin/program\" }` or `{ tool = \"NAME\", path = \"bin/program\" }`"),
            );
            None
        }
    };
    let tool = tool_entry.and_then(|entry| launcher_tool_ref(l, entry.value, owner));
    if l.clean_since(mark) {
        Some(LaunchProgram { tool, path: path? })
    } else {
        None
    }
}

/// `ARG` word: literal string, `{ path = REL [, tool = NAME] [, prefix = STRING] }`,
/// or `{ home = REL [, prefix = STRING] }`.
fn launcher_arg(l: &mut Lower, node: Node, owner: &str, cmd: &str) -> Option<LaunchArg> {
    match node.value {
        Value::String(text) => {
            if text.contains('\0') {
                l.report(
                    Diagnostic::new(
                        Code::File(FileCode::InvalidPath),
                        format!("an argument of launcher `{cmd}` contains a NUL byte"),
                    )
                    .at(node.span)
                    .help("remove the NUL byte; process arguments cannot carry NUL"),
                );
                return None;
            }
            Some(LaunchArg::Literal(text))
        }
        Value::Table(mut table) => {
            let span = table.span;
            let mark = l.mark();
            let path_entry = table.take("path");
            let tool_entry = table.take("tool");
            let home_entry = table.take("home");
            let prefix_entry = table.take("prefix");
            l.unknown(
                table,
                &format!("an argument of launcher `{cmd}`"),
                "`path` (with optional `tool` and `prefix`), or `home` (with optional `prefix`)",
            );
            let prefix = prefix_entry.and_then(|entry| {
                let text = l.string(entry.value, "`prefix`")?;
                if text.value.contains('\0') {
                    l.report(
                        Diagnostic::new(
                            Code::File(FileCode::InvalidPath),
                            format!("`prefix` in launcher `{cmd}` contains a NUL byte"),
                        )
                        .at(text.span)
                        .help("remove the NUL byte; process arguments cannot carry NUL"),
                    );
                    return None;
                }
                (!text.value.is_empty()).then_some(text.value)
            });
            match (home_entry, path_entry, tool_entry) {
                (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
                    l.report(
                        Diagnostic::new(
                            Code::File(FileCode::WrongType),
                            format!(
                                "an argument of launcher `{cmd}` cannot combine `home` with `path` or `tool`"
                            ),
                        )
                        .at(span)
                        .help("use either `{ home = \"REL\" [, prefix = \"...\"] }` or `{ path = \"REL\" [, tool = \"NAME\"] [, prefix = \"...\"] }`"),
                    );
                    None
                }
                (Some(home), None, None) => {
                    let path = l
                        .string(home.value, "`home`")
                        .and_then(|text| launcher_rel_path(l, &text, "`home` path"));
                    if l.clean_since(mark) {
                        Some(LaunchArg::Home {
                            path: path?,
                            prefix,
                        })
                    } else {
                        None
                    }
                }
                (None, Some(path_entry), tool_entry) => {
                    let path = l
                        .string(path_entry.value, "`path`")
                        .and_then(|text| launcher_rel_path(l, &text, "argument path"));
                    let tool =
                        tool_entry.and_then(|entry| launcher_tool_ref(l, entry.value, owner));
                    if l.clean_since(mark) {
                        Some(LaunchArg::Path {
                            tool,
                            path: path?,
                            prefix,
                        })
                    } else {
                        None
                    }
                }
                (None, None, _) => {
                    l.report(
                        Diagnostic::new(
                            Code::File(FileCode::WrongType),
                            format!(
                                "an argument table of launcher `{cmd}` must state `path` or `home`"
                            ),
                        )
                        .at(span)
                        .help("write `{ path = \"REL\" [, tool = \"NAME\"] [, prefix = \"...\"] }` or `{ home = \"REL\" [, prefix = \"...\"] }`"),
                    );
                    None
                }
            }
        }
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float
        | Value::Datetime
        | Value::Array(_) => {
            l.wrong_type(
                &node,
                &format!("an argument of launcher `{cmd}`"),
                "a string, `{ path = \"REL\" ... }`, or `{ home = \"REL\" ... }`",
            );
            None
        }
    }
}

fn launcher_rel_path(l: &mut Lower, text: &Spanned<String>, what: &str) -> Option<RelPath> {
    match RelPath::new(&text.value) {
        Ok(path) => Some(path),
        Err(why) => {
            l.report(
                invalid(Code::File(FileCode::InvalidPath), what, text, why)
                    .help("write a relative path with no leading `/`, `.` or `..`"),
            );
            None
        }
    }
}

fn launcher_tool_ref(l: &mut Lower, node: Node, owner: &str) -> Option<ToolName> {
    let text = l.string(node, "`tool`")?;
    match ToolName::new(&text.value) {
        Ok(name) => {
            let spanned = Spanned::new(name.clone(), text.span);
            l.references.push(spanned.clone());
            l.launcher_refs
                .entry(owner.to_owned())
                .or_default()
                .push(spanned);
            Some(name)
        }
        Err(why) => {
            l.report(invalid(
                Code::File(FileCode::InvalidName),
                "tool name",
                &text,
                why,
            ));
            None
        }
    }
}
