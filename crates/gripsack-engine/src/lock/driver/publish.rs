//! Spec: docs/spec/lock.md
//!
//! A staged tree into the store: its commands, what its programs need, and
//! whether this host can run them.

use super::LockCaps;
use super::block::{Published, listed};
use super::download::Staged;
use super::job::Job;
use crate::lock::infer::{self, Commands, Needs};
use crate::port::{Fs, Locks, Name, Net, Spawn, Spool};
use crate::store::{Area, StoreError, object};
use crate::workspace;
use gripsack_kernel::version;
use gripsack_manifest::diag::{Code, Diagnostic, LockCode};
use gripsack_manifest::lock as lockfile;

fn parts(version: (u32, u32)) -> [u64; 2] {
    [u64::from(version.0), u64::from(version.1)]
}

#[tauten::pure]
fn dotted(parts: &[u64]) -> String {
    let text: Vec<String> = parts.iter().map(u64::to_string).collect();
    text.join(".")
}

impl<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks> Job<'_, F, N, S, P, L> {
    /// The commands, the ELF facts and the host check of a staged tree,
    /// then its place in the store. A tree that is refused is removed.
    pub(super) fn publish(&self, staged: Staged<F::Dir>) -> Result<Published, Diagnostic> {
        let caps = self.caps;
        let home = &caps.state.home();
        let (bin, needs) = match self.exposed(&staged) {
            Ok(exposed) => exposed,
            Err(diagnostic) => {
                object::abandon(staged.staged, home, caps.fs);
                return Err(diagnostic);
            }
        };
        let tree = object::seal(staged.staged, None, home, caps.fs)
            .and_then(|sealed| object::publish(sealed, Area::Shared, home, caps.fs))
            .map_err(|error| self.state_refusal(&error))?;
        Ok(Published {
            tree,
            sha256: staged.sha256,
            strip: staged.strip,
            bin,
            needs,
        })
    }

    pub(super) fn exposed(&self, staged: &Staged<F::Dir>) -> Result<(Commands, Needs), Diagnostic> {
        let caps = self.caps;
        let inferred = || {
            infer::inferred(
                &staged.entries,
                staged.strip,
                staged.payload,
                self.declared.name,
            )
        };
        let bin = match &self.declared.tool.value.bin {
            None if staged.sha256.is_some() => inferred(),
            // A working tree exposes only what `bin` names.
            None => Commands::new(),
            Some(bin) => {
                infer::stated(&staged.entries, staged.strip, bin).map_err(|missing| {
                    let diagnostic = self.refuse(
                        Code::Lock(LockCode::BinNotInTree),
                        format!(
                            "`bin` names `{}`, and the tree has no file {}",
                            missing.command,
                            listed(&missing.looked)
                        ),
                    );
                    let found: Vec<String> = inferred()
                        .iter()
                        .map(|(name, path)| format!("`{name}` (`{path}`)"))
                        .collect();
                    if found.is_empty() {
                        diagnostic
                            .note("the tree rule finds no command in this tree")
                            .help("give the program's path in the tree, as in `bin = [{ name = \"path/in/tree\" }]`")
                    } else {
                        diagnostic
                            .note(format!("the tree's commands: {}", found.join(", ")))
                            .help("name one of them, or give a path in the tree, as in `bin = [{ name = \"path/in/tree\" }]`")
                    }
                })?
            }
        };
        let needs = infer::needs(caps.fs, staged.staged.root(), &staged.entries, &bin)
            .map_err(|error| self.state_refusal(&StoreError::Io(error)))?
            .map_err(|foreign| foreign_program(self, &foreign))?;
        self.runnable(&needs)?;
        Ok((bin, needs))
    }

    /// The glibc the tool is locked for and the host checks of the machine
    /// that locks (`E0223`, `E0224`).
    pub(super) fn runnable(&self, needs: &Needs) -> Result<(), Diagnostic> {
        let host = self.caps.host;
        let declared = &self.declared;
        let stated = lockfile::stated_glibc(declared.manifest, declared.name, declared.spec)
            .map(|glibc| glibc.version);
        if let Some(stated) = &stated
            && !version::admits(&parts((stated.major(), stated.minor())), &needs.glibc)
        {
            return Err(self
                .refuse(
                    Code::Lock(LockCode::GlibcTooNew),
                    format!(
                        "its programs need glibc {}, and the file states glibc {stated}",
                        dotted(&needs.glibc)
                    ),
                )
                .help(format!(
                    "name an asset built for glibc {stated} or older, or a static one, with `asset = \"…\"`; or raise the stated `glibc`"
                )));
        }
        // A tool only another environment has may be for another machine:
        // `resolve` compares what is recorded with the machine that uses it
        // (`E0401`).
        if !declared.in_use {
            return Ok(());
        }
        let cannot = |why: String| {
            self.refuse(
                Code::Lock(LockCode::AssetCannotRun),
                format!("its programs cannot run on this host: {why}"),
            )
            .help("name another asset with `asset = \"…\"`, or lock on the machine that runs it")
        };
        if needs.musl && host.glibc().is_some() {
            return Err(cannot(String::from(
                "they are dynamically linked for musl, and this host has glibc",
            )));
        }
        match (stated, host.glibc()) {
            (Some(_), _) => {}
            (None, Some(found)) => {
                if !version::admits(&parts(found), &needs.glibc) {
                    return Err(cannot(format!(
                        "they need glibc {}, and this host has glibc {}.{}",
                        dotted(&needs.glibc),
                        found.0,
                        found.1
                    )));
                }
            }
            (None, None) => {
                if needs.gnu || !needs.glibc.is_empty() {
                    return Err(cannot(String::from(
                        "they are dynamically linked for glibc, and this host has none",
                    )));
                }
            }
        }
        match needs
            .libraries
            .iter()
            .find(|library| !host_has(self.caps, library))
        {
            Some(library) => Err(cannot(format!(
                "they need `{library}` from the host, which does not have it"
            ))),
            None => Ok(()),
        }
    }
}

pub(super) fn foreign_program<F: Fs, N: Net, S: Spawn, P: Spool, L: Locks>(
    job: &Job<'_, F, N, S, P, L>,
    foreign: &infer::Foreign,
) -> Diagnostic {
    job.refuse(
        Code::Lock(LockCode::AssetCannotRun),
        format!(
            "`{}` cannot run on this host: {}",
            foreign.path, foreign.why
        ),
    )
    .help("a tool's programs are built for Linux x86_64; for a release, name such an asset with `asset = \"…\"`")
}

/// Whether one of the host's library directories holds `library`.
fn host_has<F: Fs, N, S, P, L>(caps: &LockCaps<'_, F, N, S, P, L>, library: &str) -> bool {
    let Ok(name) = Name::new(library) else {
        return false;
    };
    caps.host.library_directories().iter().any(|directory| {
        workspace::directory(caps.fs, directory)
            .and_then(|(dir, _)| caps.fs.metadata(&dir, &name))
            .is_ok()
    })
}
