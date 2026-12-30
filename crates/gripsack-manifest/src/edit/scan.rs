//! Spec: docs/spec/authoring.md
//!
//! The lines of a document, which of them lie inside a multi-line string, and
//! its table sections.

use super::header::parse_table_header;

#[derive(Debug, Clone, Copy)]
pub(super) struct LineInfo {
    /// Byte offset of the first byte of the line.
    pub(super) start: usize,
    /// Byte offset after the line's text (before `\r\n` or `\n`).
    pub(super) text_end: usize,
    /// Byte offset after the line's newline (or `text.len()` on the last line).
    pub(super) end: usize,
    /// Whether this line starts inside a multi-line TOML string (`"""` or `'''`).
    pub(super) in_multiline_string: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Section {
    pub(super) index: usize,
    pub(super) path: Vec<String>,
    pub(super) header_line: usize,
    pub(super) header_start: usize,
    /// Byte offset right after the header line's newline.
    pub(super) body_start: usize,
    /// Line index of the next section header (or `lines.len()`).
    pub(super) end_line: usize,
    /// Byte offset of the next section header (or `text.len()`).
    pub(super) section_end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MultiState {
    None,
    Basic,
    Literal,
}

#[tauten::pure]
pub(super) fn scan_lines(text: &str) -> Vec<LineInfo> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut state = MultiState::None;
    let mut pos = 0usize;
    while pos < bytes.len() {
        let start = pos;
        let in_multiline = state != MultiState::None;
        let mut nl_pos = pos;
        while nl_pos < bytes.len() && bytes.get(nl_pos) != Some(&b'\n') {
            nl_pos = nl_pos.saturating_add(1);
        }
        let text_end = if nl_pos > start && bytes.get(nl_pos.saturating_sub(1)) == Some(&b'\r') {
            nl_pos.saturating_sub(1)
        } else {
            nl_pos
        };
        let end = if nl_pos < bytes.len() {
            nl_pos.saturating_add(1)
        } else {
            bytes.len()
        };
        if let Some(slice) = bytes.get(start..text_end) {
            state = advance_multiline_state(state, slice);
        }
        lines.push(LineInfo {
            start,
            text_end,
            end,
            in_multiline_string: in_multiline,
        });
        pos = end;
    }
    lines
}

fn advance_multiline_state(mut state: MultiState, line: &[u8]) -> MultiState {
    let mut i = 0usize;
    while i < line.len() {
        (state, i) = match state {
            MultiState::None => outside_string(line, i),
            MultiState::Basic => in_multiline_basic(line, i),
            MultiState::Literal => in_multiline_literal(line, i),
        };
    }
    state
}

/// One step outside a multi-line string: the state after it and where the
/// next begins. A comment ends the line.
fn outside_string(line: &[u8], i: usize) -> (MultiState, usize) {
    let b = line.get(i).copied().unwrap_or(0);
    if b == b'#' {
        (MultiState::None, line.len())
    } else if b == b'"' {
        if line.get(i..i.saturating_add(3)) == Some(b"\"\"\"") {
            (MultiState::Basic, i.saturating_add(3))
        } else {
            (MultiState::None, after_basic_string(line, i))
        }
    } else if b == b'\'' {
        if line.get(i..i.saturating_add(3)) == Some(b"'''") {
            (MultiState::Literal, i.saturating_add(3))
        } else {
            (MultiState::None, after_literal_string(line, i))
        }
    } else {
        (MultiState::None, i.saturating_add(1))
    }
}

/// Where the single-line basic string that opens at `i` ends.
fn after_basic_string(line: &[u8], mut i: usize) -> usize {
    i = i.saturating_add(1);
    while i < line.len() {
        let c = line.get(i).copied().unwrap_or(0);
        if c == b'\\' {
            i = i.saturating_add(2);
        } else if c == b'"' {
            i = i.saturating_add(1);
            break;
        } else {
            i = i.saturating_add(1);
        }
    }
    i
}

/// Where the single-line literal string that opens at `i` ends.
fn after_literal_string(line: &[u8], mut i: usize) -> usize {
    i = i.saturating_add(1);
    while i < line.len() {
        let c = line.get(i).copied().unwrap_or(0);
        i = i.saturating_add(1);
        if c == b'\'' {
            break;
        }
    }
    i
}

fn in_multiline_basic(line: &[u8], i: usize) -> (MultiState, usize) {
    if line.get(i) == Some(&b'\\') {
        (MultiState::Basic, i.saturating_add(2))
    } else if line.get(i..i.saturating_add(3)) == Some(b"\"\"\"") {
        (MultiState::None, i.saturating_add(3))
    } else {
        (MultiState::Basic, i.saturating_add(1))
    }
}

fn in_multiline_literal(line: &[u8], i: usize) -> (MultiState, usize) {
    if line.get(i..i.saturating_add(3)) == Some(b"'''") {
        (MultiState::None, i.saturating_add(3))
    } else {
        (MultiState::Literal, i.saturating_add(1))
    }
}

#[tauten::pure]
pub(super) fn scan_sections(text: &str, lines: &[LineInfo]) -> Vec<Section> {
    let mut raw: Vec<(Vec<String>, usize, usize, usize)> = Vec::new();
    for (idx, info) in lines.iter().enumerate() {
        if info.in_multiline_string {
            continue;
        }
        let Some(line) = text.get(info.start..info.text_end) else {
            continue;
        };
        if let Some(path) = parse_table_header(line) {
            raw.push((path, idx, info.start, info.end));
        }
    }
    let mut out = Vec::with_capacity(raw.len());
    for (idx, (path, header_line, header_start, body_start)) in raw.iter().enumerate() {
        let (end_line, section_end) = match raw.get(idx.saturating_add(1)) {
            Some((_, next_line, next_start, _)) => (*next_line, *next_start),
            None => (lines.len(), text.len()),
        };
        out.push(Section {
            index: idx,
            path: path.clone(),
            header_line: *header_line,
            header_start: *header_start,
            body_start: *body_start,
            end_line,
            section_end,
        });
    }
    out
}

pub(super) fn line_index_of(lines: &[LineInfo], byte_offset: usize) -> usize {
    for (idx, info) in lines.iter().enumerate() {
        if byte_offset < info.end {
            return idx;
        }
    }
    lines.len().saturating_sub(1)
}

pub(super) fn line_start_of(lines: &[LineInfo], byte_offset: usize) -> usize {
    lines
        .get(line_index_of(lines, byte_offset))
        .map_or(0, |info| info.start)
}

pub(super) fn line_end_after_nl(lines: &[LineInfo], byte_offset: usize, total_len: usize) -> usize {
    let target = byte_offset.saturating_sub(1);
    lines
        .get(line_index_of(lines, target))
        .map_or(total_len, |info| info.end)
}

pub(super) fn detect_newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}
