//! Spec: docs/spec/manifest.md
//!
//! `[environments.NAME]`: `extends`, `glibc`, `tools`, `env`, and for home
//! `files`, `hooks`, `mirrors` and `bin`; what it removes from earlier
//! layers; and the checks on `extends` (docs/spec/machines.md).

use super::value::{self, Of};
use super::{Lower, defaults, files, home, hooks, invalid, mirrors, removals, tools};
use crate::diag::{Code, DeclarationCode, Diagnostic, FileCode, Span, Spanned};
use crate::layers;
use crate::model::{Environment, Map, Removals};
use crate::names::{Destination, EnvName, HookName, Invalid, ToolName, UrlPrefix, VarName};
use crate::syntax::{Node, Table};
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_HELP: &str =
    "`default` is every environment's first layer: write its content in the top-level tables";

/// Every environment as written, with what it extends.
type Written = BTreeMap<String, Vec<Spanned<EnvName>>>;

pub(super) fn lower(l: &mut Lower, node: Option<Node>) -> Map<EnvName, Environment> {
    let mut map = Map::new();
    let Some(table) = node.and_then(|node| l.table(node, "`environments`")) else {
        return map;
    };
    // Every environment as written, also one that did not lower: the valid
    // names in its `extends`.
    let mut written: Written = BTreeMap::new();
    for entry in table.into_entries() {
        let name = name(l, &entry.key);
        let mark = l.mark();
        let place = format!("`[environments.{}]`", entry.key.value);
        let Some(mut table) = l.table(entry.value, &place) else {
            continue;
        };
        let extends: Vec<Spanned<EnvName>> = table
            .take("extends")
            .and_then(|entry| l.strings(entry.value, "`extends`"))
            .unwrap_or_default()
            .iter()
            .filter_map(|text| Some(Spanned::new(self::name(l, text)?, text.span)))
            .collect();
        let part = |key: &str| format!("`[environments.{}.{key}]`", entry.key.value);
        let glibc = table
            .take("glibc")
            .and_then(|entry| defaults::glibc(l, entry.value));
        let mut tools = taken(l, &mut table, "tools");
        let mut env = taken(l, &mut table, "env");
        let mut files = taken(l, &mut table, "files");
        let mut hooks = taken(l, &mut table, "hooks");
        let mut mirrors = taken(l, &mut table, "mirrors");
        let (name_code, path_code) = (FileCode::InvalidName, FileCode::InvalidPath);
        let removed = Removals {
            tools: removed(l, &mut tools, ("tool name", name_code), ToolName::new),
            env: removed(l, &mut env, ("variable name", name_code), VarName::new),
            files: removed(l, &mut files, ("destination", path_code), Destination::new),
            hooks: removed(l, &mut hooks, ("hook name", name_code), HookName::new),
            mirrors: removed(
                l,
                &mut mirrors,
                ("mirror prefix", FileCode::InvalidMirror),
                UrlPrefix::new,
            ),
        };
        let environment = Environment {
            span: entry.key.span,
            extends: extends.clone(),
            glibc,
            tools: tools.map_or_else(Map::new, |table| tools::lower(l, table, &part("tools"))),
            env: env.map_or_else(Map::new, |table| {
                value::variables(l, table, &part("env"), Of::Environment)
            }),
            files: files.map_or_else(Map::new, |table| files::lower(l, table, &part("files"))),
            hooks: hooks.map_or_else(Map::new, |table| hooks::lower(l, table, &part("hooks"))),
            mirrors: mirrors
                .map_or_else(Map::new, |table| mirrors::lower(l, table, &part("mirrors"))),
            bin: table
                .take("bin")
                .and_then(|entry| home::bin(l, entry.value)),
            activate_in: table
                .take("activate_in")
                .map(|entry| activate_in(l, entry.value))
                .unwrap_or_default(),
            removed,
        };
        l.unknown(
            table,
            &place,
            "`extends`, `glibc`, `tools`, `env`, `files`, `hooks`, `mirrors`, `bin` and `activate_in`",
        );
        written.insert(entry.key.value.clone(), extends);
        if let (Some(name), true) = (name, l.clean_since(mark)) {
            map.insert(name, environment);
        }
    }
    extends(l, &written);
    cycles(l, &written);
    map
}

/// The table under `key`, if the environment has one.
fn taken(l: &mut Lower, table: &mut Table, key: &str) -> Option<Table> {
    let entry = table.take(key)?;
    l.table(entry.value, &format!("`{key}`"))
}

/// The keys that `{ remove = true }` takes away in `table`, out of it.
fn removed<K: Ord>(
    l: &mut Lower,
    table: &mut Option<Table>,
    (what, code): (&str, FileCode),
    parse: impl Fn(&str) -> Result<K, Invalid>,
) -> Map<K, Span> {
    let mut map = Map::new();
    let Some(table) = table else {
        return map;
    };
    for key in removals::take(l, table) {
        match parse(&key.value) {
            Ok(name) => {
                map.insert(name, key.span);
            }
            Err(why) => l.report(invalid(Code::File(code), what, &key, why)),
        }
    }
    map
}

fn activate_in(l: &mut Lower, node: Node) -> Vec<Spanned<Destination>> {
    let mut dirs = Vec::new();
    for text in l.strings(node, "`activate_in`").unwrap_or_default() {
        match Destination::new(&text.value) {
            Ok(dir) => dirs.push(Spanned::new(dir, text.span)),
            Err(why) => l.report(
                invalid(Code::File(FileCode::InvalidPath), "activation directory", &text, why).help(
                    "write each directory as `\"~/PATH\"` or as an absolute path, as in `activate_in = [\"~/workspace/cpp\"]`",
                ),
            ),
        }
    }
    dirs
}

fn name(l: &mut Lower, text: &Spanned<String>) -> Option<EnvName> {
    match EnvName::new(&text.value) {
        Ok(name) => Some(name),
        Err(why) => {
            let diagnostic = invalid(
                Code::File(FileCode::InvalidName),
                "environment name",
                text,
                why,
            );
            l.report(if text.value == EnvName::DEFAULT {
                diagnostic.help(DEFAULT_HELP)
            } else {
                diagnostic
            });
            None
        }
    }
}

fn refuse(message: String, at: Span) -> Diagnostic {
    Diagnostic::new(Code::Declaration(DeclarationCode::InvalidExtends), message).at(at)
}

/// Every name in `extends` is another environment of the file, listed once.
fn extends(l: &mut Lower, written: &Written) {
    for (environment, list) in written {
        let mut seen: Vec<&Spanned<EnvName>> = Vec::new();
        for layer in list {
            let layer_name = layer.value.as_str();
            if layer_name == environment {
                l.report(
                    refuse(format!("`{environment}` extends itself"), layer.span)
                        .help(format!("remove \"{layer_name}\" from the list")),
                );
            } else if let Some(first) = seen.iter().find(|earlier| earlier.value == layer.value) {
                l.report(
                    refuse(
                        format!("`extends` of `{environment}` lists `{layer_name}` twice"),
                        layer.span,
                    )
                    .label(first.span, "first listed here")
                    .help("list it once; the first place in the list is the one that counts"),
                );
            } else if !written.contains_key(layer_name) {
                l.report(unknown_layer(environment, layer, written));
            }
            seen.push(layer);
        }
    }
}

/// `E0127` for each cycle of two environments or more, once, from its first
/// environment by name. One that extends itself is `extends`'.
fn cycles(l: &mut Lower, written: &Written) {
    let graph: Vec<(&str, Vec<&str>)> = written
        .iter()
        .map(|(name, list)| {
            let others = list.iter().map(|layer| layer.value.as_str());
            (
                name.as_str(),
                others.filter(|other| other != name).collect(),
            )
        })
        .collect();
    let mut reported: BTreeSet<Vec<usize>> = BTreeSet::new();
    for name in written.keys() {
        let Err(mut cycle) = layers::linear(&graph, name) else {
            continue;
        };
        let first = cycle.iter().min().copied();
        let at = cycle.iter().position(|id| Some(*id) == first);
        cycle.rotate_left(at.unwrap_or(0));
        if !cycle.is_empty() && reported.insert(cycle.clone()) {
            let names: Vec<&str> = cycle
                .iter()
                .filter_map(|id| graph.get(*id).map(|(name, _)| *name))
                .collect();
            l.report(cycle_of(&names, written));
        }
    }
}

/// The cycle `names`: each extends the next, and the last the first.
fn cycle_of(names: &[&str], written: &Written) -> Diagnostic {
    let next = names.iter().cycle().skip(1);
    let steps: Vec<(&str, &str, Option<Span>)> = names
        .iter()
        .zip(next)
        .map(|(name, layer)| {
            let entry = written
                .get(*name)
                .and_then(|list| list.iter().find(|entry| entry.value.as_str() == *layer));
            (*name, *layer, entry.map(|entry| entry.span))
        })
        .collect();
    let path: Vec<String> = steps
        .iter()
        .map(|(name, _, _)| format!("`{name}` extends "))
        .collect();
    let start = names.first().copied().unwrap_or_default();
    let mut diagnostic = Diagnostic::new(
        Code::Declaration(DeclarationCode::InvalidExtends),
        format!("`extends` makes a cycle: {}`{start}`", path.concat()),
    );
    if let Some(((name, layer, span), before)) = steps.split_last() {
        if let Some(span) = span {
            diagnostic = diagnostic.at(*span);
        }
        for (name, layer, span) in before {
            if let Some(span) = span {
                diagnostic = diagnostic.label(*span, format!("`{name}` extends `{layer}` here"));
            }
        }
        diagnostic = diagnostic.help(format!(
            "a layer comes before what extends it: remove one of these, such as \"{layer}\" from the list of `{name}`"
        ));
    }
    diagnostic
}

/// An `extends` entry that names no environment of the file.
fn unknown_layer(environment: &str, layer: &Spanned<EnvName>, written: &Written) -> Diagnostic {
    let layer_name = layer.value.as_str();
    let others = || {
        written
            .keys()
            .filter(|name| *name != environment)
            .map(String::as_str)
    };
    let known: Vec<_> = others().map(|name| format!("`{name}`")).collect();
    let suggestion = crate::diag::did_you_mean(layer_name, others());
    let mut diagnostic = Diagnostic::new(
        Code::Declaration(DeclarationCode::UnknownEnvironment),
        format!("`extends` of `{environment}` names `{layer_name}`, which is not an environment of this file"),
    )
    .at(layer.span);
    if let Some(env_name) = suggestion {
        diagnostic = diagnostic.help(format!("did you mean `{env_name}`?"));
    }
    if known.is_empty() {
        diagnostic.note("this file has no other environment")
    } else {
        diagnostic.note(format!("the other environments are {}", known.join(", ")))
    }
}
