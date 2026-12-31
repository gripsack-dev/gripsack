//! Spec: docs/spec/cli.md
//!
//! One function per command. `self-update` is in [`self_update`], the
//! engine's `update` over the ports (#571). `init` and `check` find their
//! workspace and read it through the filesystem port; `lock` and `update` are in [`lock`]; `sync`, `run` and
//! `shell` are in [`env`]; `plan`, `apply` and `rollback` are in [`deploy`];
//! `gc` is in [`gc`]; `generations` and `status` are in [`state`] and
//! `doctor` in [`doctor`]. The reserved commands answer `E0701`.

mod author;
mod deploy;
mod doctor;
mod env;
mod gc;
pub(crate) mod lock;
mod self_update;
mod state;

use crate::cli::{Cli, Command};
use crate::exit::{self, Outcome};
use crate::output::Output;
use gripsack_engine::fetch::conda::helper::HelperProcess;
use gripsack_engine::lock::driver;
use gripsack_engine::port::{
    Clock, Fs, FsRead, Host, LockDirs, Locks, Name, Net, NetSettings, ObjectKind, Spawn, Spool,
};
use gripsack_engine::workspace::{self, Kind, Scope, Workspace};
use gripsack_manifest::diag::{
    BugCode, Code, CommandCode, DeclarationCode, DeployCode, Diagnostic, LockCode, Report,
    Severity, Sources, Span, WorkspaceCode,
};
use gripsack_manifest::lock::Lock;
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::EnvName;
use gripsack_manifest::resolve::{self, HostFacts};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A command whose name is taken and that this build cannot run: its name
/// and what to do meanwhile.
struct Later {
    name: &'static str,
    until: &'static str,
}

const UNRELEASED: &str =
    "a release candidate or a build from source can lack a command of its release";

/// A command of this release that this build lacks.
fn unbuilt(name: &'static str) -> Later {
    Later {
        name,
        until: UNRELEASED,
    }
}

/// `E0701` for a command this build cannot run.
fn not_here(later: &Later) -> Report {
    let message = format!("`grip {}` is not in this build", later.name);
    Report::one(
        Diagnostic::new(Code::Command(CommandCode::ReservedCommand), message).help(later.until),
    )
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
    /// The proxy and the certificates `net` uses, for `git`.
    pub network: &'a NetSettings,
    /// Temporary files for a download that is unpacked.
    pub spool: &'a P,
    /// `exec`, for `run` and `shell`.
    pub spawn: &'a S,
    /// What starts the Conda helper: only the pinned one in a release.
    pub helper: HelperProcess<'a>,
    /// None when the machine names no state directory (`state::location`).
    pub state: Option<StateLocks<'a, L>>,
    /// Monotonic time for deadlines and optional phase observations.
    pub clock: &'a dyn Clock,
}

/// The running `grip` as a thing to replace: what `self-update` needs
/// besides [`Caps`], and no other command.
pub struct Installation<'a, S, D> {
    /// The locks of the installation's own directory, where a lock file
    /// serializes two `self-update`s.
    pub locks: &'a D,
    /// The running binary, as the system names it; none when it cannot be
    /// told.
    pub exe: Option<&'a Path>,
    /// `exec` bounded for asking a binary its `--version`.
    pub probe: &'a S,
}

/// What every command is told besides its own arguments: where it was
/// started and the two options that every command takes.
struct Told {
    /// The current directory, or `-C DIR`. Absolute.
    start: PathBuf,
    /// `--home` skips the search for a project.
    scope: Scope,
    /// `--locked`: the lock must already answer the file.
    locked: bool,
}

/// Runs the command `cli` names through `caps`, writes what it says to
/// `out`, and returns the exit status of `grip`. `run` and `shell` do not
/// return when the command starts: it is then this process.
pub fn dispatch<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks, D: LockDirs>(
    cli: Cli,
    caps: &Caps<'_, F, N, P, S, L>,
    installation: &Installation<'_, S, D>,
    out: &mut Output<'_>,
) -> ExitCode {
    exit::code(status(cli, caps, installation, out))
}

/// [`dispatch`], with the exit status as a number.
#[tauten::pure]
pub fn status<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks, D: LockDirs>(
    cli: Cli,
    caps: &Caps<'_, F, N, P, S, L>,
    installation: &Installation<'_, S, D>,
    out: &mut Output<'_>,
) -> u8 {
    out.verbose = cli.verbose;
    out.live_tools = matches!(
        cli.command,
        Command::Lock { check: false, .. } | Command::Apply { .. }
    );
    let told = Told {
        // `-C DIR`: act as if started in DIR.
        start: match &cli.dir {
            Some(dir) => caps.cwd.join(dir),
            None => caps.cwd.to_path_buf(),
        },
        scope: if cli.home {
            Scope::Home
        } else if matches!(cli.command, Command::Apply { .. }) {
            if cli.yes {
                Scope::HomeOrProject
            } else {
                Scope::Home
            }
        } else {
            Scope::ProjectOrHome
        },
        locked: cli.locked,
    };
    let command = match cli.command {
        Command::SelfUpdate(args) => {
            // Its failure is one line and no diagnostic (docs/spec/cli.md).
            let status = self_update::self_update(args, caps, installation, out);
            out.finish();
            return status;
        }
        Command::Init { directory, home } => Command::Init {
            directory,
            // `grip --home init` and `grip init --home` are one request.
            home: home || cli.home,
        },
        command @ (Command::Check { .. }
        | Command::Lock { .. }
        | Command::Update { .. }
        | Command::Sync { .. }
        | Command::Run { .. }
        | Command::Shell(_)
        | Command::Plan { .. }
        | Command::Apply { .. }
        | Command::Rollback { .. }
        | Command::Generations { .. }
        | Command::Status { .. }
        | Command::Gc { .. }
        | Command::Doctor { .. }
        | Command::Add { .. }
        | Command::Remove { .. }
        | Command::Adopt { .. }
        | Command::Env { .. }
        | Command::Hook { .. }) => command,
    };
    let result = run(command, &told, caps, out);
    if let Err(report) = &result {
        out.diagnostics(report.diagnostics());
    }
    out.finish();
    exit::status(&result)
}

/// One command: every one has this shape (docs/spec/cli.md). What it has to
/// say goes to `out` as it happens; what it refuses is the `Report`.
fn run<F: Fs, N: Net, P: Spool, S: Spawn, L: Locks>(
    command: Command,
    told: &Told,
    caps: &Caps<'_, F, N, P, S, L>,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let later = match command {
        Command::Init { directory, home } => {
            let directory = match directory {
                Some(dir) => told.start.join(dir),
                None => told.start.clone(),
            };
            return init(caps.fs, caps.host, &directory, home, out);
        }
        Command::Check { json } => {
            out.set_json(json);
            return check(caps.fs, caps.host, told, out);
        }
        Command::Lock { check, json } => {
            out.set_json(json);
            return lock::lock(caps, told, &lock::Asked::Lock, check, out);
        }
        Command::Update { names, check, json } => {
            out.set_json(json);
            return lock::lock(caps, told, &lock::Asked::Update(names), check, out);
        }
        Command::Sync {
            env: selected,
            json,
        } => {
            out.set_json(json);
            let selected = selected.env.as_deref();
            return env::environment(caps, told, selected, env::Action::Sync, out);
        }
        Command::Shell(selected) => {
            let selected = selected.env.as_deref();
            return env::environment(caps, told, selected, env::Action::Shell, out);
        }
        Command::Run {
            env: selected,
            declared,
            command,
        } => {
            let selected = selected.env.as_deref();
            return env::environment(
                caps,
                told,
                selected,
                env::Action::Run {
                    words: command,
                    declared,
                },
                out,
            );
        }
        Command::Add { env, name, specs } => {
            return author::add(caps, told, env.env.as_deref(), name.as_deref(), &specs, out);
        }
        Command::Remove { names } => {
            return author::remove(caps, told, &names, out);
        }
        Command::Adopt { env, copy, path } => {
            return author::adopt_cmd(caps, told, env.env.as_deref(), copy, &path, out);
        }
        Command::Env {
            env: selected,
            shell,
            json,
        } => {
            return env::env_cmd(
                caps.fs,
                caps.host,
                told,
                selected.env.as_deref(),
                shell,
                json,
                out,
            );
        }
        Command::Hook { shell } => {
            return env::hook_cmd(caps.host, shell, out);
        }
        Command::Plan {
            env,
            check,
            json,
            rollback,
        } => {
            out.set_json(json);
            return deploy::deploy(
                caps,
                told,
                deploy::Asked::Plan {
                    env,
                    check,
                    rollback,
                },
                out,
            );
        }
        Command::Apply {
            env,
            take_over,
            json,
        } => {
            out.set_json(json);
            if caps.host.running_as_root {
                out.diagnostics(&[Diagnostic::new(
                    Code::Deploy(DeployCode::RunningAsRoot),
                    "running as root: read-only modes do not protect the store from root writes",
                )]);
            }
            return deploy::deploy(caps, told, deploy::Asked::Apply { env, take_over }, out);
        }
        Command::Rollback { generation, json } => {
            out.set_json(json);
            return deploy::deploy(caps, told, deploy::Asked::Rollback { generation }, out);
        }
        Command::Generations { json } => {
            out.set_json(json);
            let locks = caps.state.as_ref().map(|state| state.locks);
            return state::generations(caps.fs, caps.host, locks, out);
        }
        Command::Status { path, json } => {
            out.set_json(json);
            let locks = caps.state.as_ref().map(|state| state.locks);
            return state::status(caps.fs, caps.host, told, locks, path.as_deref(), out);
        }
        Command::Gc {
            dry_run,
            keep,
            json,
        } => {
            out.set_json(json);
            return gc::gc(caps, told, dry_run, keep, out);
        }
        Command::Doctor {
            store,
            repair,
            json,
        } => {
            out.set_json(json);
            return doctor::doctor(caps, store, repair, out);
        }
        // `status` runs it, with its own way of failing, and never passes
        // it here.
        Command::SelfUpdate(_) => unbuilt("self-update"),
    };
    Err(not_here(&later))
}

/// `grip init [DIR] [--home]`: says what it made.
///
/// # Errors
///
/// `E0405` when it would replace a file or a home workspace, or cannot write.
fn init<F: Fs>(
    fs: &F,
    host: &Host,
    directory: &Path,
    home: bool,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let done = workspace::init(fs, host, directory, home)?;
    let created = out.palette().good("Created");
    if done.wrote_manifest {
        out.say(&format!("{created} {}\n", done.manifest.display()));
    }
    if let Some(tree) = &done.home_tree {
        out.say(&format!("{created} {}/\n", tree.display()));
    }
    if let Some(link) = &done.link {
        let target = done.manifest.parent().unwrap_or(directory);
        out.say(&format!(
            "{created} {} -> {}\n",
            link.display(),
            target.display()
        ));
    }
    Ok(Outcome::Done)
}

/// `grip check`: validates the file and the lock, offline. Warnings alone
/// are reported and do not fail it.
///
/// # Errors
///
/// Everything it found, in order, when any of it is an error.
fn check<F: FsRead>(
    fs: &F,
    host: &Host,
    told: &Told,
    out: &mut Output<'_>,
) -> Result<Outcome, Report> {
    let found = workspace::discover(fs, host, &told.start, told.scope)?;
    let diagnostics = checked(fs, &found, &told.start, told.locked, out.sources());
    let failed = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity() == Severity::Error);
    if failed && let Some(report) = Report::in_order(diagnostics.clone()) {
        return Err(report);
    }
    out.diagnostics(&diagnostics);
    Ok(Outcome::Done)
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
    let files = workspace::read(fs, found, start, sources);
    diagnostics.extend(files.diagnostics);
    (files.manifest, files.lock)
}

/// Everything `check` finds in one workspace: what the file's reader and
/// the lock's reader refuse; under `--locked`, a lock that does not answer
/// the file (`E0220`); a command two tools of one environment expose
/// (`E0215`); a tool locked for a newer glibc than the file states for it
/// (`E0224`); in the home workspace, what the home plan of any environment
/// refuses (`E0125`, `E0126`, `E0128`, `E0129`); in a project, what is only
/// deployed from the home workspace (`W0130`).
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
        diagnostics.extend(environments(&manifest, lock));
    }
    if found.kind == Kind::Home {
        diagnostics.extend(home_plans(fs, found, &manifest, lock.as_ref()));
    }
    if found.kind == Kind::Project {
        diagnostics.extend(home_only(fs, found, &manifest));
    }
    // A reader's report is sorted; the notes follow in a fixed order.
    diagnostics
}

/// What `resolve` finds in any environment of the file that is the same on
/// every machine, each finding once: `E0215` and `E0224` (D-0066). The rest
/// is not `check`'s to report: a stale lock is `E0220` under `--locked`
/// alone, and a tool of another machine's environment need not run here.
fn environments(manifest: &Manifest, lock: &Lock) -> Vec<Diagnostic> {
    let environments = std::iter::once(None).chain(manifest.environments().keys().map(Some));
    let mut found: Vec<Diagnostic> = Vec::new();
    for environment in environments {
        let Err(report) = resolve::resolve(manifest, lock, environment, &HostFacts::default())
        else {
            continue;
        };
        for diagnostic in report.diagnostics() {
            let anywhere = matches!(
                diagnostic.code,
                Code::Lock(LockCode::CommandClash) | Code::Lock(LockCode::GlibcTooNew)
            );
            if anywhere && !found.contains(diagnostic) {
                found.push(diagnostic.clone());
            }
        }
    }
    found
}

/// What the home plan of each environment refuses that concerns the
/// workspace and not the lock, each finding once (docs/spec/machines.md,
/// `MACH-10`). It reads the workspace's tree and no state directory, so it is
/// the same on every machine. Without a usable lock, the workspace-file
/// part of the plan still checks sources; only `--locked` demands pins.
fn home_plans<F: FsRead>(
    fs: &F,
    found: &Workspace<F::Dir>,
    manifest: &Manifest,
    lock: Option<&Lock>,
) -> Vec<Diagnostic> {
    use gripsack_engine::deploy::stage;
    let Ok(listing) = stage::listing(fs, &found.path, manifest) else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    let environments = std::iter::once(None).chain(manifest.environments().keys().map(Some));
    for environment in environments {
        let Some(report) =
            gripsack_manifest::home::check_home(manifest, lock, environment, &listing)
        else {
            continue;
        };
        for diagnostic in report.diagnostics() {
            let home = matches!(
                diagnostic.code,
                Code::Declaration(DeclarationCode::HookInterpreter)
                    | Code::Declaration(DeclarationCode::FilesSource)
                    | Code::Declaration(DeclarationCode::HiddenHomeFile)
                    | Code::Declaration(DeclarationCode::DestinationClash)
                    | Code::Declaration(DeclarationCode::UnboundHookInput)
                    | Code::Declaration(DeclarationCode::HookCycle)
            );
            if home && !findings.contains(diagnostic) {
                findings.push(diagnostic.clone());
            }
        }
    }
    findings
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
                Code::Workspace(WorkspaceCode::NoSuchEnvironment),
                format!("unknown environment `{text}`: {}", invalid.0),
            )
            .help("name an environment of the file with `-e`, or `default`")
        }),
    }
}

/// What the state directory's `format` marker says, when it says this
/// grip cannot use the directory: `E0514` for damaged 1.0 state, `E0502`
/// for state another release wrote.
fn marker_report(state: &gripsack_engine::store::StoreError) -> Option<Report> {
    use gripsack_engine::store::{DAMAGED_HELP, INTERNAL_HELP, PREDATES_HELP, StoreError};
    let (code, help) = match state {
        StoreError::DamagedState => (Code::Deploy(DeployCode::DamagedState), DAMAGED_HELP),
        StoreError::Predates { .. } => (Code::Deploy(DeployCode::StatePredates), PREDATES_HELP),
        StoreError::Internal(_) => (Code::Bug(BugCode::Internal), INTERNAL_HELP),
        StoreError::DownloadDigest { .. }
        | StoreError::TreeDigest { .. }
        | StoreError::Unpack(_)
        | StoreError::Download { .. }
        | StoreError::StateWritable { .. }
        | StoreError::StateNotPrivate { .. }
        | StoreError::Io(_) => return None,
    };
    Some(Report::one(
        Diagnostic::new(code, state.to_string()).help(help),
    ))
}

/// The state directory could not be opened: `E0514` or `E0502` from its
/// marker, `E0509` otherwise.
fn opened(error: &gripsack_engine::env::EnvError) -> Report {
    use gripsack_engine::env::EnvError;
    let help = if let EnvError::State(state) = error {
        if let Some(report) = marker_report(state) {
            return report;
        }
        state_help(state)
    } else {
        STATE_HELP.to_owned()
    };
    Report::one(
        Diagnostic::new(Code::Deploy(DeployCode::StateDirectory), error.to_string()).help(help),
    )
}

/// What to do when the state directory could not be used.
const STATE_HELP: &str =
    "check the state directory's mode and the space left, and run the command again";

/// `E0509`'s help: the `chmod` to run when a directory has lost its mode,
/// else [`STATE_HELP`].
fn state_help(error: &gripsack_engine::store::StoreError) -> String {
    error.chmod().unwrap_or_else(|| STATE_HELP.to_owned())
}

/// `E0220`: under `--locked` the lock must already answer the file. The
/// plan is the kernel's, as it is for `grip lock` (docs/spec/lock.md).
fn not_settled(manifest: &Manifest, lock: &Lock) -> Option<Diagnostic> {
    let plan = driver::planned(manifest, lock, &driver::Request::Complete).ok()?;
    driver::not_settled(manifest, lock, &plan)
}

/// `W0130`: what a project's file says for a home, which is deployed only
/// from the home workspace.
fn home_only<F: FsRead>(fs: &F, found: &Workspace<F::Dir>, manifest: &Manifest) -> Vec<Diagnostic> {
    const HELP: &str = "it takes effect in the home workspace; `grip init --home` makes this directory the home workspace";
    let note = |what: String, span: Option<Span>| {
        let diagnostic = Diagnostic::new(
            Code::Declaration(DeclarationCode::HomeOnlyTable),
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
        first(
            &mut manifest
                .files()
                .values()
                .map(|rule| rule.span)
                .chain(manifest.files_exclude().first().map(|glob| glob.span)),
        ),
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
        first(
            &mut home
                .keep_generations
                .as_ref()
                .map(|keep| keep.span)
                .into_iter()
                .chain(home.exclude.first().map(|glob| glob.span))
                .chain(home.bin.as_ref().map(|bin| bin.span)),
        ),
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
    // An environment's tools are a project's too; its command directory and
    // `activate_in` are home-only (#610, #326).
    for (name, environment) in manifest.environments().iter() {
        if let Some(bin) = &environment.bin {
            notes.push(note(
                format!("`bin` of `[environments.{name}]`"),
                Some(bin.span),
            ));
        }
        if let Some(first_dir) = environment.activate_in.first() {
            notes.push(note(
                format!("`activate_in` of `[environments.{name}]`"),
                Some(first_dir.span),
            ));
        }
    }
    notes.sort_by_key(|diagnostic| diagnostic.primary);
    let tree = Name::new(workspace::HOME_TREE)
        .ok()
        .and_then(|name| fs.metadata(&found.dir, &name).ok())
        .is_some_and(|metadata| metadata.kind == ObjectKind::Dir);
    if tree {
        notes.push(note(format!("`{}/`", workspace::HOME_TREE), None));
    }
    if let Ok(entries) = fs.read_dir(&found.dir) {
        let mut layer_dirs: Vec<String> = entries
            .into_iter()
            .filter_map(|entry| {
                let text = entry.as_os_str().to_str()?;
                let suffix = text.strip_prefix("home.")?;
                if suffix.is_empty() {
                    return None;
                }
                let is_dir = fs
                    .metadata(&found.dir, &entry)
                    .is_ok_and(|meta| meta.kind == ObjectKind::Dir);
                is_dir.then(|| text.to_owned())
            })
            .collect();
        layer_dirs.sort();
        for dir in layer_dirs {
            notes.push(note(format!("`{dir}/`"), None));
        }
    }
    notes
}
