//! Spec: docs/spec/lock.md
//!
//! The trees that are not downloads: a `git:` checkout and a `path:`
//! directory of the workspace.

use super::block::{listed, needed_glibc, tree_facts};
use super::download::{Staged, behind};
use super::job::Job;
use super::publish::foreign_program;
use super::report::Line;
use crate::fetch::checkout as git;
use crate::fetch::mirrors::{self, Through};
use crate::fetch::unpack::Payload;
use crate::lock::infer::{self, Commands};
use crate::port::{Fs, Locks, Name, Net, ObjectKind, Spawn, Spool};
use crate::store::{StoreError, object};
use gripsack_manifest::diag::{Code, Diagnostic, FetchCode, LockCode, WorkspaceCode};
use gripsack_manifest::lock::{LockedTool, Platform, Trust};
use gripsack_manifest::names::RelPath;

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

pub(super) fn path<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    path: &RelPath,
) -> Result<(LockedTool, Line), Diagnostic> {
    let caps = job.caps;
    let unreadable = |error: &dyn std::fmt::Display| {
        job.refuse(
            Code::Workspace(WorkspaceCode::NoWorkspace),
            format!(
                "the tree `{}` of the workspace cannot be read: {error}",
                job.ws.path.join(path.as_str()).display()
            ),
        )
        .help("a `path:` tool names a directory of the workspace")
    };
    let mut held: Option<F::Dir> = None;
    for (depth, part) in path.as_str().split('/').enumerate() {
        let current = held.as_ref().unwrap_or(&job.ws.dir);
        let name = Name::new(part).map_err(|error| unreadable(&error))?;
        let metadata = caps
            .fs
            .metadata(current, &name)
            .map_err(|e| unreadable(&e))?;
        match metadata.kind {
            ObjectKind::Dir => {
                held = Some(
                    caps.fs
                        .open_dir(current, &name)
                        .map_err(|e| unreadable(&e))?,
                );
            }
            ObjectKind::Symlink => {
                let mut link = job.ws.path.clone();
                link.extend(path.as_str().split('/').take(depth.saturating_add(1)));
                return Err(job
                    .refuse(
                        Code::Workspace(WorkspaceCode::NoWorkspace),
                        format!("`path:{path}` goes through symlink `{}`", link.display()),
                    )
                    .help("name the physical directory relative to the workspace in `path:`; if the tree is outside the workspace, place it inside first"));
            }
            ObjectKind::File | ObjectKind::Other => {
                return Err(unreadable(&"not a directory"));
            }
        }
    }
    let root = held.as_ref().unwrap_or(&job.ws.dir);
    let entries = infer::entries(caps.fs, root).map_err(|error| unreadable(&error))?;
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
        .map_err(|error| unreadable(&error))?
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
