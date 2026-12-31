//! Spec: docs/spec/manifest.md
//!
//! `{ KIND = "LOCATION", version = …, … }`: the table form.

use super::bin::bin;
use super::parts::parts;
use super::short::{source, version};
use super::{KINDS, Kind};
use crate::diag::{Code, Diagnostic, FileCode, Spanned};
use crate::lower::{Lower, invalid};
use crate::model::{Source, Tool};
use crate::names::{Channel, GithubHost, Glob, MatchSpec, Version};
use crate::syntax::{Entry, Node, Table, Value};

/// `{ KIND = "LOCATION", version = …, … }`.
pub(super) fn long(l: &mut Lower, mut table: Table, tool: &str) -> Option<Tool> {
    let mut sources: Vec<(Kind, Entry)> = KINDS
        .iter()
        .filter_map(|(key, kind)| Some((*kind, table.take(key)?)))
        .collect();
    sources.sort_by_key(|(_, entry)| entry.key.span);
    let mut sources = sources.into_iter();
    let (kind, entry) = match (sources.next(), sources.next()) {
        (Some(one), None) => one,
        (None, _) => {
            l.report(
                Diagnostic::new(Code::File(FileCode::UnknownSource), format!("the tool `{tool}` has no source"))
                    .at(table.span)
                    .help("add one of `github`, `conda`, `git`, `url`, `path` or `editable`, as in `{ github = \"OWNER/REPO\" }`"),
            );
            return None;
        }
        (Some((first, _)), Some((second, extra))) => {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::UnknownSource),
                    format!(
                        "the tool `{tool}` has two sources, `{}` and `{}`",
                        first.name(),
                        second.name()
                    ),
                )
                .at(extra.key.span)
                .help("keep one source; a second tool needs a name of its own"),
            );
            return None;
        }
    };
    let source = match (kind, entry.value.value) {
        (Kind::Url, Value::Table(parts)) => self::parts(l, parts),
        (_, value) => l
            .string(
                Node {
                    value,
                    span: entry.value.span,
                },
                &format!("`{}`", kind.name()),
            )
            .and_then(|text| source(l, kind, &text.value, text.span)),
    };

    let (mut version_req, mut asset, mut commands, mut glibc) = (None, None, None, None);
    let (mut with, mut channels) = (Vec::new(), Vec::new());
    let mut host = None;
    for key in [
        "version", "asset", "host", "bin", "with", "channels", "glibc",
    ] {
        let Some(entry) = table.take(key) else {
            continue;
        };
        let (applies, to) = kind.takes(key);
        if !applies {
            l.report(
                Diagnostic::new(
                    Code::File(FileCode::KeyNotForSource),
                    format!("`{key}` is not valid for a `{}` tool", kind.name()),
                )
                .at(entry.key.span)
                .help(format!("remove it; `{key}` belongs to {to}")),
            );
            continue;
        }
        let what = format!("`{key}`");
        match key {
            "version" => {
                version_req = l
                    .string(entry.value, &what)
                    .and_then(|text| version(l, kind, &text.value, text.span));
            }
            "asset" => {
                asset = l.string(entry.value, &what).and_then(|text| {
                    Glob::name(&text.value)
                        .map_err(|why| {
                            l.report(invalid(
                                Code::File(FileCode::InvalidGlob),
                                "asset glob",
                                &text,
                                why,
                            ))
                        })
                        .ok()
                });
            }
            "host" => {
                host = l
                    .string(entry.value, &what)
                    .and_then(|text| github_host(l, &text))
            }
            "bin" => commands = bin(l, entry.value, tool),
            "with" => {
                for text in l.strings(entry.value, &what).unwrap_or_default() {
                    match MatchSpec::new(&text.value) {
                        Ok(spec) => with.push(spec),
                        Err(why) => l.report(
                            invalid(Code::File(FileCode::InvalidVersion), "match specification", &text, why)
                                .help("write a package and optionally a version, as in \"numpy\" or \"gxx=15\""),
                        ),
                    }
                }
            }
            "channels" => {
                let node_span = entry.value.span;
                let listed = l.strings(entry.value, &what);
                if listed.as_ref().is_some_and(Vec::is_empty) {
                    l.report(
                        Diagnostic::new(
                            Code::File(FileCode::WrongType),
                            "`channels` must name at least one channel",
                        )
                        .at(node_span)
                        .help("remove the key to use `conda-forge`"),
                    );
                }
                for text in listed.unwrap_or_default() {
                    match Channel::new(&text.value) {
                        Ok(channel) => channels.push(channel),
                        Err(why) => l.report(invalid(
                            Code::File(FileCode::InvalidName),
                            "channel",
                            &text,
                            why,
                        )),
                    }
                }
            }
            "glibc" => {
                glibc = l.string(entry.value, &what).and_then(|text| {
                    Version::new(&text.value)
                        .map_err(|why| {
                            l.report(invalid(
                                Code::File(FileCode::InvalidVersion),
                                "glibc version",
                                &text,
                                why,
                            ))
                        })
                        .ok()
                });
            }
            // The loop names every key matched above.
            _ => {}
        }
    }
    l.unknown(
        table,
        &format!("the tool `{tool}`"),
        "a source (`github`, `conda`, `git`, `url`, `path` or `editable`) and `version`, `asset`, `host`, `bin`, `with`, `channels`, `glibc`",
    );
    // `host` is only taken for a `github` tool, so it is `None` for the others.
    let source = match source? {
        Source::Github { owner, repo, .. } => Source::Github { host, owner, repo },
        other @ (Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_)
        | Source::Editable(_)) => other,
    };
    Some(Tool {
        source,
        version: version_req,
        asset,
        bin: commands,
        with,
        channels,
        glibc,
    })
}

/// `host`: the name of a GitHub Enterprise Server (`E0111`).
fn github_host(l: &mut Lower, text: &Spanned<String>) -> Option<GithubHost> {
    match GithubHost::new(&text.value) {
        Ok(host) => Some(host),
        Err(why) => {
            let diagnostic = invalid(Code::File(FileCode::InvalidHost), "`host`", text, why);
            l.report(if text.value == "github.com" {
                diagnostic.help("remove the line: a tool without `host` comes from github.com")
            } else {
                diagnostic
                    .help("write the server's name alone, as in `host = \"ghe.corp.example\"`")
            });
            None
        }
    }
}
