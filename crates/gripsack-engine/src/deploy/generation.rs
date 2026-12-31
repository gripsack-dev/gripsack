//! Spec: docs/spec/deploy.md
//!
//! `generations/N/manifest`: what a generation asks of every destination,
//! and everything else it records (the environment's name, its download
//! mirrors, its tools, its variables and its hooks). It is written once, by
//! stage, and never changes. The kernel reads it as a `deploy::Manifest`:
//! destinations are interned into [`Interned`], and everything but the
//! destinations is one digest, `rest`, so that `deploy::same` compares it.
//!
//! The file is JSON, `0600`, beside the generation's `home/`, `root/`,
//! `bin/` and `session/`. A destination is written as the manifest has it
//! (`~/P` or `/P`); an object as its 64 hexadecimal digits.
use crate::session::ResolvedVar;
use crate::store::Sha256;
use gripsack_kernel::deploy::{self, Entry, Kept, Manifest, Slot as KernelSlot};
use gripsack_kernel::inputs::{AtomDigest, HookRecord, InputKind};
use gripsack_kernel::{DestId, Digest};
use serde::{Deserialize, Serialize};
use std::io;

/// Refined generation manifest format version (`#856`): only format `1` is
/// admitted on deserialization, with compile-time checked `FORMAT`.
#[tauten::refined(value == 1, serde)]
pub struct GenerationFormat(u32);

/// The only format a generation is written in.
pub const FORMAT: GenerationFormat = GenerationFormat::lit::<1>();

/// How an entry reaches its destination, as the manifest spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Link,
    /// A whole-directory read-only link (`{ link = "dir/", whole = true }`, #612).
    Whole,
    Copy,
    Block,
    /// Some keys of a file whose other keys are a program's (2.0, #948).
    Patch,
    /// Written once, where nothing is (2.0, #947).
    Seed,
    /// Nothing is there (2.0, #947): `object` names no object.
    Absent,
}

impl Mode {
    pub fn kernel(self) -> deploy::Mode {
        match self {
            Mode::Link | Mode::Whole => deploy::Mode::Link,
            Mode::Copy => deploy::Mode::Copy,
            Mode::Block => deploy::Mode::Block,
            Mode::Patch => deploy::Mode::Patch,
            Mode::Seed => deploy::Mode::Seed,
            Mode::Absent => deploy::Mode::Absent,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Mode::Link | Mode::Whole => "link",
            Mode::Copy => "copy",
            Mode::Block => "block",
            Mode::Patch => "patch",
            Mode::Seed => "seed",
            Mode::Absent => "absent",
        }
    }

    /// Whether the store has the content: a patch is in the manifest.
    pub(super) fn stored(self) -> bool {
        !matches!(self, Mode::Absent | Mode::Patch)
    }

    /// Whether this slot is deployed as a public symlink through `current/`.
    pub fn is_link(self) -> bool {
        matches!(self, Mode::Link | Mode::Whole)
    }
}

/// How the file of a patch is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyFormat {
    Json,
    Toml,
    Ini,
}

/// One key of a file that Gripsack has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    /// The names from the document's root.
    pub path: Vec<String>,
    /// What Gripsack writes, as the format spells it.
    pub value: String,
    /// What the key had before Gripsack; nothing when it was not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displaced: Option<String>,
}

/// The keys a patch owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keys {
    pub format: KeyFormat,
    /// Ascending by path.
    pub values: Vec<Key>,
}

/// What stood at a destination, with all its permission bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Displaced {
    pub object: Sha256,
    pub perm: u16,
}

impl Displaced {
    pub(super) fn kernel(self) -> Kept {
        Kept {
            object: digest(&self.object),
            perm: self.perm,
        }
    }

    pub(super) fn of(kept: &Kept) -> Self {
        Self {
            object: sha(&kept.object),
            perm: kept.perm,
        }
    }
}

/// What this switch may replace at one destination: exactly this object. It
/// is consent, or a file with the entry's bytes, and never a part of the
/// generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    /// As converge observes it.
    pub object: Sha256,
    pub perm: u16,
    /// As the store holds it, where the filesystem keeps no permission bits
    /// and shows the file otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<Displaced>,
}

impl Admission {
    /// What stands at the destination, and the copy the store has of it.
    pub(super) fn new(observed: Displaced, kept: Displaced) -> Self {
        Self {
            object: observed.object,
            perm: observed.perm,
            kept: (observed != kept).then_some(kept),
        }
    }

    pub(super) fn observed(&self) -> Displaced {
        Displaced {
            object: self.object,
            perm: self.perm,
        }
    }
}

/// By destination.
pub(super) type Admissions = std::collections::BTreeMap<String, Admission>;

/// One destination of a generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    /// `~/P` or `/P`, as the plan has it.
    pub destination: String,
    pub mode: Mode,
    /// What a link resolves to, a copy is written from, or the digest of a
    /// block's normalized content or of a patch's keys.
    pub object: Sha256,
    pub exec: bool,
    pub private: bool,
    /// What stood there before Gripsack, when the generation was written:
    /// what a rollback may replace there again without asking. Read beside
    /// the ledger it is the origin of now ([`super::origins`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displaced: Option<Displaced>,
    /// A command of a tool: its link is `bin/NAME` of the generation.
    #[serde(default)]
    pub command: bool,
    /// For a link, the path the generation's link names; for a block, the
    /// path of the file that holds its content. A copy is always
    /// `private/OBJECT/NAME`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// An external link (#613): the path the generation's link names, as
    /// written. `object` is then the descriptor (`external-link-v1`) whose
    /// `target` holds the same text, and `source` that object in `store/`;
    /// the target itself is never read. A generation written before 1.1
    /// has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_target: Option<String>,
    /// The keys of a patch (2.0, #948).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Keys>,
}

impl Slot {
    /// The object the store holds for it: none where nothing is deployed, or
    /// only some keys are.
    pub fn content(&self) -> Option<Sha256> {
        self.mode.stored().then_some(self.object)
    }

    pub fn entry(&self) -> Entry {
        Entry {
            mode: self.mode.kernel(),
            object: digest(&self.object),
            exec: self.exec,
            private: self.private,
            origin: self.displaced.map(Displaced::kernel),
            takeover: None,
        }
    }

    /// Where the generation's link for this destination is, below the
    /// generation: `bin/NAME`, `home/P` or `root/P`.
    pub fn served(&self) -> Option<String> {
        served(&self.destination, self.command)
    }
}

/// `bin/NAME` for a command, `home/P` for `~/P`, `root/P` for `/P`. A
/// command in a command directory is not a `command` slot (#610).
#[tauten::pure]
pub fn served(destination: &str, command: bool) -> Option<String> {
    if command {
        let name = destination.rsplit('/').next()?;
        return Some(format!("bin/{name}"));
    }
    if let Some(rest) = destination.strip_prefix("~/") {
        return Some(format!("home/{rest}"));
    }
    destination
        .strip_prefix('/')
        .map(|rest| format!("root/{rest}"))
}

/// Which closed namespace a hook input atom belongs to (`#795`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AtomKind {
    Script,
    Interpreter,
    CommandDir,
    HookEnv,
    Destination,
    Variable,
    Tool,
    Hook,
    WorkspaceFile,
}

impl AtomKind {
    pub fn kernel(self) -> InputKind {
        match self {
            AtomKind::Script => InputKind::Script,
            AtomKind::Interpreter => InputKind::Interpreter,
            AtomKind::CommandDir => InputKind::CommandDir,
            AtomKind::HookEnv => InputKind::HookEnv,
            AtomKind::Destination => InputKind::Destination,
            AtomKind::Variable => InputKind::Variable,
            AtomKind::Tool => InputKind::Tool,
            AtomKind::Hook => InputKind::Hook,
            AtomKind::WorkspaceFile => InputKind::WorkspaceFile,
        }
    }

    pub fn from_kernel(kind: InputKind) -> Self {
        match kind {
            InputKind::Script => AtomKind::Script,
            InputKind::Interpreter => AtomKind::Interpreter,
            InputKind::CommandDir => AtomKind::CommandDir,
            InputKind::HookEnv => AtomKind::HookEnv,
            InputKind::Destination => AtomKind::Destination,
            InputKind::Variable => AtomKind::Variable,
            InputKind::Tool => AtomKind::Tool,
            InputKind::Hook => AtomKind::Hook,
            InputKind::WorkspaceFile => AtomKind::WorkspaceFile,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            AtomKind::Script => "script",
            AtomKind::Interpreter => "interpreter",
            AtomKind::CommandDir => "command-dir",
            AtomKind::HookEnv => "env",
            AtomKind::Destination => "destination",
            AtomKind::Variable => "variable",
            AtomKind::Tool => "tool",
            AtomKind::Hook => "hook",
            AtomKind::WorkspaceFile => "workspace",
        }
    }
}

/// One canonical input atom summary retained in `generations/N/manifest` and
/// `hooks/NAME` (`#795`): kind, key, and 32-byte atom SHA-256 (never variable values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtomSummary {
    pub kind: AtomKind,
    pub key: String,
    pub digest: Sha256,
}

impl AtomSummary {
    pub fn kernel(&self) -> AtomDigest {
        AtomDigest {
            kind: self.kind.kernel(),
            key: self.key.as_bytes().to_vec(),
            digest: *self.digest.as_bytes(),
        }
    }

    pub fn from_kernel(atom: &AtomDigest) -> Self {
        Self {
            kind: AtomKind::from_kernel(atom.kind),
            key: String::from_utf8_lossy(&atom.key).into_owned(),
            digest: Sha256::from_bytes(atom.digest),
        }
    }
}

/// A hook as the generation records it: everything that makes it due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hook {
    pub name: String,
    /// Canonical `gripsack-hook-v2` Merkle root over `atoms`.
    pub digest: Sha256,
    /// Canonical input atom summaries, strictly ascending by `(kind, key)`.
    /// Absent in pre-1.3 generations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub atoms: Vec<AtomSummary>,
    /// Direct predecessor hook names (`{ hook = "NAME" }`), ascending.
    /// Absent in pre-1.3 generations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// The script's object, `private/DIGEST/NAME` below the state directory.
    pub script: String,
    /// The program, an absolute path.
    pub program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    /// The program is the machine's: whether it exists is asked at stage.
    pub machine: bool,
    /// Its own variables, resolved, ascending by name.
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Those of its variables that `PATH` or another value of the hook's
    /// start is a part of, or that are taken away (2.0, #942).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub over: Vec<(String, ResolvedVar)>,
}

impl Hook {
    /// Convert this hook's retained digest and canonical atoms into a kernel `HookRecord`.
    pub fn record(&self) -> HookRecord {
        HookRecord {
            digest: *self.digest.as_bytes(),
            atoms: self.atoms.iter().map(AtomSummary::kernel).collect(),
        }
    }
}

/// A generation's manifest.
#[tauten::persisted]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub format: GenerationFormat,
    /// The environment; `None` is the default.
    pub env: Option<String>,
    /// The download mirrors, ascending.
    #[serde(default)]
    pub mirrors: Vec<(String, String)>,
    /// Every tool the plan names, with its tree.
    #[serde(default)]
    pub tools: Vec<(String, Option<Sha256>)>,
    /// The session's variables, as the shells write them: the value and
    /// whether it is below `$HOME`.
    #[serde(default)]
    pub vars: Vec<(String, String, bool)>,
    /// The session's variables that the caller's value is a part of, or that
    /// are taken away (2.0, #942), ascending by name. Absent when there are
    /// none, so that such a generation is 1.0's byte for byte.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub over: Vec<(String, ResolvedVar)>,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// The command directory when it is not `~/.local/bin` (1.1, #610).
    /// Absent in a 1.0 generation and whenever it is the default, so that
    /// such a generation is 1.0's byte for byte. Its commands are plain
    /// link slots, which a 1.0 reader serves where they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin: Option<String>,
    /// Ascending by destination.
    pub slots: Vec<Slot>,
}

impl Generation {
    /// Everything but the destinations, as one digest.
    /// Without a command directory it is 1.0's digest.
    pub fn rest(&self) -> Sha256 {
        let rest = (
            &self.env,
            &self.mirrors,
            &self.tools,
            &self.vars,
            &self.hooks,
        );
        let bytes = match (&self.bin, self.over.as_slice()) {
            (None, []) => serde_json::to_vec(&rest),
            (Some(bin), []) => serde_json::to_vec(&(rest, bin)),
            (bin, over) => serde_json::to_vec(&(rest, bin, over)),
        };
        Sha256::of(&bytes.unwrap_or_default())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec_pretty(self).unwrap_or_default();
        bytes.push(b'\n');
        bytes
    }

    /// # Errors
    ///
    /// `InvalidData` for a manifest that is not one of this format.
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        serde_json::from_slice(bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn slot(&self, destination: &str) -> Option<&Slot> {
        self.slots
            .binary_search_by(|slot| slot.destination.as_str().cmp(destination))
            .ok()
            .and_then(|index| self.slots.get(index))
    }

    /// Every object the generation names, displaced ones included.
    pub fn objects(&self) -> Vec<Sha256> {
        let mut out = Vec::new();
        for slot in &self.slots {
            out.extend(slot.content());
            if let Some(kept) = slot.displaced {
                out.push(kept.object);
            }
        }
        out
    }
}

pub fn digest(sha: &Sha256) -> Digest {
    Digest::from_bytes(*sha.as_bytes())
}

pub fn sha(digest: &Digest) -> Sha256 {
    Sha256::from_bytes(*digest.as_bytes())
}

/// Every destination of the manifests of one convergence, ascending: a
/// `DestId` is an index into it, so the slots of each manifest ascend.
#[derive(Debug, Clone, Default)]
pub struct Interned {
    paths: Vec<String>,
}

impl Interned {
    pub fn new<'a>(generations: impl IntoIterator<Item = &'a Generation>) -> Self {
        let mut paths: Vec<String> = generations
            .into_iter()
            .flat_map(|generation| generation.slots.iter().map(|slot| slot.destination.clone()))
            .collect();
        paths.sort();
        paths.dedup();
        Self { paths }
    }

    pub fn id(&self, destination: &str) -> Option<DestId> {
        let index = self
            .paths
            .binary_search_by(|path| path.as_str().cmp(destination))
            .ok()?;
        u32::try_from(index).ok().map(DestId::new)
    }

    pub fn path(&self, dest: DestId) -> Option<&str> {
        usize::try_from(dest.value())
            .ok()
            .and_then(|index| self.paths.get(index))
            .map(String::as_str)
    }

    /// The generation as the kernel reads it; `None` is the vacant manifest
    /// of no generation.
    ///
    /// # Errors
    ///
    /// `InvalidData` when a destination is not interned or the slots do not
    /// ascend.
    pub fn manifest(&self, generation: Option<&Generation>) -> io::Result<Manifest> {
        self.admitted_manifest(generation, &Admissions::new())
    }

    pub(super) fn admitted_manifest(
        &self,
        generation: Option<&Generation>,
        admissions: &Admissions,
    ) -> io::Result<Manifest> {
        let Some(generation) = generation else {
            return Ok(Manifest::vacant());
        };
        let slots = generation
            .slots
            .iter()
            .map(|slot| {
                let mut entry = slot.entry();
                if let Some(admitted) = admissions.get(&slot.destination) {
                    let observed = admitted.observed();
                    // The origin, as this filesystem shows it.
                    if admitted.kept.is_some() && admitted.kept == slot.displaced {
                        entry.origin = Some(observed.kernel());
                    }
                    entry.takeover = Some(observed.kernel());
                }
                self.id(&slot.destination)
                    .map(|dest| KernelSlot { dest, entry })
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
            })
            .collect::<io::Result<Vec<_>>>()?;
        Manifest::new(slots, digest(&generation.rest()))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unsorted manifest"))
    }
}
