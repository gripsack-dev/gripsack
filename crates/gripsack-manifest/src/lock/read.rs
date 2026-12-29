//! Spec: docs/spec/lock.md
//!
//! The lock reader. It refuses any `version` but 1 (`E0201`) and a tool
//! block that lacks or garbles a fact (`E0202`). A key or a top-level table
//! it does not know is not an error: it stays in the block's `raw` text, in
//! `keys` or in `foreign`, and the writer puts it back.

use super::model::{
    Fact, Lock, LockedLaunch, LockedLaunchArg, LockedLaunchProgram, LockedTool, PLATFORM, Package,
    Part, Platform, RawBlock,
};
use super::raw;
use crate::diag::{Code, Diagnostic, FileId, Report, Span, Spanned};
use crate::lower::git_ref;
use crate::model::{Map, Source};
use crate::names::{
    Channel, CommandName, GitUrl, GithubHost, HttpsUrl, Invalid, Owner, PackageName, RelPath, Repo,
    Sha256, ToolName, Version, VersionKind, VersionReq,
};
use crate::spec::SpecDigest;
use crate::syntax::{self, Node, Table, Value};
use std::collections::BTreeMap;

/// Reads the text of a `gripsack.lock`: the lock, or every diagnostic found,
/// sorted by position. Like the manifest's reader it takes the text and
/// nothing else.
///
/// # Errors
///
/// The report holds `E0201` alone for a `version` this `grip` does not read,
/// else one diagnostic for each fault in the TOML and in each tool block
/// (`E0202`).
pub fn read(file: FileId, text: &str) -> Result<Lock, Report> {
    // A TOML document cannot start with an inline table. Do not run TOML
    // error recovery over a pre-1.0 JSON lock, or try to import its pins.
    let body = text.trim_start_matches([' ', '\t', '\r', '\n']);
    if body.starts_with('{') {
        let start = text.len().saturating_sub(body.len());
        return Err(Report::one(
            Diagnostic::new(
                Code::TomlSyntax,
                "this JSON lock was written by grip before 1.0",
            )
            .at(Span::new(file, start..start.saturating_add(1)))
            .help("move `gripsack.lock` away, then run `grip lock`"),
        ));
    }
    let failed = |diagnostics| match Report::new(diagnostics) {
        Some(report) => report,
        // Unreachable: a failure carries at least one diagnostic.
        None => Report::one(Diagnostic::new(
            Code::TomlSyntax,
            "the lock could not be read",
        )),
    };
    let mut root = syntax::parse(file, text).map_err(failed)?;
    let mut reader = Reader { out: Vec::new() };
    version(&mut reader, &mut root);
    if !reader.out.is_empty() {
        // The blocks of another format are not this reader's to judge.
        return Err(failed(reader.out));
    }
    let pieces = raw::split(text);
    let mut tools = Vec::new();
    match root.take("tool") {
        None => {}
        Some(entry) => match entry.value.value {
            Value::Array(blocks) if !pieces.loose_tools && blocks.len() == pieces.tools.len() => {
                for (block, written) in blocks.into_iter().zip(pieces.tools) {
                    let mark = reader.out.len();
                    let tool = tool(&mut reader, block, RawBlock(written));
                    if let (Some(tool), true) = (tool, reader.out.len() == mark) {
                        tools.push(tool);
                    }
                }
            }
            Value::Array(_)
            | Value::Table(_)
            | Value::String(_)
            | Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime => reader.report(
                Diagnostic::new(
                    Code::IncompleteLockEntry,
                    "the tools of a lock are `[[tool]]` blocks, each followed by its own tables",
                )
                .at(entry.key.span)
                .help(REWRITE),
            ),
        },
    }
    duplicates(&mut reader, &tools);
    if !reader.out.is_empty() {
        return Err(failed(reader.out));
    }
    tools.sort_by(|a, b| a.value.name.cmp(&b.value.name));
    Ok(Lock {
        tools: tools.into_iter().map(|tool| tool.value).collect(),
        keys: pieces.keys.into_iter().map(RawBlock).collect(),
        foreign: pieces.foreign.into_iter().map(RawBlock).collect(),
    })
}

const REWRITE: &str = "delete `gripsack.lock` and run `grip lock` to write it again";
const UPDATE: &str = "update with `grip self-update`";

struct Reader {
    out: Vec<Diagnostic>,
}

/// `version = 1`, and nothing else (`E0201`).
fn version(reader: &mut Reader, root: &mut Table) {
    let refused = |message: &str| Diagnostic::new(Code::UnsupportedLockVersion, message);
    match root.take("version") {
        None => reader.report(
            refused("the lock states no `version`")
                .at(Span {
                    start: root.span.start,
                    ..root.span
                })
                .help(REWRITE),
        ),
        Some(entry) => match entry.value.value {
            Value::Integer(Some(1)) => {}
            Value::Integer(Some(newer)) if newer > 1 => reader.report(
                refused("this lock needs a newer grip: it states a `version` other than 1")
                    .at(entry.value.span)
                    .help(UPDATE),
            ),
            Value::Integer(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_)
            | Value::Table(_) => reader.report(
                refused("the `version` of a lock is the integer 1")
                    .at(entry.value.span)
                    .help(REWRITE),
            ),
        },
    }
}

/// A name occurs once.
fn duplicates(reader: &mut Reader, tools: &[Spanned<LockedTool>]) {
    let mut seen: BTreeMap<&ToolName, Span> = BTreeMap::new();
    for tool in tools {
        let name = &tool.value.name;
        match seen.get(name) {
            Some(first) => reader.report(
                Diagnostic::new(
                    Code::IncompleteLockEntry,
                    format!("the lock has two entries for the tool `{name}`"),
                )
                .at(tool.span)
                .label(*first, "the first entry")
                .help(format!(
                    "remove one `[[tool]]` block of `{name}`, then run `grip lock`"
                )),
            ),
            None => {
                seen.insert(name, tool.span);
            }
        }
    }
}

impl Reader {
    fn report(&mut self, diagnostic: Diagnostic) {
        self.out.push(diagnostic);
    }
}

/// One block being read: its name for the messages, and where it is.
struct Block<'a> {
    reader: &'a mut Reader,
    name: String,
    span: Span,
}

impl Block<'_> {
    fn help(&self) -> String {
        format!(
            "remove the `[[tool]]` block of `{}`, then run `grip lock`",
            self.name
        )
    }

    fn refuse(&mut self, message: String, span: Span) {
        let help = self.help();
        self.reader.report(
            Diagnostic::new(Code::IncompleteLockEntry, message)
                .at(span)
                .help(help),
        );
    }

    /// `E0202`: the block has no `key`.
    fn missing(&mut self, key: &str) {
        self.refuse(
            format!("the lock entry of `{}` has no `{key}`", self.name),
            self.span,
        );
    }

    fn wrong_type(&mut self, node: &Node, key: &str, expected: &str) {
        self.refuse(
            format!(
                "`{key}` in the lock entry of `{}` must be {expected}, found {}",
                self.name,
                node.value.kind()
            ),
            node.span,
        );
    }

    fn invalid(&mut self, what: &str, text: &Spanned<String>, why: Invalid) {
        self.refuse(
            format!("`{}` is not a valid {what}: {}", text.value, why.0),
            text.span,
        );
    }

    fn string(&mut self, table: &mut Table, key: &str) -> Option<Spanned<String>> {
        let node = table.take(key)?.value;
        self.text(node, key)
    }

    fn text(&mut self, node: Node, key: &str) -> Option<Spanned<String>> {
        match node.value {
            Value::String(text) => Some(Spanned::new(text, node.span)),
            Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_)
            | Value::Table(_) => {
                self.wrong_type(&node, key, "a string");
                None
            }
        }
    }

    /// A string that must be there.
    fn required(&mut self, table: &mut Table, key: &str) -> Option<Spanned<String>> {
        let mark = self.reader.out.len();
        let found = self.string(table, key);
        if found.is_none() && self.reader.out.len() == mark {
            self.missing(key);
        }
        found
    }

    /// A string checked by the constructor of its type.
    fn checked<T>(
        &mut self,
        text: Option<Spanned<String>>,
        what: &str,
        new: impl FnOnce(&str) -> Result<T, Invalid>,
    ) -> Option<T> {
        let text = text?;
        match new(&text.value) {
            Ok(value) => Some(value),
            Err(why) => {
                self.invalid(what, &text, why);
                None
            }
        }
    }

    fn number(&mut self, table: &mut Table, key: &str) -> Option<Spanned<u64>> {
        let node = table.take(key)?.value;
        match node.value {
            Value::Integer(Some(number)) if number >= 0 => {
                Some(Spanned::new(number.unsigned_abs(), node.span))
            }
            Value::Integer(_) => {
                self.refuse(
                    format!(
                        "`{key}` in the lock entry of `{}` must be a whole number from 0 up",
                        self.name
                    ),
                    node.span,
                );
                None
            }
            Value::String(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_)
            | Value::Table(_) => {
                self.wrong_type(&node, key, "a whole number");
                None
            }
        }
    }

    fn strings(&mut self, table: &mut Table, key: &str) -> Option<Vec<Spanned<String>>> {
        let node = table.take(key)?.value;
        let Value::Array(items) = node.value else {
            self.wrong_type(&node, key, "an array of strings");
            return None;
        };
        let mut strings = Vec::new();
        for item in items {
            match item.value {
                Value::String(text) => strings.push(Spanned::new(text, item.span)),
                Value::Integer(_)
                | Value::Boolean(_)
                | Value::Float
                | Value::Datetime
                | Value::Array(_)
                | Value::Table(_) => {
                    self.wrong_type(&item, key, "an array of strings");
                    return None;
                }
            }
        }
        Some(strings)
    }

    fn table(&mut self, table: &mut Table, key: &str) -> Option<Table> {
        let node = table.take(key)?.value;
        match node.value {
            Value::Table(inner) => Some(inner),
            Value::String(_)
            | Value::Integer(_)
            | Value::Boolean(_)
            | Value::Float
            | Value::Datetime
            | Value::Array(_) => {
                self.wrong_type(&node, key, "a table");
                None
            }
        }
    }
}

/// `LOCATION[@VERSION]`.
fn at(rest: &str) -> (&str, Option<&str>) {
    match rest.split_once('@') {
        Some((location, version)) => (location, Some(version)),
        None => (rest, None),
    }
}

/// What a `source` string says.
fn source(text: &str) -> Result<(Source, Option<VersionReq>), Invalid> {
    const SHAPE: Invalid = Invalid(
        "a source is `github:OWNER/REPO`, `conda:PACKAGE`, `git:URL`, `url:URL` or `path:DIR`, with `@VERSION` after it when one was declared",
    );
    let (kind, rest) = text.split_once(':').ok_or(SHAPE)?;
    let (source, version) = match kind {
        "github" => {
            let (location, version) = at(rest);
            let (owner, repo) = location.split_once('/').ok_or(SHAPE)?;
            let source = Source::Github {
                host: None,
                owner: Owner::new(owner)?,
                repo: Repo::new(repo)?,
            };
            (source, version.map(|text| (VersionKind::Release, text)))
        }
        "conda" => {
            let (location, version) = at(rest);
            let package = PackageName::new(location)?;
            let version = version.map(|text| (VersionKind::Conda, text));
            (Source::Conda { package }, version)
        }
        "git" => {
            let (location, version) = git_ref(rest);
            let url = GitUrl::new(location)?;
            let version = version.map(|text| (VersionKind::GitRef, text));
            (Source::Git { url }, version)
        }
        // A tool made of parts: its parts are in its platform table.
        "url" if rest.is_empty() => (Source::UrlParts(Map::new()), None),
        "url" => (Source::Url(HttpsUrl::new(rest)?), None),
        "path" => (Source::Path(RelPath::new(rest)?), None),
        _ => return Err(SHAPE),
    };
    let requirement = match version {
        Some((kind, text)) => Some(VersionReq::new(kind, text)?),
        None => None,
    };
    Ok((source, requirement))
}

/// One `[[tool]]` block, or nothing when a diagnostic was reported.
fn tool(reader: &mut Reader, node: Node, raw: RawBlock) -> Option<Spanned<LockedTool>> {
    let span = node.span;
    let Value::Table(mut table) = node.value else {
        reader.report(
            Diagnostic::new(
                Code::IncompleteLockEntry,
                format!(
                    "an entry of `tool` must be a table, found {}",
                    node.value.kind()
                ),
            )
            .at(span)
            .help(REWRITE),
        );
        return None;
    };
    if !table.contains("name") {
        reader.report(
            Diagnostic::new(
                Code::IncompleteLockEntry,
                "a `[[tool]]` block has no `name`",
            )
            .at(span)
            .help("remove the block, then run `grip lock`"),
        );
        return None;
    }
    let mut block = Block {
        reader,
        name: String::from("?"),
        span,
    };
    let written = block.string(&mut table, "name")?;
    block.name.clone_from(&written.value);
    let name = block.checked(Some(written), "tool name", ToolName::new);

    let declared = block.required(&mut table, "source");
    let declared = block.checked(declared, "source", source);
    let host = block.string(&mut table, "host");
    let host = block.checked(host, "host", GithubHost::new);
    let spec = block.required(&mut table, "spec");
    let spec = block.checked(spec, "spec digest", SpecDigest::new);
    let (mut source, requirement) = declared?;

    let pinned = match &source {
        Source::Git { .. } => block.required(&mut table, "rev"),
        Source::Github { .. } | Source::Conda { .. } => block.required(&mut table, "version"),
        Source::Url(_) | Source::UrlParts(_) | Source::Path(_) => {
            let mark = block.reader.out.len();
            let stated = block.string(&mut table, "version");
            if block.reader.out.len() == mark {
                Some(stated.unwrap_or(Spanned::new(String::new(), span)))
            } else {
                None
            }
        }
    };
    let another_github = host.is_some();
    match (&mut source, host) {
        (Source::Github { host: place, .. }, host) => *place = host,
        (
            Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_),
            None,
        ) => {}
        (
            Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_),
            Some(_),
        ) => {
            block.refuse(
                format!(
                    "the lock entry of `{}` has a `host`, which only a `github:` tool has",
                    block.name
                ),
                span,
            );
        }
    }

    let inferred = block.strings(&mut table, "inferred").unwrap_or_default();
    let channels: Vec<Channel> = block
        .strings(&mut table, "channels")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|channel| block.checked(Some(channel), "Conda channel", Channel::new))
        .collect();

    if !table.contains(PLATFORM) {
        block.missing(&format!("[tool.{PLATFORM}]"));
        return None;
    }
    let facts = block.table(&mut table, PLATFORM)?;
    let present: Vec<&str> = FACTS
        .into_iter()
        .filter(|key| facts.contains(key))
        .collect();
    let platform = platform(&mut block, facts);

    // What each source cannot do without: `resolve` takes every fact from
    // the lock and never a default.
    let needs: &[&str] = match &source {
        Source::Github { .. } if another_github => {
            &["url", "asset_id", "sha256", "tree", "strip", "bin"]
        }
        Source::Github { .. } | Source::Url(_) => &["url", "sha256", "tree", "strip", "bin"],
        Source::UrlParts(_) => &["tree", "bin", "part"],
        Source::Conda { .. } => &["bin", "packages"],
        Source::Git { .. } => &["tree", "bin"],
        Source::Path(_) => &["bin"],
    };
    for key in needs {
        if !present.contains(key) {
            block.missing(key);
        }
    }
    // A tool made of parts is its parts: the source the file declared is
    // rebuilt from them, so it compares with the manifest's.
    if let Source::UrlParts(declared) = &mut source {
        if platform.parts.is_empty() {
            // `missing("part")` above said so.
        } else if let Some(map) = parts_source(&mut block, &platform.parts, span) {
            *declared = map;
        }
    }
    // A fact the block says was inferred is in the block (`E0202`). A fact
    // this version does not know stays in `raw`.
    let mut known = Vec::new();
    for written in &inferred {
        let Some(fact) = Fact::ALL
            .into_iter()
            .find(|fact| fact.as_str() == written.value)
        else {
            continue;
        };
        let key = match fact {
            Fact::Asset => Some("url"),
            // A tool made of parts strips each part.
            Fact::Strip if matches!(source, Source::UrlParts(_)) => Some("part"),
            Fact::Strip => Some("strip"),
            Fact::Bin => Some("bin"),
            Fact::Abi => None,
        };
        let absent = key.filter(|key| !present.contains(key) && !needs.contains(key));
        if let Some(key) = absent {
            block.refuse(
                format!(
                    "the lock entry of `{}` says `{}` was inferred and has no `{key}`",
                    block.name, written.value
                ),
                written.span,
            );
        }
        known.push(fact);
    }

    Some(Spanned::new(
        LockedTool {
            name: name?,
            source,
            requirement,
            spec: spec?,
            version: pinned?.value,
            inferred: known,
            channels,
            platform,
            raw: Some(raw),
        },
        span,
    ))
}

/// The keys of a platform table.
const FACTS: [&str; 11] = [
    "url",
    "asset_id",
    "sha256",
    "tree",
    "strip",
    "bin",
    "launch",
    "glibc",
    "host_libraries",
    "packages",
    "part",
];

fn platform(block: &mut Block, mut table: Table) -> Platform {
    let url = block.string(&mut table, "url");
    let url = block.checked(url, "download URL", HttpsUrl::new);
    let asset_id = block.number(&mut table, "asset_id").map(|id| id.value);
    let sha256 = block.string(&mut table, "sha256");
    let sha256 = block.checked(sha256, "SHA-256", Sha256::new);
    let tree = block.string(&mut table, "tree");
    let tree = block.checked(tree, "tree digest", Sha256::new);
    let strip = block.number(&mut table, "strip").and_then(|strip| {
        let levels = u32::try_from(strip.value).ok();
        if levels.is_none() {
            block.refuse(
                format!(
                    "`strip` in the lock entry of `{}` is not a number of directory levels",
                    block.name
                ),
                strip.span,
            );
        }
        levels
    });
    let bin = commands(block, &mut table);
    let launch = launchers(block, &mut table, &bin);
    let glibc = block.string(&mut table, "glibc");
    let glibc = block.checked(glibc, "glibc version", Version::new);
    let host_libraries = block
        .strings(&mut table, "host_libraries")
        .unwrap_or_default()
        .into_iter()
        .map(|library| library.value)
        .collect();
    let packages = packages(block, &mut table);
    let parts = parts(block, &mut table);
    Platform {
        url,
        asset_id,
        sha256,
        tree,
        strip,
        bin,
        launch,
        glibc,
        host_libraries,
        packages,
        parts,
    }
}

/// `[tool.linux-x86_64.launch]`: `COMMAND = [PROGRAM, ARG, …]` (`#611`).
fn launchers(
    block: &mut Block,
    table: &mut Table,
    direct: &BTreeMap<CommandName, RelPath>,
) -> BTreeMap<CommandName, LockedLaunch> {
    let mut out = BTreeMap::new();
    let Some(written) = block.table(table, "launch") else {
        return out;
    };
    for entry in written.into_entries() {
        let key_span = entry.key.span;
        let command = block.checked(Some(entry.key), "command name", CommandName::new);
        let mark = block.reader.out.len();
        let spec = launch_words(block, entry.value);
        if let Some(command) = command {
            if direct.contains_key(&command) {
                block.reader.report(
                    Diagnostic::new(
                        Code::CommandClash,
                        format!(
                            "the lock entry of `{}` defines `{command}` in both `bin` and `launch`",
                            block.name
                        ),
                    )
                    .at(key_span)
                    .help(block.help()),
                );
                continue;
            }
            if let (Some(spec), true) = (spec, block.reader.out.len() == mark) {
                out.insert(command, spec);
            }
        }
    }
    out
}

fn launch_words(block: &mut Block, node: Node) -> Option<LockedLaunch> {
    let span = node.span;
    let Value::Array(items) = node.value else {
        block.wrong_type(&node, "launch", "a non-empty array `[PROGRAM, ARG, ...]`");
        return None;
    };
    let mut iter = items.into_iter();
    let Some(first) = iter.next() else {
        block.refuse(
            format!(
                "a launcher in the lock entry of `{}` has an empty `run` array",
                block.name
            ),
            span,
        );
        return None;
    };
    let program = launch_program(block, first);
    let mut args = Vec::new();
    for item in iter {
        if let Some(arg) = launch_arg(block, item) {
            args.push(arg);
        }
    }
    Some(LockedLaunch {
        program: program?,
        args,
    })
}

fn launch_program(block: &mut Block, node: Node) -> Option<LockedLaunchProgram> {
    let span = node.span;
    let Value::Table(mut table) = node.value else {
        block.wrong_type(&node, "launch program", "a `{ tool, path }` table");
        return None;
    };
    let mark = block.reader.out.len();
    let tool_text = block.string(&mut table, "tool");
    if tool_text.is_none() && block.reader.out.len() == mark {
        block.refuse(
            format!(
                "a launcher program in the lock entry of `{}` has no `tool`",
                block.name
            ),
            span,
        );
    }
    let mark_path = block.reader.out.len();
    let path_text = block.string(&mut table, "path");
    if path_text.is_none() && block.reader.out.len() == mark_path {
        block.refuse(
            format!(
                "a launcher program in the lock entry of `{}` has no `path`",
                block.name
            ),
            span,
        );
    }
    for extra in table.into_entries() {
        block.refuse(
            format!(
                "unexpected key `{}` in a launcher program of `{}`",
                extra.key.value, block.name
            ),
            extra.key.span,
        );
    }
    let tool = block.checked(tool_text, "tool name", ToolName::new);
    let path = block.checked(path_text, "path inside the tool", RelPath::new);
    Some(LockedLaunchProgram {
        tool: tool?,
        path: path?,
    })
}

fn launch_arg(block: &mut Block, node: Node) -> Option<LockedLaunchArg> {
    match node.value {
        Value::String(text) => {
            if text.contains('\0') {
                block.refuse(
                    format!(
                        "a launcher argument in the lock entry of `{}` contains a NUL byte",
                        block.name
                    ),
                    node.span,
                );
                return None;
            }
            Some(LockedLaunchArg::Literal(text))
        }
        Value::Table(mut table) => {
            let span = table.span;
            let tool_text = block.string(&mut table, "tool");
            let path_text = block.string(&mut table, "path");
            let home_text = block.string(&mut table, "home");
            let prefix_text = block.string(&mut table, "prefix");
            for extra in table.into_entries() {
                block.refuse(
                    format!(
                        "unexpected key `{}` in a launcher argument of `{}`",
                        extra.key.value, block.name
                    ),
                    extra.key.span,
                );
            }
            let prefix = match prefix_text {
                Some(text) if text.value.contains('\0') => {
                    block.refuse(
                        format!(
                            "a launcher argument prefix in the lock entry of `{}` contains a NUL byte",
                            block.name
                        ),
                        text.span,
                    );
                    return None;
                }
                Some(text) => (!text.value.is_empty()).then_some(text.value),
                None => None,
            };
            match (home_text, tool_text, path_text) {
                (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
                    block.refuse(
                        format!(
                            "a launcher argument in the lock entry of `{}` mixes `home` with `tool` or `path`",
                            block.name
                        ),
                        span,
                    );
                    None
                }
                (Some(home), None, None) => {
                    let path = block.checked(Some(home), "home-relative path", RelPath::new)?;
                    Some(LockedLaunchArg::Home { path, prefix })
                }
                (None, Some(tool), Some(path)) => {
                    let tool = block.checked(Some(tool), "tool name", ToolName::new);
                    let path = block.checked(Some(path), "path inside the tool", RelPath::new);
                    Some(LockedLaunchArg::Path {
                        tool: tool?,
                        path: path?,
                        prefix,
                    })
                }
                (None, _, _) => {
                    block.refuse(
                        format!(
                            "a launcher argument table in the lock entry of `{}` must state `tool` and `path`, or `home`",
                            block.name
                        ),
                        span,
                    );
                    None
                }
            }
        }
        Value::Integer(_)
        | Value::Boolean(_)
        | Value::Float
        | Value::Datetime
        | Value::Array(_) => {
            block.wrong_type(
                &node,
                "launch argument",
                "a string, `{ tool, path }`, or `{ home }` table",
            );
            None
        }
    }
}

/// `bin = { COMMAND = "PATH" }`.
fn commands(block: &mut Block, table: &mut Table) -> BTreeMap<CommandName, RelPath> {
    let mut commands = BTreeMap::new();
    let Some(written) = block.table(table, "bin") else {
        return commands;
    };
    for entry in written.into_entries() {
        let command = block.checked(Some(entry.key), "command name", CommandName::new);
        let path = block.text(entry.value, "bin");
        let path = block.checked(path, "path inside the tool", RelPath::new);
        if let (Some(command), Some(path)) = (command, path) {
            commands.insert(command, path);
        }
    }
    commands
}

/// `packages = [{ name, version, build, url, sha256 }, …]`.
fn packages(block: &mut Block, table: &mut Table) -> Vec<Package> {
    let Some(node) = table.take("packages").map(|entry| entry.value) else {
        return Vec::new();
    };
    let Value::Array(items) = node.value else {
        block.wrong_type(&node, "packages", "an array of tables");
        return Vec::new();
    };
    let mut packages = Vec::new();
    for item in items {
        let span = item.span;
        let Value::Table(mut package) = item.value else {
            block.wrong_type(&item, "packages", "an array of tables");
            continue;
        };
        let mut field = |block: &mut Block, key: &str| {
            let mark = block.reader.out.len();
            let found = block.string(&mut package, key);
            if found.is_none() && block.reader.out.len() == mark {
                block.refuse(
                    format!(
                        "a package in the lock entry of `{}` has no `{key}`",
                        block.name
                    ),
                    span,
                );
            }
            found
        };
        let name = field(block, "name");
        let version = field(block, "version");
        let build = field(block, "build");
        let url = field(block, "url");
        let sha256 = field(block, "sha256");
        let url = block.checked(url, "package URL", HttpsUrl::new);
        let sha256 = block.checked(sha256, "SHA-256", Sha256::new);
        if let (Some(name), Some(version), Some(build), Some(url), Some(sha256)) =
            (name, version, build, url, sha256)
        {
            packages.push(Package {
                name: name.value,
                version: version.value,
                build: build.value,
                url,
                sha256,
            });
        }
    }
    packages
}

/// `[[tool.linux-x86_64.part]]`: `path`, `url`, `sha256`, `strip`, in
/// ascending order of path whatever order they were written in.
fn parts(block: &mut Block, table: &mut Table) -> Vec<Part> {
    let Some(node) = table.take("part").map(|entry| entry.value) else {
        return Vec::new();
    };
    let Value::Array(items) = node.value else {
        block.wrong_type(&node, "part", "an array of tables");
        return Vec::new();
    };
    let mut parts = Vec::new();
    for item in items {
        let span = item.span;
        let Value::Table(mut part) = item.value else {
            block.wrong_type(&item, "part", "an array of tables");
            continue;
        };
        let missing = |block: &mut Block, key: &str| {
            block.refuse(
                format!(
                    "a part in the lock entry of `{}` has no `{key}`",
                    block.name
                ),
                span,
            );
        };
        let mut field = |block: &mut Block, key: &str| {
            let mark = block.reader.out.len();
            let found = block.string(&mut part, key);
            if found.is_none() && block.reader.out.len() == mark {
                missing(block, key);
            }
            found
        };
        let path = field(block, "path");
        let url = field(block, "url");
        let sha256 = field(block, "sha256");
        let path = block.checked(path, "part path", RelPath::new);
        let url = block.checked(url, "download URL", HttpsUrl::new);
        let sha256 = block.checked(sha256, "SHA-256", Sha256::new);
        let mark = block.reader.out.len();
        let strip = block.number(&mut part, "strip");
        if strip.is_none() && block.reader.out.len() == mark {
            missing(block, "strip");
        }
        let strip = strip.and_then(|strip| {
            let levels = u32::try_from(strip.value).ok();
            if levels.is_none() {
                block.refuse(
                    format!(
                        "`strip` of a part in the lock entry of `{}` is not a number of directory levels",
                        block.name
                    ),
                    strip.span,
                );
            }
            levels
        });
        if let (Some(path), Some(url), Some(sha256), Some(strip)) = (path, url, sha256, strip) {
            parts.push(Part {
                path,
                url,
                sha256,
                strip,
            });
        }
    }
    parts.sort_by(|a, b| a.path.cmp(&b.path));
    parts
}

/// The declared source of a tool made of parts, from its parts; a block
/// whose part paths clash cannot be used (`E0202`).
fn parts_source(block: &mut Block, parts: &[Part], span: Span) -> Option<Map<RelPath, HttpsUrl>> {
    let mut ids: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    let mut claims: Vec<gripsack_kernel::overlay::OverlayClaim> = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let mut intern = |component: &str| {
            if let Some(&id) = ids.get(component) {
                return id;
            }
            let id = u32::try_from(ids.len()).unwrap_or(u32::MAX);
            ids.insert(component.to_owned(), id);
            id
        };
        let exact: Vec<u32> = part.path.as_str().split('/').map(&mut intern).collect();
        let folded: Vec<u32> = part
            .path
            .as_str()
            .split('/')
            .map(|component| intern(&component.to_ascii_lowercase()))
            .collect();
        claims.push(gripsack_kernel::overlay::OverlayClaim {
            path: exact,
            case_key: folded,
            layer: 0,
            kind: gripsack_kernel::overlay::EntryKind::Part,
            payload: u32::try_from(index).unwrap_or(u32::MAX),
        });
    }
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.payload.cmp(&b.payload))
    });
    if let Err(err) = gripsack_kernel::overlay::resolve_overlay_sorted(&claims) {
        let idx = match err {
            gripsack_kernel::overlay::OverlayError::PathClash { first, second } => {
                usize::try_from(first.max(second)).ok()
            }
            gripsack_kernel::overlay::OverlayError::HiddenLeaf { leaf, .. } => {
                usize::try_from(leaf).ok()
            }
        };
        if let Some(part) = idx.and_then(|i| parts.get(i)) {
            block.refuse(
                format!(
                    "the lock entry of `{}` has parts whose paths clash at `{}`",
                    block.name, part.path
                ),
                span,
            );
        } else {
            block.refuse(
                format!(
                    "the lock entry of `{}` has parts whose paths clash",
                    block.name
                ),
                span,
            );
        }
        return None;
    }
    let mut map = Map::new();
    for part in parts {
        map.insert(part.path.clone(), part.url.clone());
    }
    Some(map)
}
