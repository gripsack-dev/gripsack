//! Spec: docs/spec/patch.md
//!
//! JSON, with the comments and the last comma that editors allow in their
//! settings. The reader keeps where each member is, so a change touches one
//! member.

use super::{Fault, Tree, cut, indent_at, newline, replaced};
use crate::syntax::{Node, Value};
use std::collections::BTreeMap;

/// Deeper than this is refused.
const DEPTH: usize = 128;

/// A value and the bytes it is written in.
#[derive(Debug, Clone)]
struct Item {
    start: usize,
    end: usize,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Object(Vec<Member>),
    /// Anything else, as [`Tree::Leaf`] spells it.
    Leaf(String),
}

#[derive(Debug, Clone)]
struct Member {
    name: String,
    /// Where its name is.
    start: usize,
    value: Item,
}

impl Item {
    fn tree(&self) -> Tree {
        match &self.kind {
            Kind::Leaf(text) => Tree::Leaf(text.clone()),
            Kind::Object(members) => Tree::Table(
                members
                    .iter()
                    .map(|member| (member.name.clone(), member.value.tree()))
                    .collect(),
            ),
        }
    }

    fn literal(&self) -> String {
        match &self.kind {
            Kind::Leaf(text) => text.clone(),
            Kind::Object(_) => self.tree().literal(super::Format::Json),
        }
    }
}

pub(super) fn read(text: &str) -> Result<Tree, Fault> {
    if text.trim().is_empty() {
        return Ok(Tree::empty());
    }
    parse(text).map(|item| item.tree())
}

fn parse(text: &str) -> Result<Item, Fault> {
    let mut reader = Reader { text, at: 0 };
    reader.blanks()?;
    let item = reader.value(0)?;
    reader.blanks()?;
    if reader.at < text.len() {
        return Err(reader.wrong("something follows the value"));
    }
    Ok(item)
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn wrong(&self, what: &str) -> Fault {
        let read = self.text.get(..self.at).unwrap_or(self.text);
        let line = read.matches('\n').count().saturating_add(1);
        Fault::Syntax(format!("line {line}: {what}"))
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.at..).unwrap_or("")
    }

    fn skip(&mut self, bytes: usize) {
        self.at = self.at.saturating_add(bytes);
    }

    fn takes(&mut self, what: char) -> bool {
        let found = self.rest().starts_with(what);
        if found {
            self.skip(what.len_utf8());
        }
        found
    }

    /// Past white space and comments.
    fn blanks(&mut self) -> Result<(), Fault> {
        loop {
            let rest = self.rest();
            let kept = rest.trim_start_matches([' ', '\t', '\r', '\n', '\u{feff}']);
            self.skip(rest.len().saturating_sub(kept.len()));
            if kept.starts_with("//") {
                self.skip(kept.find('\n').unwrap_or(kept.len()));
            } else if kept.starts_with("/*") {
                let Some(end) = kept.find("*/") else {
                    return Err(self.wrong("a comment has no end"));
                };
                self.skip(end.saturating_add(2));
            } else {
                return Ok(());
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Item, Fault> {
        if depth > DEPTH {
            return Err(self.wrong("the values are nested too deeply"));
        }
        let start = self.at;
        let kind = match self.rest().chars().next() {
            Some('{') => self.members(depth)?,
            Some('[') => self.array(depth)?,
            Some('"') => Kind::Leaf(quoted(&self.string()?)),
            Some(_) => self.word()?,
            None => return Err(self.wrong("a value is missing")),
        };
        Ok(Item {
            start,
            end: self.at,
            kind,
        })
    }

    fn members(&mut self, depth: usize) -> Result<Kind, Fault> {
        self.skip(1);
        let mut members: Vec<Member> = Vec::new();
        loop {
            self.blanks()?;
            if self.takes('}') {
                return Ok(Kind::Object(members));
            }
            let start = self.at;
            if !self.rest().starts_with('"') {
                return Err(self.wrong("expected a name in quotes or `}`"));
            }
            let name = self.string()?;
            if members.iter().any(|member| member.name == name) {
                return Err(self.wrong(&format!("`{name}` is there twice")));
            }
            self.blanks()?;
            if !self.takes(':') {
                return Err(self.wrong("expected `:` after a name"));
            }
            self.blanks()?;
            let value = self.value(depth.saturating_add(1))?;
            members.push(Member { name, start, value });
            self.blanks()?;
            if !self.takes(',') && !self.rest().starts_with('}') {
                return Err(self.wrong("expected `,` or `}` after a value"));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Kind, Fault> {
        self.skip(1);
        let mut items = Vec::new();
        loop {
            self.blanks()?;
            if self.takes(']') {
                return Ok(Kind::Leaf(format!("[{}]", items.join(", "))));
            }
            items.push(self.value(depth.saturating_add(1))?.literal());
            self.blanks()?;
            if !self.takes(',') && !self.rest().starts_with(']') {
                return Err(self.wrong("expected `,` or `]` after a value"));
            }
        }
    }

    /// `true`, `false`, `null` or a number, as written.
    fn word(&mut self) -> Result<Kind, Fault> {
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.')))
            .unwrap_or(rest.len());
        let word = rest.get(..end).unwrap_or("");
        if !matches!(word, "true" | "false" | "null") && !number(word) {
            return Err(self.wrong("expected a value"));
        }
        self.skip(end);
        Ok(Kind::Leaf(word.to_owned()))
    }

    fn string(&mut self) -> Result<String, Fault> {
        self.skip(1);
        let mut out = String::new();
        loop {
            let Some(c) = self.rest().chars().next() else {
                return Err(self.wrong("a string has no end"));
            };
            self.skip(c.len_utf8());
            match c {
                '"' => return Ok(out),
                '\\' => out.push(self.escape()?),
                c if u32::from(c) < 0x20 => {
                    return Err(self.wrong("a string holds a control character"));
                }
                c => out.push(c),
            }
        }
    }

    fn escape(&mut self) -> Result<char, Fault> {
        let Some(c) = self.rest().chars().next() else {
            return Err(self.wrong("a string has no end"));
        };
        self.skip(c.len_utf8());
        Ok(match c {
            '"' | '\\' | '/' => c,
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => self.unicode()?,
            _ => return Err(self.wrong("a string has an unknown escape")),
        })
    }

    fn unicode(&mut self) -> Result<char, Fault> {
        let high = self.unit()?;
        let mut units = vec![high];
        if (0xd800..0xdc00).contains(&high) && self.rest().starts_with("\\u") {
            self.skip(2);
            units.push(self.unit()?);
        }
        let mut decoded = char::decode_utf16(units);
        match (decoded.next(), decoded.next()) {
            (Some(Ok(c)), None) => Ok(c),
            _ => Err(self.wrong("a string has half a character")),
        }
    }

    fn unit(&mut self) -> Result<u16, Fault> {
        let digits = self.rest().get(..4).unwrap_or("");
        let hex = digits.bytes().all(|b| b.is_ascii_hexdigit());
        match u16::from_str_radix(digits, 16) {
            Ok(unit) if hex => {
                self.skip(4);
                Ok(unit)
            }
            _ => Err(self.wrong("a string has an unknown escape")),
        }
    }
}

/// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`
fn number(word: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let word = word.strip_prefix('-').unwrap_or(word);
    let (word, exponent) = match word.split_once(['e', 'E']) {
        Some((word, exponent)) => (word, Some(exponent)),
        None => (word, None),
    };
    let (whole, fraction) = match word.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (word, None),
    };
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|text| digits(text.strip_prefix(['+', '-']).unwrap_or(text)))
}

/// A string as JSON writes it.
pub(super) fn quoted(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) fn object(entries: &BTreeMap<String, Tree>) -> String {
    let members: Vec<String> = entries
        .iter()
        .map(|(name, value)| {
            let value = value.literal(super::Format::Json);
            format!("{}: {value}", quoted(name))
        })
        .collect();
    format!("{{{}}}", members.join(", "))
}

/// A value of `gripsack.toml` that is no table.
pub(super) fn spelled(node: &Node) -> Result<String, &'static str> {
    Ok(match &node.value {
        Value::String(text) => quoted(text),
        Value::Boolean(flag) => flag.to_string(),
        Value::Integer(Some(number)) => number.to_string(),
        Value::Integer(None) => return Err("the number does not fit 64 bits"),
        Value::Float(text) => {
            let text = text.replace('_', "");
            let text = text.strip_prefix('+').unwrap_or(&text);
            if !number(text) {
                return Err("JSON has no infinity and no NaN");
            }
            text.to_owned()
        }
        Value::Datetime(_) => {
            return Err("JSON has no dates: write a string");
        }
        Value::Array(items) => {
            let items: Result<Vec<String>, _> = items
                .iter()
                .map(|item| {
                    super::of_toml(super::Format::Json, item)
                        .map(|tree| tree.literal(super::Format::Json))
                })
                .collect();
            format!("[{}]", items?.join(", "))
        }
        Value::Table(_) => return Err("a table is no value"),
    })
}

/// The ways to put `value` at `path`.
pub(super) fn set(text: &str, path: &[String], value: &str) -> Vec<String> {
    placed(text, path, value).into_iter().collect()
}

fn placed(text: &str, path: &[String], value: &str) -> Option<String> {
    if text.trim().is_empty() {
        let end = newline(text);
        return placed(&format!("{{{end}}}{end}"), path, value);
    }
    let mut at = parse(text).ok()?;
    let mut rest = path;
    while let Some((name, below)) = rest.split_first() {
        let Kind::Object(members) = &at.kind else {
            return None;
        };
        match members.iter().find(|member| member.name == *name) {
            Some(member) => {
                at = member.value.clone();
                rest = below;
            }
            None => {
                let value = below.iter().rev().fold(value.to_owned(), |value, name| {
                    format!("{{{}: {value}}}", quoted(name))
                });
                return insert(text, &at, members, &format!("{}: {value}", quoted(name)));
            }
        }
    }
    replaced(text, at.start, at.end, value)
}

/// `text` with one more member at the end of an object.
fn insert(text: &str, object: &Item, members: &[Member], member: &str) -> Option<String> {
    let end = newline(text);
    let open = object.start.saturating_add(1);
    let Some(last) = members.last() else {
        let inside = text.get(open..object.end.checked_sub(1)?)?;
        let outer = indent_at(text, object.start);
        let close = if inside.contains('\n') {
            String::new()
        } else {
            format!("{end}{outer}")
        };
        let new = format!("{end}{outer}  {member}{close}");
        return replaced(text, open, open, &new);
    };
    let first = members.first()?;
    let between = text.get(open..first.start)?;
    let gap = if between.contains('\n') {
        format!("{end}{}", indent_at(text, first.start))
    } else {
        " ".to_owned()
    };
    match comma(text, last.value.end) {
        // A comma after the last member stays the way of the file.
        Some(comma) => replaced(text, comma, comma, &format!("{gap}{member},")),
        None => replaced(
            text,
            last.value.end,
            last.value.end,
            &format!(",{gap}{member}"),
        ),
    }
}

/// Where the comma after a value that ends at `at` ends.
fn comma(text: &str, at: usize) -> Option<usize> {
    let mut reader = Reader { text, at };
    reader.blanks().ok()?;
    reader.takes(',').then_some(reader.at)
}

/// The ways to take the member at `path` away, and the objects above it that
/// then hold nothing at all.
pub(super) fn unset(text: &str, path: &[String]) -> Vec<String> {
    removed(text, path).into_iter().collect()
}

fn removed(text: &str, path: &[String]) -> Option<String> {
    let mut at = parse(text).ok()?;
    let mut above: Vec<(Vec<Member>, usize)> = Vec::new();
    for name in path {
        let Kind::Object(members) = at.kind else {
            return None;
        };
        let index = members.iter().position(|member| member.name == *name)?;
        at = members.get(index)?.value.clone();
        above.push((members, index));
    }
    let (mut members, mut index) = above.pop()?;
    while let Some((outer, at)) = above.pop() {
        let object = &outer.get(at)?.value;
        let inside = text.get(object.start.saturating_add(1)..object.end.checked_sub(1)?)?;
        let member = members.get(index)?;
        let own = text.get(member.start..member.value.end)?;
        if members.len() > 1 || inside.trim().trim_end_matches(',').trim_end() != own {
            break;
        }
        (members, index) = (outer, at);
    }
    let member = members.get(index)?;
    let (start, end) = (member.start, member.value.end);
    match (comma(text, end), index.checked_sub(1)) {
        // The comma after it goes with it.
        (Some(comma), _) => {
            let end = if text.get(comma..)?.starts_with(' ') {
                comma.saturating_add(1)
            } else {
                comma
            };
            if text.get(member.value.end..comma)? != "," {
                let text = replaced(text, comma.checked_sub(1)?, comma, "")?;
                return cut(&text, start, member.value.end);
            }
            cut(text, start, end)
        }
        // The last one takes the comma before it.
        (None, Some(before)) => {
            let before = members.get(before)?.value.end;
            let comma = comma(text, before)?;
            let blanks = text.get(comma..start)?;
            if blanks.trim().is_empty() {
                return replaced(text, comma.checked_sub(1)?, end, "");
            }
            let text = cut(text, start, end)?;
            replaced(&text, comma.checked_sub(1)?, comma, "")
        }
        (None, None) => cut(text, start, end),
    }
}
