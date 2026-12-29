//! Spec: docs/spec/authoring.md
//!
//! Pure line-splicing editor for `gripsack.toml` (`grip add` and `grip remove`).
//! Never re-serializes the document: splices whole lines or exact value spans
//! located through [`crate::syntax::parse`], then verifies the result with
//! [`crate::read`] (`EDIT-1`, `EDIT-2`, `EDIT-3`).

use crate::diag::{Code, Diagnostic, FileId, Report, Span, Spanned, did_you_mean};
use crate::model::{
    Bin, EnvPart, EnvValue, Environment, FileRule, HookValue, InputSelector, LaunchArg, Manifest,
    Map, Source, Tool,
};
use crate::names::{Destination, EnvName, Owner, RelPath, Repo, ToolName};
use crate::syntax::{self, Entry, Table, Value};
use std::collections::{BTreeMap, BTreeSet};

const SPEC_HELP: &str = "write `KIND:LOCATION[@VERSION]` or `OWNER/REPO[@VERSION]`; KIND is `github`, `conda`, `git`, `url` or `path`";

/// A validated tool specification from the command line (`grip add`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSpec {
    /// Tool name as declared in `[tools]` or `[environments.ENV.tools]`.
    pub name: ToolName,
    /// Canonical short-form string written to `gripsack.toml`.
    pub short: String,
    /// Lowered tool validated by [`crate::read`].
    pub tool: Tool,
}

/// The result of [`add_tools`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Whether the bytes of `gripsack.toml` changed.
    pub changed: bool,
    /// Whether `-e ENV` created an environment that was not previously declared.
    pub created_env: bool,
    /// Tools that already existed in the target table with the same source and
    /// were re-pinned in place (`#800`).
    pub repinned: Vec<ToolName>,
}

/// The result of [`remove_tools`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Removed tool names, in the order requested (deduplicated).
    pub removed: Vec<ToolName>,
}

/// The result of [`add_file_rules`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    /// Edited `gripsack.toml` text, verified by [`crate::read`].
    pub text: String,
    /// Whether the bytes of `gripsack.toml` changed.
    pub changed: bool,
}

/// Parse one command-line `SPEC` (`KIND:LOCATION[@VERSION]` or `OWNER/REPO[@VERSION]`)
/// and derive or validate its [`ToolName`].
///
/// # Errors
///
/// `E0702` when the spec is malformed, uses an unknown kind, has no derived name
/// (`url:` without `--name`), or its name is not a valid [`ToolName`].
pub fn parse_spec(raw: &str, explicit_name: Option<&str>) -> Result<ParsedSpec, Diagnostic> {
    let short = canonical_short(raw)?;
    let synthetic = format!("[tools]\nx = {}\n", toml_string(&short));
    let parsed = crate::read(FileId(0), &synthetic).map_err(|report| {
        let detail = report.diagnostics().first().map_or_else(
            || "invalid tool specification".to_owned(),
            |d| d.message.clone(),
        );
        Diagnostic::new(
            Code::InvalidToolSpec,
            format!("`{raw}` is not a valid tool specification: {detail}"),
        )
        .help(SPEC_HELP)
    })?;
    let key = ToolName::new("x").map_err(|_| {
        Diagnostic::new(
            Code::InvalidToolSpec,
            format!("`{raw}` could not be parsed"),
        )
        .help(SPEC_HELP)
    })?;
    let Some(spanned) = parsed.tools().get(&key) else {
        return Err(Diagnostic::new(
            Code::InvalidToolSpec,
            format!("`{raw}` could not be parsed"),
        )
        .help(SPEC_HELP));
    };
    let tool = spanned.value.clone();
    let name = match explicit_name {
        Some(given) => ToolName::new(given).map_err(|why| {
            Diagnostic::new(
                Code::InvalidToolSpec,
                format!("`{given}` is not a valid tool name: {}", why.0),
            )
            .help("a tool name starts with a lower-case letter or digit and uses only `a-z`, `0-9`, `.`, `_`, `+` and `-`")
        })?,
        None => derive_name(raw, &tool.source)?,
    };
    Ok(ParsedSpec { name, short, tool })
}

fn canonical_short(raw: &str) -> Result<String, Diagnostic> {
    if raw.is_empty() {
        return Err(
            Diagnostic::new(Code::InvalidToolSpec, "tool specification cannot be empty")
                .help(SPEC_HELP),
        );
    }
    if let Some((kind, _)) = raw.split_once(':') {
        if matches!(kind, "github" | "conda" | "git" | "url" | "path") {
            return Ok(raw.to_owned());
        }
        return Err(Diagnostic::new(
            Code::InvalidToolSpec,
            format!("unknown source `{kind}:` in `{raw}`"),
        )
        .help(SPEC_HELP));
    }
    let (loc, _) = match raw.split_once('@') {
        Some((loc, ver)) => (loc, Some(ver)),
        None => (raw, None),
    };
    let Some((owner, repo)) = loc.split_once('/') else {
        return Err(Diagnostic::new(
            Code::InvalidToolSpec,
            format!("`{raw}` is not a valid tool specification"),
        )
        .help(SPEC_HELP));
    };
    if Owner::new(owner).is_err() || Repo::new(repo).is_err() {
        return Err(Diagnostic::new(
            Code::InvalidToolSpec,
            format!("`{raw}` is not a valid `OWNER/REPO[@VERSION]` specification"),
        )
        .help(SPEC_HELP));
    }
    Ok(format!("github:{raw}"))
}

fn derive_name(raw: &str, source: &Source) -> Result<ToolName, Diagnostic> {
    let candidate = match source {
        Source::Github { repo, .. } => repo.as_str().to_ascii_lowercase(),
        Source::Conda { package } => package.as_str().to_ascii_lowercase(),
        Source::Git { url } => {
            let text = url.as_str();
            let path = text
                .split_once("://")
                .and_then(|(_, rest)| rest.split_once('/').map(|(_, p)| p))
                .unwrap_or("")
                .trim_end_matches('/');
            let last = path.rsplit('/').next().unwrap_or("");
            let base = last.strip_suffix(".git").unwrap_or(last);
            base.to_ascii_lowercase()
        }
        Source::Path(rel) => rel
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase(),
        Source::Url(_) | Source::UrlParts(_) => {
            return Err(Diagnostic::new(
                Code::InvalidToolSpec,
                format!("`{raw}` has no derived tool name"),
            )
            .help("pass `--name NAME` to name a `url:` tool"));
        }
    };
    ToolName::new(&candidate).map_err(|why| {
        Diagnostic::new(
            Code::InvalidToolSpec,
            format!(
                "cannot derive a valid tool name from `{raw}` (`{candidate}`): {}",
                why.0
            ),
        )
        .help("pass `--name NAME` to choose the tool name")
    })
}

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
pub fn add_tools(
    file: FileId,
    text: &str,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
) -> Result<AddEdit, Report> {
    if specs.is_empty() {
        return Err(Report::one(
            Diagnostic::new(
                Code::InvalidToolSpec,
                "at least one tool specification is required",
            )
            .help(SPEC_HELP),
        ));
    }
    let old_manifest = crate::read(file, text)?;
    let root = syntax::parse(file, text).map_err(|diags| {
        Report::new(diags)
            .unwrap_or_else(|| Report::one(Diagnostic::new(Code::TomlSyntax, "invalid TOML")))
    })?;
    let lines = scan_lines(text);
    let sections = scan_sections(text, &lines);

    // Reject duplicate tool names within the same invocation.
    let mut seen_names: BTreeSet<&ToolName> = BTreeSet::new();
    let mut conflicts: Vec<Diagnostic> = Vec::new();
    for spec in specs {
        if !seen_names.insert(&spec.name) {
            conflicts.push(
                Diagnostic::new(
                    Code::AlreadyDeclared,
                    format!("tool `{}` is listed more than once", spec.name),
                )
                .help("pass each tool once, or give the second one another name with `--name`"),
            );
        }
    }

    let mut to_insert: Vec<&ParsedSpec> = Vec::new();
    let mut to_repin: Vec<&ParsedSpec> = Vec::new();
    for spec in specs {
        if let Some((existing_env, existing_tool)) = find_declared(&old_manifest, &spec.name) {
            if existing_env == env && existing_tool.value.source == spec.tool.source {
                to_repin.push(spec);
            } else {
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
                conflicts.push(
                    Diagnostic::new(Code::AlreadyDeclared, message)
                        .at(existing_tool.span)
                        .label(existing_tool.span, "already declared here")
                        .help(format!(
                            "pass `--name NAME` to add it under another name, or run `grip remove {}` first",
                            spec.name
                        )),
                );
            }
        } else {
            to_insert.push(spec);
        }
    }
    if let Some(report) = Report::in_order(conflicts) {
        return Err(report);
    }

    let target_path = tools_table_path(env);
    let target_header = format_table_header(&target_path);
    let manual_one = |s: &ParsedSpec| -> String {
        format!(
            "{} = {}",
            format_key(s.name.as_str()),
            toml_string(&s.short)
        )
    };
    let manual_lines = |list: &[ParsedSpec]| -> String {
        list.iter().map(manual_one).collect::<Vec<_>>().join("\n")
    };

    let target_syntax = find_tools_syntax(&root, env, text, &target_header, &manual_lines(specs))?;
    let target_sections: Vec<&Section> = sections
        .iter()
        .filter(|sec| sec.path == target_path)
        .collect();
    if target_sections.len() > 1 {
        return Err(Report::one(uneditable(
            &target_header,
            "the table appears more than once",
            &manual_lines(specs),
            None,
        )));
    }
    let target_section = target_sections.first().copied();

    // Verify existing entries of the target table are in editable forms (no dotted keys outside section).
    if let Some(table) = target_syntax {
        check_table_entries_editable(
            table,
            &target_path,
            target_section,
            &sections,
            &target_header,
            &manual_lines(specs),
        )?;
    }

    // Collect non-overlapping byte replacements: (start, end, replacement).
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut repinned: Vec<ToolName> = Vec::new();
    let nl = detect_newline(text);

    for spec in &to_repin {
        let Some(table) = target_syntax else {
            return Err(Report::one(uneditable(
                &target_header,
                "could not locate the existing declaration",
                &manual_one(spec),
                None,
            )));
        };
        let Some(entry) = table
            .entries()
            .iter()
            .find(|e| e.key.value == spec.name.as_str())
        else {
            return Err(Report::one(uneditable(
                &target_header,
                "could not locate the existing declaration",
                &manual_one(spec),
                None,
            )));
        };
        if let Some(edit) = build_repin_edit(
            text,
            &lines,
            &sections,
            &target_path,
            entry,
            spec,
            nl,
            &target_header,
        )? {
            edits.push(edit);
        }
        repinned.push(spec.name.clone());
    }

    if !to_insert.is_empty() {
        let insert_edit = build_insert_edit(
            text,
            &lines,
            target_section,
            target_syntax,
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
        &manual_lines(specs),
    )?;

    Ok(AddEdit {
        text: new_text,
        changed,
        created_env,
        repinned,
    })
}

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
                Code::UnknownToolToRemove,
                "at least one tool name is required",
            )
            .help("run `grip remove NAME`"),
        ));
    }
    let old_manifest = crate::read(file, text)?;
    let root = syntax::parse(file, text).map_err(|diags| {
        Report::new(diags)
            .unwrap_or_else(|| Report::one(Diagnostic::new(Code::TomlSyntax, "invalid TOML")))
    })?;
    let declared_list: Vec<&str> = old_manifest
        .declared()
        .into_iter()
        .map(|(n, _)| n.as_str())
        .collect();

    let mut ordered_remove: Vec<ToolName> = Vec::new();
    let mut remove_set: BTreeSet<ToolName> = BTreeSet::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();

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
            None => {
                let help = match did_you_mean(raw, declared_list.iter().copied()) {
                    Some(suggestion) => format!("did you mean `{suggestion}`?"),
                    None if declared_list.is_empty() => "the file declares no tools".to_owned(),
                    None => {
                        let listed: Vec<String> =
                            declared_list.iter().map(|n| format!("`{n}`")).collect();
                        format!("declared tools: {}", listed.join(", "))
                    }
                };
                diagnostics.push(
                    Diagnostic::new(
                        Code::UnknownToolToRemove,
                        format!("tool `{raw}` is not declared in `gripsack.toml`"),
                    )
                    .help(help),
                );
            }
        }
    }

    // Check references to each tool being removed (`E0705`).
    for target in &ordered_remove {
        let refs = find_tool_references(
            &old_manifest,
            target,
            &remove_set,
            hook_first_lines,
            tool_commands,
        );
        if let Some((first_span, first_label)) = refs.first() {
            let mut diag = Diagnostic::new(
                Code::ToolStillReferenced,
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
            diagnostics.push(diag);
        }
    }

    if let Some(report) = Report::in_order(diagnostics) {
        return Err(report);
    }

    let lines = scan_lines(text);
    let sections = scan_sections(text, &lines);
    let mut deletions: Vec<(usize, usize, String)> = Vec::new();

    for target in &ordered_remove {
        let Some((env, _)) = find_declared(&old_manifest, target) else {
            continue;
        };
        let target_path = tools_table_path(env);
        let target_header = format_table_header(&target_path);
        let manual = format!("remove `{target}` from {target_header} by hand");
        let table =
            find_tools_syntax(&root, env, text, &target_header, &manual)?.ok_or_else(|| {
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
        let subtable_sections: Vec<&Section> = sections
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
            // Check no child sub-tables exist under `[tools.NAME.*]` that would be orphaned
            // or if they do exist right after, include only `[tools.NAME]`?
            // Actually `[tools.NAME]` can have `[tools.NAME.url]` (for UrlParts)!
            // Delete from sub's header start through any immediately following child sub-tables
            // of `subtable_path`, up to the line before the next unrelated header (or EOF).
            let mut del_end = sub.section_end;
            let mut next_idx = sub.index.saturating_add(1);
            while let Some(next_sec) = sections.get(next_idx) {
                if next_sec.path.starts_with(&subtable_path) {
                    del_end = next_sec.section_end;
                    next_idx = next_idx.saturating_add(1);
                } else {
                    break;
                }
            }
            // If any other section elsewhere also starts with subtable_path, refuse `E0706`.
            if sections
                .iter()
                .skip(next_idx)
                .any(|sec| sec.path.starts_with(&subtable_path))
            {
                return Err(Report::one(uneditable(
                    &format_table_header(&subtable_path),
                    "the sub-table is split across the file",
                    &manual,
                    Some(entry.key.span),
                )));
            }
            deletions.push((sub.header_start, del_end, String::new()));
        } else {
            // Direct key-value entry inside `[tools]` or `[environments.ENV.tools]`.
            let target_sections: Vec<&Section> = sections
                .iter()
                .filter(|sec| sec.path == target_path)
                .collect();
            if target_sections.len() != 1 {
                return Err(Report::one(uneditable(
                    &target_header,
                    "the entry is not under a single standard table header",
                    &manual,
                    Some(entry.key.span),
                )));
            }
            let Some(sec) = target_sections.first().copied() else {
                continue;
            };
            let key_start = usize::try_from(entry.key.span.start).unwrap_or(0);
            let val_end = usize::try_from(entry.value.span.end).unwrap_or(0);
            if key_start < sec.body_start || val_end > sec.section_end {
                return Err(Report::one(uneditable(
                    &target_header,
                    "the entry is written with a dotted key outside its table",
                    &manual,
                    Some(entry.key.span),
                )));
            }
            // Guard against dotted subkeys like `bat.github = "..."` inside `[tools]`.
            if matches!(entry.value.value, Value::Table(_))
                && text
                    .as_bytes()
                    .get(usize::try_from(entry.value.span.start).unwrap_or(0))
                    != Some(&b'{')
            {
                return Err(Report::one(uneditable(
                    &target_header,
                    "the tool is written with dotted keys",
                    &manual,
                    Some(entry.key.span),
                )));
            }
            let del_start = line_start_of(&lines, key_start);
            let del_end = line_end_after_nl(&lines, val_end, text.len());
            deletions.push((del_start, del_end, String::new()));
        }
    }

    let new_text = apply_edits(text, deletions)?;
    verify_remove_model(file, &old_manifest, &new_text, &remove_set)?;

    Ok(RemoveEdit {
        text: new_text,
        removed: ordered_remove,
    })
}

/// Append short-form `"DESTINATION" = "MODE"` entries (such as `"copy"` for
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
    entries: &[(Destination, &str)],
) -> Result<FileEdit, Report> {
    let old_manifest = crate::read(file, text)?;
    let existing_files = match env {
        None => old_manifest.files(),
        Some(name) => match old_manifest.environments().get(name) {
            Some(environment) => &environment.files,
            None => {
                return Err(Report::one(
                    Diagnostic::new(
                        Code::NoSuchEnvironment,
                        format!("unknown environment `{name}`"),
                    )
                    .help("declare `[environments.NAME]` in `gripsack.toml` first"),
                ));
            }
        },
    };
    let pending: Vec<(&Destination, &str)> = entries
        .iter()
        .filter(|(dest, _)| !existing_files.contains_key(dest))
        .map(|(dest, mode)| (dest, *mode))
        .collect();
    if pending.is_empty() {
        return Ok(FileEdit {
            text: text.to_owned(),
            changed: false,
        });
    }

    let root = syntax::parse(file, text).map_err(|diags| {
        Report::new(diags)
            .unwrap_or_else(|| Report::one(Diagnostic::new(Code::TomlSyntax, "invalid TOML")))
    })?;
    let lines = scan_lines(text);
    let sections = scan_sections(text, &lines);
    let target_path = files_table_path(env);
    let target_header = format_table_header(&target_path);
    let manual: String = pending
        .iter()
        .map(|(dest, mode)| format!("{} = {}", toml_string(dest.as_str()), toml_string(mode)))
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
        for (dest, mode) in &pending {
            let key = toml_string(dest.as_str());
            let val = toml_string(mode);
            block.push_str(&format_aligned_line(&indent, eq_col, &key, &val));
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
        for (dest, mode) in &pending {
            block.push_str(&format!(
                "{} = {}{nl}",
                toml_string(dest.as_str()),
                toml_string(mode)
            ));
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

// ---- line & section scanning -----------------------------------------------

#[derive(Debug, Clone, Copy)]
struct LineInfo {
    /// Byte offset of the first byte of the line.
    start: usize,
    /// Byte offset after the line's text (before `\r\n` or `\n`).
    text_end: usize,
    /// Byte offset after the line's newline (or `text.len()` on the last line).
    end: usize,
    /// Whether this line starts inside a multi-line TOML string (`"""` or `'''`).
    in_multiline_string: bool,
}

#[derive(Debug, Clone)]
struct Section {
    index: usize,
    path: Vec<String>,
    header_line: usize,
    header_start: usize,
    /// Byte offset right after the header line's newline.
    body_start: usize,
    /// Line index of the next section header (or `lines.len()`).
    end_line: usize,
    /// Byte offset of the next section header (or `text.len()`).
    section_end: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MultiState {
    None,
    Basic,
    Literal,
}

fn scan_lines(text: &str) -> Vec<LineInfo> {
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
        let b = line.get(i).copied().unwrap_or(0);
        match state {
            MultiState::None => {
                if b == b'#' {
                    break;
                } else if b == b'"' {
                    if line.get(i..i.saturating_add(3)) == Some(b"\"\"\"") {
                        state = MultiState::Basic;
                        i = i.saturating_add(3);
                        continue;
                    }
                    // Single-line basic string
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
                    continue;
                } else if b == b'\'' {
                    if line.get(i..i.saturating_add(3)) == Some(b"'''") {
                        state = MultiState::Literal;
                        i = i.saturating_add(3);
                        continue;
                    }
                    // Single-line literal string
                    i = i.saturating_add(1);
                    while i < line.len() {
                        let c = line.get(i).copied().unwrap_or(0);
                        i = i.saturating_add(1);
                        if c == b'\'' {
                            break;
                        }
                    }
                    continue;
                }
                i = i.saturating_add(1);
            }
            MultiState::Basic => {
                if b == b'\\' {
                    i = i.saturating_add(2);
                } else if line.get(i..i.saturating_add(3)) == Some(b"\"\"\"") {
                    state = MultiState::None;
                    i = i.saturating_add(3);
                } else {
                    i = i.saturating_add(1);
                }
            }
            MultiState::Literal => {
                if line.get(i..i.saturating_add(3)) == Some(b"'''") {
                    state = MultiState::None;
                    i = i.saturating_add(3);
                } else {
                    i = i.saturating_add(1);
                }
            }
        }
    }
    state
}

fn scan_sections(text: &str, lines: &[LineInfo]) -> Vec<Section> {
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

/// Parses a single-line `[a.b.c]` TOML table header (returning `None` for `[[...]]`
/// or non-header lines).
fn parse_table_header(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('[') || trimmed.starts_with("[[") {
        return None;
    }
    // Find the closing `]` outside quotes.
    let bytes = trimmed.as_bytes();
    let mut i = 1usize;
    let mut in_basic = false;
    let mut in_literal = false;
    let mut close = None;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(0);
        if in_basic {
            if b == b'\\' {
                i = i.saturating_add(2);
                continue;
            }
            if b == b'"' {
                in_basic = false;
            }
        } else if in_literal {
            if b == b'\'' {
                in_literal = false;
            }
        } else if b == b'"' {
            in_basic = true;
        } else if b == b'\'' {
            in_literal = true;
        } else if b == b']' {
            close = Some(i);
            break;
        } else if b == b'#' {
            return None;
        }
        i = i.saturating_add(1);
    }
    let close = close?;
    let trailing = trimmed.get(close.saturating_add(1)..).unwrap_or("").trim();
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    let inner = trimmed.get(1..close)?;
    parse_dotted_key_segments(inner)
}

fn parse_dotted_key_segments(inner: &str) -> Option<Vec<String>> {
    let bytes = inner.as_bytes();
    let mut parts = Vec::new();
    let mut i = 0usize;
    loop {
        while i < bytes.len() && matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i = i.saturating_add(1);
        }
        if i >= bytes.len() {
            return None;
        }
        let b = bytes.get(i).copied().unwrap_or(0);
        let segment = if b == b'"' {
            i = i.saturating_add(1);
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes.get(i).copied().unwrap_or(0);
                if c == b'\\' {
                    i = i.saturating_add(1);
                    let esc = bytes.get(i).copied()?;
                    s.push(char::from(esc));
                    i = i.saturating_add(1);
                } else if c == b'"' {
                    i = i.saturating_add(1);
                    closed = true;
                    break;
                } else {
                    let ch = inner.get(i..)?.chars().next()?;
                    s.push(ch);
                    i = i.saturating_add(ch.len_utf8());
                }
            }
            if !closed {
                return None;
            }
            s
        } else if b == b'\'' {
            i = i.saturating_add(1);
            let start = i;
            while i < bytes.len() && bytes.get(i) != Some(&b'\'') {
                i = i.saturating_add(1);
            }
            if bytes.get(i) != Some(&b'\'') {
                return None;
            }
            let s = inner.get(start..i)?.to_owned();
            i = i.saturating_add(1);
            s
        } else {
            let start = i;
            while i < bytes.len() && !matches!(bytes.get(i), Some(b' ' | b'\t' | b'.')) {
                i = i.saturating_add(1);
            }
            let s = inner.get(start..i)?;
            if s.is_empty() {
                return None;
            }
            s.to_owned()
        };
        parts.push(segment);
        while i < bytes.len() && matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i = i.saturating_add(1);
        }
        if i >= bytes.len() {
            break;
        }
        if bytes.get(i) != Some(&b'.') {
            return None;
        }
        i = i.saturating_add(1);
    }
    (!parts.is_empty()).then_some(parts)
}

fn line_index_of(lines: &[LineInfo], byte_offset: usize) -> usize {
    for (idx, info) in lines.iter().enumerate() {
        if byte_offset < info.end {
            return idx;
        }
    }
    lines.len().saturating_sub(1)
}

fn line_start_of(lines: &[LineInfo], byte_offset: usize) -> usize {
    lines
        .get(line_index_of(lines, byte_offset))
        .map_or(0, |info| info.start)
}

fn line_end_after_nl(lines: &[LineInfo], byte_offset: usize, total_len: usize) -> usize {
    let target = byte_offset.saturating_sub(1);
    lines
        .get(line_index_of(lines, target))
        .map_or(total_len, |info| info.end)
}

fn detect_newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

// ---- edit construction -----------------------------------------------------

fn files_table_path(env: Option<&EnvName>) -> Vec<String> {
    match env {
        None => vec!["files".to_owned()],
        Some(name) => vec![
            "environments".to_owned(),
            name.as_str().to_owned(),
            "files".to_owned(),
        ],
    }
}

fn tools_table_path(env: Option<&EnvName>) -> Vec<String> {
    match env {
        None => vec!["tools".to_owned()],
        Some(name) => vec![
            "environments".to_owned(),
            name.as_str().to_owned(),
            "tools".to_owned(),
        ],
    }
}

fn is_bare_toml_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn format_key(key: &str) -> String {
    if is_bare_toml_key(key) {
        key.to_owned()
    } else {
        toml_string(key)
    }
}

fn format_table_header(path: &[String]) -> String {
    let joined: Vec<String> = path.iter().map(|p| format_key(p)).collect();
    format!("[{}]", joined.join("."))
}

fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len().saturating_add(2));
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn uneditable(header: &str, why: &str, manual: &str, span: Option<Span>) -> Diagnostic {
    let diag = Diagnostic::new(
        Code::UneditableTable,
        format!("cannot edit `{header}` in place: {why}"),
    )
    .help(format!("edit `gripsack.toml` by hand:\n{manual}"));
    match span {
        Some(s) => diag.at(s),
        None => diag,
    }
}

/// Finds the syntax `Table` for `[tools]` or `[environments.ENV.tools]`,
/// refusing inline tables along the path with `E0706`.
fn find_tools_syntax<'a>(
    root: &'a Table,
    env: Option<&EnvName>,
    text: &str,
    header: &str,
    manual: &str,
) -> Result<Option<&'a Table>, Report> {
    find_named_subtable_syntax(root, env, "tools", text, header, manual)
}

fn find_named_subtable_syntax<'a>(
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
                | Value::Float
                | Value::Datetime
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
                | Value::Float
                | Value::Datetime
                | Value::Array(_) => Ok(None),
            }
        }
    }
}

/// Ensures every entry in `table` is either inside `target_section` or its own
/// `[target_path.NAME]` sub-table; refuses dotted-key forms like `tools.bat = ...`.
fn check_table_entries_editable(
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

#[expect(
    clippy::too_many_arguments,
    reason = "re-pinning handles short strings, inline tables, and sub-tables cleanly in one place"
)]
fn build_repin_edit(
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
        | Value::Float
        | Value::Datetime
        | Value::Array(_) => Err(Report::one(uneditable(
            target_header,
            "unexpected tool declaration shape",
            &manual,
            Some(entry.value.span),
        ))),
    }
}

fn build_insert_edit(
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
fn insertion_point<'a>(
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
fn detect_alignment(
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

fn format_aligned_line(indent: &str, eq_col: Option<usize>, key: &str, value: &str) -> String {
    let prefix_len = indent.len().saturating_add(key.len());
    let spaces = match eq_col {
        Some(col) if prefix_len.saturating_add(1) <= col => col.saturating_sub(prefix_len),
        _ => 1,
    };
    let pad = " ".repeat(spaces);
    format!("{indent}{key}{pad}= {value}")
}

fn apply_edits(text: &str, mut edits: Vec<(usize, usize, String)>) -> Result<String, Report> {
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    // Ensure non-overlapping.
    for pair in edits.windows(2) {
        if let [first, second] = pair
            && first.1 > second.0
        {
            return Err(Report::one(Diagnostic::new(
                Code::UneditableTable,
                "cannot apply overlapping edits to `gripsack.toml`",
            )));
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        if start > text.len() || end > text.len() || start > end || cursor > start {
            return Err(Report::one(Diagnostic::new(
                Code::UneditableTable,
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

// ---- references & model verification ---------------------------------------

fn find_declared<'a>(
    manifest: &'a Manifest,
    name: &ToolName,
) -> Option<(Option<&'a EnvName>, &'a Spanned<Tool>)> {
    if let Some(tool) = manifest.tools().get(name) {
        return Some((None, tool));
    }
    for (env_name, env) in manifest.environments().iter() {
        if let Some(tool) = env.tools.get(name) {
            return Some((Some(env_name), tool));
        }
    }
    None
}

fn find_tool_references(
    manifest: &Manifest,
    target: &ToolName,
    removing: &BTreeSet<ToolName>,
    hook_first_lines: &BTreeMap<RelPath, Vec<u8>>,
    tool_commands: &BTreeMap<ToolName, Vec<String>>,
) -> Vec<(Span, String)> {
    let mut refs: Vec<(Span, String)> = Vec::new();
    let check_files = |files: &Map<crate::names::Destination, Spanned<FileRule>>,
                       refs: &mut Vec<(Span, String)>| {
        for (dest, rule) in files.iter() {
            if let FileRule::Tool { tool, .. } = &rule.value
                && tool.value == *target
            {
                refs.push((tool.span, format!("referenced by `[files]` entry `{dest}`")));
            }
        }
    };
    let check_env = |vars: &Map<crate::names::VarName, Spanned<EnvValue>>,
                     refs: &mut Vec<(Span, String)>| {
        for (var, val) in vars.iter() {
            collect_env_value_refs(
                &val.value,
                target,
                &format!("`[env]` variable `{var}`"),
                refs,
            );
        }
    };
    let target_cmds: BTreeSet<&str> = std::iter::once(target.as_str())
        .chain(
            tool_commands
                .get(target)
                .into_iter()
                .flat_map(|cmds| cmds.iter().map(String::as_str)),
        )
        .collect();
    let check_hooks = |hooks: &Map<crate::names::HookName, Spanned<crate::model::Hook>>,
                       refs: &mut Vec<(Span, String)>| {
        for (hook_name, hook) in hooks.iter() {
            for (var, val) in hook.value.env.iter() {
                match &val.value {
                    HookValue::Tool { tool, .. } if tool.value == *target => {
                        refs.push((
                            tool.span,
                            format!("referenced by hook `{hook_name}` variable `{var}`"),
                        ));
                    }
                    HookValue::Literal(ev) => {
                        collect_env_value_refs(
                            ev,
                            target,
                            &format!("hook `{hook_name}` variable `{var}`"),
                            refs,
                        );
                    }
                    HookValue::Tool { .. } | HookValue::Destination(_) => {}
                }
            }
            for selector in &hook.value.inputs {
                if let InputSelector::Tool { tool, .. } = &selector.value
                    && tool.value == *target
                {
                    refs.push((tool.span, format!("referenced by hook `{hook_name}` input")));
                }
            }
            if let Some(first_line) = hook_first_lines.get(&hook.value.run)
                && let Some(env_cmd) = shebang_env_name(first_line)
                && target_cmds.contains(env_cmd)
            {
                refs.push((
                    hook.span,
                    format!("hook `{hook_name}` runs `#!/usr/bin/env {env_cmd}`"),
                ));
            }
        }
    };
    let check_launchers = |tools: &Map<ToolName, Spanned<Tool>>, refs: &mut Vec<(Span, String)>| {
        for (owner, tool) in tools.iter() {
            if removing.contains(owner) {
                continue;
            }
            let Some(bins) = &tool.value.bin else {
                continue;
            };
            for bin in bins {
                let Bin::Launcher { name: cmd, run } = bin else {
                    continue;
                };
                let mut hit = run.program.tool.as_ref() == Some(target);
                if !hit {
                    hit = run.args.iter().any(|arg| match arg {
                        LaunchArg::Path { tool: Some(t), .. } => t == target,
                        LaunchArg::Path { tool: None, .. }
                        | LaunchArg::Literal(_)
                        | LaunchArg::Home { .. } => false,
                    });
                }
                if hit {
                    refs.push((
                        tool.span,
                        format!("referenced by launcher `{cmd}` of tool `{owner}`"),
                    ));
                }
            }
        }
    };

    check_files(manifest.files(), &mut refs);
    check_env(manifest.env(), &mut refs);
    check_hooks(manifest.hooks(), &mut refs);
    check_launchers(manifest.tools(), &mut refs);
    for env in manifest.environments().values() {
        check_files(&env.files, &mut refs);
        check_env(&env.env, &mut refs);
        check_hooks(&env.hooks, &mut refs);
        check_launchers(&env.tools, &mut refs);
    }
    refs.sort_by_key(|(span, _)| *span);
    refs
}

fn collect_env_value_refs(
    value: &EnvValue,
    target: &ToolName,
    place: &str,
    refs: &mut Vec<(Span, String)>,
) {
    match value {
        EnvValue::Literal(_) | EnvValue::UnderHome(_) => {}
        EnvValue::Tool { tool, .. } => {
            if tool.value == *target {
                refs.push((tool.span, format!("referenced by {place}")));
            }
        }
        EnvValue::List(parts) => {
            for part in parts {
                if let EnvPart::Tool { tool, .. } = part
                    && tool.value == *target
                {
                    refs.push((tool.span, format!("referenced by {place}")));
                }
            }
        }
    }
}

/// Extracts `NAME` from `#!/usr/bin/env NAME` (matching `home.rs`'s `HOOK-1` grammar).
fn shebang_env_name(first_line: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(first_line).ok()?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    let rest = trimmed.strip_prefix("#!")?.trim();
    let mut words = rest.split_whitespace();
    let prog = words.next()?;
    if prog != "/usr/bin/env" {
        return None;
    }
    let name = words.next()?;
    if words.next().is_some() {
        return None;
    }
    Some(name)
}

// ---- EDIT-1 self-check (span-insensitive model equality) -------------------

fn verify_add_model(
    file: FileId,
    old: &Manifest,
    new_text: &str,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
    header: &str,
    manual: &str,
) -> Result<(), Report> {
    let new = crate::read(file, new_text).map_err(|_| {
        Report::one(uneditable(
            header,
            "the edited file failed validation",
            manual,
            None,
        ))
    })?;
    if !non_tool_fields_match(old, &new) {
        return Err(Report::one(uneditable(
            header,
            "editing changed an unrelated section of the file",
            manual,
            None,
        )));
    }
    // Check default tools.
    let expected_default =
        expected_tools_after_add(old.tools(), if env.is_none() { specs } else { &[] });
    if !tools_map_eq(&expected_default, new.tools()) {
        return Err(Report::one(uneditable(
            header,
            "the edited `[tools]` model did not match expectations",
            manual,
            None,
        )));
    }
    // Check environments.
    let mut expected_env_names: BTreeSet<&EnvName> = old.environments().keys().collect();
    if let Some(e) = env {
        expected_env_names.insert(e);
    }
    let actual_env_names: BTreeSet<&EnvName> = new.environments().keys().collect();
    if expected_env_names != actual_env_names {
        return Err(Report::one(uneditable(
            header,
            "the edited environments did not match expectations",
            manual,
            None,
        )));
    }
    for env_name in expected_env_names {
        let Some(new_env) = new.environments().get(env_name) else {
            return Err(Report::one(uneditable(
                header,
                "missing environment",
                manual,
                None,
            )));
        };
        let specs_for = if env == Some(env_name) { specs } else { &[] };
        match old.environments().get(env_name) {
            Some(old_env) => {
                if !env_non_tools_eq(old_env, new_env)
                    || !tools_map_eq(
                        &expected_tools_after_add(&old_env.tools, specs_for),
                        &new_env.tools,
                    )
                {
                    return Err(Report::one(uneditable(
                        header,
                        "the edited environment model did not match expectations",
                        manual,
                        None,
                    )));
                }
            }
            None => {
                let empty = Map::new();
                if !new_env.extends.is_empty()
                    || new_env.glibc.is_some()
                    || !new_env.env.is_empty()
                    || !new_env.files.is_empty()
                    || !new_env.hooks.is_empty()
                    || !new_env.mirrors.is_empty()
                    || new_env.bin.is_some()
                    || !new_env.activate_in.is_empty()
                    || !tools_map_eq(&expected_tools_after_add(&empty, specs_for), &new_env.tools)
                {
                    return Err(Report::one(uneditable(
                        header,
                        "the newly created environment did not match expectations",
                        manual,
                        None,
                    )));
                }
            }
        }
    }
    Ok(())
}

fn verify_remove_model(
    file: FileId,
    old: &Manifest,
    new_text: &str,
    removed: &BTreeSet<ToolName>,
) -> Result<(), Report> {
    let manual = "edit `gripsack.toml` by hand to remove the tool";
    let new = crate::read(file, new_text).map_err(|_| {
        Report::one(uneditable(
            "[tools]",
            "the edited file failed validation",
            manual,
            None,
        ))
    })?;
    if !non_tool_fields_match(old, &new) {
        return Err(Report::one(uneditable(
            "[tools]",
            "editing changed an unrelated section of the file",
            manual,
            None,
        )));
    }
    if !tools_map_eq(
        &expected_tools_after_remove(old.tools(), removed),
        new.tools(),
    ) {
        return Err(Report::one(uneditable(
            "[tools]",
            "the edited `[tools]` model did not match expectations",
            manual,
            None,
        )));
    }
    let old_names: BTreeSet<&EnvName> = old.environments().keys().collect();
    let new_names: BTreeSet<&EnvName> = new.environments().keys().collect();
    if old_names != new_names {
        return Err(Report::one(uneditable(
            "[tools]",
            "editing changed the declared environments",
            manual,
            None,
        )));
    }
    for env_name in old_names {
        let (Some(old_env), Some(new_env)) = (
            old.environments().get(env_name),
            new.environments().get(env_name),
        ) else {
            return Err(Report::one(uneditable(
                "[tools]",
                "missing environment",
                manual,
                None,
            )));
        };
        if !env_non_tools_eq(old_env, new_env)
            || !tools_map_eq(
                &expected_tools_after_remove(&old_env.tools, removed),
                &new_env.tools,
            )
        {
            return Err(Report::one(uneditable(
                "[tools]",
                "the edited environment model did not match expectations",
                manual,
                None,
            )));
        }
    }
    Ok(())
}

fn expected_tools_after_add(
    old: &Map<ToolName, Spanned<Tool>>,
    specs: &[ParsedSpec],
) -> BTreeMap<ToolName, Tool> {
    let mut map: BTreeMap<ToolName, Tool> = old
        .iter()
        .map(|(k, v)| (k.clone(), v.value.clone()))
        .collect();
    for spec in specs {
        if let Some(existing) = map.get_mut(&spec.name) {
            existing.version = spec.tool.version.clone();
        } else {
            map.insert(spec.name.clone(), spec.tool.clone());
        }
    }
    map
}

fn expected_tools_after_remove(
    old: &Map<ToolName, Spanned<Tool>>,
    removed: &BTreeSet<ToolName>,
) -> BTreeMap<ToolName, Tool> {
    old.iter()
        .filter(|(k, _)| !removed.contains(*k))
        .map(|(k, v)| (k.clone(), v.value.clone()))
        .collect()
}

fn tools_map_eq(
    expected: &BTreeMap<ToolName, Tool>,
    actual: &Map<ToolName, Spanned<Tool>>,
) -> bool {
    expected.len() == actual.len()
        && expected
            .iter()
            .all(|(k, v)| actual.get(k).is_some_and(|a| &a.value == v))
}

fn spanned_opt_eq<T: PartialEq>(a: Option<&Spanned<T>>, b: Option<&Spanned<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.value == y.value,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

fn spanned_vec_eq<T: PartialEq>(a: &[Spanned<T>], b: &[Spanned<T>]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.value == y.value)
}

fn env_value_eq(a: &EnvValue, b: &EnvValue) -> bool {
    match (a, b) {
        (EnvValue::Literal(x), EnvValue::Literal(y)) => x == y,
        (EnvValue::UnderHome(x), EnvValue::UnderHome(y)) => x == y,
        (EnvValue::Tool { tool: t1, path: p1 }, EnvValue::Tool { tool: t2, path: p2 }) => {
            t1.value == t2.value && p1 == p2
        }
        (EnvValue::List(l1), EnvValue::List(l2)) => {
            l1.len() == l2.len()
                && l1.iter().zip(l2.iter()).all(|(x, y)| match (x, y) {
                    (EnvPart::Literal(a), EnvPart::Literal(b)) => a == b,
                    (EnvPart::UnderHome(a), EnvPart::UnderHome(b)) => a == b,
                    (
                        EnvPart::Tool { tool: t1, path: p1 },
                        EnvPart::Tool { tool: t2, path: p2 },
                    ) => t1.value == t2.value && p1 == p2,
                    (EnvPart::Literal(_), EnvPart::UnderHome(_) | EnvPart::Tool { .. })
                    | (EnvPart::UnderHome(_), EnvPart::Literal(_) | EnvPart::Tool { .. })
                    | (EnvPart::Tool { .. }, EnvPart::Literal(_) | EnvPart::UnderHome(_)) => false,
                })
        }
        (
            EnvValue::Literal(_),
            EnvValue::UnderHome(_) | EnvValue::Tool { .. } | EnvValue::List(_),
        )
        | (
            EnvValue::UnderHome(_),
            EnvValue::Literal(_) | EnvValue::Tool { .. } | EnvValue::List(_),
        )
        | (
            EnvValue::Tool { .. },
            EnvValue::Literal(_) | EnvValue::UnderHome(_) | EnvValue::List(_),
        )
        | (
            EnvValue::List(_),
            EnvValue::Literal(_) | EnvValue::UnderHome(_) | EnvValue::Tool { .. },
        ) => false,
    }
}

fn file_rule_eq(a: &FileRule, b: &FileRule) -> bool {
    match (a, b) {
        (FileRule::Link(x), FileRule::Link(y)) => x == y,
        (
            FileRule::WholeLink {
                path: p1,
                exclude: e1,
            },
            FileRule::WholeLink {
                path: p2,
                exclude: e2,
            },
        ) => p1 == p2 && e1 == e2,
        (FileRule::Copy(x), FileRule::Copy(y)) => x == y,
        (FileRule::Block(x), FileRule::Block(y)) => x == y,
        (
            FileRule::Tool {
                tool: t1,
                path: p1,
                mode: m1,
                exclude: e1,
            },
            FileRule::Tool {
                tool: t2,
                path: p2,
                mode: m2,
                exclude: e2,
            },
        ) => t1.value == t2.value && p1 == p2 && m1 == m2 && e1 == e2,
        (FileRule::Symlink(x), FileRule::Symlink(y)) => x == y,
        (
            FileRule::Link(_),
            FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::WholeLink { .. },
            FileRule::Link(_)
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Copy(_),
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Block(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Block(_),
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Tool { .. },
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Symlink(_),
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Tool { .. },
        ) => false,
    }
}

fn hook_eq(a: &crate::model::Hook, b: &crate::model::Hook) -> bool {
    if a.run != b.run || a.env.len() != b.env.len() || a.inputs.len() != b.inputs.len() {
        return false;
    }
    let env_ok = a.env.iter().all(|(k, v)| {
        b.env.get(k).is_some_and(|w| match (&v.value, &w.value) {
            (HookValue::Literal(x), HookValue::Literal(y)) => env_value_eq(x, y),
            (HookValue::Tool { tool: t1, path: p1 }, HookValue::Tool { tool: t2, path: p2 }) => {
                t1.value == t2.value && p1 == p2
            }
            (HookValue::Destination(d1), HookValue::Destination(d2)) => d1.value == d2.value,
            (HookValue::Literal(_), HookValue::Tool { .. } | HookValue::Destination(_))
            | (HookValue::Tool { .. }, HookValue::Literal(_) | HookValue::Destination(_))
            | (HookValue::Destination(_), HookValue::Literal(_) | HookValue::Tool { .. }) => false,
        })
    });
    let inputs_ok = a
        .inputs
        .iter()
        .zip(b.inputs.iter())
        .all(|(x, y)| match (&x.value, &y.value) {
            (InputSelector::Workspace(g1), InputSelector::Workspace(g2)) => g1 == g2,
            (InputSelector::Destination(g1), InputSelector::Destination(g2)) => g1 == g2,
            (InputSelector::Variable(v1), InputSelector::Variable(v2)) => v1 == v2,
            (
                InputSelector::Tool { tool: t1, path: p1 },
                InputSelector::Tool { tool: t2, path: p2 },
            ) => t1.value == t2.value && p1 == p2,
            (InputSelector::Hook(h1), InputSelector::Hook(h2)) => h1 == h2,
            (
                InputSelector::Workspace(_),
                InputSelector::Destination(_)
                | InputSelector::Variable(_)
                | InputSelector::Tool { .. }
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Destination(_),
                InputSelector::Workspace(_)
                | InputSelector::Variable(_)
                | InputSelector::Tool { .. }
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Variable(_),
                InputSelector::Workspace(_)
                | InputSelector::Destination(_)
                | InputSelector::Tool { .. }
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Tool { .. },
                InputSelector::Workspace(_)
                | InputSelector::Destination(_)
                | InputSelector::Variable(_)
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Hook(_),
                InputSelector::Workspace(_)
                | InputSelector::Destination(_)
                | InputSelector::Variable(_)
                | InputSelector::Tool { .. },
            ) => false,
        });
    env_ok && inputs_ok
}

fn map_eq_by<K: Ord, V>(
    a: &Map<K, Spanned<V>>,
    b: &Map<K, Spanned<V>>,
    eq: impl Fn(&V, &V) -> bool,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(k, v)| b.get(k).is_some_and(|w| eq(&v.value, &w.value)))
}

fn env_non_tools_eq(a: &Environment, b: &Environment) -> bool {
    spanned_vec_eq(&a.extends, &b.extends)
        && spanned_opt_eq(a.glibc.as_ref(), b.glibc.as_ref())
        && map_eq_by(&a.env, &b.env, env_value_eq)
        && map_eq_by(&a.files, &b.files, file_rule_eq)
        && map_eq_by(&a.hooks, &b.hooks, hook_eq)
        && map_eq_by(&a.mirrors, &b.mirrors, |x, y| x == y)
        && spanned_opt_eq(a.bin.as_ref(), b.bin.as_ref())
        && spanned_vec_eq(&a.activate_in, &b.activate_in)
}

fn non_tool_fields_match(a: &Manifest, b: &Manifest) -> bool {
    spanned_opt_eq(a.name(), b.name())
        && a.tool_paths() == b.tool_paths()
        && spanned_opt_eq(a.defaults().libc.as_ref(), b.defaults().libc.as_ref())
        && spanned_opt_eq(a.defaults().glibc.as_ref(), b.defaults().glibc.as_ref())
        && map_eq_by(a.env(), b.env(), env_value_eq)
        && map_eq_by(a.files(), b.files(), file_rule_eq)
        && spanned_vec_eq(a.files_exclude(), b.files_exclude())
        && map_eq_by(a.mirrors(), b.mirrors(), |x, y| x == y)
        && map_eq_by(a.hooks(), b.hooks(), hook_eq)
        && spanned_opt_eq(
            a.home().keep_generations.as_ref(),
            b.home().keep_generations.as_ref(),
        )
        && spanned_vec_eq(&a.home().exclude, &b.home().exclude)
        && spanned_opt_eq(a.home().bin.as_ref(), b.home().bin.as_ref())
}
