//! `grip run` / `grip shell` / `grip task` — native project consumers over a
//! current workspace catalog. One shared path: evaluate, realize the selected closure
//! through native package acquisition, then launch through the common
//! consumer service. No personal generation is created. `run`/`shell` start
//! in the caller's directory (or `--cwd`); `task` runs in the checkout.
use super::{eval_repo, validated_ir};
use crate::live::LiveRenderer;
use crate::render::{DiagnosticSink, Palette};
use gripsack_exec::{BuildOptions, ConsumerRequest, Ctx, ExecError, Repository, consume};
use gripsack_host::process::{OperatorEnvironment, Sha256Digest, terminal::tame};
use gripsack_ir::workspace_model::identity::PackageDigest;
use std::{
    ffi::OsString,
    num::NonZeroU64,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::{Duration, Instant},
};
mod task_cli;
pub use task_cli::{TaskArgs, task};

enum NativeRequest<'a> {
    Consumer(ConsumerRequest<'a>),
    Task {
        name: &'a str,
        policy: gripsack_exec::TaskRunPolicy,
        json: bool,
    },
}

#[derive(Debug, clap::Args)]
pub struct RunArgs {
    /// Environment output providing the commands and variables.
    #[arg(long)]
    pub env: String,
    #[arg(long)]
    pub repo: Option<String>,
    /// Working directory for the command (default: the current directory).
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    /// Deadline for realization and launch admission; an interactive session
    /// itself is unbounded.
    #[arg(long, default_value = "1800")]
    pub timeout_seconds: NonZeroU64,
    /// The command and its exact arguments (preserve empty/spaced values).
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    pub argv: Vec<OsString>,
}

#[derive(Debug, clap::Args)]
pub struct ShellArgs {
    /// Environment output for the interactive shell.
    pub env: String,
    #[arg(long)]
    pub repo: Option<String>,
    /// Working directory for the shell (default: the current directory).
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    #[arg(long, default_value = "1800")]
    pub timeout_seconds: NonZeroU64,
}

/// Internal retained-wrapper protocol; never evaluates a repository.
#[derive(Debug, clap::Args)]
pub struct PackageCommandArgs {
    #[arg(long)]
    pub home: PathBuf,
    #[arg(long, value_parser = PackageDigest::parse)]
    pub package: PackageDigest,
    #[arg(long, value_parser = Sha256Digest::parse)]
    pub receipt: Sha256Digest,
    #[arg(long, allow_hyphen_values = true)]
    pub command: String,
    #[arg(long, value_parser = Sha256Digest::parse)]
    pub environment_sha256: Option<Sha256Digest>,
    #[arg(last = true, allow_hyphen_values = true)]
    pub arguments: Vec<OsString>,
}

pub fn package_command(args: PackageCommandArgs, palette: Palette) -> ExitCode {
    let sink = DiagnosticSink::terminal(palette, &args.home);
    let environment = match OperatorEnvironment::capture() {
        Ok(environment) => environment,
        Err(error) => {
            eprintln!("grip: {}", tame(error.to_string()));
            return ExitCode::FAILURE;
        }
    };
    let arguments: Vec<_> = args.arguments.iter().map(OsString::as_os_str).collect();
    match gripsack_exec::run_package_command(
        &args.home,
        args.package,
        args.receipt,
        &args.command,
        &arguments,
        args.environment_sha256,
        &environment,
    ) {
        Ok(outcome) => propagate(&outcome.receipt, outcome.root_retained),
        Err(error) => report_execution_error(error, sink),
    }
}

/// The launch directory, admitted before evaluation or realization: the
/// explicit `--cwd` (relative to the caller) or the caller's directory.
fn launch_directory(explicit: Option<&Path>) -> Result<PathBuf, ExitCode> {
    let here = std::env::current_dir().map_err(|error| {
        eprintln!(
            "grip: cannot read the current directory: {}",
            tame(error.to_string())
        );
        ExitCode::from(2)
    })?;
    let Some(explicit) = explicit else {
        return Ok(here);
    };
    let path = here.join(explicit);
    match std::fs::canonicalize(&path) {
        Ok(path) if path.is_dir() => Ok(path),
        _ => {
            eprintln!(
                "grip: --cwd {} is not a directory",
                tame(explicit.display().to_string())
            );
            Err(ExitCode::from(2))
        }
    }
}

pub fn run(repo: &Path, args: RunArgs, palette: Palette) -> ExitCode {
    let cwd = match launch_directory(args.cwd.as_deref()) {
        Ok(cwd) => cwd,
        Err(code) => return code,
    };
    let request = ConsumerRequest::Run {
        environment: &args.env,
        argv: args.argv,
        cwd,
    };
    inner(
        repo,
        palette,
        NativeRequest::Consumer(request),
        args.timeout_seconds,
    )
}

pub fn shell(repo: &Path, args: ShellArgs, palette: Palette) -> ExitCode {
    // Shell startup policy: the operator's SHELL when set, else `sh` from
    // the operator PATH. The shell's own startup files run — host access is
    // not hermetic.
    let shell = std::env::var_os("SHELL")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from("sh"));
    let cwd = match launch_directory(args.cwd.as_deref()) {
        Ok(cwd) => cwd,
        Err(code) => return code,
    };
    let request = ConsumerRequest::Shell {
        environment: &args.env,
        shell,
        cwd,
    };
    inner(
        repo,
        palette,
        NativeRequest::Consumer(request),
        args.timeout_seconds,
    )
}

fn inner(
    repo: &Path,
    palette: Palette,
    request: NativeRequest<'_>,
    timeout_seconds: NonZeroU64,
) -> ExitCode {
    let mut sink = DiagnosticSink::terminal(palette, repo);
    let deadline = match Instant::now().checked_add(Duration::from_secs(timeout_seconds.get())) {
        Some(deadline) => deadline,
        None => {
            eprintln!("grip: operation deadline is out of range");
            return ExitCode::from(2);
        }
    };
    let environment = match OperatorEnvironment::capture() {
        Ok(environment) => environment,
        Err(error) => {
            eprintln!("grip: {}", tame(error.to_string()));
            return ExitCode::FAILURE;
        }
    };
    let live_task = matches!(&request, NativeRequest::Task { json: false, .. });
    if live_task {
        LiveRenderer::announce_evaluation();
    }
    let outcome = match eval_repo(repo, None, &mut sink) {
        Ok(outcome) => outcome,
        Err(code) => return code,
    };
    let ir = match validated_ir(&outcome, &mut sink) {
        Ok(ir) => ir,
        Err(code) => return code,
    };
    let live = live_task.then(|| LiveRenderer::for_task(palette, &ir));
    let only = vec![match &request {
        NativeRequest::Consumer(
            ConsumerRequest::Run { environment, .. } | ConsumerRequest::Shell { environment, .. },
        ) => (*environment).to_owned(),
        NativeRequest::Task { name, .. } => (*name).to_owned(),
    }];
    let ctx = Ctx {
        home: gripsack_host::store::gripsack_home(),
        home_dir: Default::default(),
        repository: Repository::evaluated(Arc::clone(&outcome.sources), outcome.receipt),
        only,
        host: outcome.host,
        take_over: false,
        take_over_entries: None,
        fetch: outcome.fetch,
        on_progress: live.map(|live| -> gripsack_exec::ProgressCallback {
            Box::new(move |event| live.render(event))
        }),
    };
    if let NativeRequest::Consumer(
        ConsumerRequest::Run { environment, .. } | ConsumerRequest::Shell { environment, .. },
    ) = &request
    {
        let warnings =
            gripsack_exec::conda_toolchain_warnings(&ir, &ctx.repository, Some(environment));
        if !warnings.is_empty() {
            sink.report(&warnings);
        }
    }
    let options = BuildOptions {
        environment: &environment,
        deadline,
    };
    match request {
        NativeRequest::Consumer(request) => match consume(&ir, &ctx, &options, &request) {
            Ok(outcome) => propagate(&outcome.receipt, outcome.root_retained),
            Err(error) => report_execution_error(error, sink),
        },
        NativeRequest::Task { name, policy, json } => {
            match gripsack_exec::run_task(&ir, &ctx, &options, name, policy) {
                Ok(report) => task_cli::finish(report, json),
                Err(error) => report_execution_error(error, sink),
            }
        }
    }
}

fn report_execution_error(error: ExecError, mut sink: DiagnosticSink) -> ExitCode {
    match error {
        ExecError::Gate(diagnostic) => sink.report(&[diagnostic]),
        ExecError::Fetch(gripsack_fetch::FetchError::Diagnostics(diagnostics)) => {
            sink.report(&diagnostics)
        }
        other => sink.report(&[gripsack_ir::Diagnostic::error(
            gripsack_ir::codes::EXEC_STEP,
            other.to_string(),
        )]),
    }
    sink.finish_failure(ExitCode::FAILURE)
}

/// Exit with the child's exact status: its exit code, or the same signal
/// re-raised so a waiting shell observes a signal death, not a number.
fn propagate(receipt: &gripsack_host::process::ProcessReceipt, root_retained: bool) -> ExitCode {
    if root_retained {
        eprintln!("grip: process cleanup was unconfirmed; the process root stays registered");
    }
    if let Some(code) = receipt.exit_code {
        return ExitCode::from(code as u8);
    }
    if let Some(signal) = receipt.signal {
        // SAFETY: restores the default disposition before re-raising, so the
        // process dies of the same signal as its child.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        return ExitCode::from(128 + signal as u8);
    }
    if receipt.disposition == gripsack_host::process::ProcessDisposition::SpawnFailure {
        eprintln!(
            "grip: command failed to launch{}",
            receipt
                .error
                .as_ref()
                .map(|error| format!(": {error:?}"))
                .unwrap_or_default()
        );
    } else {
        eprintln!(
            "grip: command did not exit cleanly ({:?})",
            receipt.disposition
        );
    }
    ExitCode::FAILURE
}
