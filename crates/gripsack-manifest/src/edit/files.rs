//! Spec: docs/spec/authoring.md
//!
//! `add_file_rules`: entries of one `files` table.

use super::FileEdit;
use super::emit::{format_table_header, toml_string, uneditable};
use super::scan::{Section, detect_newline, scan_lines, scan_sections};
use super::splice::{apply_edits, detect_alignment, format_aligned_line, insertion_point};
use super::tables::{check_table_entries_editable, files_table_path, find_named_subtable_syntax};
use crate::diag::{Code, Diagnostic, FileCode, FileId, Report, WorkspaceCode};
use crate::names::{Destination, EnvName, RelPath};
use crate::syntax;

/// What [`add_file_rules`] writes for a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileValue {
    /// `"copy"`.
    Copy,
    /// `"seed"`.
    Seed,
    /// `"block"`.
    Block,
    /// `{ patch = "PATH" }`.
    Patch(RelPath),
}

impl FileValue {
    fn toml(&self) -> String {
        match self {
            FileValue::Copy => toml_string("copy"),
            FileValue::Seed => toml_string("seed"),
            FileValue::Block => toml_string("block"),
            FileValue::Patch(path) => format!("{{ patch = {} }}", toml_string(path.as_str())),
        }
    }
}

/// Append `"DESTINATION" = VALUE` entries (such as `"copy"` for
/// `grip adopt --copy`) into `[files]` (`env == None`) or
/// `[environments.ENV.files]`, preserving comments and alignment.
///
/// Entries whose destination already exists in the target table are skipped.
///
/// # Errors
///
/// Reader errors or `E0706` if the target `[files]` table is written in an
/// uneditable form.
pub fn add_file_rules(
    file: FileId,
    text: &str,
    env: Option<&EnvName>,
    entries: &[(Destination, FileValue)],
) -> Result<FileEdit, Report> {
    let old_manifest = crate::read(file, text)?;
    let existing_files = match env {
        None => old_manifest.files(),
        Some(name) => match old_manifest.environments().get(name) {
            Some(environment) => &environment.files,
            None => {
                return Err(Report::one(
                    Diagnostic::new(
                        Code::Workspace(WorkspaceCode::NoSuchEnvironment),
                        format!("unknown environment `{name}`"),
                    )
                    .help("declare `[environments.NAME]` in `gripsack.toml` first"),
                ));
            }
        },
    };
    let pending: Vec<(&Destination, String)> = entries
        .iter()
        .filter(|(dest, _)| !existing_files.contains_key(dest))
        .map(|(dest, value)| (dest, value.toml()))
        .collect();
    if pending.is_empty() {
        return Ok(FileEdit {
            text: text.to_owned(),
            changed: false,
        });
    }

    let root = syntax::parse(file, text).map_err(|diags| {
        Report::new(diags).unwrap_or_else(|| {
            Report::one(Diagnostic::new(
                Code::File(FileCode::TomlSyntax),
                "invalid TOML",
            ))
        })
    })?;
    let lines = scan_lines(text);
    let sections = scan_sections(text, &lines);
    let target_path = files_table_path(env);
    let target_header = format_table_header(&target_path);
    let manual: String = pending
        .iter()
        .map(|(dest, value)| format!("{} = {value}", toml_string(dest.as_str())))
        .collect::<Vec<_>>()
        .join("\n");

    let target_syntax =
        find_named_subtable_syntax(&root, env, "files", text, &target_header, &manual)?;
    let target_sections: Vec<&Section> = sections
        .iter()
        .filter(|sec| sec.path == target_path)
        .collect();
    if target_sections.len() > 1 {
        return Err(Report::one(uneditable(
            &target_header,
            "the table appears more than once",
            &manual,
            None,
        )));
    }
    let target_section = target_sections.first().copied();
    if let Some(table) = target_syntax {
        check_table_entries_editable(
            table,
            &target_path,
            target_section,
            &sections,
            &target_header,
            &manual,
        )?;
    }

    let nl = detect_newline(text);
    let edit = if let Some(sec) = target_section {
        let (indent, eq_col) = detect_alignment(text, &lines, sec, target_syntax);
        let (at, prefix) = insertion_point(text, &lines, sec, target_syntax, nl);
        let mut block = String::from(prefix);
        for (dest, value) in &pending {
            let key = toml_string(dest.as_str());
            block.push_str(&format_aligned_line(&indent, eq_col, &key, value));
            block.push_str(nl);
        }
        (at, at, block)
    } else {
        let mut block = String::new();
        if !text.is_empty() {
            if !text.ends_with('\n') {
                block.push_str(nl);
            }
            if !text.ends_with("\n\n") && !text.ends_with("\r\n\r\n") {
                block.push_str(nl);
            }
        }
        block.push_str(&target_header);
        block.push_str(nl);
        for (dest, value) in &pending {
            block.push_str(&format!("{} = {value}{nl}", toml_string(dest.as_str())));
        }
        (text.len(), text.len(), block)
    };

    let new_text = apply_edits(text, vec![edit])?;
    // Self-check through `crate::read`.
    crate::read(file, &new_text).map_err(|_| {
        Report::one(uneditable(
            &target_header,
            "the edited file failed validation",
            &manual,
            None,
        ))
    })?;
    Ok(FileEdit {
        changed: new_text != text,
        text: new_text,
    })
}
