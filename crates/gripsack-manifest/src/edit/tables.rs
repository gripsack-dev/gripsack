//! Spec: docs/spec/authoring.md
//!
//! The table an edit targets: its path, its syntax and whether it is written
//! in a form `grip` edits.

use super::emit::uneditable;
use super::scan::Section;
use crate::diag::{Report, Span};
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
    let is_inline = |span: Span| -> bool {
        let start = usize::try_from(span.start).unwrap_or(0);
        text.as_bytes().get(start) == Some(&b'{')
    };
    match env {
        None => {
            let Some(entry) = root.entries().iter().find(|e| e.key.value == table_key) else {
                return Ok(None);
            };
            if is_inline(entry.value.span) {
                return Err(Report::one(uneditable(
                    header,
                    &format!("`{table_key}` is written as an inline table"),
                    manual,
                    Some(entry.value.span),
                )));
            }
            match &entry.value.value {
                Value::Table(tbl) => Ok(Some(tbl)),
                Value::String(_)
                | Value::Integer(_)
                | Value::Boolean(_)
                | Value::Float(_)
                | Value::Datetime(_)
                | Value::Array(_) => Ok(None),
            }
        }
        Some(env_name) => {
            let Some(envs_entry) = root
                .entries()
                .iter()
                .find(|e| e.key.value == "environments")
            else {
                return Ok(None);
            };
            if is_inline(envs_entry.value.span) {
                return Err(Report::one(uneditable(
                    header,
                    "`environments` is written as an inline table",
                    manual,
                    Some(envs_entry.value.span),
                )));
            }
            let Value::Table(envs_tbl) = &envs_entry.value.value else {
                return Ok(None);
            };
            let Some(env_entry) = envs_tbl
                .entries()
                .iter()
                .find(|e| e.key.value == env_name.as_str())
            else {
                return Ok(None);
            };
            if is_inline(env_entry.value.span) {
                return Err(Report::one(uneditable(
                    header,
                    &format!("`environments.{env_name}` is written as an inline table"),
                    manual,
                    Some(env_entry.value.span),
                )));
            }
            let Value::Table(env_tbl) = &env_entry.value.value else {
                return Ok(None);
            };
            let Some(sub_entry) = env_tbl.entries().iter().find(|e| e.key.value == table_key)
            else {
                return Ok(None);
            };
            if is_inline(sub_entry.value.span) {
                return Err(Report::one(uneditable(
                    header,
                    &format!("`{table_key}` is written as an inline table"),
                    manual,
                    Some(sub_entry.value.span),
                )));
            }
            match &sub_entry.value.value {
                Value::Table(tbl) => Ok(Some(tbl)),
                Value::String(_)
                | Value::Integer(_)
                | Value::Boolean(_)
                | Value::Float(_)
                | Value::Datetime(_)
                | Value::Array(_) => Ok(None),
            }
        }
    }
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
