//! Spec: docs/spec/lock.md
//!
//! The lock reader. It reads version 2 and the version 1 of grip 1.x,
//! refuses any other (`E0201`) and a pin's
//! block that lacks or garbles a fact (`E0202`). A key or a top-level table
//! it does not know is not an error: it stays in the block's `raw` text, in
//! `keys` or in `foreign`, and the writer puts it back.

use super::model::{Lock, LockedTool, RawBlock};
use super::raw;
use crate::diag::{Code, Diagnostic, FileCode, FileId, LockCode, Report, Span, Spanned};
use crate::names::ToolName;
use crate::spec::SpecDigest;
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
    let Some(format) = version(&mut reader, &mut root) else {
        // The blocks of another format are not this reader's to judge.
        return Err(failed(reader.out));
    };
    let pieces = raw::split(text, format.array());
    let mut tools = Vec::new();
    match root.take(format.array()) {
        None => {}
        Some(entry) => match entry.value.value {
            Value::Array(blocks) if !pieces.loose && blocks.len() == pieces.pins.len() => {
                for (block, written) in blocks.into_iter().zip(pieces.pins) {
                    let mark = reader.out.len();
                    let tool = tool(&mut reader, format, block, RawBlock(written));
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
            | Value::Float(_)
            | Value::Datetime(_) => reader.report(
                Diagnostic::new(
                    Code::Lock(LockCode::IncompleteLockEntry),
                    format!(
                        "the pins of a lock are `[[{}]]` blocks, each followed by its own tables",
                        format.array()
                    ),
                )
                .at(entry.key.span)
                .help(REWRITE),
            ),
        },
    }
    duplicates(&mut reader, format, &tools);
    if !reader.out.is_empty() {
        return Err(failed(reader.out));
    }
    tools.sort_by(|a, b| (&a.value.name, a.value.spec).cmp(&(&b.value.name, b.value.spec)));
    Ok(Lock {
        tools: tools.into_iter().map(|tool| tool.value).collect(),
        keys: pieces.keys.into_iter().map(RawBlock).collect(),
        foreign: pieces.foreign.into_iter().map(RawBlock).collect(),
        outdated: format == Format::One,
    })
}

const REWRITE: &str = "delete `gripsack.lock` and run `grip lock` to write it again";

const UPDATE: &str = "update with `grip self-update`";

struct Reader {
    out: Vec<Diagnostic>,
}

/// The two versions that are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// Of grip 1.x: a `[[tool]]` per name, its version beside its source.
    One,
    /// A `[[pin]]` per name and spec, all that was found per platform.
    Two,
}

impl Format {
    /// The name of the blocks.
    fn array(self) -> &'static str {
        match self {
            Format::One => "tool",
            Format::Two => "pin",
        }
    }
}

/// `version = 2`, or the 1 of grip 1.x, and nothing else (`E0201`).
fn version(reader: &mut Reader, root: &mut Table) -> Option<Format> {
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
            Value::Integer(Some(1)) => return Some(Format::One),
            Value::Integer(Some(2)) => return Some(Format::Two),
            Value::Integer(Some(newer)) if newer > 2 => reader.report(
                refused("this lock needs a newer grip: it states a `version` above 2")
                    .at(entry.value.span)
                    .help(UPDATE),
            ),
            Value::Integer(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Datetime(_)
            | Value::Array(_)
            | Value::Table(_) => reader.report(
                refused("the `version` of a lock is the integer 2")
                    .at(entry.value.span)
                    .help(REWRITE),
            ),
        },
    }
    None
}

/// A name occurs once with one spec, and in version 1 once.
fn duplicates(reader: &mut Reader, format: Format, tools: &[Spanned<LockedTool>]) {
    let mut seen: BTreeMap<(&ToolName, Option<SpecDigest>), Span> = BTreeMap::new();
    for tool in tools {
        let name = &tool.value.name;
        let key = (name, (format == Format::Two).then_some(tool.value.spec));
        match seen.get(&key) {
            Some(first) => reader.report(
                Diagnostic::new(
                    Code::Lock(LockCode::IncompleteLockEntry),
                    format!("the lock has two entries for the tool `{name}`"),
                )
                .at(tool.span)
                .label(*first, "the first entry")
                .help(format!(
                    "remove one `[[{}]]` block of `{name}`, then run `grip lock`",
                    format.array()
                )),
            ),
            None => {
                seen.insert(key, tool.span);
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
