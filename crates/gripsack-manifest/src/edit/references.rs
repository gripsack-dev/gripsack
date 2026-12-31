//! Spec: docs/spec/authoring.md
//!
//! Where a tool is declared, and everything that refers to it (`E0705`).

use crate::diag::{Span, Spanned};
use crate::model::{
    Bin, EnvPart, EnvValue, FileRule, Hook, HookValue, InputSelector, LaunchArg, LaunchSpec,
    Manifest, Map, Tool,
};
use crate::names::{Destination, EnvName, HookName, RelPath, ToolName, VarName};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn find_declared<'a>(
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

pub(super) fn find_tool_references(
    manifest: &Manifest,
    target: &ToolName,
    removing: &BTreeSet<ToolName>,
    hook_first_lines: &BTreeMap<RelPath, Vec<u8>>,
    tool_commands: &BTreeMap<ToolName, Vec<String>>,
) -> Vec<(Span, String)> {
    let target_cmds: BTreeSet<&str> = std::iter::once(target.as_str())
        .chain(
            tool_commands
                .get(target)
                .into_iter()
                .flat_map(|cmds| cmds.iter().map(String::as_str)),
        )
        .collect();
    let mut search = Search {
        target,
        removing,
        hook_first_lines,
        target_cmds,
        refs: Vec::new(),
    };
    search.files(manifest.files());
    search.env(manifest.env());
    search.hooks(manifest.hooks());
    search.launchers(manifest.tools());
    for (name, env) in manifest.environments().iter() {
        if let Some(span) = env.removed.tools.get(target) {
            let place = format!("removed by `[environments.{name}.tools]`");
            search.refs.push((*span, place));
        }
        search.files(&env.files);
        search.env(&env.env);
        search.hooks(&env.hooks);
        search.launchers(&env.tools);
    }
    let mut refs = search.refs;
    refs.sort_by_key(|(span, _)| *span);
    refs
}

/// The references to one tool, gathered table by table.
struct Search<'a> {
    target: &'a ToolName,
    removing: &'a BTreeSet<ToolName>,
    hook_first_lines: &'a BTreeMap<RelPath, Vec<u8>>,
    /// The tool's name and the commands it exposes.
    target_cmds: BTreeSet<&'a str>,
    refs: Vec<(Span, String)>,
}

impl Search<'_> {
    fn files(&mut self, files: &Map<Destination, Spanned<FileRule>>) {
        for (dest, rule) in files.iter() {
            if let FileRule::Tool { tool, .. } = &rule.value
                && tool.value == *self.target
            {
                self.refs
                    .push((tool.span, format!("referenced by `[files]` entry `{dest}`")));
            }
        }
    }

    fn env(&mut self, vars: &Map<VarName, Spanned<EnvValue>>) {
        for (var, val) in vars.iter() {
            collect_env_value_refs(
                &val.value,
                self.target,
                &format!("`[env]` variable `{var}`"),
                &mut self.refs,
            );
        }
    }

    fn hooks(&mut self, hooks: &Map<HookName, Spanned<Hook>>) {
        for (hook_name, hook) in hooks.iter() {
            self.hook_variables(hook_name, &hook.value);
            for selector in &hook.value.inputs {
                if let InputSelector::Tool { tool, .. } = &selector.value
                    && tool.value == *self.target
                {
                    self.refs
                        .push((tool.span, format!("referenced by hook `{hook_name}` input")));
                }
            }
            if let Some(first_line) = self.hook_first_lines.get(&hook.value.run)
                && let Some(env_cmd) = shebang_env_name(first_line)
                && self.target_cmds.contains(env_cmd)
            {
                self.refs.push((
                    hook.span,
                    format!("hook `{hook_name}` runs `#!/usr/bin/env {env_cmd}`"),
                ));
            }
        }
    }

    fn hook_variables(&mut self, hook_name: &HookName, hook: &Hook) {
        for (var, val) in hook.env.iter() {
            match &val.value {
                HookValue::Tool { tool, .. } if tool.value == *self.target => {
                    self.refs.push((
                        tool.span,
                        format!("referenced by hook `{hook_name}` variable `{var}`"),
                    ));
                }
                HookValue::Literal(ev) => {
                    collect_env_value_refs(
                        ev,
                        self.target,
                        &format!("hook `{hook_name}` variable `{var}`"),
                        &mut self.refs,
                    );
                }
                HookValue::Tool { .. } | HookValue::Destination(_) => {}
            }
        }
    }

    fn launchers(&mut self, tools: &Map<ToolName, Spanned<Tool>>) {
        for (owner, tool) in tools.iter() {
            if self.removing.contains(owner) {
                continue;
            }
            let Some(bins) = &tool.value.bin else {
                continue;
            };
            for bin in bins {
                let Bin::Launcher { name: cmd, run } = bin else {
                    continue;
                };
                if launches(run, self.target) {
                    self.refs.push((
                        tool.span,
                        format!("referenced by launcher `{cmd}` of tool `{owner}`"),
                    ));
                }
            }
        }
    }
}

/// Whether a launcher runs a program of `target` or passes a path inside it.
fn launches(run: &LaunchSpec, target: &ToolName) -> bool {
    run.program.tool.as_ref() == Some(target)
        || run.args.iter().any(|arg| match arg {
            LaunchArg::Path { tool: Some(t), .. } => t == target,
            LaunchArg::Path { tool: None, .. } | LaunchArg::Literal(_) | LaunchArg::Home { .. } => {
                false
            }
        })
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

/// Extracts `NAME` from `#!/usr/bin/env NAME` (matching `home/interpreter.rs`'s `HOOK-1` grammar).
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
