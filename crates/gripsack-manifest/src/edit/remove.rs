//! Spec: docs/spec/authoring.md
//!
//! `remove_tools`: the lines of each removed declaration.

use super::RemoveEdit;
use super::document::Document;
use super::references::find_tool_references;
use super::splice::apply_edits;
use super::tables::tools_table_path;
use super::verify::verify_remove_model;
use crate::diag::{Code, CommandCode, Diagnostic, FileCode, FileId, Report, Span, did_you_mean};
use crate::model::Manifest;
use crate::names::{RelPath, ToolName};
use crate::syntax;
use std::collections::{BTreeMap, BTreeSet};

/// Remove the named tools from `gripsack.toml`, wherever each is declared.
///
/// Refuses with `E0704` for undeclared tools, `E0705` if any remaining `[files]`,
/// `[env]`, `[hooks]` (`env`, `inputs`, or `#!/usr/bin/env NAME`), or launcher
/// references a removed tool, and `E0706` if a declaration is in an uneditable form.
///
/// # Errors
///
/// Reader errors, `E0704`, `E0705`, or `E0706`.
pub fn remove_tools(
    file: FileId,
    text: &str,
    names: &[&str],
    hook_first_lines: &BTreeMap<RelPath, Vec<u8>>,
    tool_commands: &BTreeMap<ToolName, Vec<String>>,
) -> Result<RemoveEdit, Report> {
    if names.is_empty() {
        return Err(Report::one(
            Diagnostic::new(
                Code::Command(CommandCode::UnknownToolToRemove),
                "at least one tool name is required",
            )
            .help("run `grip remove NAME`"),
        ));
    }
    let old_manifest = crate::read(file, text)?;
    let root = syntax::parse(file, text).map_err(|diags| {
        Report::new(diags).unwrap_or_else(|| {
            Report::one(Diagnostic::new(
                Code::File(FileCode::TomlSyntax),
                "invalid TOML",
            ))
        })
    })?;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let (ordered_remove, remove_set) = named(&old_manifest, names, &mut diagnostics);

    // Check references to each tool being removed (`E0705`).
    for target in &ordered_remove {
        let refs = find_tool_references(
            &old_manifest,
            target,
            &remove_set,
            hook_first_lines,
            tool_commands,
        );
        diagnostics.extend(still_referenced(target, &refs));
    }

    if let Some(report) = Report::in_order(diagnostics) {
        return Err(report);
    }

    let document = Document::new(text, &root);
    let mut deletions: Vec<(usize, usize, String)> = Vec::new();

    for target in &ordered_remove {
        for declaration in old_manifest.declared() {
            if declaration.name == target {
                deletions.push(
                    document.deletion(&tools_table_path(declaration.layer), target.as_str())?,
                );
            }
        }
    }

    let new_text = apply_edits(text, deletions)?;
    verify_remove_model(file, &old_manifest, &new_text, &remove_set)?;

    Ok(RemoveEdit {
        text: new_text,
        removed: ordered_remove,
    })
}

/// The declared tools among `names`, in the order requested and as a set,
/// with `E0704` for every other name.
fn named(
    old_manifest: &Manifest,
    names: &[&str],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Vec<ToolName>, BTreeSet<ToolName>) {
    let declared_list: Vec<&str> = old_manifest
        .declared()
        .into_iter()
        .map(|declaration| declaration.name.as_str())
        .collect::<BTreeSet<&str>>()
        .into_iter()
        .collect();

    let mut ordered_remove: Vec<ToolName> = Vec::new();
    let mut remove_set: BTreeSet<ToolName> = BTreeSet::new();

    for raw in names {
        let found = ToolName::new(raw)
            .ok()
            .filter(|tn| old_manifest.tool(tn).is_some());
        match found {
            Some(tn) => {
                if remove_set.insert(tn.clone()) {
                    ordered_remove.push(tn);
                }
            }
            None => diagnostics.push(unknown_tool(raw, &declared_list)),
        }
    }
    (ordered_remove, remove_set)
}

fn unknown_tool(raw: &str, declared_list: &[&str]) -> Diagnostic {
    let help = match did_you_mean(raw, declared_list.iter().copied()) {
        Some(suggestion) => format!("did you mean `{suggestion}`?"),
        None if declared_list.is_empty() => "the file declares no tools".to_owned(),
        None => {
            let listed: Vec<String> = declared_list.iter().map(|n| format!("`{n}`")).collect();
            format!("declared tools: {}", listed.join(", "))
        }
    };
    Diagnostic::new(
        Code::Command(CommandCode::UnknownToolToRemove),
        format!("tool `{raw}` is not declared in `gripsack.toml`"),
    )
    .help(help)
}

/// `E0705` with every reference, when there is one.
fn still_referenced(target: &ToolName, refs: &[(Span, String)]) -> Option<Diagnostic> {
    let (first_span, first_label) = refs.first()?;
    let mut diag = Diagnostic::new(
        Code::Command(CommandCode::ToolStillReferenced),
        format!("tool `{target}` is still referenced in `gripsack.toml`"),
    )
    .at(*first_span)
    .label(*first_span, first_label.clone())
    .help(format!(
        "remove those references first, then run `grip remove {target}`"
    ));
    for (span, label) in refs.iter().skip(1) {
        diag = diag.label(*span, label.clone());
    }
    Some(diag)
}
