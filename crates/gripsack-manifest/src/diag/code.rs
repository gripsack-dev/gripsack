//! Spec: docs/spec/cli.md
//!
//! The codes of diagnostics, one enum for each area. A code keeps its number
//! and its meaning forever; which enum holds it is no part of the contract.

use super::Severity;
use std::fmt;

/// A code (docs/spec/cli.md), by the area that reports it. The numbers of an
/// area follow those of the one before, so codes sort by number. A code is
/// added with its fixture (`CLI-2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Code {
    /// What one place of `gripsack.toml` says: `E0101` to `E0111`.
    File(FileCode),
    /// What the declarations of a workspace say together: `E0120` to `E0135`.
    Declaration(DeclarationCode),
    /// The lock and inference: `E02xx`.
    Lock(LockCode),
    /// Fetching: `E03xx`.
    Fetch(FetchCode),
    /// The workspace and what runs in it: `E04xx`.
    Workspace(WorkspaceCode),
    /// Deployment and the state directory: `E05xx`.
    Deploy(DeployCode),
    /// What the store holds: `E06xx`.
    Store(StoreCode),
    /// The command line and the edits it asks for: `E07xx`.
    Command(CommandCode),
    /// A bug in `grip`: `E09xx`.
    Bug(BugCode),
}

impl Code {
    /// Every code, in number order.
    pub const ALL: &'static [Code] = &[
        Code::File(FileCode::TomlSyntax),
        Code::File(FileCode::UnknownKey),
        Code::File(FileCode::WrongType),
        Code::File(FileCode::UnknownSource),
        Code::File(FileCode::InvalidName),
        Code::File(FileCode::InvalidPath),
        Code::File(FileCode::InvalidGlob),
        Code::File(FileCode::InvalidVersion),
        Code::File(FileCode::KeyNotForSource),
        Code::File(FileCode::InvalidMirror),
        Code::File(FileCode::InvalidHost),
        Code::Declaration(DeclarationCode::UnknownTool),
        Code::Declaration(DeclarationCode::UnknownEnvironment),
        Code::Declaration(DeclarationCode::PathInEnv),
        Code::Declaration(DeclarationCode::UnsupportedSchema),
        Code::Declaration(DeclarationCode::HookInterpreter),
        Code::Declaration(DeclarationCode::FilesSource),
        Code::Declaration(DeclarationCode::InvalidExtends),
        Code::Declaration(DeclarationCode::HiddenHomeFile),
        Code::Declaration(DeclarationCode::DestinationClash),
        Code::Declaration(DeclarationCode::HomeOnlyTable),
        Code::Declaration(DeclarationCode::UnmatchedHomeDirectory),
        Code::Declaration(DeclarationCode::UnboundHookInput),
        Code::Declaration(DeclarationCode::HookCycle),
        Code::Declaration(DeclarationCode::ProjectOnlyKey),
        Code::Declaration(DeclarationCode::NothingRemoved),
        Code::Lock(LockCode::UnsupportedLockVersion),
        Code::Lock(LockCode::IncompleteLockEntry),
        Code::Lock(LockCode::AmbiguousAsset),
        Code::Lock(LockCode::NoAsset),
        Code::Lock(LockCode::AssetNotMatched),
        Code::Lock(LockCode::BinNotInTree),
        Code::Lock(LockCode::CommandClash),
        Code::Lock(LockCode::LockNotSettled),
        Code::Lock(LockCode::UndeclaredUpdate),
        Code::Lock(LockCode::NoRelease),
        Code::Lock(LockCode::AssetCannotRun),
        Code::Lock(LockCode::GlibcTooNew),
        Code::Lock(LockCode::OutdatedLock),
        Code::Fetch(FetchCode::DownloadDigest),
        Code::Fetch(FetchCode::TreeDigest),
        Code::Fetch(FetchCode::UnsafeArchive),
        Code::Fetch(FetchCode::ArchiveLimit),
        Code::Fetch(FetchCode::DownloadFailed),
        Code::Fetch(FetchCode::UnsupportedArchive),
        Code::Fetch(FetchCode::CondaHelper),
        Code::Fetch(FetchCode::CondaScripts),
        Code::Workspace(WorkspaceCode::HostCannotRun),
        Code::Workspace(WorkspaceCode::NoSuchEnvironment),
        Code::Workspace(WorkspaceCode::CommandNotFound),
        Code::Workspace(WorkspaceCode::NoWorkspace),
        Code::Workspace(WorkspaceCode::InitRefused),
        Code::Workspace(WorkspaceCode::NotDeclared),
        Code::Deploy(DeployCode::ForeignObject),
        Code::Deploy(DeployCode::StatePredates),
        Code::Deploy(DeployCode::NoSuchGeneration),
        Code::Deploy(DeployCode::MalformedBlock),
        Code::Deploy(DeployCode::HookFailed),
        Code::Deploy(DeployCode::NotAFile),
        Code::Deploy(DeployCode::DestinationInside),
        Code::Deploy(DeployCode::MissingObject),
        Code::Deploy(DeployCode::StateDirectory),
        Code::Deploy(DeployCode::KeptUnexpected),
        Code::Deploy(DeployCode::NoAtomicExchange),
        Code::Deploy(DeployCode::KeptDisplaced),
        Code::Deploy(DeployCode::NoInterpreter),
        Code::Deploy(DeployCode::DamagedState),
        Code::Deploy(DeployCode::RunningAsRoot),
        Code::Deploy(DeployCode::ExternalTarget),
        Code::Deploy(DeployCode::DanglingTarget),
        Code::Deploy(DeployCode::InTheWay),
        Code::Deploy(DeployCode::Unpatched),
        Code::Store(StoreCode::CorruptObject),
        Code::Store(StoreCode::UnreadableManifest),
        Code::Store(StoreCode::UnreadableRoot),
        Code::Command(CommandCode::InvalidToolSpec),
        Code::Command(CommandCode::AlreadyDeclared),
        Code::Command(CommandCode::UnknownToolToRemove),
        Code::Command(CommandCode::ToolStillReferenced),
        Code::Command(CommandCode::UneditableTable),
        Code::Command(CommandCode::AdoptRefused),
        Code::Command(CommandCode::AdoptConflict),
        Code::Command(CommandCode::ReleaseRefused),
        Code::Bug(BugCode::Internal),
    ];

    /// The codes [`lock::read`](crate::lock::read) can report, besides
    /// `E0101` for text that is not TOML.
    pub const LOCK_READER: &'static [Code] = &[
        Code::Lock(LockCode::UnsupportedLockVersion),
        Code::Lock(LockCode::IncompleteLockEntry),
    ];

    /// The codes [`read`](crate::read) can report: what the text of the file
    /// decides alone. The others of `E01xx` need the lock, the listing of
    /// `home/` or the kind of workspace, and belong to `resolve`, `home_plan`
    /// and `grip check`.
    pub const READER: &'static [Code] = &[
        Code::File(FileCode::TomlSyntax),
        Code::File(FileCode::UnknownKey),
        Code::File(FileCode::WrongType),
        Code::File(FileCode::UnknownSource),
        Code::File(FileCode::InvalidName),
        Code::File(FileCode::InvalidPath),
        Code::File(FileCode::InvalidGlob),
        Code::File(FileCode::InvalidVersion),
        Code::File(FileCode::KeyNotForSource),
        Code::File(FileCode::InvalidMirror),
        Code::File(FileCode::InvalidHost),
        Code::Declaration(DeclarationCode::UnknownTool),
        Code::Declaration(DeclarationCode::UnknownEnvironment),
        Code::Declaration(DeclarationCode::PathInEnv),
        Code::Declaration(DeclarationCode::UnsupportedSchema),
        Code::Declaration(DeclarationCode::InvalidExtends),
        Code::Declaration(DeclarationCode::DestinationClash),
        Code::Declaration(DeclarationCode::UnboundHookInput),
        Code::Declaration(DeclarationCode::NothingRemoved),
    ];

    /// The number of the code, without its letter: 102 for `E0102`.
    #[expect(
        clippy::as_conversions,
        reason = "the discriminant of a `#[repr(u16)]` enum: the cast cannot lose a bit"
    )]
    pub fn number(self) -> u16 {
        match self {
            Code::File(code) => code as u16,
            Code::Declaration(code) => code as u16,
            Code::Lock(code) => code as u16,
            Code::Fetch(code) => code as u16,
            Code::Workspace(code) => code as u16,
            Code::Deploy(code) => code as u16,
            Code::Store(code) => code as u16,
            Code::Command(code) => code as u16,
            Code::Bug(code) => code as u16,
        }
    }

    /// Whether the code is an error or a warning.
    pub fn severity(self) -> Severity {
        match self {
            Code::File(code) => code.severity(),
            Code::Declaration(code) => code.severity(),
            Code::Lock(code) => code.severity(),
            Code::Fetch(code) => code.severity(),
            Code::Workspace(code) => code.severity(),
            Code::Deploy(code) => code.severity(),
            Code::Store(code) => code.severity(),
            Code::Command(code) => code.severity(),
            Code::Bug(code) => code.severity(),
        }
    }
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

/// What one place of `gripsack.toml` says: `E0101` to `E0111`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileCode {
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
}

impl FileCode {
    fn severity(self) -> Severity {
        match self {
            FileCode::TomlSyntax
            | FileCode::UnknownKey
            | FileCode::WrongType
            | FileCode::UnknownSource
            | FileCode::InvalidName
            | FileCode::InvalidPath
            | FileCode::InvalidGlob
            | FileCode::InvalidVersion
            | FileCode::KeyNotForSource
            | FileCode::InvalidMirror
            | FileCode::InvalidHost => Severity::Error,
        }
    }
}

/// What the declarations of a workspace say together: `E0120` to `E0135`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclarationCode {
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

    /// `E0127`: an `extends` that names itself, one environment twice, or makes a cycle.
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

    /// `E0135`: a `{ remove = true }` of what no earlier layer has.
    NothingRemoved = 135,
}

impl DeclarationCode {
    fn severity(self) -> Severity {
        match self {
            DeclarationCode::HomeOnlyTable | DeclarationCode::UnmatchedHomeDirectory => {
                Severity::Warning
            }
            DeclarationCode::UnknownTool
            | DeclarationCode::UnknownEnvironment
            | DeclarationCode::PathInEnv
            | DeclarationCode::UnsupportedSchema
            | DeclarationCode::HookInterpreter
            | DeclarationCode::FilesSource
            | DeclarationCode::InvalidExtends
            | DeclarationCode::HiddenHomeFile
            | DeclarationCode::DestinationClash
            | DeclarationCode::UnboundHookInput
            | DeclarationCode::HookCycle
            | DeclarationCode::ProjectOnlyKey
            | DeclarationCode::NothingRemoved => Severity::Error,
        }
    }
}

/// The lock and inference: `E02xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LockCode {
    /// `E0201`: the lock's `version` is missing or is not the one this `grip` reads.
    UnsupportedLockVersion = 201,

    /// `E0202`: a `[[pin]]` block cannot be used, or lacks a fact it says was inferred.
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

    /// `W0225`: the lock is of an earlier version that is still read.
    OutdatedLock = 225,
}

impl LockCode {
    fn severity(self) -> Severity {
        match self {
            LockCode::UnsupportedLockVersion
            | LockCode::IncompleteLockEntry
            | LockCode::AmbiguousAsset
            | LockCode::NoAsset
            | LockCode::AssetNotMatched
            | LockCode::BinNotInTree
            | LockCode::CommandClash
            | LockCode::LockNotSettled
            | LockCode::UndeclaredUpdate
            | LockCode::NoRelease
            | LockCode::AssetCannotRun
            | LockCode::GlibcTooNew => Severity::Error,
            LockCode::OutdatedLock => Severity::Warning,
        }
    }
}

/// Fetching: `E03xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FetchCode {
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
}

impl FetchCode {
    fn severity(self) -> Severity {
        match self {
            FetchCode::CondaScripts => Severity::Warning,
            FetchCode::DownloadDigest
            | FetchCode::TreeDigest
            | FetchCode::UnsafeArchive
            | FetchCode::ArchiveLimit
            | FetchCode::DownloadFailed
            | FetchCode::UnsupportedArchive
            | FetchCode::CondaHelper => Severity::Error,
        }
    }
}

/// The workspace and what runs in it: `E04xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkspaceCode {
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
}

impl WorkspaceCode {
    fn severity(self) -> Severity {
        match self {
            WorkspaceCode::HostCannotRun
            | WorkspaceCode::NoSuchEnvironment
            | WorkspaceCode::CommandNotFound
            | WorkspaceCode::NoWorkspace
            | WorkspaceCode::InitRefused
            | WorkspaceCode::NotDeclared => Severity::Error,
        }
    }
}

/// Deployment and the state directory: `E05xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeployCode {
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

    /// `E0518`: something stays where a destination, or a directory above it, has to be.
    InTheWay = 518,
    /// `E0519`: the file at a destination of `patch` cannot be patched.
    Unpatched = 519,
}

impl DeployCode {
    fn severity(self) -> Severity {
        match self {
            DeployCode::KeptUnexpected
            | DeployCode::NoAtomicExchange
            | DeployCode::KeptDisplaced
            | DeployCode::RunningAsRoot
            | DeployCode::DanglingTarget => Severity::Warning,
            DeployCode::ForeignObject
            | DeployCode::StatePredates
            | DeployCode::NoSuchGeneration
            | DeployCode::MalformedBlock
            | DeployCode::HookFailed
            | DeployCode::NotAFile
            | DeployCode::DestinationInside
            | DeployCode::MissingObject
            | DeployCode::StateDirectory
            | DeployCode::NoInterpreter
            | DeployCode::DamagedState
            | DeployCode::ExternalTarget
            | DeployCode::InTheWay
            | DeployCode::Unpatched => Severity::Error,
        }
    }
}

/// What the store holds: `E06xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StoreCode {
    /// `E0601`: a store object does not match its digest (`doctor --store`).
    CorruptObject = 601,

    /// `E0602`: a generation's manifest is missing or cannot be read; `gc` deleted nothing.
    UnreadableManifest = 602,

    /// `E0603`: a root file cannot be read; `gc` deleted nothing.
    UnreadableRoot = 603,
}

impl StoreCode {
    fn severity(self) -> Severity {
        match self {
            StoreCode::CorruptObject
            | StoreCode::UnreadableManifest
            | StoreCode::UnreadableRoot => Severity::Error,
        }
    }
}

/// The command line and the edits it asks for: `E07xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommandCode {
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

    /// `E0709`: `grip release` cannot let the path go (not managed, a command, a link to a directory, one file of a tree, or a workspace file with other content).
    ReleaseRefused = 709,
}

impl CommandCode {
    fn severity(self) -> Severity {
        match self {
            CommandCode::InvalidToolSpec
            | CommandCode::AlreadyDeclared
            | CommandCode::UnknownToolToRemove
            | CommandCode::ToolStillReferenced
            | CommandCode::UneditableTable
            | CommandCode::AdoptRefused
            | CommandCode::AdoptConflict
            | CommandCode::ReleaseRefused => Severity::Error,
        }
    }
}

/// A bug in `grip`: `E09xx`.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BugCode {
    /// `E0901`: an internal invariant failed; this is a bug in grip.
    Internal = 901,
}

impl BugCode {
    fn severity(self) -> Severity {
        match self {
            BugCode::Internal => Severity::Error,
        }
    }
}
