//! Spec: docs/spec/authoring.md
//!
//! Where new lines go, how they are aligned, and applying the byte edits.

use super::ParsedSpec;
use super::emit::{format_key, toml_string};
use super::scan::{LineInfo, Section, line_index_of};
use crate::diag::{Code, CommandCode, Diagnostic, Report};
use crate::syntax::Table;

pub(super) fn build_insert_edit(
    text: &str,
    lines: &[LineInfo],
    target_section: Option<&Section>,
    target_syntax: Option<&Table>,
    target_header: &str,
    specs: &[&ParsedSpec],
    nl: &str,
) -> (usize, usize, String) {
    if let Some(sec) = target_section {
        let (indent, eq_col) = detect_alignment(text, lines, sec, target_syntax);
        let (at, prefix) = insertion_point(text, lines, sec, target_syntax, nl);
        let mut block = String::from(prefix);
        for spec in specs {
            let key = format_key(spec.name.as_str());
            let val = toml_string(&spec.short);
            block.push_str(&format_aligned_line(&indent, eq_col, &key, &val));
            block.push_str(nl);
        }
        (at, at, block)
    } else {
        // Append new table at end of file after one empty line.
        let mut block = String::new();
        if !text.is_empty() {
            if !text.ends_with('\n') {
                block.push_str(nl);
            }
            if !text.ends_with("\n\n") && !text.ends_with("\r\n\r\n") {
                block.push_str(nl);
            }
        }
        block.push_str(target_header);
        block.push_str(nl);
        for spec in specs {
            let key = format_key(spec.name.as_str());
            let val = toml_string(&spec.short);
            block.push_str(&format!("{key} = {val}{nl}"));
        }
        (text.len(), text.len(), block)
    }
}

/// Finds the byte offset inside `sec` where new entries should be appended,
/// plus a leading newline if the last line of the file lacked one.
#[tauten::pure]
pub(super) fn insertion_point<'a>(
    text: &str,
    lines: &[LineInfo],
    sec: &Section,
    table: Option<&Table>,
    nl: &'a str,
) -> (usize, &'a str) {
    // Find the last entry in `table` that lies directly inside `sec`.
    let last_entry_end = table.and_then(|tbl| {
        tbl.entries()
            .iter()
            .filter_map(|e| {
                let start = usize::try_from(e.key.span.start).ok()?;
                let end = usize::try_from(e.value.span.end).ok()?;
                (start >= sec.body_start && end <= sec.section_end).then_some(end)
            })
            .max()
    });
    let target_line = match last_entry_end {
        Some(end) => line_index_of(lines, end.saturating_sub(1)),
        None => {
            // Empty section: advance over contiguous comment lines immediately
            // below the header (e.g., `grip init`'s starter file), stopping at
            // the first blank line.
            let mut last = sec.header_line;
            let mut idx = sec.header_line.saturating_add(1);
            while idx < sec.end_line {
                let Some(info) = lines.get(idx) else {
                    break;
                };
                let slice = text.get(info.start..info.text_end).unwrap_or("");
                if slice.trim().is_empty() {
                    break;
                }
                last = idx;
                idx = idx.saturating_add(1);
            }
            last
        }
    };
    let Some(info) = lines.get(target_line) else {
        return (
            text.len(),
            if text.ends_with('\n') || text.is_empty() {
                ""
            } else {
                nl
            },
        );
    };
    let needs_nl = info.end == info.text_end;
    (info.end, if needs_nl { nl } else { "" })
}

/// Detects shared leading indentation and `=` column alignment of direct entries
/// in `sec`. Returns `(indent, Some(eq_col))` when all direct entries share one
/// `=` column (and either there are 2+ entries or the single entry has padded
/// spaces before `=`).
pub(super) fn detect_alignment(
    text: &str,
    lines: &[LineInfo],
    sec: &Section,
    table: Option<&Table>,
) -> (String, Option<usize>) {
    let Some(tbl) = table else {
        return (String::new(), None);
    };
    let mut indents: Vec<&str> = Vec::new();
    let mut eq_cols: Vec<(usize, usize)> = Vec::new(); // (eq_col, spaces_before_eq)
    for entry in tbl.entries() {
        let key_start = usize::try_from(entry.key.span.start).unwrap_or(0);
        let key_end = usize::try_from(entry.key.span.end).unwrap_or(0);
        let val_end = usize::try_from(entry.value.span.end).unwrap_or(0);
        if key_start < sec.body_start || val_end > sec.section_end {
            continue;
        }
        let line_idx = line_index_of(lines, key_start);
        let Some(info) = lines.get(line_idx) else {
            continue;
        };
        let line_str = text.get(info.start..info.text_end).unwrap_or("");
        let rel_key_start = key_start.saturating_sub(info.start);
        let rel_key_end = key_end.saturating_sub(info.start);
        let indent = line_str.get(..rel_key_start).unwrap_or("");
        indents.push(indent);
        if let Some(after_key) = line_str.get(rel_key_end..)
            && let Some(eq_offset) = after_key.find('=')
        {
            let before_eq = after_key.get(..eq_offset).unwrap_or("");
            if before_eq.bytes().all(|b| b == b' ') {
                let col = rel_key_end.saturating_add(eq_offset);
                eq_cols.push((col, before_eq.len()));
            }
        }
    }
    let indent = match indents.first() {
        Some(first) if indents.iter().all(|i| i == first) => (*first).to_owned(),
        _ => String::new(),
    };
    let eq_col = match eq_cols.as_slice() {
        [] => None,
        [(col, spaces)] if *spaces >= 2 => Some(*col),
        [(_col, _)] => None,
        [(first_col, _), rest @ ..] if rest.iter().all(|(c, _)| c == first_col) => Some(*first_col),
        _ => None,
    };
    (indent, eq_col)
}

pub(super) fn format_aligned_line(
    indent: &str,
    eq_col: Option<usize>,
    key: &str,
    value: &str,
) -> String {
    let prefix_len = indent.len().saturating_add(key.len());
    let spaces = match eq_col {
        Some(col) if prefix_len.saturating_add(1) <= col => col.saturating_sub(prefix_len),
        _ => 1,
    };
    let pad = " ".repeat(spaces);
    format!("{indent}{key}{pad}= {value}")
}

#[tauten::pure]
pub(super) fn apply_edits(
    text: &str,
    mut edits: Vec<(usize, usize, String)>,
) -> Result<String, Report> {
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    // Ensure non-overlapping.
    for pair in edits.windows(2) {
        if let [first, second] = pair
            && first.1 > second.0
        {
            return Err(Report::one(Diagnostic::new(
                Code::Command(CommandCode::UneditableTable),
                "cannot apply overlapping edits to `gripsack.toml`",
            )));
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        if start > text.len() || end > text.len() || start > end || cursor > start {
            return Err(Report::one(Diagnostic::new(
                Code::Command(CommandCode::UneditableTable),
                "edit range fell outside `gripsack.toml`",
            )));
        }
        if let Some(chunk) = text.get(cursor..start) {
            out.push_str(chunk);
        }
        out.push_str(&replacement);
        cursor = end;
    }
    if let Some(tail) = text.get(cursor..) {
        out.push_str(tail);
    }
    Ok(out)
}
