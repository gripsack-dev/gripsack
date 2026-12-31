//! Spec: docs/spec/lock.md
//!
//! The lock writer: one fixed layout. Key order, quoting and line breaks are
//! a function of the data, and the data holds no clock, host name or absolute
//! path (`LOCK-6`). A tool that still has the block it was read from is
//! written from those bytes (`LOCK-7`, `LOCK-8`).

use super::model::{
    Lock, LockedLaunch, LockedLaunchArg, LockedTool, PLATFORM, Package, Part, Platform, RawBlock,
};
use crate::model::Source;

const HEADER: &str = "# gripsack.lock. Written by grip; do not edit.\nversion = 2\n";

/// The text of `lock`: the header, the unknown top-level keys, the tools by
/// name, then the unknown tables, each piece after one blank line.
pub fn write(lock: &Lock) -> String {
    let mut out = String::from(HEADER);
    for key in &lock.keys {
        line(&mut out, key.as_str());
    }
    let mut tools: Vec<&LockedTool> = lock.tools.iter().collect();
    tools.sort_by(|a, b| (&a.name, a.spec).cmp(&(&b.name, b.spec)));
    for tool in tools {
        out.push('\n');
        match &tool.raw {
            Some(raw) => line(&mut out, raw.as_str()),
            None => block(&mut out, tool),
        }
    }
    for table in &lock.foreign {
        out.push('\n');
        line(&mut out, table.as_str());
    }
    out
}

fn line(out: &mut String, text: &str) {
    out.push_str(text);
    out.push('\n');
}

/// A TOML basic string.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len().saturating_add(2));
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            control if control.is_control() => {
                out.push_str(&format!("\\u{:04X}", u32::from(control)));
            }
            plain => out.push(plain),
        }
    }
    out.push('"');
    out
}

/// A key: bare when TOML allows it.
fn key(text: &str) -> String {
    let bare = !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if bare { text.to_owned() } else { quoted(text) }
}

fn entry(out: &mut String, name: &str, value: &str) {
    line(out, &format!("{name} = {value}"));
}

fn strings<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let items: Vec<String> = items.map(quoted).collect();
    format!("[{}]", items.join(", "))
}

/// `KIND:LOCATION[@VERSION]`, the canonical short form of the declaration.
/// The `host` of another GitHub has no place in it and is written beside it.
pub(super) fn source(tool: &LockedTool) -> String {
    let location = match &tool.source {
        Source::Github { owner, repo, .. } => format!("github:{owner}/{repo}"),
        Source::Conda { package } => format!("conda:{package}"),
        Source::Git { url } => format!("git:{url}"),
        Source::Url(url) => format!("url:{url}"),
        // The parts are in the platform table.
        Source::UrlParts(_) => "url:".to_owned(),
        Source::Path(path) => format!("path:{path}"),
        Source::Editable(path) => format!("editable:{path}"),
    };
    match &tool.requirement {
        Some(requirement) => format!("{location}@{requirement}"),
        None => location,
    }
}

fn block(out: &mut String, tool: &LockedTool) {
    line(out, "[[pin]]");
    entry(out, "name", &quoted(tool.name.as_str()));
    entry(out, "source", &quoted(&source(tool)));
    if let Source::Github {
        host: Some(host), ..
    } = &tool.source
    {
        entry(out, "host", &quoted(host.as_str()));
    }
    entry(out, "spec", &quoted(&tool.spec.to_string()));
    if !tool.channels.is_empty() {
        let channels = strings(tool.channels.iter().map(|channel| channel.as_str()));
        entry(out, "channels", &channels);
    }
    out.push('\n');
    line(out, &format!("[pin.{PLATFORM}]"));
    match &tool.source {
        Source::Git { .. } => entry(out, "rev", &quoted(&tool.version)),
        Source::Github { .. } | Source::Conda { .. } => {
            entry(out, "version", &quoted(&tool.version));
        }
        Source::Url(_) | Source::UrlParts(_) | Source::Path(_) | Source::Editable(_) => {
            if !tool.version.is_empty() {
                entry(out, "version", &quoted(&tool.version));
            }
        }
    }
    if !tool.inferred.is_empty() {
        let facts = strings(tool.inferred.iter().map(|fact| fact.as_str()));
        entry(out, "inferred", &facts);
    }
    if let Some(trust) = tool.trust {
        entry(out, "trust_grade", &quoted(trust.as_str()));
    }
    let conda = matches!(tool.source, Source::Conda { .. });
    platform(out, &tool.platform, conda);
    for RawBlock(sibling) in tool.siblings.iter().map(|sibling| &sibling.raw) {
        out.push('\n');
        line(out, sibling);
    }
}

/// `solved`: the tool is a Conda solve, whose packages are always listed.
fn platform(out: &mut String, platform: &Platform, solved: bool) {
    if let Some(url) = &platform.url {
        entry(out, "url", &quoted(url.as_str()));
    }
    if let Some(asset_id) = platform.asset_id {
        entry(out, "asset_id", &asset_id.to_string());
    }
    if let Some(sha256) = &platform.sha256 {
        entry(out, "sha256", &quoted(&sha256.to_string()));
    }
    if let Some(tree) = &platform.tree {
        entry(out, "tree", &quoted(&tree.to_string()));
    }
    if let Some(strip) = platform.strip {
        entry(out, "strip", &strip.to_string());
    }
    let commands: Vec<String> = platform
        .bin
        .iter()
        .map(|(command, path)| format!("{} = {}", key(command.as_str()), quoted(path.as_str())))
        .collect();
    if commands.is_empty() {
        entry(out, "bin", "{}");
    } else {
        entry(out, "bin", &format!("{{ {} }}", commands.join(", ")));
    }
    if let Some(glibc) = platform.glibc {
        entry(out, "glibc", &quoted(&glibc.to_string()));
    }
    if !platform.host_libraries.is_empty() {
        let libraries = strings(platform.host_libraries.iter().map(String::as_str));
        entry(out, "host_libraries", &libraries);
    }
    if solved || !platform.packages.is_empty() {
        line(out, "packages = [");
        platform.packages.iter().for_each(|package| {
            line(out, &format!("  {},", self::package(package)));
        });
        line(out, "]");
    }
    if !platform.launch.is_empty() {
        out.push('\n');
        line(out, &format!("[pin.{PLATFORM}.launch]"));
        for (command, spec) in &platform.launch {
            entry(out, &key(command.as_str()), &launcher(spec));
        }
    }
    // In ascending order of path, whatever order they were fetched in.
    let mut parts: Vec<&Part> = platform.parts.iter().collect();
    parts.sort_by(|a, b| a.path.cmp(&b.path));
    for part in parts {
        out.push('\n');
        line(out, &format!("[[pin.{PLATFORM}.part]]"));
        entry(out, "path", &quoted(part.path.as_str()));
        entry(out, "url", &quoted(part.url.as_str()));
        entry(out, "sha256", &quoted(&part.sha256.to_string()));
        entry(out, "strip", &part.strip.to_string());
    }
}

fn launcher(spec: &LockedLaunch) -> String {
    let mut words = Vec::with_capacity(spec.args.len().saturating_add(1));
    words.push(format!(
        "{{ tool = {}, path = {} }}",
        quoted(spec.program.tool.as_str()),
        quoted(spec.program.path.as_str()),
    ));
    for arg in &spec.args {
        let word = match arg {
            LockedLaunchArg::Literal(text) => quoted(text),
            LockedLaunchArg::Path { tool, path, prefix } => match prefix {
                Some(prefix) if !prefix.is_empty() => format!(
                    "{{ tool = {}, path = {}, prefix = {} }}",
                    quoted(tool.as_str()),
                    quoted(path.as_str()),
                    quoted(prefix),
                ),
                Some(_) | None => format!(
                    "{{ tool = {}, path = {} }}",
                    quoted(tool.as_str()),
                    quoted(path.as_str()),
                ),
            },
            LockedLaunchArg::Home { path, prefix } => match prefix {
                Some(prefix) if !prefix.is_empty() => format!(
                    "{{ home = {}, prefix = {} }}",
                    quoted(path.as_str()),
                    quoted(prefix),
                ),
                Some(_) | None => format!("{{ home = {} }}", quoted(path.as_str())),
            },
        };
        words.push(word);
    }
    format!("[{}]", words.join(", "))
}

fn package(package: &Package) -> String {
    format!(
        "{{ name = {}, version = {}, build = {}, url = {}, sha256 = {} }}",
        quoted(&package.name),
        quoted(&package.version),
        quoted(&package.build),
        quoted(package.url.as_str()),
        quoted(&package.sha256.to_string()),
    )
}
