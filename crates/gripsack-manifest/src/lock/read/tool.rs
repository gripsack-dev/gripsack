//! Spec: docs/spec/lock.md
//!
//! One `[[pin]]` block: its name, its source and what the source needs.

use super::block::Block;
use super::platform::{FACTS, parts_source, platform};
use super::{Format, REWRITE, Reader};
use crate::diag::{Code, Diagnostic, LockCode, Spanned};
use crate::lock::model::{Fact, LockedTool, PLATFORM, RawBlock, Trust};
use crate::lock::raw;
use crate::lower::git_ref;
use crate::model::{Map, Source};
use crate::names::{
    Channel, GitUrl, GithubHost, HttpsUrl, Invalid, Owner, PackageName, RelPath, Repo, ToolName,
    VersionKind, VersionReq,
};
use crate::spec::SpecDigest;
use crate::syntax::{Node, Table, Value};

/// `LOCATION[@VERSION]`.
pub(super) fn at(rest: &str) -> (&str, Option<&str>) {
    match rest.split_once('@') {
        Some((location, version)) => (location, Some(version)),
        None => (rest, None),
    }
}

/// What a `source` string says.
fn source(text: &str) -> Result<(Source, Option<VersionReq>), Invalid> {
    const SHAPE: Invalid = Invalid(
        "a source is `github:OWNER/REPO`, `conda:PACKAGE`, `git:URL`, `url:URL`, `path:DIR` or `editable:DIR`, with `@VERSION` after it when one was declared",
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
        "editable" => (Source::Editable(RelPath::new(rest)?), None),
        _ => return Err(SHAPE),
    };
    let requirement = match version {
        Some((kind, text)) => Some(VersionReq::new(kind, text)?),
        None => None,
    };
    Ok((source, requirement))
}

/// One block of a file of `format`, or nothing when a diagnostic was
/// reported. A block of version 1 keeps no `raw`: it is written as version 2.
pub(super) fn tool(
    reader: &mut Reader,
    format: Format,
    node: Node,
    raw: RawBlock,
) -> Option<Spanned<LockedTool>> {
    let array = format.array();
    let span = node.span;
    let Value::Table(mut table) = node.value else {
        reader.report(
            Diagnostic::new(
                Code::Lock(LockCode::IncompleteLockEntry),
                format!(
                    "an entry of `{array}` must be a table, found {}",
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
                Code::Lock(LockCode::IncompleteLockEntry),
                format!("a `[[{array}]]` block has no `name`"),
            )
            .at(span)
            .help("remove the block, then run `grip lock`"),
        );
        return None;
    }
    let mut block = Block {
        reader,
        format,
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
    // To version 1 a `path:` tool was the live directory, and its pin says no
    // more than that: no declaration of today is answered by it.
    if let (Format::One, Source::Path(path)) = (format, &source) {
        source = Source::Editable(path.clone());
    }

    let another_github = host.is_some();
    match (&mut source, host) {
        (Source::Github { host: place, .. }, host) => *place = host,
        (
            Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_)
            | Source::Editable(_),
            None,
        ) => {}
        (
            Source::Conda { .. }
            | Source::Git { .. }
            | Source::Url(_)
            | Source::UrlParts(_)
            | Source::Path(_)
            | Source::Editable(_),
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

    let channels: Vec<Channel> = block
        .strings(&mut table, "channels")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|channel| block.checked(Some(channel), "Conda channel", Channel::new))
        .collect();

    if !table.contains(PLATFORM) {
        block.missing(&format!("[{array}.{PLATFORM}]"));
        return None;
    }
    let mut facts = block.table(&mut table, PLATFORM)?;
    // What was found for the platform is in its table since version 2.
    let found = match format {
        Format::One => &mut table,
        Format::Two => &mut facts,
    };
    let pinned = match &source {
        Source::Git { .. } => block.required(found, "rev"),
        Source::Github { .. } | Source::Conda { .. } => block.required(found, "version"),
        Source::Url(_) | Source::UrlParts(_) | Source::Path(_) | Source::Editable(_) => {
            let mark = block.reader.out.len();
            let stated = block.string(found, "version");
            if block.reader.out.len() == mark {
                Some(stated.unwrap_or(Spanned::new(String::new(), span)))
            } else {
                None
            }
        }
    };
    let inferred = block.strings(found, "inferred").unwrap_or_default();
    let trust = match format {
        Format::One => Trust::unrecorded(&source),
        Format::Two => trust(&mut block, found, &source),
    };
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
        Source::Git { .. } | Source::Path(_) => &["tree", "bin"],
        Source::Editable(_) => &["bin"],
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
            trust,
            channels,
            platform,
            siblings: raw::siblings(raw.as_str(), PLATFORM),
            raw: (format == Format::Two).then_some(raw),
        },
        span,
    ))
}

/// `trust_grade`: every pin with a download, a commit or a solve has one.
fn trust(block: &mut Block, found: &mut Table, source: &Source) -> Option<Trust> {
    Trust::unrecorded(source)?;
    let written = block.required(found, "trust_grade");
    block.checked(written, "trust grade", |text| {
        Trust::ALL
            .into_iter()
            .find(|grade| grade.as_str() == text)
            .ok_or(Invalid(
                "a trust grade is `attested`, `upstream_digest` or `mirror_tofu`",
            ))
    })
}
