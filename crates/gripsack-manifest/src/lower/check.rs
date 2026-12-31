//! Spec: docs/spec/manifest.md
//!
//! The cross-checks that need the whole file: every `tool = "NAME"` names a
//! tool, and no two layers of one environment spell a destination in two
//! cases. Unique tool names are checked where a tool is declared
//! (`tools.rs`), `extends` where the environments are (`environments.rs`).

use super::Lower;
use crate::diag::{Code, DeclarationCode, Diagnostic, Span};
use crate::layers;
use crate::model::{EnvPart, EnvValue, InputSelector, Manifest, Map};
use crate::names::{EnvName, VarName};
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
/// the table is lowered. A spelling an environment removes is free again.
pub(super) fn destinations(l: &mut Lower, manifest: &Manifest) {
    let mut reported: BTreeSet<(Span, Span)> = BTreeSet::new();
    for name in manifest.environments.keys() {
        let mut spellings: BTreeMap<String, (&str, Span)> = BTreeMap::new();
        for layer in layers::order(manifest, Some(name)) {
            for removed in layers::removed_files(manifest, layer.as_ref()) {
                spellings.retain(|folded, _| !removed.covers(folded));
            }
            let files = layers::files_of(manifest, layer.as_ref());
            for (destination, rule) in files.into_iter().flat_map(|files| files.iter()) {
                let written = l.destinations.get(&rule.span).copied().unwrap_or(rule.span);
                match spellings.get(&destination.folded()) {
                    Some((spelling, first)) if *spelling != destination.as_str() => {
                        if reported.insert((written, *first)) {
                            let first = (*spelling, *first);
                            l.report(two_spellings(name, (destination.as_str(), written), first));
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
}

fn two_spellings(
    environment: &EnvName,
    (destination, at): (&str, Span),
    (spelling, first): (&str, Span),
) -> Diagnostic {
    Diagnostic::new(
        Code::Declaration(DeclarationCode::DestinationClash),
        format!("`{destination}` and `{spelling}` differ only in case and are one destination"),
    )
    .at(at)
    .label(first, "the spelling of an earlier layer")
    .note(format!(
        "both are layers of the environment `{environment}`"
    ))
    .help(format!("spell it `{spelling}` in both layers"))
}

/// `E0135`: a removal of a tool, a variable, a hook or a mirror that no layer
/// before it has, in any environment. Those of files need the home trees
/// (`home::unused_removals`).
pub(super) fn removals(l: &mut Lower, m: &Manifest) {
    // An entry left out for another error is not missing.
    if !l.out.is_empty() {
        return;
    }
    let mut found = Vec::new();
    for (name, e) in m.environments.iter() {
        let of = |layer: Option<&EnvName>| layer.and_then(|layer| m.environments.get(layer));
        let mut unused = Unused {
            m,
            name,
            found: &mut found,
        };
        unused.look("tools", &e.removed.tools, |layer| {
            of(layer).map_or(&m.tools, |e| &e.tools).keys().collect()
        });
        unused.look("env", &e.removed.env, |layer| {
            of(layer).map_or(&m.env, |e| &e.env).keys().collect()
        });
        unused.look("hooks", &e.removed.hooks, |layer| {
            of(layer).map_or(&m.hooks, |e| &e.hooks).keys().collect()
        });
        unused.look("mirrors", &e.removed.mirrors, |layer| {
            of(layer)
                .map_or(&m.mirrors, |e| &e.mirrors)
                .keys()
                .collect()
        });
    }
    for diagnostic in found {
        l.report(diagnostic);
    }
}

/// The search for removals of the layer `name` that remove nothing.
struct Unused<'m, 'f> {
    m: &'m Manifest,
    name: &'m EnvName,
    found: &'f mut Vec<Diagnostic>,
}

impl<'m> Unused<'m, '_> {
    fn look<K: Ord + std::fmt::Display + 'm>(
        &mut self,
        table: &str,
        removed: &Map<K, Span>,
        keys: impl Fn(Option<&EnvName>) -> Vec<&'m K>,
    ) {
        if removed.is_empty() {
            return;
        }
        let earlier: BTreeSet<&K> = layers::before(self.m, self.name)
            .iter()
            .flat_map(|layer| keys(layer.as_ref()))
            .collect();
        for (key, span) in removed.iter().filter(|(key, _)| !earlier.contains(key)) {
            let names: Vec<String> = earlier.iter().map(ToString::to_string).collect();
            self.found.push(nothing_removed(
                &format!("`[environments.{}.{table}]`", self.name),
                &key.to_string(),
                *span,
                names.iter().map(String::as_str),
            ));
        }
    }
}

/// `E0135`: `place` removes `key`, which no layer before it gives.
pub(crate) fn nothing_removed<'a>(
    place: &str,
    key: &str,
    at: Span,
    earlier: impl Iterator<Item = &'a str>,
) -> Diagnostic {
    let diagnostic = Diagnostic::new(
        Code::Declaration(DeclarationCode::NothingRemoved),
        format!("{place} removes `{key}`, which no layer before it has"),
    )
    .at(at);
    match crate::diag::did_you_mean(key, earlier) {
        Some(name) => diagnostic.help(format!("did you mean `{name}`?")),
        None => diagnostic.help(
            "delete the line; a layer removes only what the default or an environment it extends gives",
        ),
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
