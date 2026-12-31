//! Spec: docs/spec/authoring.md
//!
//! A single-line `[a.b.c]` table header and its dotted key.

/// Parses a single-line `[a.b.c]` TOML table header (returning `None` for `[[...]]`
/// or non-header lines).
#[tauten::pure]
pub(crate) fn parse_table_header(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('[') || trimmed.starts_with("[[") {
        return None;
    }
    // Find the closing `]` outside quotes.
    let bytes = trimmed.as_bytes();
    let mut i = 1usize;
    let mut in_basic = false;
    let mut in_literal = false;
    let mut close = None;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(0);
        if in_basic {
            if b == b'\\' {
                i = i.saturating_add(2);
                continue;
            }
            if b == b'"' {
                in_basic = false;
            }
        } else if in_literal {
            if b == b'\'' {
                in_literal = false;
            }
        } else if b == b'"' {
            in_basic = true;
        } else if b == b'\'' {
            in_literal = true;
        } else if b == b']' {
            close = Some(i);
            break;
        } else if b == b'#' {
            return None;
        }
        i = i.saturating_add(1);
    }
    let close = close?;
    let trailing = trimmed.get(close.saturating_add(1)..).unwrap_or("").trim();
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    let inner = trimmed.get(1..close)?;
    dotted_key(inner)
}

/// The names of a dotted key.
#[tauten::pure]
pub(crate) fn dotted_key(inner: &str) -> Option<Vec<String>> {
    let bytes = inner.as_bytes();
    let mut parts = Vec::new();
    let mut i = 0usize;
    loop {
        i = after_blanks(bytes, i);
        if i >= bytes.len() {
            return None;
        }
        let b = bytes.get(i).copied().unwrap_or(0);
        let (segment, after) = if b == b'"' {
            basic_segment(inner, i)?
        } else if b == b'\'' {
            literal_segment(inner, i)?
        } else {
            bare_segment(inner, i)?
        };
        parts.push(segment);
        i = after_blanks(bytes, after);
        if i >= bytes.len() {
            break;
        }
        if bytes.get(i) != Some(&b'.') {
            return None;
        }
        i = i.saturating_add(1);
    }
    (!parts.is_empty()).then_some(parts)
}

fn after_blanks(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i = i.saturating_add(1);
    }
    i
}

/// The quoted segment that opens at `i`, and where what follows it begins.
fn basic_segment(inner: &str, mut i: usize) -> Option<(String, usize)> {
    let bytes = inner.as_bytes();
    i = i.saturating_add(1);
    let mut s = String::new();
    while i < bytes.len() {
        let c = bytes.get(i).copied().unwrap_or(0);
        if c == b'\\' {
            i = i.saturating_add(1);
            let esc = bytes.get(i).copied()?;
            s.push(char::from(esc));
            i = i.saturating_add(1);
        } else if c == b'"' {
            return Some((s, i.saturating_add(1)));
        } else {
            let ch = inner.get(i..)?.chars().next()?;
            s.push(ch);
            i = i.saturating_add(ch.len_utf8());
        }
    }
    None
}

/// As [`basic_segment`], for a `'…'` segment.
fn literal_segment(inner: &str, mut i: usize) -> Option<(String, usize)> {
    let bytes = inner.as_bytes();
    i = i.saturating_add(1);
    let start = i;
    while i < bytes.len() && bytes.get(i) != Some(&b'\'') {
        i = i.saturating_add(1);
    }
    if bytes.get(i) != Some(&b'\'') {
        return None;
    }
    let s = inner.get(start..i)?.to_owned();
    Some((s, i.saturating_add(1)))
}

/// As [`basic_segment`], for a bare segment.
fn bare_segment(inner: &str, mut i: usize) -> Option<(String, usize)> {
    let bytes = inner.as_bytes();
    let start = i;
    while i < bytes.len() && !matches!(bytes.get(i), Some(b' ' | b'\t' | b'.')) {
        i = i.saturating_add(1);
    }
    let s = inner.get(start..i)?;
    if s.is_empty() {
        return None;
    }
    Some((s.to_owned(), i))
}
