//! Spec: docs/spec/lock.md
//!
//! The trees that are not downloads: a `git:` checkout, and a directory of
//! the workspace, taken as it is (`path:`) or live (`editable:`).

use super::block::{listed, needed_glibc, tree_facts};
use super::download::{Staged, behind};
use super::job::Job;
use super::publish::foreign_program;
use super::report::Line;
use crate::fetch::checkout as git;
use crate::fetch::mirrors::{self, Through};
use crate::fetch::unpack::Payload;
use crate::lock::infer::{self, Commands};
use crate::port::{Fs, Locks, Net, Spawn, Spool};
use crate::store::directory::{self, Directory, Refused};
use crate::store::{StoreError, object};
use gripsack_manifest::diag::{Code, Diagnostic, FetchCode, LockCode, WorkspaceCode};
use gripsack_manifest::lock::{LockedTool, Platform, Trust};
use gripsack_manifest::names::RelPath;
use gripsack_manifest::snapshot;
use std::io;

pub(super) fn git<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    url: &str,
) -> Result<(LockedTool, Line), Diagnostic> {
    let caps = job.caps;
    let home = &caps.state.home();
    let runner = git::Git::new(caps.spawn, caps.host, caps.network, job.task());
    let routed = mirrors::routed(caps.downloads.mirrors, url);
    let via = mirrors::via(caps.downloads.mirrors, url);
    let failed = |error: &dyn std::fmt::Display| {
        let refused = job.refuse(
            Code::Fetch(FetchCode::DownloadFailed),
            format!(
                "`{url}` cannot be fetched{}: {error}",
                Through(via.as_ref())
            ),
        );
        match via {
            Some(_) => behind(refused),
            None => refused.help("check the URL and the revision, and that `git` is installed"),
        }
    };
    let rev = match &job.declared.tool.value.version {
        Some(rev) => rev.as_str().to_owned(),
        None => job
            .task()
            .during("lookup", || runner.head(&routed, caps.state.path()))
            .map_err(|error| failed(&error))?,
    };
    let (staged, commit) = runner
        .tree(caps.fs, caps.state.home(), caps.state.path(), &routed, &rev)
        .map_err(|error| match error {
            git::TreeError::Git(error) => failed(&error),
            git::TreeError::Io(error) => job.state_refusal(&StoreError::Io(error)),
        })?;
    let entries = match infer::entries(caps.fs, staged.root()) {
        Ok(entries) => entries,
        Err(error) => {
            object::abandon(staged, home, caps.fs);
            return Err(job.state_refusal(&StoreError::Io(error)));
        }
    };
    let done = job.publish(Staged {
        staged,
        entries,
        strip: 0,
        payload: Payload::Archive,
        sha256: None,
    })?;
    let platform = job.declared.platform(None, None, &done);
    let mut line = job
        .declared
        .line(commit.get(..12).unwrap_or(&commit), url, &done.bin);
    // The commit names its tree.
    line.trust = Some(Trust::UpstreamDigest);
    Ok((
        job.declared
            .locked(commit, tree_facts(&done.needs), line.trust, platform),
        line,
    ))
}

/// Why a directory of the workspace is not taken for a `kind:` tool.
fn refused<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    kind: &str,
    path: &RelPath,
    why: &Refused,
) -> Diagnostic {
    let workspace = Code::Workspace(WorkspaceCode::NoWorkspace);
    match why {
        Refused::Linked(link) => job
            .refuse(
                workspace,
                format!("`{kind}:{path}` goes through symlink `{}`", job.ws.path.join(link).display()),
            )
            .help(format!("name the physical directory relative to the workspace in `{kind}:`; if the tree is outside the workspace, place it inside first")),
        Refused::Unsafe(why) => job
            .refuse(
                Code::Fetch(FetchCode::UnsafeArchive),
                format!("`{kind}:{path}` cannot be copied: {why}"),
            )
            .help(format!("make the link relative and inside the directory, or use `editable:{path}`, which copies nothing")),
        Refused::Invalid(_) | Refused::Inside | Refused::Special(_) | Refused::Io(_) => job
            .refuse(
                workspace,
                format!(
                    "the tree `{}` of the workspace cannot be read: {why}",
                    job.ws.path.join(path.as_str()).display()
                ),
            )
            .help(format!("a `{kind}:` tool names a directory of the workspace")),
    }
}

/// `path:`: the directory as it is now, taken into the store.
pub(super) fn path<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    path: &RelPath,
) -> Result<(LockedTool, Line), Diagnostic> {
    let caps = job.caps;
    let home = &caps.state.home();
    let from = Directory {
        workspace: &job.ws.dir,
        path: &job.ws.path,
        rel: path,
        exclude: &[],
    };
    let (tree, taken) = directory::read(caps.fs, &from, caps.state.path(), true)
        .map_err(|error| refused(job, "path", path, &error))?;
    let declared = snapshot::tree(job.declared.manifest, path).flatten();
    if declared.is_some_and(|declared| declared.as_bytes() != tree.as_bytes()) {
        return Err(refused(
            job,
            "path",
            path,
            &Refused::Io(io::Error::other("it changed while it was read")),
        ));
    }
    let staged = directory::stage(caps.fs, home, &taken)
        .map_err(|error| job.state_refusal(&StoreError::Io(error)))?;
    let entries = match infer::entries(caps.fs, staged.root()) {
        Ok(entries) => entries,
        Err(error) => {
            object::abandon(staged, home, caps.fs);
            return Err(job.state_refusal(&StoreError::Io(error)));
        }
    };
    let done = job.publish(Staged {
        staged,
        entries,
        strip: 0,
        payload: Payload::Archive,
        sha256: None,
    })?;
    let platform = job.declared.platform(None, None, &done);
    let line = job.declared.line("", path.as_str(), &done.bin);
    let locked = job
        .declared
        .locked(String::new(), tree_facts(&done.needs), None, platform);
    Ok((locked, line))
}

/// `editable:`: the live directory. Its commands are recorded and nothing of
/// it is copied.
pub(super) fn editable<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    path: &RelPath,
) -> Result<(LockedTool, Line), Diagnostic> {
    let caps = job.caps;
    let unreadable = |error: io::Error| refused(job, "editable", path, &Refused::Io(error));
    let root = &directory::open(caps.fs, &job.ws.dir, path)
        .map_err(|error| refused(job, "editable", path, &error))?;
    let entries = infer::entries(caps.fs, root).map_err(unreadable)?;
    let bin = match &job.declared.tool.value.bin {
        None => Commands::new(),
        Some(bin) => infer::stated(&entries, 0, bin).map_err(|missing| {
            job.refuse(
                Code::Lock(LockCode::BinNotInTree),
                format!(
                    "`bin` names `{}`, and `{path}` has no file {}",
                    missing.command,
                    listed(&missing.looked)
                ),
            )
            .help(
                "give the program's path in the tree, as in `bin = [{ name = \"path/in/tree\" }]`",
            )
        })?,
    };
    let needs = infer::needs(caps.fs, root, &entries, &bin)
        .map_err(unreadable)?
        .map_err(|foreign| foreign_program(job, &foreign))?;
    job.runnable(&needs)?;
    let platform = Platform {
        bin: bin.clone(),
        launch: job.declared.launchers(),
        glibc: needed_glibc(&needs),
        host_libraries: needs.libraries.clone(),
        ..Platform::default()
    };
    let line = job.declared.line("", path.as_str(), &bin);
    Ok((
        job.declared
            .locked(String::new(), tree_facts(&needs), None, platform),
        line,
    ))
}
