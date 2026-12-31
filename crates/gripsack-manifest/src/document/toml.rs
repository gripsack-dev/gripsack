//! Spec: docs/spec/patch.md
//!
//! TOML. The `toml` crate says what the text means; this module finds the
//! statement of a key, so a change touches one statement.

use super::{Fault, Tree, cut, newline, replaced};
use crate::diag::FileId;
use crate::edit::emit::{format_key as key, toml_string as quoted};
use crate::edit::header::{dotted_key, parse_table_header};
use crate::syntax::{self, Node, Value};
use std::collections::BTreeMap;

pub(super) fn read(text: &str) -> Result<Tree, Fault> {
    let table = syntax::parse(FileId(0), text).map_err(|errors| {
        let mut errors = errors.into_iter();
        Fault::Syntax(errors.next().map_or_else(String::new, |first| {
            let what = first.message.trim().replace('\n', ", ");
            match first.primary {
                Some(span) => {
                    let before = usize::try_from(span.start)
                        .ok()
                        .and_then(|start| text.get(..start))
                        .unwrap_or(text);
                    let line = before.matches('\n').count().saturating_add(1);
                    format!("line {line}: {what}")
                }
                None => what,
            }
        }))
    })?;
    entries(&table).map_err(|what| Fault::Syntax(what.to_owned()))
}

fn entries(table: &syntax::Table) -> Result<Tree, &'static str> {
    let entries = table.entries().iter();
    entries
        .map(|entry| {
            let value = super::of_toml(super::Format::Toml, &entry.value)?;
            Ok((entry.key.value.clone(), value))
        })
        .collect::<Result<_, _>>()
        .map(Tree::Table)
}

/// A value alone.
pub(super) fn value(text: &str) -> Result<Tree, Fault> {
    match read(&format!("v = {text}"))? {
        Tree::Table(mut entries) => entries
            .remove("v")
            .ok_or_else(|| Fault::Syntax("a value is missing".to_owned())),
        Tree::Leaf(_) => Err(Fault::Syntax("a value is missing".to_owned())),
    }
}

/// A value that is no table.
pub(super) fn spelled(node: &Node) -> Result<String, &'static str> {
    Ok(match &node.value {
        Value::String(text) => quoted(text),
        Value::Boolean(flag) => flag.to_string(),
        Value::Integer(Some(number)) => number.to_string(),
        Value::Integer(None) => return Err("the number does not fit 64 bits"),
        Value::Float(text) => text.replace('_', ""),
        Value::Datetime(text) => text.clone(),
        Value::Array(items) => {
            let items: Result<Vec<String>, _> = items
                .iter()
                .map(|item| {
                    super::of_toml(super::Format::Toml, item)
                        .map(|tree| tree.literal(super::Format::Toml))
                })
                .collect();
            format!("[{}]", items?.join(", "))
        }
        Value::Table(_) => return Err("a table is no value"),
    })
}

pub(super) fn inline(entries: &BTreeMap<String, Tree>) -> String {
    if entries.is_empty() {
        return "{}".to_owned();
    }
    let entries: Vec<String> = entries
        .iter()
        .map(|(name, value)| format!("{} = {}", key(name), value.literal(super::Format::Toml)))
        .collect();
    format!("{{ {} }}", entries.join(", "))
}

/// `key = value`, where a statement or a member of an inline table is.
#[derive(Debug, Clone)]
struct Pair {
    start: usize,
    key: Vec<String>,
    value: usize,
    end: usize,
}

/// A header and the pairs under it; the first has no header.
#[derive(Debug, Clone)]
struct Section {
    /// `None` for `[[…]]`, below which no key is edited.
    path: Option<Vec<String>>,
    start: usize,
    /// Where the line of the header ends.
    body: usize,
    pairs: Vec<Pair>,
}

/// The end of the line `at` is on, its line break included.
fn after_line(text: &str, at: usize) -> usize {
    let rest = text.get(at..).unwrap_or("");
    let line = rest.find('\n').map_or(rest.len(), |n| n.saturating_add(1));
    at.saturating_add(line)
}

/// Where the string that opens at `at` ends.
fn after_string(text: &str, at: usize) -> Option<usize> {
    let rest = text.get(at..)?;
    let quote = rest.chars().next()?;
    let triple = quote.to_string().repeat(3);
    let mark = if rest.starts_with(&triple) {
        triple
    } else {
        quote.to_string()
    };
    let mut i = at.saturating_add(mark.len());
    loop {
        let rest = text.get(i..)?;
        let next = rest.chars().next()?;
        if quote == '"' && next == '\\' {
            i = i.saturating_add(1);
            i = i.saturating_add(text.get(i..)?.chars().next()?.len_utf8());
        } else if rest.starts_with(&mark) {
            i = i.saturating_add(mark.len());
            // `""""` ends with a quote of the content.
            while mark.len() == 3 && text.get(i..)?.starts_with(quote) {
                i = i.saturating_add(1);
            }
            return Some(i);
        } else {
            i = i.saturating_add(next.len_utf8());
        }
    }
}

/// The first of `stops` outside strings, comments and brackets, or the end.
fn until(text: &str, mut at: usize, stops: &[char]) -> Option<usize> {
    let mut depth = 0usize;
    while let Some(c) = text.get(at..)?.chars().next() {
        if depth == 0 && stops.contains(&c) {
            return Some(at);
        }
        match c {
            '"' | '\'' => {
                at = after_string(text, at)?;
                continue;
            }
            '#' => {
                let rest = text.get(at..)?;
                at = at.saturating_add(rest.find('\n').unwrap_or(rest.len()));
                continue;
            }
            '[' | '{' => depth = depth.saturating_add(1),
            ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        at = at.saturating_add(c.len_utf8());
    }
    Some(at)
}

/// The pair that begins at `start` and ends before one of `stops`.
fn pair(text: &str, start: usize, stops: &[char]) -> Option<Pair> {
    let equals = until(text, start, &['='])?;
    let key = dotted_key(text.get(start..equals)?)?;
    let after = equals.saturating_add(1);
    let blanks = |text: &str| text.len().saturating_sub(text.trim_start().len());
    let value = after.saturating_add(blanks(text.get(after..)?));
    let stop = until(text, value, stops)?;
    let end = value.saturating_add(text.get(value..stop)?.trim_end().len());
    Some(Pair {
        start,
        key,
        value,
        end,
    })
}

fn sections(text: &str) -> Option<Vec<Section>> {
    let mut done = Vec::new();
    let mut open = Section {
        path: Some(Vec::new()),
        start: 0,
        body: 0,
        pairs: Vec::new(),
    };
    let mut at = 0usize;
    while at < text.len() {
        let rest = text.get(at..)?;
        let next = rest.chars().next()?;
        if next.is_whitespace() || next == '\u{feff}' {
            at = at.saturating_add(next.len_utf8());
        } else if next == '#' {
            at = after_line(text, at);
        } else if next == '[' {
            let end = after_line(text, at);
            let line = text.get(at..end)?.trim_end();
            let path = parse_table_header(line);
            if path.is_none() && !line.starts_with("[[") {
                return None;
            }
            done.push(open);
            open = Section {
                path,
                start: at,
                body: end,
                pairs: Vec::new(),
            };
            at = end;
        } else {
            let pair = pair(text, at, &['\n', '#'])?;
            at = pair.end;
            open.pairs.push(pair);
        }
    }
    done.push(open);
    Some(done)
}

/// The members of the inline table that opens at `at`.
fn members(text: &str, at: usize) -> Option<Vec<Pair>> {
    let mut at = at.saturating_add(1);
    let mut out = Vec::new();
    loop {
        let next = text.get(at..)?.chars().next()?;
        if next == '}' {
            return Some(out);
        } else if next == '#' {
            at = after_line(text, at);
        } else if next.is_whitespace() || next == ',' {
            at = at.saturating_add(next.len_utf8());
        } else {
            // A comment before the comma would be read as the value's.
            let member = pair(text, at, &[',', '}', '#'])?;
            at = member.end;
            out.push(member);
        }
    }
}

/// Where a key is written.
enum Place {
    /// In this pair.
    At(Pair),
    /// Not there: the inline table that opens here would hold the rest of
    /// the path.
    Inside(Pair, Vec<String>),
}

fn place(text: &str, pairs: &[Pair], path: &[String]) -> Option<Place> {
    for pair in pairs {
        let Some(rest) = path.strip_prefix(pair.key.as_slice()) else {
            continue;
        };
        if rest.is_empty() {
            return Some(Place::At(pair.clone()));
        }
        if text.get(pair.value..)?.starts_with('{') {
            let inner = members(text, pair.value)?;
            return place(text, &inner, rest)
                .or_else(|| Some(Place::Inside(pair.clone(), rest.to_vec())));
        }
    }
    None
}

fn find(text: &str, sections: &[Section], path: &[String]) -> Option<(usize, Place)> {
    sections.iter().enumerate().find_map(|(index, section)| {
        let rest = path.strip_prefix(section.path.as_deref()?)?;
        Some((index, place(text, &section.pairs, rest)?))
    })
}

/// `path` as a dotted key.
fn dotted(path: &[String]) -> String {
    let names: Vec<String> = path.iter().map(|name| key(name)).collect();
    names.join(".")
}

/// The ways to put `value` at `path`, the best first.
pub(super) fn set(text: &str, path: &[String], value: &str) -> Vec<String> {
    let Some(sections) = sections(text) else {
        return Vec::new();
    };
    match find(text, &sections, path) {
        Some((_, Place::At(pair))) => replaced(text, pair.value, pair.end, value)
            .into_iter()
            .collect(),
        Some((_, Place::Inside(pair, rest))) => {
            let new = format!("{} = {value}", dotted(&rest));
            inside(text, &pair, &new).into_iter().collect()
        }
        None => added(text, &sections, path, value),
    }
}

/// `text` with `new` as the last member of an inline table.
fn inside(text: &str, table: &Pair, new: &str) -> Option<String> {
    match members(text, table.value)?.last() {
        Some(last) => replaced(text, last.end, last.end, &format!(", {new}")),
        None => replaced(text, table.value, table.end, &format!("{{ {new} }}")),
    }
}

fn added(text: &str, sections: &[Section], path: &[String], value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let above = path.split_last().map_or(&[][..], |(_, above)| above);
    // Under the header of its table, then with a header of its own, then as
    // a dotted key under a shorter one.
    for length in (0..=above.len()).rev() {
        if let Some((prefix, rest)) = path.split_at_checked(length) {
            let under = sections
                .iter()
                .find(|section| section.path.as_deref() == Some(prefix));
            if let Some(section) = under {
                out.extend(under_header(text, section, &dotted(rest), value));
            }
        }
        if length == above.len()
            && let Some(name) = path.last()
            && !above.is_empty()
        {
            let end = newline(text);
            let gap = match text {
                "" => String::new(),
                text if text.ends_with('\n') => end.to_owned(),
                _ => format!("{end}{end}"),
            };
            out.push(format!(
                "{text}{gap}[{}]{end}{} = {value}{end}",
                dotted(above),
                key(name)
            ));
        }
    }
    out
}

fn under_header(text: &str, section: &Section, name: &str, value: &str) -> Option<String> {
    let end = newline(text);
    let (at, indent) = match section.pairs.last() {
        Some(last) => (
            after_line(text, last.end),
            super::indent_at(text, last.start),
        ),
        None => (section.body, ""),
    };
    let before = text.get(..at)?;
    let gap = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        end
    };
    // Before a comment or a header at the top of the file.
    replaced(text, at, at, &format!("{gap}{indent}{name} = {value}{end}"))
}

/// The ways to take the key at `path` away, the best first.
pub(super) fn unset(text: &str, path: &[String]) -> Vec<String> {
    removed(text, path).into_iter().collect()
}

fn removed(text: &str, path: &[String]) -> Option<String> {
    let sections = sections(text)?;
    let (index, Place::At(pair)) = find(text, &sections, path)? else {
        return None;
    };
    let section = sections.get(index)?;
    let whole = section.pairs.iter().any(|own| own.start == pair.start);
    if !whole {
        return without_member(text, &section.pairs, &pair);
    }
    let until = sections
        .get(index.saturating_add(1))
        .map_or(text.len(), |next| next.start);
    let around = |from: usize, to: usize| Some(text.get(from..to)?.trim().is_empty());
    let named = section.path.as_ref().is_some_and(|path| !path.is_empty());
    let header = text.get(section.start..section.body)?.trim_end();
    if named
        && section.pairs.len() == 1
        && header.ends_with(']')
        && around(section.body, pair.start)?
        && around(pair.end, until)?
    {
        // The header held this key and nothing else: it goes too, with the
        // blank line before it when it was the last.
        let before = text.get(..section.start)?;
        if until < text.len() {
            return replaced(text, section.start, until, "");
        }
        let end = newline(text);
        let gap = format!("{end}{end}");
        let kept = match before.strip_suffix(&gap) {
            Some(kept) => format!("{kept}{end}"),
            None if before == end => String::new(),
            None => before.to_owned(),
        };
        return Some(kept);
    }
    cut(text, pair.start, pair.end)
}

/// `text` without one member of an inline table.
fn without_member(text: &str, pairs: &[Pair], gone: &Pair) -> Option<String> {
    let table = pairs
        .iter()
        .find(|pair| pair.value <= gone.start && gone.end <= pair.end)?;
    let inner = members(text, table.value)?;
    let Some(index) = inner.iter().position(|member| member.start == gone.start) else {
        return without_member(text, &inner, gone);
    };
    if inner.len() == 1 {
        return replaced(text, table.value, table.end, "{}");
    }
    match index.checked_sub(1) {
        Some(before) => replaced(text, inner.get(before)?.end, gone.end, ""),
        None => replaced(text, gone.start, inner.get(1)?.start, ""),
    }
}
