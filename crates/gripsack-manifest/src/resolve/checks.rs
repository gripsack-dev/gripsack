//! Spec: docs/spec/env.md
//!
//! What refuses one tool: a stale lock block, the host and a stated glibc;
//! and an environment the file does not have.

use super::{DEFAULT, HostFacts};
use crate::diag::{Code, Diagnostic, LockCode, Spanned, WorkspaceCode};
use crate::layers::{self, Bound};
use crate::lock::{Lock, LockedTool};
use crate::model::{Declaration, Manifest, Tool};
use crate::names::{EnvName, ToolName, Version};
use crate::spec;
use gripsack_kernel::env_admit::{self, HostCaps, HostNeeds, Missing};
use gripsack_kernel::version;

/// Intern a sorted slice of library names into stable `u32` IDs for `env_admit`.
fn glibc_parts(version: Version) -> Vec<u64> {
    vec![u64::from(version.major()), u64::from(version.minor())]
}

/// `E0402`, with the names the file has.
pub(super) fn no_such_environment(m: &Manifest, name: &EnvName) -> Diagnostic {
    let names: Vec<String> = m
        .environments()
        .keys()
        .map(|name| format!("`{name}`"))
        .collect();
    let suggestion = crate::diag::did_you_mean(
        name.as_str(),
        std::iter::once(DEFAULT).chain(m.environments().keys().map(EnvName::as_str)),
    );
    let help = match (suggestion, names.is_empty()) {
        (Some(hint), true) => format!(
            "did you mean `{hint}`?; the file has no `[environments.{name}]`; leave out `-e` for the default"
        ),
        (Some(hint), false) => format!(
            "did you mean `{hint}`?; the file has `default`, {}",
            names.join(", ")
        ),
        (None, true) => {
            format!("the file has no `[environments.{name}]`; leave out `-e` for the default")
        }
        (None, false) => format!("the file has `default`, {}", names.join(", ")),
    };
    Diagnostic::new(
        Code::Workspace(WorkspaceCode::NoSuchEnvironment),
        format!("unknown environment `{name}`"),
    )
    .help(help)
}

/// The block of the lock that answers for `tool` as it is declared now, or
/// `E0220`: nothing is taken from a block locked for another declaration.
#[tauten::pure]
pub(crate) fn answer<'l>(
    m: &Manifest,
    lock: &'l Lock,
    declaration: &Declaration<'_>,
) -> Result<&'l LockedTool, Diagnostic> {
    let (name, tool) = (declaration.name, declaration.tool);
    let stale = |what: &str| {
        Diagnostic::new(
            Code::Lock(LockCode::LockNotSettled),
            format!("the lock does not answer for `{name}`: it is {what}"),
        )
        .at(tool.span)
        .help("run `grip lock` and commit `gripsack.lock`")
    };
    lock.pin(name, spec::digest(m, declaration)).ok_or_else(|| {
        stale(if lock.tools.iter().any(|tool| tool.name == *name) {
            "changed since it was locked"
        } else {
            "not in the lock"
        })
    })
}

/// `E0401` when the host cannot run what was locked for `name`, decided by
/// `gripsack_kernel::env_admit::admits` (`#511`).
#[tauten::pure]
pub(super) fn host_check(
    name: &ToolName,
    tool: &Spanned<Tool>,
    locked: &LockedTool,
    host: &HostFacts,
) -> Option<Diagnostic> {
    let mut table: Vec<&str> = locked
        .platform
        .host_libraries
        .iter()
        .map(String::as_str)
        .collect();
    let req_ids: Vec<u32> = (0..table.len())
        .filter_map(|index| u32::try_from(index).ok())
        .collect();
    let host_ids: Vec<u32> = table
        .iter()
        .enumerate()
        .filter(|(_, lib)| host.libraries.contains(**lib))
        .filter_map(|(index, _)| u32::try_from(index).ok())
        .collect();
    let needs = HostNeeds {
        glibc: locked.platform.glibc.map(glibc_parts),
        libraries: req_ids,
    };
    let caps = HostCaps {
        glibc: host
            .glibc
            .map(|(major, minor)| vec![u64::from(major), u64::from(minor)]),
        libraries: host_ids,
    };
    let refuse = |why: String| {
        Diagnostic::new(
            Code::Workspace(WorkspaceCode::HostCannotRun),
            format!("this machine cannot run `{name}`: {why}"),
        )
        .at(tool.span)
    };
    match env_admit::admits(&needs, &caps) {
        Ok(()) => None,
        Err(Missing::GlibcTooOld) => {
            let needs_v = locked.platform.glibc?;
            let (major, minor) = host.glibc?;
            Some(
                refuse(format!(
                    "it needs glibc {needs_v}, and this machine has {major}.{minor}"
                ))
                .help(format!(
                    "lock for this machine: `glibc = \"{major}.{minor}\"` under `[defaults]`, then `grip update {name}`"
                )),
            )
        }
        Err(Missing::GlibcUnknown) => {
            let needs_v = locked.platform.glibc?;
            Some(
                refuse(format!(
                    "it needs glibc {needs_v}, and this machine's glibc version could not be determined"
                ))
                .help("restore the system's `getconf` or `ldd` in /usr/bin or /bin; on a machine without glibc, `libc = \"musl\"` under `[defaults]` prefers a static build"),
            )
        }
        Err(Missing::Libraries(missing_ids)) => {
            let missing: Vec<&str> = missing_ids
                .into_iter()
                .filter_map(|id| {
                    usize::try_from(id)
                        .ok()
                        .and_then(|idx| table.get(idx))
                        .copied()
                })
                .collect();
            table.clear();
            Some(
                refuse(format!("this machine does not have {}", missing.join(", ")))
                    .help("install the libraries with the system's package manager"),
            )
        }
    }
}

/// `E0224` when the lock records for `name` a glibc greater than the one
/// the file states for it: its own `glibc`, else the least of the
/// environments that contain it (`layers::stated_glibc`; docs/spec/lock.md,
/// "A stated glibc is checked again by `resolve`").
/// The same on every machine, and offline: no glibc of the host enters it.
pub(super) fn stated_glibc(
    m: &Manifest,
    declaration: &Declaration<'_>,
    locked: &LockedTool,
) -> Option<Diagnostic> {
    let (name, tool) = (declaration.name, declaration.tool);
    let needs = locked.platform.glibc?;
    let held = layers::stated_glibc(m, declaration)?;
    let stated = held.version;
    let parts = |version: Version| [u64::from(version.major()), u64::from(version.minor())];
    if version::admits(&parts(stated), &parts(needs)) {
        return None;
    }
    let diagnostic = Diagnostic::new(
        Code::Lock(LockCode::GlibcTooNew),
        format!("`{name}` is locked for glibc {needs}, and the file states glibc {stated} for it"),
    )
    .at(tool.span);
    let raise = match &held.bound {
        Bound::Environment(env, _) => format!("raise `glibc` in `[environments.{env}]`"),
        Bound::Tool | Bound::Defaults(_) => "raise the stated `glibc`".to_owned(),
    };
    let diagnostic = diagnostic.help(format!(
        "`grip update {name}` locks a build for glibc {stated} or older; or {raise}"
    ));
    Some(match held.bound {
        Bound::Tool => diagnostic,
        Bound::Defaults(span) => diagnostic.label(span, "the glibc stated for every tool"),
        Bound::Environment(env, span) => diagnostic.label(
            span,
            format!("the glibc of `{env}`, which contains `{name}`"),
        ),
    })
}
