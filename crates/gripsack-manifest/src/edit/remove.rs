//! Spec: docs/spec/authoring.md
//!
//! `remove_tools`: the lines of each removed declaration.

use super::RemoveEdit;
use super::emit::{format_table_header, uneditable};
use super::references::find_tool_references;
use super::scan::{LineInfo, Section, line_end_after_nl, line_start_of, scan_lines, scan_sections};
use super::splice::apply_edits;
use super::tables::{find_tools_syntax, tools_table_path};
use super::verify::verify_remove_model;
use crate::diag::{Code, CommandCode, Diagnostic, FileCode, FileId, Report, Span, did_you_mean};
use crate::model::Manifest;
use crate::names::{EnvName, RelPath, ToolName};
use crate::syntax::{self, Entry, Table, Value};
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
                deletions.extend(document.deletion(declaration.layer, target)?);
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

/// The file being edited, as text, lines, sections and syntax.
struct Document<'a> {
    text: &'a str,
    root: &'a Table,
    lines: Vec<LineInfo>,
    sections: Vec<Section>,
}

impl<'a> Document<'a> {
    fn new(text: &'a str, root: &'a Table) -> Self {
        let lines = scan_lines(text);
        let sections = scan_sections(text, &lines);
        Self {
            text,
            root,
            lines,
            sections,
        }
    }

    /// The lines that declare `target`, to be removed.
    fn deletion(
        &self,
        env: Option<&EnvName>,
        target: &ToolName,
    ) -> Result<Option<(usize, usize, String)>, Report> {
        let target_path = tools_table_path(env);
        let target_header = format_table_header(&target_path);
        let manual = format!("remove `{target}` from {target_header} by hand");
        let table = find_tools_syntax(self.root, env, self.text, &target_header, &manual)?
            .ok_or_else(|| {
                Report::one(uneditable(&target_header, "table not found", &manual, None))
            })?;
        let entry = table
            .entries()
            .iter()
            .find(|e| e.key.value == target.as_str())
            .ok_or_else(|| {
                Report::one(uneditable(&target_header, "entry not found", &manual, None))
            })?;

        let subtable_path: Vec<String> = target_path
            .iter()
            .cloned()
            .chain(std::iter::once(target.as_str().to_owned()))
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
            self.subtable(sub, &subtable_path, entry, &manual).map(Some)
        } else {
            self.entry_line(&target_path, entry, &manual)
        }
    }

    /// Removing a tool written as `[tools.NAME]`.
    fn subtable(
        &self,
        sub: &Section,
        subtable_path: &[String],
        entry: &Entry,
        manual: &str,
    ) -> Result<(usize, usize, String), Report> {
        // Check no child sub-tables exist under `[tools.NAME.*]` that would be orphaned
        // or if they do exist right after, include only `[tools.NAME]`?
        // Actually `[tools.NAME]` can have `[tools.NAME.url]` (for UrlParts)!
        // Delete from sub's header start through any immediately following child sub-tables
        // of `subtable_path`, up to the line before the next unrelated header (or EOF).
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

    /// Removing a direct key-value entry inside `[tools]` or
    /// `[environments.ENV.tools]`.
    fn entry_line(
        &self,
        target_path: &[String],
        entry: &Entry,
        manual: &str,
    ) -> Result<Option<(usize, usize, String)>, Report> {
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
        if target_sections.len() != 1 {
            return Err(refuse(
                "the entry is not under a single standard table header",
            ));
        }
        let Some(sec) = target_sections.first().copied() else {
            return Ok(None);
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
            return Err(refuse("the tool is written with dotted keys"));
        }
        let del_start = line_start_of(&self.lines, key_start);
        let del_end = line_end_after_nl(&self.lines, val_end, self.text.len());
        Ok(Some((del_start, del_end, String::new())))
    }
}
