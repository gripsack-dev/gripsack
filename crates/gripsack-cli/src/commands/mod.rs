//! Spec: docs/spec/cli.md
//!
//! One function per command. `self-update` is carried from 0.63 and runs in
//! the binary, which owns its I/O until it moves behind the engine's ports
//! (#501). `init` and `check` find their workspace and read it through the
//! filesystem port; `sync`, `run` and `shell` are in [`env`]. Every other
//! command answers `not yet implemented` until its issue lands.

mod env;

use crate::cli::{Cli, Command, SelfUpdateArgs};
use crate::exit;
use crate::render::{self, Palette};
use gripsack_engine::port::{Fs, FsRead, Host, Locks, Name, Net, ObjectKind, Spawn, Spool};
use gripsack_engine::workspace::{self, Kind, Scope, Workspace};
use gripsack_manifest::diag::{Code, Diagnostic, FileId, Severity, Sources, Span};
use gripsack_manifest::lock::{self, Lock, Stale};
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::EnvName;
use gripsack_manifest::resolve::{self, HostFacts};
use std::io;
use std::path::Path;
use std::process::ExitCode;

/// Commands that exist in the grammar and in the RFC but have no implementation
/// in this development build.
pub const NOT_YET_IMPLEMENTED: &str = "not yet implemented in this 1.0 development build";

/// The release that first ships a reserved command (docs/spec/cli.md, E0701).
fn reserved(command: &Command) -> Option<(&'static str, &'static str)> {
    match command {
        Command::Add { .. } => Some(("add", "1.1.0")),
        Command::Remove { .. } => Some(("remove", "1.1.0")),
        Command::Adopt { .. } => Some(("adopt", "1.1.0")),
        Command::Env => Some(("env", "1.2.0")),
        Command::Hook { .. } => Some(("hook", "1.2.0")),
        Command::Init { .. }
        | Command::Check { .. }
        | Command::Lock { .. }
        | Command::Update { .. }
        | Command::Sync(_)
        | Command::Run { .. }
        | Command::Shell(_)
        | Command::Plan { .. }
        | Command::Apply { .. }
        | Command::Rollback { .. }
        | Command::Generations
        | Command::Status { .. }
        | Command::Gc { .. }
        | Command::Doctor { .. }
        | Command::SelfUpdate(_) => None,
    }
}

fn name(command: &Command) -> &'static str {
    match command {
        Command::Init { .. } => "init",
        Command::Check { .. } => "check",
        Command::Lock { .. } => "lock",
        Command::Update { .. } => "update",
        Command::Sync(_) => "sync",
        Command::Run { .. } => "run",
        Command::Shell(_) => "shell",
        Command::Plan { .. } => "plan",
        Command::Apply { .. } => "apply",
        Command::Rollback { .. } => "rollback",
        Command::Generations => "generations",
        Command::Status { .. } => "status",
        Command::Gc { .. } => "gc",
        Command::Doctor { .. } => "doctor",
        Command::SelfUpdate(_) => "self-update",
        Command::Add { .. } => "add",
        Command::Remove { .. } => "remove",
        Command::Adopt { .. } => "adopt",
        Command::Env => "env",
        Command::Hook { .. } => "hook",
    }
}

/// What is not behind a port yet. The binary implements it and passes itself
/// in.
pub trait Carried {
    fn self_update(&self, palette: Palette, args: SelfUpdateArgs) -> ExitCode;
}

/// The locks of the state directory, which is known once the machine names
/// one: those of `locks/`, and those whose files are the process roots.
pub struct StateLocks<'a, L> {
    /// The locks of `$GRIPSACK_HOME/locks/`.
    pub locks: &'a L,
    /// The locks on the files of `$GRIPSACK_HOME/roots/processes/`.
    pub roots: &'a L,
}

/// How a command touches the world: the filesystem from its root, the
/// snapshot of the machine, the directory `grip` was started in, the
/// network, processes and locks. The binary builds them; nothing here can
/// reach past them (`CLI-3`).
pub struct Caps<'a, F, N, P, S, L> {
    /// The filesystem, held from its root.
    pub fs: &'a F,
    /// The machine as it was when `grip` started: its platform and the user's directories.
    pub host: &'a Host,
    /// Absolute.
    pub cwd: &'a Path,
    /// Bounded HTTPS, for what the store lacks.
    pub net: &'a N,
    /// Temporary files for a download that is unpacked.
    pub spool: &'a P,
    /// `exec`, for `run` and `shell`.
    pub spawn: &'a S,
    /// None when the machine names no state directory (`state::location`).
    pub state: Option<StateLocks<'a, L>>,
}

/// Runs the command `cli` names through `caps`, writes what it says to the
/// terminal, and returns the exit status of `grip`. `run` and `shell` do not
/// return when the command starts: it is then this process.
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "until a command writes to the `Output` it is given (docs/spec/cli.md, #483)"
)]
pub fn dispatch<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    cli: Cli,
    palette: Palette,
    carried: &impl Carried,
    caps: &Caps<'_, F, N, P, S, L>,
) -> ExitCode {
    // `-C DIR`: act as if started in DIR.
    let start = match &cli.dir {
        Some(dir) => caps.cwd.join(dir),
        None => caps.cwd.to_path_buf(),
    };
    let scope = if cli.home {
        Scope::Home
    } else {
        Scope::ProjectOrHome
    };
    let command = cli.command;
    if let Command::SelfUpdate(args) = command {
        return carried.self_update(palette, args);
    }
    if let Command::Init { directory, home } = &command {
        let directory = match directory {
            Some(dir) => start.join(dir),
            None => start,
        };
        let (status, said) = init(caps.fs, caps.host, &directory, *home || cli.home, palette);
        eprint!("{said}");
        return exit::code(status);
    }
    if let Command::Check { json } = command {
        let (status, said) = check(caps.fs, caps.host, &start, scope, cli.locked, json, palette);
        match said {
            Checked::Text(text) => eprint!("{text}"),
            Checked::Json(object) => println!("{object}"),
        }
        return exit::code(status);
    }
    let (selected, action) = match command {
        Command::Sync(selected) => (selected.env, env::Action::Sync),
        Command::Shell(selected) => (selected.env, env::Action::Shell),
        Command::Run {
            env: selected,
            command,
        } => (selected.env, env::Action::Run(command)),
        other @ (Command::Init { .. }
        | Command::Check { .. }
        | Command::Lock { .. }
        | Command::Update { .. }
        | Command::Plan { .. }
        | Command::Apply { .. }
        | Command::Rollback { .. }
        | Command::Generations
        | Command::Status { .. }
        | Command::Gc { .. }
        | Command::Doctor { .. }
        | Command::SelfUpdate(_)
        | Command::Add { .. }
        | Command::Remove { .. }
        | Command::Adopt { .. }
        | Command::Env
        | Command::Hook { .. }) => return unbuilt(&other, palette),
    };
    let request = env::Request {
        start: &start,
        scope,
        locked: cli.locked,
        selected: selected.as_deref(),
        action,
    };
    let (status, said) = env::environment(caps, request, palette);
    eprint!("{said}");
    exit::code(status)
}

/// What a command without an implementation says: the release that brings a
/// reserved one (`E0701`), else that this build does not have it yet.
#[expect(
    clippy::print_stderr,
    reason = "until a command writes to the `Output` it is given (docs/spec/cli.md, #483)"
)]
fn unbuilt(command: &Command, palette: Palette) -> ExitCode {
    if let Some((reserved_name, release)) = reserved(command) {
        eprintln!(
            "{}: `grip {reserved_name}` is reserved and arrives in {release}",
            palette.error("error[E0701]")
        );
    } else {
        eprintln!(
            "{}: `grip {}` is {NOT_YET_IMPLEMENTED}",
            palette.error("error"),
            name(command)
        );
    }
    exit::code(exit::FAILURE)
}

/// A report as text, one diagnostic after another.
fn rendered(diagnostics: &[Diagnostic], sources: &Sources, palette: Palette) -> String {
    let texts: Vec<String> = diagnostics
        .iter()
        .map(|diagnostic| render::text(diagnostic, sources, palette))
        .collect();
    texts.join("\n")
}

/// `grip init [DIR] [--home]`: the text for stderr that says what it made, or
/// why it made nothing. Prints nothing itself.
fn init<F: Fs>(
    fs: &F,
    host: &Host,
    directory: &Path,
    home: bool,
    palette: Palette,
) -> (u8, String) {
    match workspace::init(fs, host, directory, home) {
        Ok(done) => {
            let created = palette.good("Created");
            let mut said = Vec::new();
            if done.wrote_manifest {
                said.push(format!("{created} {}\n", done.manifest.display()));
            }
            if let Some(tree) = &done.home_tree {
                said.push(format!("{created} {}/\n", tree.display()));
            }
            if let Some(link) = &done.link {
                let target = done.manifest.parent().unwrap_or(directory);
                said.push(format!(
                    "{created} {} -> {}\n",
                    link.display(),
                    target.display()
                ));
            }
            (exit::SUCCESS, said.concat())
        }
        Err(report) => (
            exit::FAILURE,
            rendered(report.diagnostics(), &Sources::new(), palette),
        ),
    }
}

/// What `check` has to say: text for stderr, or one JSON object for stdout.
enum Checked {
    Text(String),
    Json(String),
}

/// The name a diagnostic shows for a file of the workspace: the bare name
/// when the command was started in the workspace, else the whole path.
fn shown(found: &Path, start: &Path, file: &str) -> String {
    if found == start {
        file.to_owned()
    } else {
        found.join(file).display().to_string()
    }
}

/// The text of `file` in the workspace, `None` when there is no such file.
fn text_of<F: FsRead>(
    fs: &F,
    workspace: &Workspace<F::Dir>,
    file: &str,
) -> Result<Option<String>, Diagnostic> {
    let path = workspace.path.join(file);
    let unreadable = |error: &dyn std::fmt::Display| {
        Diagnostic::new(
            Code::NoWorkspace,
            format!(
                "the workspace cannot be read: `{}`: {error}",
                path.display()
            ),
        )
        .help(format!("make `{}` a file you may read", path.display()))
    };
    let name = Name::new(file).map_err(|error| unreadable(&error))?;
    match fs.read(&workspace.dir, &name) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|error| {
            Diagnostic::new(
                Code::TomlSyntax,
                format!(
                    "`{}` is not UTF-8 text: the byte at offset {} is not part of a character",
                    path.display(),
                    error.utf8_error().valid_up_to()
                ),
            )
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable(&error)),
    }
}

/// `grip check`: validates the file and the lock, offline, and prints
/// nothing itself. `resolve` joins it with #476.
fn check<F: FsRead>(
    fs: &F,
    host: &Host,
    start: &Path,
    scope: Scope,
    locked: bool,
    json: bool,
    palette: Palette,
) -> (u8, Checked) {
    let mut sources = Sources::new();
    let diagnostics = match workspace::discover(fs, host, start, scope) {
        Ok(found) => checked(fs, &found, start, locked, &mut sources),
        Err(report) => report.diagnostics().to_vec(),
    };
    let failed = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity() == Severity::Error);
    let said = if json {
        Checked::Json(render::json(&diagnostics, &sources))
    } else {
        Checked::Text(rendered(&diagnostics, &sources, palette))
    };
    (if failed { exit::FAILURE } else { exit::SUCCESS }, said)
}

/// The file and the lock of a workspace, read: each is `None` when it could
/// not be, and `diagnostics` then says why. No lock is an empty lock:
/// nothing is pinned yet.
fn load<F: FsRead>(
    fs: &F,
    found: &Workspace<F::Dir>,
    start: &Path,
    sources: &mut Sources,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Option<Manifest>, Option<Lock>) {
    let mut read = |file: &str, diagnostics: &mut Vec<Diagnostic>| -> Option<(FileId, String)> {
        match text_of(fs, found, file) {
            Ok(Some(text)) => {
                let id = sources.add(shown(&found.path, start, file), text.as_str());
                Some((id, text))
            }
            Ok(None) => None,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                None
            }
        }
    };
    let mark = diagnostics.len();
    let manifest = read(workspace::MANIFEST, diagnostics);
    if manifest.is_none() && diagnostics.len() == mark {
        // It was there when the workspace was found.
        diagnostics.push(
            Diagnostic::new(
                Code::NoWorkspace,
                format!(
                    "no workspace found: `{}` is gone",
                    found.path.join(workspace::MANIFEST).display()
                ),
            )
            .help("run the command again"),
        );
    }
    let manifest = manifest.and_then(|(file, text)| {
        gripsack_manifest::read(file, &text)
            .map_err(|report| diagnostics.extend(report.diagnostics().iter().cloned()))
            .ok()
    });
    let lock = match read(workspace::LOCK, diagnostics) {
        Some((file, text)) => lock::read(file, &text)
            .map_err(|report| diagnostics.extend(report.diagnostics().iter().cloned()))
            .ok(),
        None => Some(Lock::default()),
    };
    (manifest, lock)
}

/// Everything `check` finds in one workspace: what the file's reader and
/// the lock's reader refuse; under `--locked`, a lock that does not answer
/// the file (`E0220`); a command two tools of one environment expose
/// (`E0215`); in a project, what is only deployed from the home workspace
/// (`W0130`).
fn checked<F: FsRead>(
    fs: &F,
    found: &Workspace<F::Dir>,
    start: &Path,
    locked: bool,
    sources: &mut Sources,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let (manifest, lock) = load(fs, found, start, sources, &mut diagnostics);
    let Some(manifest) = manifest else {
        return diagnostics;
    };
    if let Some(lock) = &lock {
        if locked {
            diagnostics.extend(not_settled(&manifest, lock));
        }
        diagnostics.extend(clashes(&manifest, lock));
    }
    if found.kind == Kind::Project {
        diagnostics.extend(home_only(fs, found, &manifest));
    }
    // A reader's report is sorted; the notes follow in a fixed order.
    diagnostics
}

/// `E0215` in any environment of the file, each clash once. What `resolve`
/// says about the lock and about this machine is not `check`'s to report:
/// a stale lock is `E0220` under `--locked` alone, and a tool of another
/// machine's environment need not run here.
fn clashes(manifest: &Manifest, lock: &Lock) -> Vec<Diagnostic> {
    let environments = std::iter::once(None).chain(manifest.environments().keys().map(Some));
    let mut found: Vec<Diagnostic> = Vec::new();
    for environment in environments {
        let Err(report) = resolve::resolve(manifest, lock, environment, &HostFacts::default())
        else {
            continue;
        };
        for diagnostic in report.diagnostics() {
            if diagnostic.code == Code::CommandClash && !found.contains(diagnostic) {
                found.push(diagnostic.clone());
            }
        }
    }
    found
}

/// The environment `-e` names: `None` is the default, which `default` also
/// names.
///
/// # Errors
///
/// `E0402` when the text cannot be the name of an environment.
fn selected(text: Option<&str>) -> Result<Option<EnvName>, Diagnostic> {
    match text {
        None | Some(resolve::DEFAULT) => Ok(None),
        Some(text) => EnvName::new(text).map(Some).map_err(|invalid| {
            Diagnostic::new(
                Code::NoSuchEnvironment,
                format!("unknown environment `{text}`: {}", invalid.0),
            )
            .help("name an environment of the file with `-e`, or `default`")
        }),
    }
}

/// `E0220`: under `--locked` the lock must already answer the file.
fn not_settled(manifest: &Manifest, lock: &Lock) -> Option<Diagnostic> {
    let stale = lock::stale(manifest, lock);
    let names: Vec<String> = stale.iter().map(|(name, _)| format!("`{name}`")).collect();
    if names.is_empty() {
        return None;
    }
    let mut diagnostic = Diagnostic::new(
        Code::LockNotSettled,
        format!(
            "the lock is not settled and `--locked` forbids completing it: {}",
            names.join(", ")
        ),
    )
    .help("run `grip lock` and commit `gripsack.lock`, or drop `--locked`");
    for (name, why) in stale {
        let declared = manifest.tool(name).map(|tool| tool.span);
        let label = match why {
            Stale::Missing => "not in the lock",
            Stale::Changed => "changed since it was locked",
            Stale::Extra => {
                diagnostic =
                    diagnostic.note(format!("`{name}` is in the lock and no longer in the file"));
                continue;
            }
        };
        diagnostic = match (declared, diagnostic.primary) {
            (Some(span), None) => diagnostic.note(format!("`{name}` is {label}")).at(span),
            (Some(span), Some(_)) => diagnostic.label(span, label),
            (None, _) => diagnostic.note(format!("`{name}` is {label}")),
        };
    }
    Some(diagnostic)
}

/// `W0130`: what a project's file says for a home, which is deployed only
/// from the home workspace.
fn home_only<F: FsRead>(fs: &F, found: &Workspace<F::Dir>, manifest: &Manifest) -> Vec<Diagnostic> {
    const HELP: &str = "it takes effect in the home workspace; `grip init --home` makes this directory the home workspace";
    let note = |what: String, span: Option<Span>| {
        let diagnostic = Diagnostic::new(
            Code::HomeOnlyTable,
            format!("{what} is not deployed from a project"),
        )
        .help(HELP);
        match span {
            Some(span) => diagnostic.at(span),
            None => diagnostic,
        }
    };
    let mut notes: Vec<Diagnostic> = Vec::new();
    let mut table = |name: String, first: Option<Span>| {
        if let Some(span) = first {
            notes.push(note(format!("`[{name}]`"), Some(span)));
        }
    };
    // The entry written first, whatever the order of the keys.
    let first = |spans: &mut dyn Iterator<Item = Span>| spans.min();
    table(
        "files".into(),
        first(&mut manifest.files().values().map(|rule| rule.span)),
    );
    table(
        "hooks".into(),
        first(&mut manifest.hooks().values().map(|hook| hook.span)),
    );
    table(
        "mirrors".into(),
        first(&mut manifest.mirrors().values().map(|mirror| mirror.span)),
    );
    let home = manifest.home();
    table(
        "home".into(),
        home.keep_generations
            .as_ref()
            .map(|keep| keep.span)
            .or_else(|| home.exclude.first().map(|glob| glob.span)),
    );
    for (name, environment) in manifest.environments().iter() {
        table(
            format!("environments.{name}.files"),
            first(&mut environment.files.values().map(|rule| rule.span)),
        );
        table(
            format!("environments.{name}.hooks"),
            first(&mut environment.hooks.values().map(|hook| hook.span)),
        );
        table(
            format!("environments.{name}.mirrors"),
            first(&mut environment.mirrors.values().map(|mirror| mirror.span)),
        );
    }
    notes.sort_by_key(|diagnostic| diagnostic.primary);
    let tree = Name::new(workspace::HOME_TREE)
        .ok()
        .and_then(|name| fs.metadata(&found.dir, &name).ok())
        .is_some_and(|metadata| metadata.kind == ObjectKind::Dir);
    if tree {
        notes.push(note(format!("`{}/`", workspace::HOME_TREE), None));
    }
    notes
}
