//! Spec: docs/spec/lock.md
//!
//! The lock as pieces of text: each `[[pin]]` block with the tables below
//! it, each unknown top-level table and each unknown top-level key, as
//! written. The writer puts a piece back byte for byte, so what a newer
//! `grip` added survives (`LOCK-7`, `LOCK-8`).
//!
//! The text has already been accepted by the TOML parser: this only finds
//! where a statement ends, which takes strings, comments and brackets and
//! nothing else of the grammar.

use super::model::{RawBlock, Sibling};
use crate::diag::FileId;
use crate::syntax::{self, Value};

/// The pieces of one lock, each without the blank lines that follow it.
#[derive(Debug, Default)]
pub(super) struct Pieces {
    /// Top-level keys other than `version`.
    pub keys: Vec<String>,
    /// One per `[[pin]]` header, in the order written.
    pub pins: Vec<String>,
    /// Every other table, one per header.
    pub foreign: Vec<String>,
    /// Something of `pin` is written outside the `[[pin]]` blocks: as a
    /// key, or as a table that does not follow its block. Such a file cannot
    /// be cut into one piece per pin.
    pub loose: bool,
}

struct Scan<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Scan<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn starts(&self, prefix: &[u8]) -> bool {
        self.bytes
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(prefix))
    }

    fn bump(&mut self, count: usize) {
        self.at = self.at.saturating_add(count).min(self.bytes.len());
    }

    /// To the end of the line, without the line ending.
    fn rest_of_line(&mut self) {
        while self.peek().is_some_and(|byte| byte != b'\n') {
            self.bump(1);
        }
    }

    /// Over a string that starts here, of either kind and either length.
    fn string(&mut self, quote: u8) {
        let escapes = quote == b'"';
        let triple = [quote; 3];
        if self.starts(&triple) {
            self.bump(3);
            loop {
                match self.peek() {
                    None => return,
                    Some(b'\\') if escapes => self.bump(2),
                    Some(_) if self.starts(&triple) => {
                        self.bump(3);
                        // Up to two quotes may stand before the closing three.
                        while self.peek() == Some(quote) {
                            self.bump(1);
                        }
                        return;
                    }
                    Some(_) => self.bump(1),
                }
            }
        }
        self.bump(1);
        loop {
            match self.peek() {
                None | Some(b'\n') => return,
                Some(b'\\') if escapes => self.bump(2),
                Some(byte) if byte == quote => {
                    self.bump(1);
                    return;
                }
                Some(_) => self.bump(1),
            }
        }
    }

    /// Over `key = value` and its line ending. The value ends at the first
    /// line ending outside every string, array and inline table.
    fn key_value(&mut self) {
        let mut depth = 0u32;
        loop {
            match self.peek() {
                None => return,
                Some(b'\n') => {
                    self.bump(1);
                    if depth == 0 {
                        return;
                    }
                }
                Some(b'#') => self.rest_of_line(),
                Some(quote @ (b'"' | b'\'')) => self.string(quote),
                Some(b'[' | b'{') => {
                    depth = depth.saturating_add(1);
                    self.bump(1);
                }
                Some(b']' | b'}') => {
                    depth = depth.saturating_sub(1);
                    self.bump(1);
                }
                Some(_) => self.bump(1),
            }
        }
    }
}

enum Statement {
    Header,
    KeyValue,
}

/// Every header and key of `text` with where it starts and ends.
fn statements(text: &str) -> Vec<(Statement, usize, usize)> {
    let mut scan = Scan {
        bytes: text.as_bytes(),
        at: 0,
    };
    let mut found = Vec::new();
    loop {
        let start = scan.at;
        while matches!(scan.peek(), Some(b' ' | b'\t')) {
            scan.bump(1);
        }
        match scan.peek() {
            None => return found,
            Some(b'\n' | b'\r') => scan.bump(1),
            Some(b'#') => scan.rest_of_line(),
            Some(b'[') => {
                scan.rest_of_line();
                scan.bump(1);
                found.push((Statement::Header, start, scan.at));
            }
            Some(_) => {
                scan.key_value();
                found.push((Statement::KeyValue, start, scan.at));
            }
        }
    }
}

/// The first key a statement names, and whether it makes that key an array:
/// `pin` and `true` for `[[pin]]`, `pin` and `false` for `[pin.linux-x86_64]`.
/// Fast byte scanner for the standard bare-key cases; falls back to the TOML
/// parser only for quoted keys.
fn first_key(statement: &str) -> Option<(String, bool)> {
    let trimmed = statement.trim_start_matches([' ', '\t']);
    let (rest, array) = if let Some(rest) = trimmed.strip_prefix("[[") {
        (rest.trim_start_matches([' ', '\t']), true)
    } else if let Some(rest) = trimmed.strip_prefix('[') {
        (rest.trim_start_matches([' ', '\t']), false)
    } else {
        (trimmed, false)
    };
    let first = rest.as_bytes().first().copied()?;
    if first == b'"' || first == b'\'' {
        let table = syntax::parse(FileId(0), statement).ok()?;
        let entry = table.into_entries().into_iter().next()?;
        let is_array = matches!(entry.value.value, Value::Array(_));
        return Some((entry.key.value, is_array));
    }
    let end = rest
        .bytes()
        .position(|b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let key = rest.get(..end)?;
    let after = rest.get(end..)?.trim_start_matches([' ', '\t']);
    // `[[pin.linux-x86_64.part]]` makes `part` an array, while `pin` itself is a table.
    let is_array = array && after.starts_with("]]");
    Some((key.to_owned(), is_array))
}

enum Owner {
    Pin,
    Foreign,
}

/// Cuts `text`, which the TOML parser accepted, into its pieces; `array` is
/// the name of the blocks, `pin`, or `tool` in a file of version 1.
pub(super) fn split(text: &str, array: &str) -> Pieces {
    let mut pieces = Pieces::default();
    // The block being collected: whose it is and where it starts.
    let mut open: Option<(Owner, usize)> = None;
    let close = |pieces: &mut Pieces, open: Option<(Owner, usize)>, end: usize| {
        let Some((owner, start)) = open else {
            return;
        };
        let piece = text.get(start..end).unwrap_or_default().trim_end();
        match owner {
            Owner::Pin => pieces.pins.push(piece.to_owned()),
            Owner::Foreign => pieces.foreign.push(piece.to_owned()),
        }
    };
    for (statement, start, end) in statements(text) {
        match statement {
            Statement::KeyValue if open.is_some() => {}
            Statement::KeyValue => {
                let written = text.get(start..end).unwrap_or_default();
                match first_key(written) {
                    Some((key, _)) if key == "version" => {}
                    Some((key, _)) if key == array => pieces.loose = true,
                    Some(_) | None => pieces.keys.push(written.trim_end().to_owned()),
                }
            }
            Statement::Header => {
                let written = text.get(start..end).unwrap_or_default();
                let key = first_key(written);
                let owner = match (key, &open) {
                    (Some((key, true)), _) if key == array => Owner::Pin,
                    // `[pin.linux-x86_64]` belongs to the block above it.
                    (Some((key, false)), Some((Owner::Pin, _))) if key == array => continue,
                    (Some((key, _)), _) if key == array => {
                        pieces.loose = true;
                        Owner::Foreign
                    }
                    (Some(_) | None, _) => Owner::Foreign,
                };
                close(&mut pieces, open.take(), start);
                open = Some((owner, start));
            }
        }
    }
    close(&mut pieces, open, text.len());
    pieces
}

/// The platform a table of a pin belongs to: the second key of its header.
fn platform_of(header: &str) -> Option<String> {
    let table = syntax::parse(FileId(0), header).ok()?;
    let pin = table.into_entries().into_iter().next()?.value.value;
    let table = match pin {
        Value::Table(table) => table,
        Value::Array(_)
        | Value::String(_)
        | Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_) => return None,
    };
    Some(table.into_entries().into_iter().next()?.key.value)
}

/// The tables of one `[[pin]]` block that are not `own` platform's, those of
/// one platform together, in the order written.
pub(super) fn siblings(block: &str, own: &str) -> Vec<Sibling> {
    let headers: Vec<(usize, Option<String>)> = statements(block)
        .into_iter()
        .filter(|(statement, _, _)| matches!(statement, Statement::Header))
        .map(|(_, start, end)| {
            (
                start,
                platform_of(block.get(start..end).unwrap_or_default()),
            )
        })
        .collect();
    let ends = headers.iter().skip(1).map(|(start, _)| *start);
    let mut found: Vec<Sibling> = Vec::new();
    for ((start, platform), end) in headers.iter().zip(ends.chain([block.len()])) {
        let Some(platform) = platform.as_ref().filter(|platform| *platform != own) else {
            continue;
        };
        let text = block.get(*start..end).unwrap_or_default().trim_end();
        match found.iter_mut().find(|held| held.platform == *platform) {
            Some(held) => {
                held.raw.0.push_str("\n\n");
                held.raw.0.push_str(text);
            }
            None => found.push(Sibling {
                platform: platform.clone(),
                raw: RawBlock(text.to_owned()),
            }),
        }
    }
    found
}
