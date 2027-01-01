//! Spec: docs/spec/authoring.md
//!
//! The lines of one entry of a table of `gripsack.toml`, to be removed.

use super::emit::{format_table_header, uneditable};
use super::scan::{LineInfo, Section, line_end_after_nl, line_start_of, scan_lines, scan_sections};
use super::tables::find_table_syntax;
use crate::diag::Report;
use crate::syntax::{Entry, Table, Value};

/// The file being edited, as text, lines, sections and syntax.
pub(super) struct Document<'a> {
    text: &'a str,
    root: &'a Table,
    lines: Vec<LineInfo>,
    sections: Vec<Section>,
}

impl<'a> Document<'a> {
    pub(super) fn new(text: &'a str, root: &'a Table) -> Self {
        let lines = scan_lines(text);
        let sections = scan_sections(text, &lines);
        Self {
            text,
            root,
            lines,
            sections,
        }
    }

    /// The lines of `target` in the table `target_path`, to be removed.
    pub(super) fn deletion(
        &self,
        target_path: &[String],
        target: &str,
    ) -> Result<(usize, usize, String), Report> {
        let target_header = format_table_header(target_path);
        let manual = format!("remove `{target}` from {target_header} by hand");
        let table = find_table_syntax(self.root, target_path, self.text, &target_header, &manual)?
            .ok_or_else(|| {
                Report::one(uneditable(&target_header, "table not found", &manual, None))
            })?;
        let entry = table
            .entries()
            .iter()
            .find(|e| e.key.value == target)
            .ok_or_else(|| {
                Report::one(uneditable(&target_header, "entry not found", &manual, None))
            })?;

        let subtable_path: Vec<String> = target_path
            .iter()
            .cloned()
            .chain(std::iter::once(target.to_owned()))
            .collect();
        let subtable_sections: Vec<&Section> = self
            .sections
            .iter()
            .filter(|sec| sec.path == subtable_path)
            .collect();

        if let Some(sub) = subtable_sections.first().copied() {
            if subtable_sections.len() > 1 {
                return Err(Report::one(uneditable(
                    &format_table_header(&subtable_path),
                    "the sub-table appears more than once",
                    &manual,
                    Some(entry.key.span),
                )));
            }
            self.subtable(sub, &subtable_path, entry, &manual)
        } else {
            self.entry_line(target_path, entry, &manual)
        }
    }

    /// Removing an entry written as `[TABLE.NAME]`.
    fn subtable(
        &self,
        sub: &Section,
        subtable_path: &[String],
        entry: &Entry,
        manual: &str,
    ) -> Result<(usize, usize, String), Report> {
        // The sub-tables directly after it are its own, as `[tools.NAME.url]` is.
        let mut del_end = sub.section_end;
        let mut next_idx = sub.index.saturating_add(1);
        while let Some(next_sec) = self.sections.get(next_idx) {
            if next_sec.path.starts_with(subtable_path) {
                del_end = next_sec.section_end;
                next_idx = next_idx.saturating_add(1);
            } else {
                break;
            }
        }
        // If any other section elsewhere also starts with subtable_path, refuse `E0706`.
        if self
            .sections
            .iter()
            .skip(next_idx)
            .any(|sec| sec.path.starts_with(subtable_path))
        {
            return Err(Report::one(uneditable(
                &format_table_header(subtable_path),
                "the sub-table is split across the file",
                manual,
                Some(entry.key.span),
            )));
        }
        Ok((sub.header_start, del_end, String::new()))
    }

    /// Removing a direct key-value entry of the table.
    fn entry_line(
        &self,
        target_path: &[String],
        entry: &Entry,
        manual: &str,
    ) -> Result<(usize, usize, String), Report> {
        let target_header = format_table_header(target_path);
        let refuse = |why: &str| {
            Report::one(uneditable(
                &target_header,
                why,
                manual,
                Some(entry.key.span),
            ))
        };
        let target_sections: Vec<&Section> = self
            .sections
            .iter()
            .filter(|sec| sec.path == target_path)
            .collect();
        let [sec] = target_sections.as_slice() else {
            return Err(refuse(
                "the entry is not under a single standard table header",
            ));
        };
        let key_start = usize::try_from(entry.key.span.start).unwrap_or(0);
        let val_end = usize::try_from(entry.value.span.end).unwrap_or(0);
        if key_start < sec.body_start || val_end > sec.section_end {
            return Err(refuse(
                "the entry is written with a dotted key outside its table",
            ));
        }
        // Guard against dotted subkeys like `bat.github = "..."` inside `[tools]`.
        if matches!(entry.value.value, Value::Table(_))
            && self
                .text
                .as_bytes()
                .get(usize::try_from(entry.value.span.start).unwrap_or(0))
                != Some(&b'{')
        {
            return Err(refuse("the entry is written with dotted keys"));
        }
        let del_start = line_start_of(&self.lines, key_start);
        let del_end = line_end_after_nl(&self.lines, val_end, self.text.len());
        Ok((del_start, del_end, String::new()))
    }
}
