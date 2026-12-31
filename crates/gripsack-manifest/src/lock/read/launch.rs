//! Spec: docs/spec/lock.md
//!
//! `[pin.linux-x86_64.launch]`: the command launchers of a block.

use super::block::Block;
use crate::diag::{Code, Diagnostic, LockCode};
use crate::lock::model::{LockedLaunch, LockedLaunchArg, LockedLaunchProgram};
use crate::names::{CommandName, RelPath, ToolName};
use crate::syntax::{Node, Table, Value};
use std::collections::BTreeMap;

/// `[pin.linux-x86_64.launch]`: `COMMAND = [PROGRAM, ARG, …]` (`#611`).
pub(super) fn launchers(
    block: &mut Block,
    table: &mut Table,
    direct: &BTreeMap<CommandName, RelPath>,
) -> BTreeMap<CommandName, LockedLaunch> {
    let mut out = BTreeMap::new();
    let Some(written) = block.table(table, "launch") else {
        return out;
    };
    for entry in written.into_entries() {
        let key_span = entry.key.span;
        let command = block.checked(Some(entry.key), "command name", CommandName::new);
        let mark = block.reader.out.len();
        let spec = launch_words(block, entry.value);
        if let Some(command) = command {
            if direct.contains_key(&command) {
                block.reader.report(
                    Diagnostic::new(
                        Code::Lock(LockCode::CommandClash),
                        format!(
                            "the lock entry of `{}` defines `{command}` in both `bin` and `launch`",
                            block.name
                        ),
                    )
                    .at(key_span)
                    .help(block.help()),
                );
                continue;
            }
            if let (Some(spec), true) = (spec, block.reader.out.len() == mark) {
                out.insert(command, spec);
            }
        }
    }
    out
}

fn launch_words(block: &mut Block, node: Node) -> Option<LockedLaunch> {
    let span = node.span;
    let Value::Array(items) = node.value else {
        block.wrong_type(&node, "launch", "a non-empty array `[PROGRAM, ARG, ...]`");
        return None;
    };
    let mut iter = items.into_iter();
    let Some(first) = iter.next() else {
        block.refuse(
            format!(
                "a launcher in the lock entry of `{}` has an empty `run` array",
                block.name
            ),
            span,
        );
        return None;
    };
    let program = launch_program(block, first);
    let mut args = Vec::new();
    for item in iter {
        if let Some(arg) = launch_arg(block, item) {
            args.push(arg);
        }
    }
    Some(LockedLaunch {
        program: program?,
        args,
    })
}

fn launch_program(block: &mut Block, node: Node) -> Option<LockedLaunchProgram> {
    let span = node.span;
    let Value::Table(mut table) = node.value else {
        block.wrong_type(&node, "launch program", "a `{ tool, path }` table");
        return None;
    };
    let mark = block.reader.out.len();
    let tool_text = block.string(&mut table, "tool");
    if tool_text.is_none() && block.reader.out.len() == mark {
        block.refuse(
            format!(
                "a launcher program in the lock entry of `{}` has no `tool`",
                block.name
            ),
            span,
        );
    }
    let mark_path = block.reader.out.len();
    let path_text = block.string(&mut table, "path");
    if path_text.is_none() && block.reader.out.len() == mark_path {
        block.refuse(
            format!(
                "a launcher program in the lock entry of `{}` has no `path`",
                block.name
            ),
            span,
        );
    }
    for extra in table.into_entries() {
        block.refuse(
            format!(
                "unexpected key `{}` in a launcher program of `{}`",
                extra.key.value, block.name
            ),
            extra.key.span,
        );
    }
    let tool = block.checked(tool_text, "tool name", ToolName::new);
    let path = block.checked(path_text, "path inside the tool", RelPath::new);
    Some(LockedLaunchProgram {
        tool: tool?,
        path: path?,
    })
}

fn launch_arg(block: &mut Block, node: Node) -> Option<LockedLaunchArg> {
    match node.value {
        Value::String(text) => {
            if text.contains('\0') {
                block.refuse(
                    format!(
                        "a launcher argument in the lock entry of `{}` contains a NUL byte",
                        block.name
                    ),
                    node.span,
                );
                return None;
            }
            Some(LockedLaunchArg::Literal(text))
        }
        Value::Table(mut table) => {
            let span = table.span;
            let tool_text = block.string(&mut table, "tool");
            let path_text = block.string(&mut table, "path");
            let home_text = block.string(&mut table, "home");
            let prefix_text = block.string(&mut table, "prefix");
            for extra in table.into_entries() {
                block.refuse(
                    format!(
                        "unexpected key `{}` in a launcher argument of `{}`",
                        extra.key.value, block.name
                    ),
                    extra.key.span,
                );
            }
            let prefix = match prefix_text {
                Some(text) if text.value.contains('\0') => {
                    block.refuse(
                        format!(
                            "a launcher argument prefix in the lock entry of `{}` contains a NUL byte",
                            block.name
                        ),
                        text.span,
                    );
                    return None;
                }
                Some(text) => (!text.value.is_empty()).then_some(text.value),
                None => None,
            };
            match (home_text, tool_text, path_text) {
                (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
                    block.refuse(
                        format!(
                            "a launcher argument in the lock entry of `{}` mixes `home` with `tool` or `path`",
                            block.name
                        ),
                        span,
                    );
                    None
                }
                (Some(home), None, None) => {
                    let path = block.checked(Some(home), "home-relative path", RelPath::new)?;
                    Some(LockedLaunchArg::Home { path, prefix })
                }
                (None, Some(tool), Some(path)) => {
                    let tool = block.checked(Some(tool), "tool name", ToolName::new);
                    let path = block.checked(Some(path), "path inside the tool", RelPath::new);
                    Some(LockedLaunchArg::Path {
                        tool: tool?,
                        path: path?,
                        prefix,
                    })
                }
                (None, _, _) => {
                    block.refuse(
                        format!(
                            "a launcher argument table in the lock entry of `{}` must state `tool` and `path`, or `home`",
                            block.name
                        ),
                        span,
                    );
                    None
                }
            }
        }
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_)
        | Value::Array(_) => {
            block.wrong_type(
                &node,
                "launch argument",
                "a string, `{ tool, path }`, or `{ home }` table",
            );
            None
        }
    }
}
