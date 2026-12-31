//! Spec: docs/spec/patch.md
//!
//! `key = value` lines under `[section]` lines. No two programs agree on
//! quotes, comments after a value or repeated keys, so this module has no
//! opinion on them: a value is the text after the separator, and a key that
//! one line does not hold is read and never changed.

use super::{Fault, Tree, cut, indent, newline, replaced};
use crate::syntax::{Node, Value};
use std::collections::BTreeMap;

struct Pair {
    section: Option<String>,
    key: String,
    start: usize,
    /// Where the value is; one of more than one line holds a line break.
    value: usize,
    end: usize,
    text: String,
}

/// One line without its line break, and where it begins.
fn lines(text: &str) -> Vec<(usize, &str)> {
    let mut at = 0usize;
    text.split_inclusive('\n')
        .map(|line| {
            let start = at;
            at = at.saturating_add(line.len());
            (start, line.trim_end_matches(['\n', '\r']))
        })
        .collect()
}

/// The name in a `[section]` line.
fn header(line: &str) -> Option<&str> {
    let inner = line.trim().strip_prefix('[')?;
    let (name, _) = inner.rsplit_once(']')?;
    Some(name.trim())
}

fn pairs(text: &str) -> Vec<Pair> {
    let mut out: Vec<Pair> = Vec::new();
    let mut section: Option<String> = None;
    // The key of the line above goes on: `\` at its end.
    let mut open = false;
    for (start, line) in lines(text) {
        let shown = line.trim();
        if open && let Some(last) = out.last_mut() {
            last.text = format!("{}\n{shown}", last.text);
            last.end = start.saturating_add(line.trim_end().len());
            open = shown.ends_with('\\');
            continue;
        }
        let shown = shown.trim_start_matches('\u{feff}');
        if shown.is_empty() || shown.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = header(shown) {
            section = Some(name.to_owned());
            continue;
        }
        let start = start.saturating_add(line.find(shown).unwrap_or(0));
        let end = start.saturating_add(shown.len());
        let (key, value) = match shown.split_once(['=', ':']) {
            Some((key, value)) => (key.trim(), Some(value.trim())),
            None => (shown, None),
        };
        open = shown.ends_with('\\');
        out.push(Pair {
            section: section.clone(),
            key: key.to_owned(),
            start,
            value: end.saturating_sub(value.map_or(0, str::len)),
            end,
            // A key without a separator is no key with an empty value.
            text: value.map_or_else(|| "\n".to_owned(), str::to_owned),
        });
    }
    out
}

pub(super) fn read(text: &str) -> Result<Tree, Fault> {
    let mut root: BTreeMap<String, Tree> = BTreeMap::new();
    for pair in pairs(text) {
        let entries = match &pair.section {
            None => &mut root,
            Some(name) => match root.entry(name.clone()).or_insert_with(Tree::empty) {
                Tree::Table(entries) => entries,
                Tree::Leaf(_) => {
                    let what = format!("`{name}` is a key and a section");
                    return Err(Fault::Syntax(what));
                }
            },
        };
        match entries.get_mut(&pair.key) {
            Some(Tree::Leaf(text)) => *text = format!("{text}\n{}", pair.text),
            Some(Tree::Table(_)) => {
                let what = format!("`{}` is a key and a section", pair.key);
                return Err(Fault::Syntax(what));
            }
            None => {
                entries.insert(pair.key, Tree::Leaf(pair.text));
            }
        }
    }
    Ok(Tree::Table(root))
}

/// A value one line holds as it is.
pub(super) fn holds(value: &str) -> Result<(), &'static str> {
    if value.contains(['\n', '\r']) {
        Err("a value of INI is one line")
    } else if value.trim() != value {
        Err("INI drops blanks around a value: put quotes in the string")
    } else if value.ends_with('\\') {
        Err("a `\\` at the end joins two lines")
    } else {
        Ok(())
    }
}

/// A path one line under one header is read back as.
pub(super) fn owns(path: &[String]) -> Result<(), &'static str> {
    let Some((section, key)) = split(path) else {
        return Err("INI has sections and keys, and nothing below them");
    };
    let line = |name: &str| !name.is_empty() && name.trim() == name && !name.contains(['\n', '\r']);
    if !line(key) || key.contains(['=', ':']) || key.starts_with(['#', ';', '[']) {
        return Err("a key of INI is one line before a `=`");
    }
    match section {
        Some(section) if !line(section) => Err("a section of INI is one line"),
        Some(_) | None => Ok(()),
    }
}

/// A value of `gripsack.toml` that is no table.
pub(super) fn spelled(node: &Node) -> Result<String, &'static str> {
    match &node.value {
        Value::String(text) => holds(text).map(|()| text.clone()),
        Value::Boolean(flag) => Ok(flag.to_string()),
        Value::Integer(Some(number)) => Ok(number.to_string()),
        Value::Integer(None) => Err("the number does not fit 64 bits"),
        Value::Float(text) | Value::Datetime(text) => Ok(text.clone()),
        Value::Array(_) => Err("INI has no arrays: write the text the program reads"),
        Value::Table(_) => Err("a table is no value"),
    }
}

fn split(path: &[String]) -> Option<(Option<&str>, &str)> {
    match path {
        [key] => Some((None, key)),
        [section, key] => Some((Some(section), key)),
        _ => None,
    }
}

fn found(text: &str, path: &[String]) -> Option<Pair> {
    let (section, key) = split(path)?;
    pairs(text)
        .into_iter()
        .find(|pair| pair.section.as_deref() == section && pair.key == key)
}

/// The ways to put `value` at `path`.
pub(super) fn set(text: &str, path: &[String], value: &str) -> Vec<String> {
    match found(text, path) {
        Some(pair) => {
            let key = text.get(pair.start..pair.value).unwrap_or("");
            let gap = if key.ends_with(['=', ':']) && key.contains([' ', '\t']) {
                " "
            } else {
                ""
            };
            replaced(text, pair.value, pair.end, &format!("{gap}{value}"))
        }
        None => added(text, path, value),
    }
    .into_iter()
    .collect()
}

fn added(text: &str, path: &[String], value: &str) -> Option<String> {
    let (section, key) = split(path)?;
    let end = newline(text);
    let own = pairs(text)
        .into_iter()
        .rfind(|pair| pair.section.as_deref() == section);
    if let Some(last) = own {
        // As the line above it is written.
        let line = text.get(..last.start)?.rsplit('\n').next()?;
        let blanks = indent(line);
        let sign = if text.get(last.start..last.end)?.contains(" =") || last.text == "\n" {
            " = "
        } else {
            "="
        };
        let new = format!("{end}{blanks}{key}{sign}{value}");
        return replaced(text, last.end, last.end, &new);
    }
    let Some(section) = section else {
        // Before the first section.
        return Some(format!("{key} = {value}{end}{text}"));
    };
    let empty = lines(text)
        .into_iter()
        .rfind(|(_, line)| header(line) == Some(section));
    if let Some((start, line)) = empty {
        let at = start.saturating_add(line.len());
        return replaced(text, at, at, &format!("{end}{key} = {value}"));
    }
    let gap = match text {
        "" => String::new(),
        text if text.ends_with('\n') => end.to_owned(),
        _ => format!("{end}{end}"),
    };
    Some(format!("{text}{gap}[{section}]{end}{key} = {value}{end}"))
}

/// The ways to take the key at `path` away.
pub(super) fn unset(text: &str, path: &[String]) -> Vec<String> {
    removed(text, path).into_iter().collect()
}

fn removed(text: &str, path: &[String]) -> Option<String> {
    let pair = found(text, path)?;
    let text = cut(text, pair.start, pair.end)?;
    // A section at the end that held this key and nothing else goes too.
    let Some(section) = pair.section else {
        return Some(text);
    };
    let last = lines(&text)
        .into_iter()
        .rfind(|(_, line)| !line.trim().is_empty());
    match last {
        Some((start, line)) if header(line) == Some(&section) && start < pair.start => {
            let end = newline(&text);
            let before = text.get(..start)?;
            let gap = format!("{end}{end}");
            Some(match before.strip_suffix(&gap) {
                Some(kept) => format!("{kept}{end}"),
                None => before.to_owned(),
            })
        }
        _ => Some(text),
    }
}
