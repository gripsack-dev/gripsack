//! Spec: docs/spec/manifest.md
//!
//! The cross-checks that need the whole file: every `tool = "NAME"` names a
//! tool, and no two layers of one environment spell a destination in two
//! cases. Unique tool names are checked where a tool is declared
//! (`tools.rs`), `extends` where the environments are (`environments.rs`).

use super::Lower;
use crate::diag::{Code, DeclarationCode, Diagnostic, Span};
use crate::layers;
use crate::model::{EnvPart, EnvValue, InputSelector, Manifest};
use crate::names::VarName;
use std::collections::{BTreeMap, BTreeSet};

/// `E0121`: a reference to a tool the file does not declare, in any
/// environment.
pub(super) fn references(l: &mut Lower) {
    let known: Vec<_> = l.declared.keys().map(|name| format!("`{name}`")).collect();
    let missing: Vec<_> = l
        .references
        .iter()
        .filter(|reference| !l.declared.contains_key(reference.value.as_str()))
        .cloned()
        .collect();
    for reference in missing {
        let suggestion = crate::diag::did_you_mean(
            reference.value.as_str(),
            l.declared.keys().map(String::as_str),
        );
        let mut diagnostic = Diagnostic::new(
            Code::Declaration(DeclarationCode::UnknownTool),
            format!("there is no tool `{}` in this file", reference.value),
        )
        .at(reference.span);
        if let Some(name) = suggestion {
            diagnostic = diagnostic.help(format!("did you mean `{name}`?"));
        }
        l.report(if known.is_empty() {
            diagnostic.note("this file declares no tools")
        } else {
            diagnostic.note(format!("the tools are {}", known.join(", ")))
        });
    }
}

/// `E0121`: a launcher in a tool references another tool that exists in the
/// file but is not present in every environment that exposes the declaring
/// tool (`#611`).
pub(super) fn launcher_tools(l: &mut Lower, manifest: &Manifest) {
    let mut reported: BTreeSet<(Span, String)> = BTreeSet::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let envs = std::iter::once(None).chain(manifest.environments.keys().map(Some));
    for env in envs {
        let env_label = env.map_or("default", |name| name.as_str());
        let present: BTreeSet<&str> = layers::tools(manifest, env)
            .into_iter()
            .map(|supplied| supplied.key.as_str())
            .collect();
        for tool_name in &present {
            let Some(refs) = l.launcher_refs.get(*tool_name) else {
                continue;
            };
            for reference in refs {
                let target = reference.value.as_str();
                if !l.declared.contains_key(target) {
                    // Already reported globally by `references`.
                    continue;
                }
                if !present.contains(target)
                    && reported.insert((reference.span, env_label.to_owned()))
                {
                    diagnostics.push(
                        Diagnostic::new(
                            Code::Declaration(DeclarationCode::UnknownTool),
                            format!(
                                "launcher in `{tool_name}` references `{target}`, which is not in environment `{env_label}`"
                            ),
                        )
                        .at(reference.span)
                        .help(format!(
                            "declare `{target}` in a layer included by `{env_label}`, or move `{tool_name}` into an environment that has `{target}`"
                        )),
                    );
                }
            }
        }
    }
    for diagnostic in diagnostics {
        l.report(diagnostic);
    }
}

/// `E0121`: an `[env]` or `[environments.NAME.env]` variable references a tool
/// that exists in the file but is not reachable in an environment that inherits
/// that variable (`#539`).
pub(super) fn env_tools(l: &mut Lower, manifest: &Manifest) {
    let mut reported: BTreeSet<(Span, String)> = BTreeSet::new();
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let envs = std::iter::once(None).chain(manifest.environments.keys().map(Some));
    for env in envs {
        let env_label = env.map_or("default", |name| name.as_str());
        let present: BTreeSet<&str> = layers::tools(manifest, env)
            .into_iter()
            .map(|supplied| supplied.key.as_str())
            .collect();
        for supplied in layers::variables(manifest, env) {
            let var_name = supplied.key.as_str();
            let mut refs = Vec::new();
            match &supplied.value.value {
                EnvValue::Literal(_) | EnvValue::UnderHome(_) => {}
                EnvValue::Tool { tool, .. } => refs.push(tool),
                EnvValue::List(parts) => {
                    for part in parts {
                        if let EnvPart::Tool { tool, .. } = part {
                            refs.push(tool);
                        }
                    }
                }
            }
            for reference in refs {
                let target = reference.value.as_str();
                if !l.declared.contains_key(target) {
                    continue;
                }
                if !present.contains(target)
                    && reported.insert((reference.span, env_label.to_owned()))
                {
                    diagnostics.push(
                        Diagnostic::new(
                            Code::Declaration(DeclarationCode::UnknownTool),
                            format!(
                                "variable `{var_name}` references `{target}`, which is not in environment `{env_label}`"
                            ),
                        )
                        .at(reference.span)
                        .help(format!(
                            "declare `{target}` in a layer included by `{env_label}`, or move `{var_name}` into an environment that has `{target}`"
                        )),
                    );
                }
            }
        }
    }
    for diagnostic in diagnostics {
        l.report(diagnostic);
    }
}

/// `E0129`: across the layers of one environment, two spellings of one
/// destination that differ only in case. Within one table it is found when
/// the table is lowered.
pub(super) fn destinations(l: &mut Lower, manifest: &Manifest) {
    let mut reported: BTreeSet<(Span, Span)> = BTreeSet::new();
    for name in manifest.environments.keys() {
        let mut spellings: BTreeMap<String, (&str, Span)> = BTreeMap::new();
        for (destination, rule) in layers::order(manifest, Some(name))
            .iter()
            .filter_map(|layer| layers::files_of(manifest, layer.as_ref()))
            .flat_map(|files| files.iter())
        {
            let written = l.destinations.get(&rule.span).copied().unwrap_or(rule.span);
            match spellings.get(&destination.folded()) {
                Some((spelling, first)) if *spelling != destination.as_str() => {
                    if reported.insert((written, *first)) {
                        l.report(
                            Diagnostic::new(
                                Code::Declaration(DeclarationCode::DestinationClash),
                                format!(
                                    "`{destination}` and `{spelling}` differ only in case and are one destination"
                                ),
                            )
                            .at(written)
                            .label(*first, "the spelling of an earlier layer")
                            .note(format!("both are layers of the environment `{name}`"))
                            .help(format!("spell it `{spelling}` in both layers")),
                        );
                    }
                }
                Some(_) => {}
                None => {
                    spellings.insert(destination.folded(), (destination.as_str(), written));
                }
            }
        }
    }
}

/// `E0129`: two environments claiming the same `activate_in` directory
/// (ASCII case ignored, `#326`).
pub(super) fn activate_in_clashes(l: &mut Lower, manifest: &Manifest) {
    let mut claimed: BTreeMap<String, (&str, &str, Span)> = BTreeMap::new();
    for (env_name, env) in manifest.environments.iter() {
        for dir in &env.activate_in {
            let folded = dir.value.folded();
            if let Some((first_env, first_dir, first_span)) = claimed.get(&folded) {
                if *first_env != env_name.as_str() {
                    l.report(
                        Diagnostic::new(
                            Code::Declaration(DeclarationCode::DestinationClash),
                            format!(
                                "`activate_in` directory `{}` of environment `{env_name}` is already claimed by `{first_env}`",
                                dir.value
                            ),
                        )
                        .at(dir.span)
                        .label(*first_span, format!("claimed as `{first_dir}` by `{first_env}` here"))
                        .help("bind each directory to at most one environment"),
                    );
                }
            } else {
                claimed.insert(folded, (env_name.as_str(), dir.value.as_str(), dir.span));
            }
        }
    }
}

/// `E0132`: a `{ env = "NAME" }` hook input naming a variable never set in any
/// `[env]`, `[environments.*.env]`, or that hook's own `env` table (`#795`).
pub(super) fn hook_env_inputs(l: &mut Lower, manifest: &Manifest) {
    let mut file_vars: BTreeSet<&VarName> = manifest.env.keys().collect();
    for env in manifest.environments.values() {
        file_vars.extend(env.env.keys());
    }
    let hooks = std::iter::once(&manifest.hooks)
        .chain(manifest.environments.values().map(|e| &e.hooks))
        .flat_map(|table| table.iter());
    for (hook_name, hook) in hooks {
        for selector in &hook.value.inputs {
            if let InputSelector::Variable(var) = &selector.value
                && !file_vars.contains(var)
                && !hook.value.env.contains_key(var)
            {
                l.report(
                    Diagnostic::new(
                        Code::Declaration(DeclarationCode::UnboundHookInput),
                        format!(
                            "hook `{hook_name}` watches variable `{var}`, which is not set in `[env]` or this hook's `env`"
                        ),
                    )
                    .at(selector.span)
                    .help(format!(
                        "set `{var}` under `[env]`, `[environments.NAME.env]`, or `[hooks.{hook_name}.env]`"
                    )),
                );
            }
        }
    }
}
