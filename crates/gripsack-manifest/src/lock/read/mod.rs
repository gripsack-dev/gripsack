//! Spec: docs/spec/lock.md
//!
//! The lock reader. It refuses any `version` but 1 (`E0201`) and a tool
//! block that lacks or garbles a fact (`E0202`). A key or a top-level table
//! it does not know is not an error: it stays in the block's `raw` text, in
//! `keys` or in `foreign`, and the writer puts it back.

use super::model::{Lock, LockedTool, RawBlock};
use super::raw;
use crate::diag::{Code, Diagnostic, FileCode, FileId, LockCode, Report, Span, Spanned};
use crate::names::ToolName;
use crate::syntax::{self, Table, Value};
use std::collections::BTreeMap;

/// Reads the text of a `gripsack.lock`: the lock, or every diagnostic found,
/// sorted by position. Like the manifest's reader it takes the text and
/// nothing else.
///
/// # Errors
///
/// The report holds `E0201` alone for a `version` this `grip` does not read,
/// else one diagnostic for each fault in the TOML and in each tool block
/// (`E0202`).
pub fn read(file: FileId, text: &str) -> Result<Lock, Report> {
    // A TOML document cannot start with an inline table. Do not run TOML
    // error recovery over a pre-1.0 JSON lock, or try to import its pins.
    let body = text.trim_start_matches([' ', '\t', '\r', '\n']);
    if body.starts_with('{') {
        let start = text.len().saturating_sub(body.len());
        return Err(Report::one(
            Diagnostic::new(
                Code::File(FileCode::TomlSyntax),
                "this JSON lock was written by grip before 1.0",
            )
            .at(Span::new(file, start..start.saturating_add(1)))
            .help("move `gripsack.lock` away, then run `grip lock`"),
        ));
    }
    let failed = |diagnostics| match Report::new(diagnostics) {
        Some(report) => report,
        // Unreachable: a failure carries at least one diagnostic.
        None => Report::one(Diagnostic::new(
            Code::File(FileCode::TomlSyntax),
            "the lock could not be read",
        )),
    };
    let mut root = syntax::parse(file, text).map_err(failed)?;
    let mut reader = Reader { out: Vec::new() };
    version(&mut reader, &mut root);
    if !reader.out.is_empty() {
        // The blocks of another format are not this reader's to judge.
        return Err(failed(reader.out));
    }
    let pieces = raw::split(text);
    let mut tools = Vec::new();
    match root.take("tool") {
        None => {}
        Some(entry) => match entry.value.value {
            Value::Array(blocks) if !pieces.loose_tools && blocks.len() == pieces.tools.len() => {
                for (block, written) in blocks.into_iter().zip(pieces.tools) {
                    let mark = reader.out.len();
                    let tool = tool(&mut reader, block, RawBlock(written));
                    if let (Some(tool), true) = (tool, reader.out.len() == mark) {
                        tools.push(tool);
                    }
                }
            }
            Value::Array(_)
            | Value::Table(_)
            | Value::String(_)
            | Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime => reader.report(
                Diagnostic::new(
                    Code::Lock(LockCode::IncompleteLockEntry),
                    "the tools of a lock are `[[tool]]` blocks, each followed by its own tables",
                )
                .at(entry.key.span)
                .help(REWRITE),
            ),
        },
    }
    duplicates(&mut reader, &tools);
    if !reader.out.is_empty() {
        return Err(failed(reader.out));
    }
    tools.sort_by(|a, b| a.value.name.cmp(&b.value.name));
    Ok(Lock {
        tools: tools.into_iter().map(|tool| tool.value).collect(),
        keys: pieces.keys.into_iter().map(RawBlock).collect(),
        foreign: pieces.foreign.into_iter().map(RawBlock).collect(),
    })
}

const REWRITE: &str = "delete `gripsack.lock` and run `grip lock` to write it again";

const UPDATE: &str = "update with `grip self-update`";

struct Reader {
    out: Vec<Diagnostic>,
}

/// `version = 1`, and nothing else (`E0201`).
fn version(reader: &mut Reader, root: &mut Table) {
    let refused =
        |message: &str| Diagnostic::new(Code::Lock(LockCode::UnsupportedLockVersion), message);
    match root.take("version") {
        None => reader.report(
            refused("the lock states no `version`")
                .at(Span {
                    start: root.span.start,
                    ..root.span
                })
                .help(REWRITE),
        ),
        Some(entry) => match entry.value.value {
            Value::Integer(Some(1)) => {}
            Value::Integer(Some(newer)) if newer > 1 => reader.report(
                refused("this lock needs a newer grip: it states a `version` other than 1")
                    .at(entry.value.span)
                    .help(UPDATE),
            ),
            Value::Integer(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_)
            | Value::Table(_) => reader.report(
                refused("the `version` of a lock is the integer 1")
                    .at(entry.value.span)
                    .help(REWRITE),
            ),
        },
    }
}

/// A name occurs once.
fn duplicates(reader: &mut Reader, tools: &[Spanned<LockedTool>]) {
    let mut seen: BTreeMap<&ToolName, Span> = BTreeMap::new();
    for tool in tools {
        let name = &tool.value.name;
        match seen.get(name) {
            Some(first) => reader.report(
                Diagnostic::new(
                    Code::Lock(LockCode::IncompleteLockEntry),
                    format!("the lock has two entries for the tool `{name}`"),
                )
                .at(tool.span)
                .label(*first, "the first entry")
                .help(format!(
                    "remove one `[[tool]]` block of `{name}`, then run `grip lock`"
                )),
            ),
            None => {
                seen.insert(name, tool.span);
            }
        }
    }
}

impl Reader {
    fn report(&mut self, diagnostic: Diagnostic) {
        self.out.push(diagnostic);
    }
}

mod block;
mod launch;
mod platform;
mod tool;

use tool::tool;
