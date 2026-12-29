//! Spec: docs/spec/cli.md
//!
//! Diagnostics as data: `Code`, `Span`, `Diagnostic`, `Report`, `Sources`.
//! Nothing here prints. `gripsack-cli` renders a `Report` as text or JSON.

use std::fmt;

/// Which source text a span points into. Handed out by [`Sources::add`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u32);

/// A byte range of one source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    /// The text the range is in.
    pub file: FileId,
    /// The first byte of the range.
    pub start: u32,
    /// The byte after the last one of the range.
    pub end: u32,
}

fn clamp(position: usize) -> u32 {
    u32::try_from(position).unwrap_or(u32::MAX)
}

impl Span {
    /// The span of `range` in `file`. A position past 4 GiB is clamped: no
    /// text that long is ever read.
    pub fn new(file: FileId, range: std::ops::Range<usize>) -> Self {
        Span {
            file,
            start: clamp(range.start),
            end: clamp(range.end),
        }
    }
}

/// A value with the place it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spanned<T> {
    /// What was written, lowered.
    pub value: T,
    /// Where it was written.
    pub span: Span,
}

impl<T> Spanned<T> {
    /// `value`, written at `span`.
    pub fn new(value: T, span: Span) -> Self {
        Spanned { value, span }
    }
}

/// Whether a diagnostic fails the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The command fails: an `E` code.
    Error,
    /// The command goes on: a `W` code.
    Warning,
}

/// The codes (docs/spec/cli.md): `E01xx` for `gripsack.toml`, `E02xx` for the
/// lock and inference, `E03xx` for fetching, `E04xx` for the workspace,
/// `E05xx` for deployment and `E07xx` for the command line. A code keeps its
/// meaning forever. The codes of the other areas are added by the components
/// that report them, each with its fixture (`CLI-2`).
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Code {
    /// `E0101`: the text is not TOML, or a key is written twice.
    TomlSyntax = 101,
    /// `E0102`: a key no table of the file takes.
    UnknownKey = 102,
    /// `E0103`: a value of another type than its key takes.
    WrongType = 103,
    /// `E0104`: a tool names no source, an unknown one or two, or its string is malformed.
    UnknownSource = 104,
    /// `E0105`: a tool, environment, hook, command or variable name that is not one.
    InvalidName = 105,
    /// `E0106`: a path or a destination that is not one.
    InvalidPath = 106,
    /// `E0107`: a pattern that is not a glob.
    InvalidGlob = 107,
    /// `E0108`: a version requirement that cannot be read.
    InvalidVersion = 108,
    /// `E0109`: a key that the tool's source does not take.
    KeyNotForSource = 109,
    /// `E0110`: a mirror that is not an `https` prefix ending in `/`, or has credentials.
    InvalidMirror = 110,
    /// `E0111`: a `host` that is not a bare DNS name, or is `github.com`.
    InvalidHost = 111,
    /// `E0120`: one tool name used twice in the file.
    DuplicateTool = 120,
    /// `E0121`: a reference to a tool the file does not declare.
    UnknownTool = 121,
    /// `E0122`: a reference to an environment the file does not declare.
    UnknownEnvironment = 122,
    /// `E0123`: `PATH` set in an `[env]` table.
    PathInEnv = 123,
    /// `E0124`: a `schema` this `grip` does not read.
    UnsupportedSchema = 124,
    /// `E0125`: a hook's first line names no interpreter.
    HookInterpreter = 125,
    /// `E0126`: a `[files]` source is missing, or its glob does not match exactly one entry.
    FilesSource = 126,
    /// `E0127`: an `extends` that names itself, an unknown or extending environment, or one twice.
    InvalidExtends = 127,
    /// `E0128`: a file under `home/` or `home.NAME/` is hidden by a `[files]` entry.
    HiddenHomeFile = 128,
    /// `E0129`: one destination lies inside another or is given twice.
    DestinationClash = 129,
    /// `W0130`: a project's file has a table that only a home workspace deploys.
    HomeOnlyTable = 130,
    /// `W0131`: a `home.NAME/` directory matches no environment.
    UnmatchedHomeDirectory = 131,
    /// `E0132`: an unbound hook input reference (`{ env }`, `{ hook }`, or `{ dest }` in `hook.env`).
    UnboundHookInput = 132,
    /// `E0133`: a cycle across `{ hook = "NAME" }` dependencies.
    HookCycle = 133,
    /// `E0134`: a project-only key (`name`) written in the home workspace.
    ProjectOnlyKey = 134,
    /// `E0201`: the lock's `version` is missing or is not the one this `grip` reads.
    UnsupportedLockVersion = 201,
    /// `E0202`: a `[[tool]]` block cannot be used, or lacks a fact it says was inferred.
    IncompleteLockEntry = 202,
    /// `E0211`: the asset rule cannot rank the candidates of a release.
    AmbiguousAsset = 211,
    /// `E0212`: a release has no asset for Linux x86_64.
    NoAsset = 212,
    /// `E0213`: a tool's `asset` matches no asset of the release, or several.
    AssetNotMatched = 213,
    /// `E0214`: a tool's `bin` names a path that is not in its tree.
    BinNotInTree = 214,
    /// `E0215`: two tools of one environment expose the same command.
    CommandClash = 215,
    /// `E0220`: under `--locked`, the lock does not answer the file tool for tool.
    LockNotSettled = 220,
    /// `E0221`: `grip update NAME` names a tool the file does not declare.
    UndeclaredUpdate = 221,
    /// `E0222`: no release satisfies the tool's version.
    NoRelease = 222,
    /// `E0223`: the chosen asset cannot run on this host.
    AssetCannotRun = 223,
    /// `E0224`: a tool needs a newer glibc than the one stated for it.
    GlibcTooNew = 224,
    /// `E0301`: a download does not have the digest that is expected of it.
    DownloadDigest = 301,
    /// `E0302`: an unpacked tree does not have the digest the lock names.
    TreeDigest = 302,
    /// `E0303`: an archive entry escapes the archive's root.
    UnsafeArchive = 303,
    /// `E0304`: an archive exceeds a limit.
    ArchiveLimit = 304,
    /// `E0305`: a download failed: a status, a timeout, a size.
    DownloadFailed = 305,
    /// `E0306`: the archive's format is not one that is unpacked.
    UnsupportedArchive = 306,
    /// `E0307`: the Conda helper failed, or a `conda:` tool cannot be locked.
    CondaHelper = 307,
    /// `W0308`: a Conda package carries an activation or post-link script, which is not run.
    CondaScripts = 308,
    /// `E0401`: the host cannot run a tool: its glibc is too old, or a host library is missing.
    HostCannotRun = 401,
    /// `E0402`: the environment that was asked for is not in the file.
    NoSuchEnvironment = 402,
    /// `E0403`: the command is not in the environment and not on `PATH`.
    CommandNotFound = 403,
    /// `E0404`: no workspace was found, or its files cannot be read or written.
    NoWorkspace = 404,
    /// `E0405`: `init` would replace a `gripsack.toml` or a home workspace that exists, or cannot write.
    InitRefused = 405,
    /// `E0406`: `grip run --declared` asked for a path or a command not declared in the selected environment.
    NotDeclared = 406,
    /// `E0501`: a destination holds an object Gripsack did not put there.
    ForeignObject = 501,
    /// `E0502`: the state directory was written by a `grip` before 1.0.
    StatePredates = 502,
    /// `E0503`: the generation that was asked for does not exist.
    NoSuchGeneration = 503,
    /// `E0504`: the managed block of a file is malformed.
    MalformedBlock = 504,
    /// `E0505`: a hook failed; the generation stands.
    HookFailed = 505,
    /// `E0506`: a directory or a special file stands at a destination.
    NotAFile = 506,
    /// `E0507`: a destination's directory resolves into the workspace or the state directory.
    DestinationInside = 507,
    /// `E0508`: a generation names an object the store does not hold.
    MissingObject = 508,
    /// `E0509`: the state directory has lost its shape or cannot be used.
    StateDirectory = 509,
    /// `W0510`: an object converge did not expect came out of a destination and is kept.
    KeptUnexpected = 510,
    /// `W0511`: a destination is on a filesystem without atomic exchange.
    NoAtomicExchange = 511,
    /// `W0512`: what a generation displaced could not be put back, or is no longer carried, and is kept.
    KeptDisplaced = 512,
    /// `E0513`: a hook's interpreter is a path at which this machine has no executable file.
    NoInterpreter = 513,
    /// `E0514`: 1.0 state layout entries remain without a format marker.
    DamagedState = 514,
    /// `W0515`: read-only store modes do not prevent writes by root.
    RunningAsRoot = 515,
    /// `E0516`: an external link's target is its own destination or inside the state directory.
    ExternalTarget = 516,
    /// `W0517`: the target of a current external link is missing, loops or cannot be checked.
    DanglingTarget = 517,
    /// `E0518`: a whole-directory link in one generation overlaps destinations inside it in the other.
    WholeOverlap = 518,
    /// `E0601`: a store object does not match its digest (`doctor --store`).
    CorruptObject = 601,
    /// `E0602`: a generation's manifest is missing or cannot be read; `gc` deleted nothing.
    UnreadableManifest = 602,
    /// `E0603`: a root file cannot be read; `gc` deleted nothing.
    UnreadableRoot = 603,
    /// `E0701`: a command that is reserved and not in this release.
    ReservedCommand = 701,
    /// `E0702`: an invalid tool SPEC, or no valid tool name can be derived (`grip add`).
    InvalidToolSpec = 702,
    /// `E0703`: the tool name is already declared in another environment or with another source (`grip add`).
    AlreadyDeclared = 703,
    /// `E0704`: `grip remove` names a tool the file does not declare.
    UnknownToolToRemove = 704,
    /// `E0705`: `grip remove` names a tool still referenced by `[files]`, `[env]`, `[hooks]` or a launcher.
    ToolStillReferenced = 705,
    /// `E0706`: the target table is written in a form `grip` does not edit.
    UneditableTable = 706,
    /// `E0707`: `grip adopt` cannot adopt the path (outside `~`, private without `--copy`, non-regular, or non-workspace destination).
    AdoptRefused = 707,
    /// `E0708`: `grip adopt` found a different file already at the target path in the workspace.
    AdoptConflict = 708,
    /// `E0901`: an internal invariant failed; this is a bug in grip.
    Internal = 901,
}

impl Code {
    /// Every code, in number order.
    pub const ALL: &'static [Code] = &[
        Code::TomlSyntax,
        Code::UnknownKey,
        Code::WrongType,
        Code::UnknownSource,
        Code::InvalidName,
        Code::InvalidPath,
        Code::InvalidGlob,
        Code::InvalidVersion,
        Code::KeyNotForSource,
        Code::InvalidMirror,
        Code::InvalidHost,
        Code::DuplicateTool,
        Code::UnknownTool,
        Code::UnknownEnvironment,
        Code::PathInEnv,
        Code::UnsupportedSchema,
        Code::HookInterpreter,
        Code::FilesSource,
        Code::InvalidExtends,
        Code::HiddenHomeFile,
        Code::DestinationClash,
        Code::HomeOnlyTable,
        Code::UnmatchedHomeDirectory,
        Code::UnboundHookInput,
        Code::HookCycle,
        Code::ProjectOnlyKey,
        Code::UnsupportedLockVersion,
        Code::IncompleteLockEntry,
        Code::AmbiguousAsset,
        Code::NoAsset,
        Code::AssetNotMatched,
        Code::BinNotInTree,
        Code::CommandClash,
        Code::LockNotSettled,
        Code::UndeclaredUpdate,
        Code::NoRelease,
        Code::AssetCannotRun,
        Code::GlibcTooNew,
        Code::DownloadDigest,
        Code::TreeDigest,
        Code::UnsafeArchive,
        Code::ArchiveLimit,
        Code::DownloadFailed,
        Code::UnsupportedArchive,
        Code::CondaHelper,
        Code::CondaScripts,
        Code::HostCannotRun,
        Code::NoSuchEnvironment,
        Code::CommandNotFound,
        Code::NoWorkspace,
        Code::InitRefused,
        Code::NotDeclared,
        Code::ForeignObject,
        Code::StatePredates,
        Code::NoSuchGeneration,
        Code::MalformedBlock,
        Code::HookFailed,
        Code::NotAFile,
        Code::DestinationInside,
        Code::MissingObject,
        Code::StateDirectory,
        Code::KeptUnexpected,
        Code::NoAtomicExchange,
        Code::KeptDisplaced,
        Code::NoInterpreter,
        Code::DamagedState,
        Code::RunningAsRoot,
        Code::ExternalTarget,
        Code::DanglingTarget,
        Code::WholeOverlap,
        Code::CorruptObject,
        Code::UnreadableManifest,
        Code::UnreadableRoot,
        Code::ReservedCommand,
        Code::InvalidToolSpec,
        Code::AlreadyDeclared,
        Code::UnknownToolToRemove,
        Code::ToolStillReferenced,
        Code::UneditableTable,
        Code::AdoptRefused,
        Code::AdoptConflict,
        Code::Internal,
    ];

    /// The codes [`lock::read`](crate::lock::read) can report, besides
    /// `E0101` for text that is not TOML.
    pub const LOCK_READER: &'static [Code] =
        &[Code::UnsupportedLockVersion, Code::IncompleteLockEntry];

    /// The codes [`read`](crate::read) can report: what the text of the file
    /// decides alone. The others of `E01xx` need the lock, the listing of
    /// `home/` or the kind of workspace, and belong to `resolve`, `home_plan`
    /// and `grip check`.
    pub const READER: &'static [Code] = &[
        Code::TomlSyntax,
        Code::UnknownKey,
        Code::WrongType,
        Code::UnknownSource,
        Code::InvalidName,
        Code::InvalidPath,
        Code::InvalidGlob,
        Code::InvalidVersion,
        Code::KeyNotForSource,
        Code::InvalidMirror,
        Code::InvalidHost,
        Code::DuplicateTool,
        Code::UnknownTool,
        Code::UnknownEnvironment,
        Code::PathInEnv,
        Code::UnsupportedSchema,
        Code::InvalidExtends,
        Code::DestinationClash,
        Code::UnboundHookInput,
    ];

    /// The number of the code, without its letter: 102 for `E0102`.
    #[expect(
        clippy::as_conversions,
        reason = "the discriminant of a `#[repr(u16)]` enum: the cast cannot lose a bit"
    )]
    pub fn number(self) -> u16 {
        self as u16
    }

    /// Whether the code is an error or a warning.
    pub fn severity(self) -> Severity {
        match self {
            Code::HomeOnlyTable
            | Code::UnmatchedHomeDirectory
            | Code::CondaScripts
            | Code::KeptUnexpected
            | Code::NoAtomicExchange
            | Code::KeptDisplaced
            | Code::RunningAsRoot
            | Code::DanglingTarget => Severity::Warning,
            Code::TomlSyntax
            | Code::UnknownKey
            | Code::WrongType
            | Code::UnknownSource
            | Code::InvalidName
            | Code::InvalidPath
            | Code::InvalidGlob
            | Code::InvalidVersion
            | Code::KeyNotForSource
            | Code::InvalidMirror
            | Code::InvalidHost
            | Code::DuplicateTool
            | Code::UnknownTool
            | Code::UnknownEnvironment
            | Code::PathInEnv
            | Code::UnsupportedSchema
            | Code::HookInterpreter
            | Code::FilesSource
            | Code::InvalidExtends
            | Code::HiddenHomeFile
            | Code::DestinationClash
            | Code::UnboundHookInput
            | Code::HookCycle
            | Code::ProjectOnlyKey
            | Code::UnsupportedLockVersion
            | Code::IncompleteLockEntry
            | Code::AmbiguousAsset
            | Code::NoAsset
            | Code::AssetNotMatched
            | Code::BinNotInTree
            | Code::CommandClash
            | Code::LockNotSettled
            | Code::UndeclaredUpdate
            | Code::NoRelease
            | Code::AssetCannotRun
            | Code::GlibcTooNew
            | Code::DownloadDigest
            | Code::TreeDigest
            | Code::UnsafeArchive
            | Code::ArchiveLimit
            | Code::DownloadFailed
            | Code::UnsupportedArchive
            | Code::CondaHelper
            | Code::HostCannotRun
            | Code::NoSuchEnvironment
            | Code::CommandNotFound
            | Code::ForeignObject
            | Code::StatePredates
            | Code::NoSuchGeneration
            | Code::MalformedBlock
            | Code::HookFailed
            | Code::NotAFile
            | Code::DestinationInside
            | Code::MissingObject
            | Code::DamagedState
            | Code::ExternalTarget
            | Code::WholeOverlap
            | Code::NoInterpreter
            | Code::CorruptObject
            | Code::UnreadableManifest
            | Code::UnreadableRoot
            | Code::StateDirectory
            | Code::ReservedCommand
            | Code::InvalidToolSpec
            | Code::AlreadyDeclared
            | Code::UnknownToolToRemove
            | Code::ToolStillReferenced
            | Code::UneditableTable
            | Code::AdoptRefused
            | Code::AdoptConflict
            | Code::Internal
            | Code::NoWorkspace
            | Code::InitRefused
            | Code::NotDeclared => Severity::Error,
        }
    }
}

/// Suggest the unique closest candidate to `query` by restricted
/// Damerau-Levenshtein (OSA) edit distance (ASCII case-insensitive, `#488`).
/// Returns `None` when no candidate is close enough or two candidates tie.
pub fn did_you_mean<'a>(
    query: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let q: Vec<u8> = query.bytes().map(|b| b.to_ascii_lowercase()).collect();
    if q.is_empty() {
        return None;
    }
    let mut best: Option<(&'a str, usize)> = None;
    let mut tied = false;
    for candidate in candidates {
        let c: Vec<u8> = candidate.bytes().map(|b| b.to_ascii_lowercase()).collect();
        if c.is_empty() || c == q {
            continue;
        }
        let max_len = q.len().max(c.len());
        let limit = if max_len <= 2 {
            0
        } else if max_len <= 5 {
            1
        } else {
            2
        };
        if limit == 0 || q.len().abs_diff(c.len()) > limit {
            continue;
        }
        let dist = osa_distance(&q, &c);
        if dist > limit {
            continue;
        }
        match best {
            None => {
                best = Some((candidate, dist));
                tied = false;
            }
            Some((_, best_dist)) if dist < best_dist => {
                best = Some((candidate, dist));
                tied = false;
            }
            Some((prev, best_dist)) if dist == best_dist && prev != candidate => {
                tied = true;
            }
            Some(_) => {}
        }
    }
    if tied { None } else { best.map(|(c, _)| c) }
}

/// Optimal String Alignment (restricted Damerau-Levenshtein) edit distance
/// without indexing.
fn osa_distance(a: &[u8], b: &[u8]) -> usize {
    let m = a.len();
    let n = b.len();
    let width = n.saturating_add(1);
    let mut dp = vec![0usize; m.saturating_add(1).saturating_mul(width)];
    let idx = |i: usize, j: usize| i.saturating_mul(width).saturating_add(j);
    let get = |dp: &[usize], i: usize, j: usize| dp.get(idx(i, j)).copied().unwrap_or(usize::MAX);
    let set = |dp: &mut [usize], i: usize, j: usize, v: usize| {
        if let Some(slot) = dp.get_mut(idx(i, j)) {
            *slot = v;
        }
    };
    for i in 0..=m {
        set(&mut dp, i, 0, i);
    }
    for j in 0..=n {
        set(&mut dp, 0, j, j);
    }
    for (i0, &ai) in a.iter().enumerate() {
        let i = i0.saturating_add(1);
        for (j0, &bj) in b.iter().enumerate() {
            let j = j0.saturating_add(1);
            let cost = usize::from(ai != bj);
            let del = get(&dp, i0, j).saturating_add(1);
            let ins = get(&dp, i, j0).saturating_add(1);
            let sub = get(&dp, i0, j0).saturating_add(cost);
            let mut val = del.min(ins).min(sub);
            if i0 > 0
                && j0 > 0
                && a.get(i0.saturating_sub(1)).copied() == Some(bj)
                && b.get(j0.saturating_sub(1)).copied() == Some(ai)
            {
                let trans = get(&dp, i0.saturating_sub(1), j0.saturating_sub(1)).saturating_add(1);
                val = val.min(trans);
            }
            set(&mut dp, i, j, val);
        }
    }
    get(&dp, m, n)
}

/// `E0102`, `W0130`.
impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let letter = match self.severity() {
            Severity::Error => 'E',
            Severity::Warning => 'W',
        };
        write!(f, "{letter}{:04}", self.number())
    }
}

/// One finding: what is wrong, where, and what to write instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Which failure it is.
    pub code: Code,
    /// What is wrong, in terms of the user's file.
    pub message: String,
    /// The text that is wrong, when a file holds it.
    pub primary: Option<Span>,
    /// Other places that explain it, each with what to say there.
    pub labels: Vec<(Span, String)>,
    /// Facts that explain it, one line each.
    pub notes: Vec<String>,
    /// What to write or run instead.
    pub help: Option<String>,
}

impl Diagnostic {
    /// A diagnostic with a code and a message, and nothing else yet.
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Diagnostic {
            code,
            message: message.into(),
            primary: None,
            labels: Vec::new(),
            notes: Vec::new(),
            help: None,
        }
    }

    /// The same, pointing at `span`.
    pub fn at(mut self, span: Span) -> Self {
        self.primary = Some(span);
        self
    }

    /// The same, with `text` said at a second place.
    pub fn label(mut self, span: Span, text: impl Into<String>) -> Self {
        self.labels.push((span, text.into()));
        self
    }

    /// The same, with one more note.
    pub fn note(mut self, text: impl Into<String>) -> Self {
        self.notes.push(text.into());
        self
    }

    /// The same, with `text` as its help line.
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    /// Whether it is an error or a warning: its code's.
    pub fn severity(&self) -> Severity {
        self.code.severity()
    }
}

/// One or more diagnostics in the order they are shown. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report(Vec<Diagnostic>);

impl Report {
    /// The report of `diagnostics`, sorted by position, or `None` when there
    /// is nothing to report.
    pub fn new(mut diagnostics: Vec<Diagnostic>) -> Option<Self> {
        if diagnostics.is_empty() {
            return None;
        }
        diagnostics.sort_by_key(|diagnostic| (diagnostic.primary, diagnostic.code));
        Some(Report(diagnostics))
    }

    /// The report of `diagnostics` as they are listed: those of one file
    /// sorted already, a file's before its lock's, or `None` when there is
    /// nothing to report.
    pub fn in_order(diagnostics: Vec<Diagnostic>) -> Option<Self> {
        if diagnostics.is_empty() {
            return None;
        }
        Some(Report(diagnostics))
    }

    /// The report of one diagnostic.
    pub fn one(diagnostic: Diagnostic) -> Self {
        Report(vec![diagnostic])
    }

    /// What the report holds, in order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.0
    }
}

/// A line and a column, both from 1. The column counts characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The line, from 1.
    pub line: u32,
    /// The character in the line, from 1.
    pub column: u32,
}

/// The texts spans point into, each with the name shown for it.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    files: Vec<(String, String)>,
}

impl Sources {
    /// No text yet.
    pub fn new() -> Self {
        Sources::default()
    }

    /// Registers `text` under the name shown for it, and returns the id its
    /// spans carry.
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) -> FileId {
        let id = FileId(clamp(self.files.len()));
        self.files.push((name.into(), text.into()));
        id
    }

    fn file(&self, id: FileId) -> Option<&(String, String)> {
        self.files.get(usize::try_from(id.0).ok()?)
    }

    /// The name shown for `id`.
    pub fn name(&self, id: FileId) -> Option<&str> {
        self.file(id).map(|(name, _)| name.as_str())
    }

    /// The whole text of `id`.
    pub fn text(&self, id: FileId) -> Option<&str> {
        self.file(id).map(|(_, text)| text.as_str())
    }

    /// The text of `file` before byte `offset`. An offset inside a character
    /// or past the end is moved back to the nearest boundary.
    fn before(&self, file: FileId, offset: u32) -> Option<&str> {
        let text = self.text(file)?;
        let mut offset = usize::try_from(offset).ok()?.min(text.len());
        while !text.is_char_boundary(offset) {
            offset = offset.saturating_sub(1);
        }
        text.get(..offset)
    }

    /// The bytes `span` covers in its text, with each end moved back to a
    /// character boundary inside the text, so that the range can always be
    /// sliced. `None` when the text is not registered.
    pub fn range(&self, span: Span) -> Option<std::ops::Range<usize>> {
        let start = self.before(span.file, span.start)?.len();
        let end = self.before(span.file, span.end)?.len();
        Some(start..end.max(start))
    }

    /// Where byte `offset` of `file` is.
    pub fn position(&self, file: FileId, offset: u32) -> Option<Position> {
        let before = self.before(file, offset)?;
        let line = before.matches('\n').count().saturating_add(1);
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |tail| tail.chars().count())
            .saturating_add(1);
        Some(Position {
            line: clamp(line),
            column: clamp(column),
        })
    }

    /// The line that holds byte `offset`, without its line ending.
    pub fn line(&self, file: FileId, offset: u32) -> Option<&str> {
        let before = self.before(file, offset)?;
        let start = before
            .rfind('\n')
            .map_or(0, |newline| newline.saturating_add(1));
        let line = self.text(file)?.get(start..)?.split('\n').next()?;
        Some(line.strip_suffix('\r').unwrap_or(line))
    }
}
