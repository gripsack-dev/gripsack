//! Spec: docs/spec/authoring.md
//!
//! The table an edit targets: its path, its syntax and whether it is written
//! in a form `grip` edits.

use super::emit::uneditable;
use super::scan::Section;
use crate::diag::Report;
use crate::names::EnvName;
use crate::syntax::{Table, Value};

pub(super) fn files_table_path(env: Option<&EnvName>) -> Vec<String> {
    match env {
        None => vec!["files".to_owned()],
        Some(name) => vec![
            "environments".to_owned(),
            name.as_str().to_owned(),
            "files".to_owned(),
        ],
    }
}

pub(super) fn tools_table_path(env: Option<&EnvName>) -> Vec<String> {
    match env {
        None => vec!["tools".to_owned()],
        Some(name) => vec![
            "environments".to_owned(),
            name.as_str().to_owned(),
            "tools".to_owned(),
        ],
    }
}

/// Finds the syntax `Table` for `[tools]` or `[environments.ENV.tools]`,
/// refusing inline tables along the path with `E0706`.
pub(super) fn find_tools_syntax<'a>(
    root: &'a Table,
    env: Option<&EnvName>,
    text: &str,
    header: &str,
    manual: &str,
) -> Result<Option<&'a Table>, Report> {
    find_named_subtable_syntax(root, env, "tools", text, header, manual)
}

pub(super) fn find_named_subtable_syntax<'a>(
    root: &'a Table,
    env: Option<&EnvName>,
    table_key: &str,
    text: &str,
    header: &str,
    manual: &str,
) -> Result<Option<&'a Table>, Report> {
    let mut path: Vec<String> = env
        .into_iter()
        .flat_map(|name| ["environments".to_owned(), name.as_str().to_owned()])
        .collect();
    path.push(table_key.to_owned());
    find_table_syntax(root, &path, text, header, manual)
}

/// Finds the syntax `Table` at `path`, refusing an inline table along it with
/// `E0706`.
pub(super) fn find_table_syntax<'a>(
    root: &'a Table,
    path: &[String],
    text: &str,
    header: &str,
    manual: &str,
) -> Result<Option<&'a Table>, Report> {
    let mut table = root;
    let mut above: Vec<&str> = Vec::new();
    for (left, key) in (1..=path.len()).rev().zip(path) {
        let Some(entry) = table.entries().iter().find(|e| e.key.value == *key) else {
            return Ok(None);
        };
        above.push(key);
        let start = usize::try_from(entry.value.span.start).unwrap_or(0);
        if text.as_bytes().get(start) == Some(&b'{') {
            let shown = if left == 1 {
                key.clone()
            } else {
                above.join(".")
            };
            return Err(Report::one(uneditable(
                header,
                &format!("`{shown}` is written as an inline table"),
                manual,
                Some(entry.value.span),
            )));
        }
        let Value::Table(below) = &entry.value.value else {
            return Ok(None);
        };
        table = below;
    }
    Ok(Some(table))
}

/// Ensures every entry in `table` is either inside `target_section` or its own
/// `[target_path.NAME]` sub-table; refuses dotted-key forms like `tools.bat = ...`.
#[tauten::pure]
pub(super) fn check_table_entries_editable(
    table: &Table,
    target_path: &[String],
    target_section: Option<&Section>,
    sections: &[Section],
    header: &str,
    manual: &str,
) -> Result<(), Report> {
    for entry in table.entries() {
        let sub_path: Vec<String> = target_path
            .iter()
            .cloned()
            .chain(std::iter::once(entry.key.value.clone()))
            .collect();
        let has_sub_header = sections.iter().any(|sec| sec.path == sub_path);
        if has_sub_header {
            continue;
        }
        let key_start = usize::try_from(entry.key.span.start).unwrap_or(0);
        let val_end = usize::try_from(entry.value.span.end).unwrap_or(0);
        let inside = target_section
            .is_some_and(|sec| key_start >= sec.body_start && val_end <= sec.section_end);
        if !inside {
            return Err(Report::one(uneditable(
                header,
                "entries are written with dotted keys instead of a standard table header",
                manual,
                Some(entry.key.span),
            )));
        }
    }
    Ok(())
}
