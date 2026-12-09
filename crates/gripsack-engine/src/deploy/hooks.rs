//! Spec: docs/spec/deploy.md
//!
//! The hooks of the current generation. A hook is due when `hooks/NAME` is
//! absent or is not its digest. Every `apply`, `rollback` and recovery ends
//! with the hooks that are due, in name order, after `pending` is removed:
//! the record is removed, and the removal synced, before the hook starts,
//! and it is written when the hook exits 0, so a hook that failed or was cut
//! short runs again (D-0038). A hook that cannot start has failed like any
//! other (`E0505`); the generation stands.
use super::generation::{Generation, Hook};
use super::{DeployCaps, DeployError, Settled, commit, layout, read_generation};
use crate::port::{Fs, FsRead, Launch, Name, Spawn};
use crate::progress::Progress;
use std::ffi::OsString;
use std::io;

/// A hook that did not exit 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub name: String,
    /// How it ended, and the end of what it wrote to standard error.
    pub why: String,
}

/// What running the due hooks did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    pub succeeded: Vec<String>,
    pub failed: Vec<Failed>,
}

fn recorded<F: FsRead>(fs: &F, dir: &F::Dir, hook: &Hook) -> io::Result<bool> {
    match fs.read(dir, &Name::new(hook.name.as_str())?) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).trim() == hook.digest.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The hooks of `generation` that are due, in name order.
///
/// # Errors
///
/// What the port refuses.
pub fn due<F: FsRead>(fs: &F, dir: &F::Dir, generation: &Generation) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    for hook in &generation.hooks {
        if !recorded(fs, dir, hook)? {
            out.push(hook.name.clone());
        }
    }
    Ok(out)
}

/// What a hook is started with: its program, the argument of its first
/// line, its script; `$HOME`, a `PATH` that has the linked commands (the
/// generation's own `commands/` when it has a command directory, #610), the
/// caller's hook variables, then the session's variables and its own.
fn launch<F: Fs, S>(
    caps: &DeployCaps<'_, F, S>,
    number: u64,
    generation: &Generation,
    hook: &Hook,
) -> Launch {
    let home = caps.home.as_os_str().to_owned();
    let mut path = match generation.bin {
        None => caps.home.join(".local/bin").into_os_string(),
        Some(_) => caps
            .state
            .path()
            .join("generations")
            .join(number.to_string())
            .join("commands")
            .into_os_string(),
    };
    path.push(":/usr/local/bin:/usr/bin:/bin");
    if let Some(caller) = caps.host.var("PATH").filter(|value| !value.is_empty()) {
        path.push(":");
        path.push(caller);
    }
    let mut env: Vec<(OsString, OsString)> = vec![
        ("HOME".into(), home),
        ("PATH".into(), path),
        (
            "GRIP_ENV".into(),
            generation.env.as_deref().unwrap_or("default").into(),
        ),
    ];
    env.extend(
        caps.host
            .hook_variables()
            .map(|(name, value)| (name.into(), value.to_owned())),
    );
    for (name, value, under) in &generation.vars {
        let value: OsString = if *under {
            caps.home.join(value).into_os_string()
        } else {
            value.into()
        };
        env.push((name.into(), value));
    }
    for (name, value) in &hook.env {
        env.push((name.into(), value.into()));
    }
    let mut args: Vec<OsString> = hook.argument.iter().map(OsString::from).collect();
    args.push(caps.state.path().join(&hook.script).into_os_string());
    Launch {
        program: hook.program.clone().into(),
        args,
        env,
        dir: caps.home.to_path_buf(),
        input: Vec::new(),
    }
}

/// Run every hook of the current generation that is due, in name order.
///
/// # Errors
///
/// `E0509` when a record cannot be removed or written. A hook that fails is
/// in [`Ran::failed`].
pub fn run_due<F: Fs, S: Spawn>(
    settled: &Settled,
    caps: &DeployCaps<'_, F, S>,
) -> Result<Ran, DeployError> {
    run_due_observed(settled, caps, Progress::default())
}

/// [`run_due`], reporting the wall time of each hook that runs as its
/// `hook` phase. The observation never changes what runs or what is recorded.
///
/// # Errors
///
/// As [`run_due`].
pub fn run_due_observed<F: Fs, S: Spawn>(
    settled: &Settled,
    caps: &DeployCaps<'_, F, S>,
    progress: Progress<'_>,
) -> Result<Ran, DeployError> {
    let mut ran = Ran::default();
    let Some(number) = settled.current() else {
        return Ok(ran);
    };
    let layout = layout(caps.fs, caps.state)?;
    let generation = read_generation(caps.fs, &layout.generations, number)?;
    let fs = caps.fs;
    for hook in &generation.hooks {
        if recorded(fs, &layout.hooks, hook)? {
            continue;
        }
        let name = Name::new(hook.name.as_str()).map_err(io::Error::from)?;
        match fs.unlink(&layout.hooks, &name) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        fs.sync_dir(&layout.hooks)?;
        let outcome = progress.task(hook.name.as_str()).during("hook", || {
            caps.spawn.run(&launch(caps, number, &generation, hook))
        });
        match outcome {
            Ok(status) if status.success() => {
                commit::replace(
                    fs,
                    &layout.hooks,
                    &hook.name,
                    format!("{}\n", hook.digest).as_bytes(),
                )?;
                ran.succeeded.push(hook.name.clone());
            }
            Ok(status) => {
                let how = match status.code {
                    Some(code) => format!("it exited with {code}"),
                    None => "a signal ended it".to_owned(),
                };
                let tail = String::from_utf8_lossy(&status.stderr).trim().to_owned();
                ran.failed.push(Failed {
                    name: hook.name.clone(),
                    why: if tail.is_empty() {
                        how
                    } else {
                        format!("{how}: {tail}")
                    },
                });
            }
            Err(error) => ran.failed.push(Failed {
                name: hook.name.clone(),
                why: format!("`{}` could not be started: {error}", hook.program),
            }),
        }
    }
    Ok(ran)
}
