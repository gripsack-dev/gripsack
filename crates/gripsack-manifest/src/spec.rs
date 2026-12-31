//! Spec: docs/spec/manifest.md
//!
//! The spec digest of a declared tool: the first 8 bytes of SHA-256 over a
//! framed encoding of what the user declared. Whitespace, key order, comments
//! and the choice of short or table form do not enter it, because it is
//! computed from the `Tool`, which has none of them.

use crate::layers;
use crate::model::{Bin, Declaration, LaunchSpec, Libc, Manifest, Source, ValueAtom};
use crate::names::{CommandName, Invalid, hex};
use crate::snapshot;
use sha2::{Digest, Sha256};
use std::fmt;

/// `spec` in the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpecDigest([u8; 8]);

impl SpecDigest {
    /// The digest written as sixteen lower-case hexadecimal digits, as the
    /// lock holds it.
    ///
    /// # Errors
    ///
    /// `text` is not exactly 16 digits, or one of them is not `0` to `9` or `a` to `f`.
    pub fn new(text: &str) -> Result<Self, Invalid> {
        hex(text)
            .map(SpecDigest)
            .ok_or(Invalid("a spec digest is 16 lower-case hexadecimal digits"))
    }

    /// The eight bytes of the digest, as stored in the `spec` key of a `gripsack.lock` entry.
    pub fn as_bytes(&self) -> &[u8; 8] {
        &self.0
    }
}

/// Sixteen hexadecimal digits, as the lock writes it.
impl fmt::Display for SpecDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// The encoding: every field is a tag byte, and when the tag is not zero a
/// length and the bytes, so no two declarations share an encoding.
struct Frame(Vec<u8>);

impl Frame {
    fn absent(&mut self) {
        self.0.push(0);
    }

    fn count(&mut self, tag: u8, count: usize) {
        self.0.push(tag);
        self.0
            .extend_from_slice(&u64::try_from(count).unwrap_or(u64::MAX).to_le_bytes());
    }

    fn field(&mut self, tag: u8, text: &str) {
        self.count(tag, text.len());
        self.0.extend_from_slice(text.as_bytes());
    }

    fn optional(&mut self, text: Option<&str>) {
        match text {
            Some(text) => self.field(1, text),
            None => self.absent(),
        }
    }
}

/// The spec digest of a declaration of `m`: what it declares, and what the file's defaults and the environments that
/// contain it decide for it (`layers::stated_glibc`).
pub fn digest(m: &Manifest, declaration: &Declaration<'_>) -> SpecDigest {
    let (name, tool) = (declaration.name, &declaration.tool.value);
    let defaults = m.defaults();
    let mut frame = Frame(Vec::new());
    match &tool.source {
        Source::Github { host, owner, repo } => {
            frame.field(1, owner.as_str());
            frame.field(1, repo.as_str());
            frame.optional(host.as_ref().map(|host| host.as_str()));
        }
        Source::Conda { package } => frame.field(2, package.as_str()),
        Source::Git { url } => frame.field(3, url.as_str()),
        Source::Url(url) => frame.field(4, url.as_str()),
        Source::Path(path) => frame.field(5, path.as_str()),
        Source::Editable(path) => frame.field(8, path.as_str()),
        // The pairs in ascending order of path (the map's own order), so
        // the order of the table does not enter.
        Source::UrlParts(parts) => {
            frame.count(6, parts.len());
            for (path, url) in parts.iter() {
                frame.field(6, path.as_str());
                frame.field(6, url.as_str());
            }
        }
    }
    frame.optional(tool.version.as_ref().map(|version| version.as_str()));
    frame.optional(tool.asset.as_ref().map(|asset| asset.as_str()));
    let mut launchers: Vec<(&CommandName, &LaunchSpec)> = Vec::new();
    match &tool.bin {
        None => frame.absent(),
        Some(commands) => {
            let direct = commands
                .iter()
                .filter(|entry| !matches!(entry, Bin::Launcher { .. }))
                .count();
            frame.count(1, direct);
            for command in commands {
                match command {
                    Bin::Name(name) => frame.field(1, name.as_str()),
                    Bin::Alias { name, path } => {
                        frame.field(2, name.as_str());
                        frame.field(2, path.as_str());
                    }
                    Bin::Launcher {
                        name: cmd_name,
                        run,
                    } => launchers.push((cmd_name, run)),
                }
            }
        }
    }
    frame.count(1, tool.with.len());
    tool.with
        .iter()
        .for_each(|spec| frame.field(1, spec.as_str()));
    frame.count(1, tool.channels.len());
    tool.channels
        .iter()
        .for_each(|channel| frame.field(1, channel.as_str()));
    let glibc = tool.glibc.map(|version| version.to_string());
    frame.optional(glibc.as_deref());

    // What the file's defaults decide for this tool is part of what was
    // declared for it.
    let libc = match defaults.effective_libc() {
        Libc::Musl => "musl",
        Libc::Gnu => "gnu",
    };
    let stated = layers::stated_glibc(m, declaration).map(|glibc| glibc.version.to_string());
    match &tool.source {
        Source::Github { .. } if tool.asset.is_none() => {
            frame.field(1, libc);
            frame.absent();
        }
        Source::Conda { .. } if tool.glibc.is_none() => {
            frame.absent();
            frame.optional(stated.as_deref());
        }
        Source::Github { .. }
        | Source::Conda { .. }
        | Source::Git { .. }
        | Source::Url(_)
        | Source::UrlParts(_)
        | Source::Path(_)
        | Source::Editable(_) => {
            frame.absent();
            frame.absent();
        }
    }

    // The directory of a `path:` tool is the workspace's own, so what it holds
    // is declared too, once it was looked at ([`snapshot::seen`]).
    if let Source::Path(path) = &tool.source
        && let Some(tree) = snapshot::tree(m, path)
    {
        frame.count(9, 1);
        frame.optional(tree.map(|tree| tree.to_string()).as_deref());
    }

    // Append the canonical launcher section ONLY when the tool declares
    // launchers (#611), so tools without launchers keep byte-identical 1.0
    // spec digests (`MAN-15`).
    if !launchers.is_empty() {
        launchers.sort_by_key(|(a, _)| *a);
        frame.count(7, launchers.len());
        for (cmd_name, run) in launchers {
            frame.field(1, cmd_name.as_str());
            let prog_tool = run.program.tool.as_ref().unwrap_or(name);
            frame.field(1, prog_tool.as_str());
            frame.field(1, run.program.path.as_str());
            frame.count(1, run.args.len());
            for arg in &run.args {
                match &arg.value {
                    ValueAtom::Literal(text) => frame.field(1, text),
                    ValueAtom::Tool(at) => {
                        let arg_tool = at.tool.as_ref().unwrap_or(name);
                        frame.field(2, arg_tool.as_str());
                        frame.field(2, at.path.as_str());
                        frame.optional(arg.prefix.as_deref().filter(|p| !p.is_empty()));
                    }
                    ValueAtom::Home(path) => {
                        frame.field(3, path.as_str());
                        frame.optional(arg.prefix.as_deref().filter(|p| !p.is_empty()));
                    }
                }
            }
        }
    }

    let hash = Sha256::digest(&frame.0);
    let mut digest = [0u8; 8];
    digest
        .iter_mut()
        .zip(hash.iter())
        .for_each(|(byte, hashed)| *byte = *hashed);
    SpecDigest(digest)
}
