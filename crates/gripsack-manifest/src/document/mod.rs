//! Spec: docs/spec/patch.md
//!
//! A file of settings as a document: tables of keys, and leaves. `patch`
//! owns some of the keys; the others are a program's. [`edited`] changes the
//! bytes of the keys it is given and no other byte, whatever comments, order
//! and spacing the file has, and reads its result back: a document with any
//! other difference is refused and never returned.

mod ini;
mod json;
mod toml;

use crate::edit::emit::format_key;
use crate::syntax::{Node, Value};
use std::collections::BTreeMap;

/// How a file of settings is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// JSON; comments and a comma after the last member are read too.
    Json,
    /// TOML.
    Toml,
    /// `key = value` lines under `[section]` lines, as in a Git config file.
    Ini,
}

impl Format {
    /// The word `format` takes.
    pub fn word(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Toml => "toml",
            Format::Ini => "ini",
        }
    }

    /// The format `word` names.
    #[tauten::pure]
    pub fn of_word(word: &str) -> Option<Self> {
        match word {
            "json" => Some(Format::Json),
            "toml" => Some(Format::Toml),
            "ini" => Some(Format::Ini),
            _ => None,
        }
    }

    /// The format of a file of this name, by its extension.
    #[tauten::pure]
    pub fn of_name(name: &str) -> Option<Self> {
        match name.rsplit_once('.')?.1 {
            "json" | "jsonc" => Some(Format::Json),
            "toml" => Some(Format::Toml),
            "ini" => Some(Format::Ini),
            _ => None,
        }
    }
}

/// The names from the root of a document to a key.
pub type KeyPath = Vec<String>;

/// A key path as a message shows it.
#[tauten::pure]
pub fn shown(path: &[String]) -> String {
    let segments: Vec<String> = path.iter().map(|name| format_key(name)).collect();
    segments.join(".")
}

/// A document, or a part of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tree {
    /// Keys, each once.
    Table(BTreeMap<String, Tree>),
    /// Any other value, spelled in the one way this module writes it.
    Leaf(String),
}

/// Why a document cannot be read or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It is not written in its format.
    Syntax(String),
    /// A key is wanted below this one, which holds a value and no keys.
    NotATable(KeyPath),
    /// There is no place for this key that leaves the rest as it is.
    NoPlace(KeyPath),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::Syntax(why) => write!(f, "{why}"),
            Fault::NotATable(path) if path.is_empty() => {
                write!(f, "it is one value and has no keys")
            }
            Fault::NotATable(path) => {
                write!(f, "`{}` holds a value and no keys", shown(path))
            }
            Fault::NoPlace(path) => write!(
                f,
                "`{}` cannot be changed without changing something else",
                shown(path)
            ),
        }
    }
}

/// Whether a key of this path can be owned in `format`.
///
/// # Errors
///
/// Why it cannot.
#[tauten::pure]
pub fn owns(format: Format, path: &[String]) -> Result<(), &'static str> {
    match format {
        Format::Json | Format::Toml => Ok(()),
        Format::Ini => ini::owns(path),
    }
}

/// Whether a file of `format` holds this value in one line.
///
/// # Errors
///
/// Why it does not.
#[tauten::pure]
pub fn holds(format: Format, value: &str) -> Result<(), &'static str> {
    match format {
        Format::Json | Format::Toml => Ok(()),
        Format::Ini => ini::holds(value),
    }
}

/// The keys of a patch that is a file: every value it has.
///
/// # Errors
///
/// Why it is no patch, as a message says it.
#[tauten::pure]
pub fn keys(format: Format, text: &str) -> Result<Vec<(KeyPath, String)>, String> {
    let tree = read(format, text).map_err(|fault| fault.to_string())?;
    let mut keys = Vec::new();
    for (path, value) in tree.leaves() {
        owns(format, &path)
            .and_then(|()| holds(format, value))
            .map_err(|why| format!("`{}` cannot be written: {why}", shown(&path)))?;
        keys.push((path, value.to_owned()));
    }
    if keys.is_empty() || keys.iter().any(|(path, _)| path.is_empty()) {
        return Err("it names no key".to_owned());
    }
    Ok(keys)
}

/// One key and what it is to hold; `None` takes the key away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The key.
    pub path: KeyPath,
    /// Its value, spelled as the format writes it.
    pub value: Option<String>,
}

/// Read a document. An empty text is an empty document.
///
/// # Errors
///
/// `Syntax` for a text that is not in `format`.
#[tauten::pure]
pub fn read(format: Format, text: &str) -> Result<Tree, Fault> {
    match format {
        Format::Json => json::read(text),
        Format::Toml => toml::read(text),
        Format::Ini => ini::read(text),
    }
}

/// `text` with `changes` made one after the other.
///
/// # Errors
///
/// `Syntax` for a text that is not in `format`; `NotATable` and `NoPlace` for
/// a change that cannot be made.
#[tauten::pure]
pub fn edited(format: Format, text: &str, changes: &[Change]) -> Result<String, Fault> {
    let mut text = text.to_owned();
    for change in changes {
        let mut wanted = read(format, &text)?;
        if wanted.get(&change.path)?.map(|tree| tree.literal(format)) == change.value {
            continue;
        }
        let next = match &change.value {
            Some(value) => {
                wanted.set(&change.path, parsed(format, value)?)?;
                match format {
                    Format::Json => json::set(&text, &change.path, value),
                    Format::Toml => toml::set(&text, &change.path, value),
                    Format::Ini => ini::set(&text, &change.path, value),
                }
            }
            None => {
                wanted.remove(&change.path);
                match format {
                    Format::Json => json::unset(&text, &change.path),
                    Format::Toml => toml::unset(&text, &change.path),
                    Format::Ini => ini::unset(&text, &change.path),
                }
            }
        };
        // Only a text that says exactly what is wanted is taken.
        let wanted = wanted.pruned();
        text = next
            .into_iter()
            .find(|text| read(format, text).is_ok_and(|found| found.pruned() == wanted))
            .ok_or_else(|| Fault::NoPlace(change.path.clone()))?;
    }
    Ok(text)
}

/// A value alone, as this module spells it.
fn parsed(format: Format, value: &str) -> Result<Tree, Fault> {
    match format {
        Format::Json => json::read(value),
        Format::Toml => toml::value(value),
        Format::Ini => Ok(Tree::Leaf(value.to_owned())),
    }
}

/// A value of `gripsack.toml` as a document of `format` holds it.
///
/// # Errors
///
/// Why the format has no such value.
#[tauten::pure]
pub fn of_toml(format: Format, node: &Node) -> Result<Tree, &'static str> {
    if let Value::Table(table) = &node.value {
        let entries = table.entries().iter();
        return entries
            .map(|entry| Ok((entry.key.value.clone(), of_toml(format, &entry.value)?)))
            .collect::<Result<_, _>>()
            .map(Tree::Table);
    }
    match format {
        Format::Json => json::spelled(node),
        Format::Toml => toml::spelled(node),
        Format::Ini => ini::spelled(node),
    }
    .map(Tree::Leaf)
}

impl Tree {
    /// An empty document.
    pub fn empty() -> Self {
        Tree::Table(BTreeMap::new())
    }

    /// The value as `format` writes it on one line.
    #[tauten::pure]
    pub fn literal(&self, format: Format) -> String {
        match self {
            Tree::Leaf(text) => text.clone(),
            Tree::Table(entries) => match format {
                Format::Json => json::object(entries),
                Format::Toml | Format::Ini => toml::inline(entries),
            },
        }
    }

    /// What is at `path`, if anything is.
    ///
    /// # Errors
    ///
    /// `NotATable` when a key above it holds a value.
    pub fn get(&self, path: &[String]) -> Result<Option<&Tree>, Fault> {
        let mut at = self;
        for (depth, name) in path.iter().enumerate() {
            let Tree::Table(entries) = at else {
                let above = path.get(..depth).unwrap_or(path);
                return Err(Fault::NotATable(above.to_vec()));
            };
            match entries.get(name) {
                Some(found) => at = found,
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    /// Put `value` at `path`, with the tables above it.
    ///
    /// # Errors
    ///
    /// `NotATable` when a key above it holds a value.
    pub fn set(&mut self, path: &[String], value: Tree) -> Result<(), Fault> {
        let mut at = self;
        for (depth, name) in path.iter().enumerate() {
            let Tree::Table(entries) = at else {
                let above = path.get(..depth).unwrap_or(path);
                return Err(Fault::NotATable(above.to_vec()));
            };
            at = entries.entry(name.clone()).or_insert_with(Tree::empty);
        }
        *at = value;
        Ok(())
    }

    /// Take away what is at `path`, if anything is.
    pub fn remove(&mut self, path: &[String]) {
        let Some((last, above)) = path.split_last() else {
            return;
        };
        let mut at = self;
        for name in above {
            let Tree::Table(entries) = at else { return };
            let Some(found) = entries.get_mut(name) else {
                return;
            };
            at = found;
        }
        if let Tree::Table(entries) = at {
            entries.remove(last);
        }
    }

    /// The document without tables that hold nothing: whether one is written
    /// down is no difference.
    #[tauten::pure]
    pub fn pruned(&self) -> Tree {
        match self {
            Tree::Leaf(text) => Tree::Leaf(text.clone()),
            Tree::Table(entries) => Tree::Table(
                entries
                    .iter()
                    .map(|(name, below)| (name.clone(), below.pruned()))
                    .filter(|(_, below)| *below != Tree::empty())
                    .collect(),
            ),
        }
    }

    /// Every value with its path: a table is taken apart, and a leaf is not.
    #[tauten::pure]
    pub fn leaves(&self) -> Vec<(KeyPath, &str)> {
        match self {
            Tree::Leaf(text) => vec![(Vec::new(), text.as_str())],
            Tree::Table(entries) => {
                let below = entries.iter().flat_map(|(name, below)| {
                    below.leaves().into_iter().map(|(mut path, text)| {
                        path.insert(0, name.clone());
                        (path, text)
                    })
                });
                below.collect()
            }
        }
    }
}

/// `text` without the bytes from `start` to `end`, and without the line they
/// were on when nothing else is on it.
fn cut(text: &str, start: usize, end: usize) -> Option<String> {
    let before = text.get(..start)?;
    let after = text.get(end..)?;
    let line = before.rfind('\n').map_or(0, |at| at.saturating_add(1));
    let alone = before.get(line..)?.trim().is_empty();
    let rest = after.find('\n').map(|at| at.saturating_add(1));
    let tail = after.get(..rest.unwrap_or(after.len()))?;
    if alone && tail.trim().is_empty() {
        let after = after.get(tail.len()..)?;
        return Some(format!("{}{after}", before.get(..line)?));
    }
    Some(format!("{before}{after}"))
}

/// `text` with `new` in place of the bytes from `start` to `end`.
fn replaced(text: &str, start: usize, end: usize, new: &str) -> Option<String> {
    Some(format!("{}{new}{}", text.get(..start)?, text.get(end..)?))
}

/// How the text ends its lines.
fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// The blanks a line begins with.
fn indent(line: &str) -> &str {
    let kept = line.trim_start_matches([' ', '\t']);
    let blanks = line.len().saturating_sub(kept.len());
    line.get(..blanks).unwrap_or("")
}

/// The blanks before `at` on its line, when nothing else is.
fn indent_at(text: &str, at: usize) -> &str {
    let before = text.get(..at).unwrap_or("");
    let line = before.rsplit('\n').next().unwrap_or("");
    indent(line)
}
