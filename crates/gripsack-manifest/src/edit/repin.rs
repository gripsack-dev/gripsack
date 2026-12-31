//! Spec: docs/spec/authoring.md
//!
//! The new version of a tool already declared (`#800`).

use super::ParsedSpec;
use super::emit::{format_key, toml_string, uneditable};
use super::scan::{LineInfo, Section, line_end_after_nl, line_start_of};
use super::splice::{detect_alignment, format_aligned_line, insertion_point};
use crate::diag::Report;
use crate::syntax::{Entry, Value};

#[expect(
    clippy::too_many_arguments,
    reason = "re-pinning handles short strings, inline tables, and sub-tables cleanly in one place"
)]
pub(super) fn build_repin_edit(
    text: &str,
    lines: &[LineInfo],
    sections: &[Section],
    target_path: &[String],
    entry: &Entry,
    spec: &ParsedSpec,
    nl: &str,
    target_header: &str,
) -> Result<Option<(usize, usize, String)>, Report> {
    let manual = format!(
        "{} = {}",
        format_key(spec.name.as_str()),
        toml_string(&spec.short)
    );
    match &entry.value.value {
        Value::String(_) => {
            let start = usize::try_from(entry.value.span.start).unwrap_or(0);
            let end = usize::try_from(entry.value.span.end).unwrap_or(0);
            let replacement = toml_string(&spec.short);
            if text.get(start..end) == Some(replacement.as_str()) {
                Ok(None)
            } else {
                Ok(Some((start, end, replacement)))
            }
        }
        Value::Table(tbl) => {
            let val_start = usize::try_from(entry.value.span.start).unwrap_or(0);
            let val_end = usize::try_from(entry.value.span.end).unwrap_or(0);
            let is_inline = text.as_bytes().get(val_start) == Some(&b'{');
            let existing_ver = tbl.entries().iter().find(|e| e.key.value == "version");
            if is_inline {
                match (&spec.tool.version, existing_ver) {
                    (Some(ver), Some(ver_entry)) => {
                        let start = usize::try_from(ver_entry.value.span.start).unwrap_or(0);
                        let end = usize::try_from(ver_entry.value.span.end).unwrap_or(0);
                        let replacement = toml_string(ver.as_str());
                        if text.get(start..end) == Some(replacement.as_str()) {
                            Ok(None)
                        } else {
                            Ok(Some((start, end, replacement)))
                        }
                    }
                    (Some(ver), None) => {
                        // Insert `, version = "..."` before closing `}`.
                        let close = val_end.saturating_sub(1);
                        let before = text.get(val_start..close).unwrap_or("");
                        let trimmed = before.trim_end();
                        let insert_at = val_start.saturating_add(trimmed.len());
                        let sep = if trimmed.ends_with('{') || trimmed.ends_with(',') {
                            " "
                        } else {
                            ", "
                        };
                        let replacement = format!("{sep}version = {}", toml_string(ver.as_str()));
                        Ok(Some((insert_at, insert_at, replacement)))
                    }
                    (None, None) => Ok(None),
                    (None, Some(ver_entry)) => Err(Report::one(uneditable(
                        target_header,
                        "cannot remove `version` from an inline tool table",
                        &manual,
                        Some(ver_entry.key.span),
                    ))),
                }
            } else {
                // `[tools.NAME]` sub-table.
                let sub_path: Vec<String> = target_path
                    .iter()
                    .cloned()
                    .chain(std::iter::once(spec.name.as_str().to_owned()))
                    .collect();
                let Some(sub) = sections.iter().find(|s| s.path == sub_path) else {
                    return Err(Report::one(uneditable(
                        target_header,
                        "tool is written with dotted keys",
                        &manual,
                        Some(entry.key.span),
                    )));
                };
                match (&spec.tool.version, existing_ver) {
                    (Some(ver), Some(ver_entry)) => {
                        let start = usize::try_from(ver_entry.value.span.start).unwrap_or(0);
                        let end = usize::try_from(ver_entry.value.span.end).unwrap_or(0);
                        let replacement = toml_string(ver.as_str());
                        if text.get(start..end) == Some(replacement.as_str()) {
                            Ok(None)
                        } else {
                            Ok(Some((start, end, replacement)))
                        }
                    }
                    (None, Some(ver_entry)) => {
                        let start = line_start_of(
                            lines,
                            usize::try_from(ver_entry.key.span.start).unwrap_or(0),
                        );
                        let end = line_end_after_nl(
                            lines,
                            usize::try_from(ver_entry.value.span.end).unwrap_or(0),
                            text.len(),
                        );
                        Ok(Some((start, end, String::new())))
                    }
                    (Some(ver), None) => {
                        let (indent, eq_col) = detect_alignment(text, lines, sub, Some(tbl));
                        let line = format_aligned_line(
                            &indent,
                            eq_col,
                            "version",
                            &toml_string(ver.as_str()),
                        );
                        let (at, prefix) = insertion_point(text, lines, sub, Some(tbl), nl);
                        Ok(Some((at, at, format!("{prefix}{line}{nl}"))))
                    }
                    (None, None) => Ok(None),
                }
            }
        }
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float(_)
        | Value::Datetime(_)
        | Value::Array(_) => Err(Report::one(uneditable(
            target_header,
            "unexpected tool declaration shape",
            &manual,
            Some(entry.value.span),
        ))),
    }
}
