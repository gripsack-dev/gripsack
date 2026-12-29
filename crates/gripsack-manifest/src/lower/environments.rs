//! Spec: docs/spec/manifest.md
//!
//! `[environments.NAME]`: `extends`, `glibc`, `tools`, `env`, and for home
//! `files`, `hooks`, `mirrors` and `bin`; and the checks on `extends`
//! (docs/spec/machines.md).

use super::{Lower, defaults, env, files, home, hooks, invalid, mirrors, tools};
use crate::diag::{Code, Diagnostic, Span, Spanned};
use crate::model::{Environment, Map};
use crate::names::{Destination, EnvName};
use crate::syntax::Node;
use std::collections::BTreeMap;

const DEFAULT_HELP: &str =
    "`default` is every environment's first layer: write its content in the top-level tables";

/// Every environment as written: where, and its `extends` when it has one.
type Written = BTreeMap<String, (Span, Option<Vec<Spanned<EnvName>>>)>;

pub(super) fn lower(l: &mut Lower, node: Option<Node>) -> Map<EnvName, Environment> {
    let mut map = Map::new();
    let Some(table) = node.and_then(|node| l.table(node, "`environments`")) else {
        return map;
    };
    // Every environment as written, also one that did not lower: whether it
    // has an `extends`, and the valid names in it.
    let mut written: Written = BTreeMap::new();
    for entry in table.into_entries() {
        let name = name(l, &entry.key);
        let mark = l.mark();
        let place = format!("`[environments.{}]`", entry.key.value);
        let Some(mut table) = l.table(entry.value, &place) else {
            continue;
        };
        let extends = table.take("extends").map(|entry| {
            let names = l.strings(entry.value, "`extends`").unwrap_or_default();
            names
                .iter()
                .filter_map(|text| Some(Spanned::new(self::name(l, text)?, text.span)))
                .collect::<Vec<_>>()
        });
        let part = |key: &str| format!("`[environments.{}.{key}]`", entry.key.value);
        let glibc = table
            .take("glibc")
            .and_then(|entry| defaults::glibc(l, entry.value));
        let environment = Environment {
            span: entry.key.span,
            extends: extends.clone().unwrap_or_default(),
            glibc,
            tools: match table
                .take("tools")
                .and_then(|e| l.table(e.value, "`tools`"))
            {
                Some(table) => tools::lower(l, table, &part("tools")),
                None => Map::new(),
            },
            env: match table.take("env").and_then(|e| l.table(e.value, "`env`")) {
                Some(table) => env::lower(l, table, &part("env")),
                None => Map::new(),
            },
            files: match table
                .take("files")
                .and_then(|e| l.table(e.value, "`files`"))
            {
                Some(table) => files::lower(l, table, &part("files")),
                None => Map::new(),
            },
            hooks: match table
                .take("hooks")
                .and_then(|e| l.table(e.value, "`hooks`"))
            {
                Some(table) => hooks::lower(l, table, &part("hooks")),
                None => Map::new(),
            },
            mirrors: match table
                .take("mirrors")
                .and_then(|e| l.table(e.value, "`mirrors`"))
            {
                Some(table) => mirrors::lower(l, table, &part("mirrors")),
                None => Map::new(),
            },
            bin: table
                .take("bin")
                .and_then(|entry| home::bin(l, entry.value)),
            activate_in: table
                .take("activate_in")
                .map(|entry| activate_in(l, entry.value))
                .unwrap_or_default(),
        };
        l.unknown(
            table,
            &place,
            "`extends`, `glibc`, `tools`, `env`, `files`, `hooks`, `mirrors`, `bin` and `activate_in`",
        );
        written.insert(entry.key.value.clone(), (entry.key.span, extends));
        if let (Some(name), true) = (name, l.clean_since(mark)) {
            map.insert(name, environment);
        }
    }
    extends(l, &written);
    map
}

fn activate_in(l: &mut Lower, node: Node) -> Vec<Spanned<Destination>> {
    let mut dirs = Vec::new();
    for text in l.strings(node, "`activate_in`").unwrap_or_default() {
        match Destination::new(&text.value) {
            Ok(dir) => dirs.push(Spanned::new(dir, text.span)),
            Err(why) => l.report(
                invalid(Code::InvalidPath, "activation directory", &text, why).help(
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
            let diagnostic = invalid(Code::InvalidName, "environment name", text, why);
            l.report(if text.value == EnvName::DEFAULT {
                diagnostic.help(DEFAULT_HELP)
            } else {
                diagnostic
            });
            None
        }
    }
}

/// Every name in `extends` is another environment of the file that has no
/// `extends` of its own, listed once: the order of layers is the list as
/// written and no cycle can be written.
fn extends(l: &mut Lower, written: &Written) {
    for (environment, (_, list)) in written {
        let mut seen: Vec<&Spanned<EnvName>> = Vec::new();
        for layer in list.iter().flatten() {
            let layer_name = layer.value.as_str();
            let refuse =
                |message: String| Diagnostic::new(Code::InvalidExtends, message).at(layer.span);
            if layer_name == environment {
                l.report(
                    refuse(format!("`{environment}` extends itself"))
                        .help(format!("remove \"{layer_name}\" from the list")),
                );
            } else if let Some(first) = seen.iter().find(|earlier| earlier.value == layer.value) {
                l.report(
                    refuse(format!(
                        "`extends` of `{environment}` lists `{layer_name}` twice"
                    ))
                    .label(first.span, "first listed here")
                    .help("list it once; the order of layers is the list as written"),
                );
            } else {
                match written.get(layer_name) {
                    None => {
                        let known: Vec<_> = written
                            .keys()
                            .filter(|name| *name != environment)
                            .map(|name| format!("`{name}`"))
                            .collect();
                        let suggestion = crate::diag::did_you_mean(
                            layer_name,
                            written
                                .keys()
                                .filter(|name| *name != environment)
                                .map(String::as_str),
                        );
                        let mut diagnostic = Diagnostic::new(
                            Code::UnknownEnvironment,
                            format!("`extends` of `{environment}` names `{layer_name}`, which is not an environment of this file"),
                        )
                        .at(layer.span);
                        if let Some(env_name) = suggestion {
                            diagnostic = diagnostic.help(format!("did you mean `{env_name}`?"));
                        }
                        l.report(if known.is_empty() {
                            diagnostic.note("this file has no other environment")
                        } else {
                            diagnostic
                                .note(format!("the other environments are {}", known.join(", ")))
                        });
                    }
                    Some((declared, Some(inner))) => {
                        let mut flat: Vec<String> = Vec::new();
                        for name in inner
                            .iter()
                            .map(|name| name.value.as_str())
                            .chain([layer_name])
                        {
                            let quoted = format!("\"{name}\"");
                            if !flat.contains(&quoted) {
                                flat.push(quoted);
                            }
                        }
                        l.report(
                            refuse(format!(
                                "`{environment}` extends `{layer_name}`, which has an `extends` of its own"
                            ))
                            .label(*declared, "this environment extends others")
                            .help(format!(
                                "list its layers here instead of \"{layer_name}\": {}",
                                flat.join(", ")
                            )),
                        );
                    }
                    Some((_, None)) => {}
                }
            }
            seen.push(layer);
        }
    }
}
