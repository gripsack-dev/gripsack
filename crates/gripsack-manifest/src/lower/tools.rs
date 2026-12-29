//! Spec: docs/spec/manifest.md
//!
//! `[tools]` and `[environments.NAME.tools]`. The short form
//! `"KIND:LOCATION[@VERSION]"` and the table form lower to the same `Tool`.

use super::{Lower, invalid};
use crate::diag::{Code, Diagnostic, Span, Spanned};
use crate::model::{Bin, Map, Source, Tool};
use crate::names::{
    Channel, CommandName, GitUrl, GithubHost, Glob, HttpsUrl, MatchSpec, Owner, PackageName,
    RelPath, Repo, ToolName, Version, VersionKind, VersionReq,
};
use crate::syntax::{Entry, Node, Table, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Github,
    Conda,
    Git,
    Url,
    Path,
}

const KINDS: [(&str, Kind); 5] = [
    ("github", Kind::Github),
    ("conda", Kind::Conda),
    ("git", Kind::Git),
    ("url", Kind::Url),
    ("path", Kind::Path),
];

const SOURCES: &str = "`github:`, `conda:`, `git:`, `url:` and `path:`";

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Github => "github",
            Kind::Conda => "conda",
            Kind::Git => "git",
            Kind::Url => "url",
            Kind::Path => "path",
        }
    }

    fn version(self) -> Option<VersionKind> {
        match self {
            Kind::Github => Some(VersionKind::Release),
            Kind::Conda => Some(VersionKind::Conda),
            Kind::Git => Some(VersionKind::GitRef),
            Kind::Url | Kind::Path => None,
        }
    }

    /// Whether a key of the table form applies to this source, and the
    /// sources it does apply to.
    fn takes(self, key: &str) -> (bool, &'static str) {
        match key {
            "version" => (
                self.version().is_some(),
                "`github`, `conda` and `git` tools",
            ),
            "asset" | "host" => (self == Kind::Github, "`github` tools"),
            "with" | "channels" => (self == Kind::Conda, "`conda` tools"),
            "glibc" => (
                matches!(self, Kind::Conda | Kind::Github | Kind::Url),
                "`conda`, `github` and `url` tools",
            ),
            _ => (true, "every tool"),
        }
    }
}

pub(super) fn lower(l: &mut Lower, table: Table, place: &str) -> Map<ToolName, Spanned<Tool>> {
    let mut map = Map::new();
    for entry in table.into_entries() {
        let span = entry.value.span;
        let name = name(l, &entry.key, place);
        let mark = l.mark();
        let tool = match entry.value.value {
            Value::String(text) => short(l, &Spanned::new(text, span)),
            Value::Table(table) => long(l, table, &entry.key.value),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                l.wrong_type(
                    &entry.value,
                    &format!("the tool `{}`", entry.key.value),
                    "a string such as \"github:OWNER/REPO\" or a table",
                );
                None
            }
        };
        if let (Some(name), Some(tool), true) = (name, tool, l.clean_since(mark)) {
            map.insert(name, Spanned::new(tool, span));
        }
    }
    map
}

/// A tool's name, unique in the file (`E0120`).
fn name(l: &mut Lower, key: &Spanned<String>, place: &str) -> Option<ToolName> {
    let name = match ToolName::new(&key.value) {
        Ok(name) => name,
        Err(why) => {
            l.report(invalid(Code::InvalidName, "tool name", key, why));
            return None;
        }
    };
    if let Some(first) = l.declared.get(&key.value).copied() {
        l.report(
            Diagnostic::new(
                Code::DuplicateTool,
                format!("the tool name `{}` is used twice", key.value),
            )
            .at(key.span)
            .label(first, "first declared here")
            .note(format!(
                "tool names are unique in the file, across the default and every environment; this one is in {place}"
            ))
            .help("give one of the two another name"),
        );
        return None;
    }
    l.declared.insert(key.value.clone(), key.span);
    Some(name)
}

/// `"KIND:LOCATION[@VERSION]"`.
fn short(l: &mut Lower, text: &Spanned<String>) -> Option<Tool> {
    let malformed = |message: String| {
        Diagnostic::new(Code::UnknownSource, message)
            .at(text.span)
            .help(format!(
                "write \"KIND:LOCATION\" or \"KIND:LOCATION@VERSION\"; the sources are {SOURCES}"
            ))
    };
    let Some((kind_name, rest)) = text.value.split_once(':') else {
        l.report(malformed(format!(
            "`{}` does not name a source",
            text.value
        )));
        return None;
    };
    let Some(kind) = KINDS
        .iter()
        .find(|(name, _)| *name == kind_name)
        .map(|(_, kind)| *kind)
    else {
        l.report(malformed(format!("unknown source `{kind_name}:`")));
        return None;
    };
    let (location, version) = match kind {
        Kind::Github | Kind::Conda => match rest.split_once('@') {
            Some((location, version)) => (location, Some(version)),
            None => (rest, None),
        },
        Kind::Git => git_ref(rest),
        Kind::Url | Kind::Path => (rest, None),
    };
    let source = source(l, kind, location, text.span);
    let version = match version {
        Some(version) => Some(self::version(l, kind, version, text.span)?),
        None => None,
    };
    Some(Tool {
        source: source?,
        version,
        asset: None,
        bin: None,
        with: Vec::new(),
        channels: Vec::new(),
        glibc: None,
    })
}

/// Splits `URL[@REF]`: the ref follows the last `@` of the URL's path, so the
/// user of `ssh://git@host/…` is not taken for one.
pub(crate) fn git_ref(rest: &str) -> (&str, Option<&str>) {
    let path_start = rest
        .find("://")
        .and_then(|scheme| {
            let after = scheme.saturating_add(3);
            rest.get(after..)?
                .find('/')
                .map(|slash| after.saturating_add(slash))
        })
        .unwrap_or(rest.len());
    let (head, path) = rest.split_at(path_start);
    match path.rfind('@') {
        Some(at) => {
            let (location, version) = rest.split_at(head.len().saturating_add(at));
            (location, version.strip_prefix('@'))
        }
        None => (rest, None),
    }
}

/// The source named by `location`, at `span`.
fn source(l: &mut Lower, kind: Kind, location: &str, span: Span) -> Option<Source> {
    let text = Spanned::new(location.to_owned(), span);
    let in_table = "; in a table, the version is `version = \"…\"`";
    let hint = |form: &str| {
        if location.contains('@') {
            format!("write {form}{in_table}")
        } else {
            format!("write {form}")
        }
    };
    let checked = match kind {
        Kind::Github => location
            .split_once('/')
            .ok_or(crate::names::Invalid("it is not `OWNER/REPO`"))
            .and_then(|(owner, repo)| {
                Ok(Source::Github {
                    host: None,
                    owner: Owner::new(owner)?,
                    repo: Repo::new(repo)?,
                })
            })
            .map_err(|why| {
                invalid(Code::UnknownSource, "GitHub repository", &text, why)
                    .help(hint("`github:OWNER/REPO`"))
            }),
        Kind::Conda => PackageName::new(location)
            .map(|package| Source::Conda { package })
            .map_err(|why| {
                invalid(Code::UnknownSource, "Conda package", &text, why)
                    .help(hint("`conda:PACKAGE`"))
            }),
        Kind::Git => GitUrl::new(location)
            .map(|url| Source::Git { url })
            .map_err(|why| {
                invalid(Code::UnknownSource, "Git URL", &text, why)
                    .help("write `git:https://HOST/PATH` or `git:ssh://USER@HOST/PATH`")
            }),
        Kind::Url => HttpsUrl::new(location).map(Source::Url).map_err(|why| {
            invalid(Code::UnknownSource, "download URL", &text, why)
                .help("write `url:https://HOST/PATH`")
        }),
        Kind::Path => RelPath::new(location).map(Source::Path).map_err(|why| {
            invalid(Code::InvalidPath, "path", &text, why)
                .help("write `path:DIR`, a directory inside the workspace")
        }),
    };
    match checked {
        Ok(source) => Some(source),
        Err(diagnostic) => {
            l.report(diagnostic);
            None
        }
    }
}

fn version(l: &mut Lower, kind: Kind, text: &str, span: Span) -> Option<VersionReq> {
    let version_kind = kind.version()?;
    let what = match version_kind {
        VersionKind::Release => "release version",
        VersionKind::Conda => "Conda version",
        VersionKind::GitRef => "Git ref",
    };
    match VersionReq::new(version_kind, text) {
        Ok(version) => Some(version),
        Err(why) => {
            l.report(invalid(
                Code::InvalidVersion,
                what,
                &Spanned::new(text.to_owned(), span),
                why,
            ));
            None
        }
    }
}

/// `{ KIND = "LOCATION", version = …, … }`.
fn long(l: &mut Lower, mut table: Table, tool: &str) -> Option<Tool> {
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
                Diagnostic::new(Code::UnknownSource, format!("the tool `{tool}` has no source"))
                    .at(table.span)
                    .help("add one of `github`, `conda`, `git`, `url` or `path`, as in `{ github = \"OWNER/REPO\" }`"),
            );
            return None;
        }
        (Some((first, _)), Some((second, extra))) => {
            l.report(
                Diagnostic::new(
                    Code::UnknownSource,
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
                    Code::KeyNotForSource,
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
                            l.report(invalid(Code::InvalidGlob, "asset glob", &text, why))
                        })
                        .ok()
                });
            }
            "host" => {
                host = l
                    .string(entry.value, &what)
                    .and_then(|text| github_host(l, &text))
            }
            "bin" => commands = bin(l, entry.value),
            "with" => {
                for text in l.strings(entry.value, &what).unwrap_or_default() {
                    match MatchSpec::new(&text.value) {
                        Ok(spec) => with.push(spec),
                        Err(why) => l.report(
                            invalid(Code::InvalidVersion, "match specification", &text, why)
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
                            Code::WrongType,
                            "`channels` must name at least one channel",
                        )
                        .at(node_span)
                        .help("remove the key to use `conda-forge`"),
                    );
                }
                for text in listed.unwrap_or_default() {
                    match Channel::new(&text.value) {
                        Ok(channel) => channels.push(channel),
                        Err(why) => l.report(invalid(Code::InvalidName, "channel", &text, why)),
                    }
                }
            }
            "glibc" => {
                glibc = l.string(entry.value, &what).and_then(|text| {
                    Version::new(&text.value)
                        .map_err(|why| {
                            l.report(invalid(Code::InvalidVersion, "glibc version", &text, why))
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
        "a source (`github`, `conda`, `git`, `url` or `path`) and `version`, `asset`, `host`, `bin`, `with`, `channels`, `glibc`",
    );
    // `host` is only taken for a `github` tool, so it is `None` for the others.
    let source = match source? {
        Source::Github { owner, repo, .. } => Source::Github { host, owner, repo },
        other @ (Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_)) => other,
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

/// `url = { PATH = "URL", … }`: a tool made of parts (#633). Each path is a
/// `RelPath` (`E0106`) and each URL an `https` one (`E0104`); two paths
/// where one is the other or lies inside it, ASCII case ignored, cannot
/// share one tree (`E0129`, at the second, by the kernel's `parts::clash`,
/// the decision the store makes); an empty table is `E0103`.
fn parts(l: &mut Lower, table: Table) -> Option<Source> {
    let span = table.span;
    let entries = table.into_entries();
    if entries.is_empty() {
        l.report(
            Diagnostic::new(Code::WrongType, "`url` names no part")
                .at(span)
                .help("map each path in the tool's tree to its URL, as in `url = { \"font.ttf\" = \"https://HOST/font.ttf\" }`, or write one URL as a string"),
        );
        return None;
    }
    let mut parts = Map::new();
    let mut ids: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    let mut placed: Vec<(String, Span, RelPath, Option<HttpsUrl>)> = Vec::new();
    let mut claims: Vec<gripsack_kernel::overlay::OverlayClaim> = Vec::new();
    let mut clean = true;
    for entry in entries {
        let path = match RelPath::new(&entry.key.value) {
            Ok(path) => Some(path),
            Err(why) => {
                l.report(
                    invalid(Code::InvalidPath, "part path", &entry.key, why)
                        .help("write a path inside the tool's tree, as in \"fonts/Regular.ttf\""),
                );
                None
            }
        };
        let url = l
            .string(entry.value, &format!("the URL of `{}`", entry.key.value))
            .and_then(|text| match HttpsUrl::new(&text.value) {
                Ok(url) => Some(url),
                Err(why) => {
                    l.report(
                        invalid(Code::UnknownSource, "download URL", &text, why)
                            .help("write `https://HOST/PATH`"),
                    );
                    None
                }
            });
        let Some(path) = path else {
            clean = false;
            continue;
        };
        let mut intern = |part: &str| {
            if let Some(&id) = ids.get(part) {
                return id;
            }
            let id = u32::try_from(ids.len()).unwrap_or(u32::MAX);
            ids.insert(part.to_owned(), id);
            id
        };
        let exact: Vec<u32> = path.as_str().split('/').map(&mut intern).collect();
        let folded: Vec<u32> = path
            .as_str()
            .split('/')
            .map(|component| intern(&component.to_ascii_lowercase()))
            .collect();
        let payload = u32::try_from(placed.len()).unwrap_or(u32::MAX);
        claims.push(gripsack_kernel::overlay::OverlayClaim {
            path: exact,
            case_key: folded,
            layer: 0,
            kind: gripsack_kernel::overlay::EntryKind::Part,
            payload,
        });
        placed.push((entry.key.value.clone(), entry.key.span, path, url));
    }
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    let mut dropped: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    loop {
        match gripsack_kernel::overlay::resolve_overlay_sorted(&claims) {
            Ok(_) => break,
            Err(gripsack_kernel::overlay::OverlayError::PathClash { first, second }) => {
                let (earlier, later) = if first <= second {
                    (first, second)
                } else {
                    (second, first)
                };
                if let (
                    Some((first_name, first_span, _, _)),
                    Some((second_name, second_span, _, _)),
                ) = (
                    usize::try_from(earlier).ok().and_then(|i| placed.get(i)),
                    usize::try_from(later).ok().and_then(|i| placed.get(i)),
                ) {
                    l.report(
                        Diagnostic::new(
                            Code::DestinationClash,
                            format!(
                                "the parts `{first_name}` and `{second_name}` cannot share one tree"
                            ),
                        )
                        .at(*second_span)
                        .label(*first_span, "the other part")
                        .note("one is the other or lies inside it, with case ignored: the tree is written on one filesystem and unpacked on another, which may fold case")
                        .help("give each part a path of its own, beside the others"),
                    );
                }
                clean = false;
                dropped.insert(later);
                let before = claims.len();
                claims.retain(|claim| claim.payload != later);
                if claims.len() == before {
                    break;
                }
            }
            Err(gripsack_kernel::overlay::OverlayError::HiddenLeaf { .. }) => break,
        }
    }
    for (index, (_, _, path, url)) in placed.into_iter().enumerate() {
        if let Ok(payload) = u32::try_from(index)
            && dropped.contains(&payload)
        {
            continue;
        }
        match url {
            Some(url) => {
                parts.insert(path, url);
            }
            None => clean = false,
        }
    }
    clean.then_some(Source::UrlParts(parts))
}

/// `host`: the name of a GitHub Enterprise Server (`E0111`).
fn github_host(l: &mut Lower, text: &Spanned<String>) -> Option<GithubHost> {
    match GithubHost::new(&text.value) {
        Ok(host) => Some(host),
        Err(why) => {
            let diagnostic = invalid(Code::InvalidHost, "`host`", text, why);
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

/// `bin`: names, and `{ name = "path" }` for an alias. `[]` exposes none.
fn bin(l: &mut Lower, node: Node) -> Option<Vec<Bin>> {
    let Value::Array(items) = node.value else {
        l.wrong_type(
            &node,
            "`bin`",
            "an array of names and `{ name = \"path\" }` tables",
        );
        return None;
    };
    let mut commands = Vec::new();
    for item in items {
        match item.value {
            Value::String(text) => {
                if let Some(name) = command(l, &Spanned::new(text, item.span)) {
                    commands.push(Bin::Name(name));
                }
            }
            Value::Table(table) => {
                let aliases = table.into_entries();
                if aliases.is_empty() {
                    l.report(
                        Diagnostic::new(Code::WrongType, "an alias in `bin` must name a command")
                            .at(item.span)
                            .help("write `{ NAME = \"PATH\" }`, as in `{ cc = \"bin/gcc\" }`"),
                    );
                }
                for alias in aliases {
                    let name = command(l, &alias.key);
                    let path = l
                        .string(alias.value, &format!("the path of `{}`", alias.key.value))
                        .and_then(|text| {
                            RelPath::new(&text.value)
                                .map_err(|why| {
                                    l.report(invalid(Code::InvalidPath, "path", &text, why).help(
                                        "write the path of the executable inside the tool, as in \"bin/gcc\"",
                                    ))
                                })
                                .ok()
                        });
                    if let (Some(name), Some(path)) = (name, path) {
                        commands.push(Bin::Alias { name, path });
                    }
                }
            }
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                l.wrong_type(
                    &item,
                    "an entry of `bin`",
                    "a name or a `{ name = \"path\" }` table",
                );
            }
        }
    }
    Some(commands)
}

fn command(l: &mut Lower, text: &Spanned<String>) -> Option<CommandName> {
    match CommandName::new(&text.value) {
        Ok(name) => Some(name),
        Err(why) => {
            l.report(invalid(Code::InvalidName, "command name", text, why));
            None
        }
    }
}
