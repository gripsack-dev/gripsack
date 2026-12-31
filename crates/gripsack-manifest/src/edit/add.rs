//! Spec: docs/spec/authoring.md
//!
//! `add_tools`: new and re-pinned entries of one `tools` table.

use super::emit::{format_key, format_table_header, toml_string, uneditable};
use super::repin::build_repin_edit;
use super::scan::{LineInfo, Section, detect_newline, scan_lines, scan_sections};
use super::splice::{apply_edits, build_insert_edit};
use super::tables::{check_table_entries_editable, find_tools_syntax, tools_table_path};
use super::verify::verify_add_model;
use super::{AddEdit, ParsedSpec, SPEC_HELP};
use crate::diag::{Code, CommandCode, Diagnostic, FileCode, FileId, Report};
use crate::model::Declaration;
use crate::model::Manifest;
use crate::names::{EnvName, ToolName};
use crate::syntax::{self, Table};
use std::collections::BTreeSet;

/// Add or re-pin `specs` in `[tools]` (`env == None`) or `[environments.ENV.tools]`.
///
/// Re-pinning (`#800`): when a spec names a tool already declared in the same
/// target table with the same source (kind and location), its version is updated
/// in place instead of refusing with `E0703`.
///
/// # Errors
///
/// - Any reader diagnostic if `text` is not a valid `gripsack.toml`.
/// - `E0703` if a tool name is repeated or already declared in another environment
///   or with a different source.
/// - `E0706` if the target table or entry is written in a form `grip` does not edit.
#[tauten::pure]
pub fn add_tools(
    file: FileId,
    text: &str,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
) -> Result<AddEdit, Report> {
    if specs.is_empty() {
        return Err(Report::one(
            Diagnostic::new(
                Code::Command(CommandCode::InvalidToolSpec),
                "at least one tool specification is required",
            )
            .help(SPEC_HELP),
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
    let Sorted {
        to_insert,
        to_repin,
    } = sort_specs(&old_manifest, env, specs)?;

    let target_path = tools_table_path(env);
    let target_header = format_table_header(&target_path);
    let manual_all = manual_lines(specs);
    let lines = scan_lines(text);
    let sections = scan_sections(text, &lines);
    let target = locate(&root, env, text, &sections, &target_path, &manual_all)?;

    // Collect non-overlapping byte replacements: (start, end, replacement).
    let nl = detect_newline(text);
    let mut edits = repin_edits(
        text,
        &lines,
        &sections,
        &target_path,
        &target,
        &to_repin,
        nl,
    )?;
    let repinned: Vec<ToolName> = to_repin.iter().map(|spec| spec.name.clone()).collect();

    if !to_insert.is_empty() {
        let insert_edit = build_insert_edit(
            text,
            &lines,
            target.section,
            target.syntax,
            &target_header,
            &to_insert,
            nl,
        );
        edits.push(insert_edit);
    }

    let new_text = apply_edits(text, edits)?;
    let changed = new_text != text;
    let created_env = env.is_some_and(|name| !old_manifest.environments().contains_key(name));

    // Self-check (`EDIT-1`): `read` must accept the edited file and produce the exact expected model.
    verify_add_model(
        file,
        &old_manifest,
        &new_text,
        env,
        specs,
        &target_header,
        &manual_all,
    )?;

    Ok(AddEdit {
        text: new_text,
        changed,
        created_env,
        repinned,
    })
}

/// The specs of one invocation: those that are new to the target table and
/// those that re-pin one of its tools.
struct Sorted<'a> {
    to_insert: Vec<&'a ParsedSpec>,
    to_repin: Vec<&'a ParsedSpec>,
}

fn sort_specs<'a>(
    old_manifest: &Manifest,
    env: Option<&EnvName>,
    specs: &'a [ParsedSpec],
) -> Result<Sorted<'a>, Report> {
    // Reject duplicate tool names within the same invocation.
    let mut seen_names: BTreeSet<&ToolName> = BTreeSet::new();
    let mut conflicts: Vec<Diagnostic> = Vec::new();
    for spec in specs {
        if !seen_names.insert(&spec.name) {
            conflicts.push(
                Diagnostic::new(
                    Code::Command(CommandCode::AlreadyDeclared),
                    format!("tool `{}` is listed more than once", spec.name),
                )
                .help("pass each tool once, or give the second one another name with `--name`"),
            );
        }
    }

    let mut to_insert: Vec<&ParsedSpec> = Vec::new();
    let mut to_repin: Vec<&ParsedSpec> = Vec::new();
    for spec in specs {
        let declared: Vec<Declaration<'_>> = old_manifest
            .declared()
            .into_iter()
            .filter(|declaration| *declaration.name == spec.name)
            .collect();
        // Another layer may declare the name for another source; the same
        // source twice says nothing.
        match declared.iter().find(|held| held.layer == env) {
            Some(held) if held.tool.value.source == spec.tool.source => to_repin.push(spec),
            Some(held) => conflicts.push(already_declared(spec, env, held)),
            None => match declared.iter().find(|held| held.tool.value == spec.tool) {
                Some(held) => conflicts.push(already_declared(spec, env, held)),
                None => to_insert.push(spec),
            },
        }
    }
    if let Some(report) = Report::in_order(conflicts) {
        return Err(report);
    }
    Ok(Sorted {
        to_insert,
        to_repin,
    })
}

/// `E0703`: the table has the name for another source, or another layer has
/// the same tool.
fn already_declared(
    spec: &ParsedSpec,
    env: Option<&EnvName>,
    held: &Declaration<'_>,
) -> Diagnostic {
    let (existing_env, span) = (held.layer, held.tool.span);
    let place = match existing_env {
        None => "`[tools]`".to_owned(),
        Some(other) => format!("`[environments.{other}.tools]`"),
    };
    let message = if existing_env != env {
        format!("tool `{}` is already declared in {place}", spec.name)
    } else {
        format!(
            "tool `{}` is already declared in {place} with a different source",
            spec.name
        )
    };
    Diagnostic::new(Code::Command(CommandCode::AlreadyDeclared), message)
        .at(span)
        .label(span, "already declared here")
        .help(format!(
            "pass `--name NAME` to add it under another name, or run `grip remove {}` first",
            spec.name
        ))
}

/// The line `spec` would be written as, for a refusal.
fn manual_one(spec: &ParsedSpec) -> String {
    format!(
        "{} = {}",
        format_key(spec.name.as_str()),
        toml_string(&spec.short)
    )
}

fn manual_lines(specs: &[ParsedSpec]) -> String {
    specs.iter().map(manual_one).collect::<Vec<_>>().join("\n")
}

/// The target table, as far as the file has it.
struct Target<'a> {
    syntax: Option<&'a Table>,
    section: Option<&'a Section>,
    header: String,
}

/// Finds the target table and refuses one that cannot be edited.
fn locate<'a>(
    root: &'a Table,
    env: Option<&EnvName>,
    text: &str,
    sections: &'a [Section],
    target_path: &[String],
    manual: &str,
) -> Result<Target<'a>, Report> {
    let header = format_table_header(target_path);
    let syntax = find_tools_syntax(root, env, text, &header, manual)?;
    let target_sections: Vec<&Section> = sections
        .iter()
        .filter(|sec| sec.path == target_path)
        .collect();
    if target_sections.len() > 1 {
        return Err(Report::one(uneditable(
            &header,
            "the table appears more than once",
            manual,
            None,
        )));
    }
    let section = target_sections.first().copied();

    // Verify existing entries of the target table are in editable forms (no dotted keys outside section).
    if let Some(table) = syntax {
        check_table_entries_editable(table, target_path, section, sections, &header, manual)?;
    }
    Ok(Target {
        syntax,
        section,
        header,
    })
}

/// The replacements that re-pin each of `specs` where it is declared.
fn repin_edits(
    text: &str,
    lines: &[LineInfo],
    sections: &[Section],
    target_path: &[String],
    target: &Target<'_>,
    specs: &[&ParsedSpec],
    nl: &str,
) -> Result<Vec<(usize, usize, String)>, Report> {
    let mut edits = Vec::new();
    for spec in specs {
        let missing = || {
            Report::one(uneditable(
                &target.header,
                "could not locate the existing declaration",
                &manual_one(spec),
                None,
            ))
        };
        let Some(table) = target.syntax else {
            return Err(missing());
        };
        let Some(entry) = table
            .entries()
            .iter()
            .find(|e| e.key.value == spec.name.as_str())
        else {
            return Err(missing());
        };
        if let Some(edit) = build_repin_edit(
            text,
            lines,
            sections,
            target_path,
            entry,
            spec,
            nl,
            &target.header,
        )? {
            edits.push(edit);
        }
    }
    Ok(edits)
}
