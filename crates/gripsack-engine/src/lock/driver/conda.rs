//! Spec: docs/spec/lock.md
//!
//! A `conda:` tool: the solve, the prefix, and the commands found in it.

use super::block::{listed, manifest_digest};
use super::job::Job;
use super::report::Line;
use crate::fetch::conda::channels::channel_urls;
use crate::fetch::conda::records::LockedPackage;
use crate::fetch::conda::tool::{self as conda, CondaCaps, CondaError};
use crate::lock::infer::Commands;
use crate::port::{Fs, Locks, Net, Spawn, Spool};
use crate::store::{self, StoreError};
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, FetchCode, LockCode};
use gripsack_manifest::lock::{self as lockfile, Fact, LockedTool, Platform, Trust};
use gripsack_manifest::model;
use gripsack_manifest::names::{self, CommandName, HttpsUrl, RelPath, Version};
use std::io;

/// One solve by the helper, its packages brought into the store and
/// its prefix built: the commands are found in the prefix, and the
/// packages with a script that is not run are named (`W0308`).
pub(super) fn pin<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    package: &str,
) -> Result<(LockedTool, Line), Diagnostic> {
    let caps = job.caps;
    let tool = &job.declared.tool.value;
    let glibc = lockfile::stated_glibc(job.declared.manifest, job.declared.name, job.declared.spec)
        .map(|stated| (stated.version.major(), stated.version.minor()))
        .or_else(|| caps.host.glibc())
        .ok_or_else(|| {
            job.refuse(
                Code::Lock(LockCode::AssetCannotRun),
                "a Conda tool is solved for a glibc, and this host has none",
            )
            .help(
                "state the glibc of the machines that run it, as in `[defaults] glibc = \"2.28\"`",
            )
        })?;
    let declared: Vec<&str> = tool
        .channels
        .iter()
        .map(|channel| channel.as_str())
        .collect();
    let wanted = conda::Wanted {
        package,
        version: tool.version.as_ref().map(names::VersionReq::as_str),
        with: tool.with.iter().map(|spec| spec.as_str()).collect(),
        channels: channel_urls(declared.iter().copied()),
        glibc,
    };
    let home = caps.state.home();
    let conda_caps = CondaCaps {
        task: job.task(),
        fetch: job.fetch_caps(),
        helper: caps.helper,
        host: caps.host,
        network: caps.network,
        state: caps.state.path(),
    };
    let solved = conda::solve(&wanted, &conda_caps).map_err(|error| conda_refusal(job, &error))?;
    let prefix = conda::ensure_prefix(&solved.packages, Some(&solved.helper), &conda_caps)
        .map_err(|error| conda_refusal(job, &error))?;
    let own = solved
        .packages
        .iter()
        .find(|locked| locked.name == package)
        .ok_or_else(|| {
            job.refuse(
                Code::Fetch(FetchCode::CondaHelper),
                format!("the solve has no `{package}`"),
            )
        })?;
    let state = |error: io::Error| job.state_refusal(&StoreError::Io(error));
    let bin = conda_commands(job, own, &prefix).map_err(|error| match error {
        Ok(diagnostic) => diagnostic,
        Err(error) => state(error),
    })?;
    let scripts = conda::scripts(
        &solved.packages,
        job.previous_packages,
        package,
        &tool.with,
        caps.fs,
        home.store(),
    )
    .map_err(state)?;
    let mut platform = Platform {
        bin: bin.clone(),
        launch: job.declared.launchers(),
        glibc: Version::new(&format!("{}.{}", glibc.0, glibc.1)).ok(),
        ..Platform::default()
    };
    for locked in &solved.packages {
        platform.packages.push(lockfile::Package {
            name: locked.name.clone(),
            version: locked.version.clone(),
            build: locked.build.clone(),
            url: HttpsUrl::new(&locked.url).map_err(|_| {
                job.refuse(
                    Code::Fetch(FetchCode::CondaHelper),
                    format!("the URL `{}` of `{}` is not one", locked.url, locked.name),
                )
                .help("name the channel with an `https://` URL")
            })?,
            sha256: manifest_digest(locked.sha256),
        });
    }
    let channels = if declared.is_empty() {
        String::from(crate::fetch::conda::channels::DEFAULT_CHANNEL)
    } else {
        declared.join(", ")
    };
    let count = solved.packages.len();
    let mut line = job.declared.line(
        &own.version,
        format!(
            "{channels}, {count} package{}",
            if count == 1 { "" } else { "s" }
        ),
        &bin,
    );
    if !scripts.is_empty() {
        line.warnings.push(scripts_warning(job, &scripts));
    }
    let inferred = if tool.bin.is_none() {
        vec![Fact::Bin]
    } else {
        Vec::new()
    };
    // The channel's index gives the digest of every package.
    line.trust = Some(Trust::UpstreamDigest);
    let mut locked = job
        .declared
        .locked(own.version.clone(), inferred, line.trust, platform);
    locked.channels = tool.channels.clone();
    Ok((locked, line))
}

/// The commands of a Conda tool: those `bin` names, found in the
/// prefix, else the programs its own package installs in `bin/`.
fn conda_commands<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    own: &LockedPackage,
    prefix: &store::Sha256,
) -> Result<Commands, Result<Diagnostic, io::Error>> {
    let fs = job.caps.fs;
    let store = job.caps.state.home().store();
    let Some(bin) = &job.declared.tool.value.bin else {
        let package = fs
            .open_dir(store, &own.sha256.name().map_err(Err)?)
            .map_err(Err)?;
        let mut commands = Commands::new();
        for name in conda::commands(fs, &package).map_err(Err)? {
            if let (Ok(command), Ok(path)) = (
                CommandName::new(&name),
                RelPath::new(&format!("bin/{name}")),
            ) {
                commands.insert(command, path);
            }
        }
        return Ok(commands);
    };
    let root = fs
        .open_dir(store, &prefix.name().map_err(Err)?)
        .map_err(Err)?;
    let mut commands = Commands::new();
    for entry in bin {
        let (command, looked) = match entry {
            model::Bin::Name(name) => (
                name,
                vec![
                    format!("bin/{name}"),
                    name.to_string(),
                    format!("usr/bin/{name}"),
                ],
            ),
            model::Bin::Alias { name, path } => (name, vec![path.to_string()]),
            model::Bin::Launcher { .. } => continue,
        };
        let mut found = None;
        for path in &looked {
            if conda::has(fs, &root, path).map_err(Err)? {
                found = RelPath::new(path).ok();
                break;
            }
        }
        let Some(path) = found else {
            return Err(Ok(job
                .refuse(
                    Code::Lock(LockCode::BinNotInTree),
                    format!(
                        "`bin` names `{command}`, and the prefix has no file {}",
                        listed(&looked)
                    ),
                )
                .help("name a program of the tool's packages, or give its path in the prefix, as in `bin = [{ name = \"path/in/prefix\" }]`")));
        };
        commands.insert(command.clone(), path);
    }
    Ok(commands)
}

/// `W0308`: the packages of the solve whose scripts are not run.
fn scripts_warning<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    scripts: &[(String, Vec<String>)],
) -> Diagnostic {
    let names: Vec<String> = scripts
        .iter()
        .map(|(name, _)| format!("`{name}`"))
        .collect();
    let mut diagnostic = job.refuse(
        Code::Fetch(FetchCode::CondaScripts),
        match scripts.len() {
            1 => format!(
                "the solve has a package with scripts that are not run: {}",
                names.join(", ")
            ),
            count => format!(
                "the solve has {count} packages with scripts that are not run: {}",
                names.join(", ")
            ),
        },
    );
    for (name, paths) in scripts {
        let paths: Vec<String> = paths.iter().map(|path| format!("`{path}`")).collect();
        diagnostic = diagnostic.note(format!("`{name}`: {}", paths.join(", ")));
    }
    diagnostic.help(
        "a command is started without activation: give a variable it needs in `[env]`, and the prefix to a script through a `[files]` entry `{ tool = \"NAME\" }`",
    )
}

/// A Conda tool that was not locked, under the code of its cause.
fn conda_refusal<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    error: &CondaError,
) -> Diagnostic {
    let code = match error.code() {
        Some("E0301") => Code::Fetch(FetchCode::DownloadDigest),
        Some("E0302") => Code::Fetch(FetchCode::TreeDigest),
        Some("E0303") => Code::Fetch(FetchCode::UnsafeArchive),
        Some("E0304") => Code::Fetch(FetchCode::ArchiveLimit),
        Some("E0305") => Code::Fetch(FetchCode::DownloadFailed),
        Some("E0306") => Code::Fetch(FetchCode::UnsupportedArchive),
        Some("E0307") => Code::Fetch(FetchCode::CondaHelper),
        Some(_) | None => {
            return job
                .refuse(
                    Code::Deploy(DeployCode::StateDirectory),
                    format!(
                        "the state directory `{}` cannot be used: {error}",
                        job.caps.state.path().display()
                    ),
                )
                .help("check its mode and the space left, and run the command again");
        }
    };
    let help = match error {
        CondaError::Locate(_) => format!(
            "check the network, or set `{}` to the absolute path of the `gripsack-conda` of this release",
            crate::fetch::conda::locate::VARIABLE
        ),
        CondaError::Helper(_) | CondaError::Records(_) => String::from(
            "check the tool's package, `version`, `with` and `channels`, and the network",
        ),
        CondaError::Package(_) | CondaError::Prefix(_)
            if code == Code::Fetch(FetchCode::UnsafeArchive) =>
        {
            String::from(crate::fetch::conda::tool::UNSAFE_PACKAGE_HELP)
        }
        CondaError::Package(_) | CondaError::Prefix(_) => {
            String::from("run the command again; if it fails again, report it")
        }
    };
    job.refuse(code, error).help(help)
}
