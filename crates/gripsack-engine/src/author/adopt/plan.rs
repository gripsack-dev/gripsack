//! Spec: docs/spec/authoring.md
//!
//! What `adopt` does with each candidate, and the refusals, all decided
//! before the first write.

use super::observe::{observe_live_target, observe_workspace_source};
use crate::port::FsRead;
use crate::workspace::Workspace;
use gripsack_kernel::adopt::{self as kernel, Adopt, Want, Why};
use gripsack_kernel::deploy::{Entry, Mode as KernelMode};
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic, Report};
use gripsack_manifest::home::{self, Content, Mode as HomeMode};
use gripsack_manifest::names::{Destination, RelPath};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(super) struct PlannedWrite {
    pub(super) dest: Destination,
    pub(super) ws_rel: RelPath,
    pub(super) bytes: Vec<u8>,
    pub(super) executable: bool,
    pub(super) overwrite: bool,
    pub(super) add_copy_rule: bool,
    pub(super) will_copy: bool,
}

/// What every candidate is decided against.
pub(super) struct Deciding<'a, F: FsRead> {
    pub(super) fs: &'a F,
    pub(super) ws: &'a Workspace<F::Dir>,
    pub(super) state_path: Option<&'a Path>,
    pub(super) planned_by_dest: BTreeMap<&'a str, &'a home::DestinationPlan>,
    pub(super) current_slots: BTreeMap<String, Entry>,
    pub(super) layer_prefix: &'a str,
    pub(super) copy_mode: bool,
}

/// The writes to perform, and the candidates already met.
#[derive(Default)]
pub(super) struct Writes {
    pub(super) planned: Vec<PlannedWrite>,
    pub(super) unchanged: usize,
}

impl<F: FsRead> Deciding<'_, F> {
    /// Every candidate's write.
    ///
    /// # Errors
    ///
    /// Every candidate's refusal, together.
    pub(super) fn writes(&self, candidates: &[(String, PathBuf)]) -> Result<Writes, Report> {
        let mut writes = Writes::default();
        let mut diagnostics: Vec<Diagnostic> = Vec::new();
        for (rel, full_path) in candidates {
            if let Err(diagnostic) = self.decide(rel, full_path, &mut writes) {
                diagnostics.push(diagnostic);
            }
        }
        match Report::in_order(diagnostics) {
            Some(report) => Err(report),
            None => Ok(writes),
        }
    }

    fn decide(&self, rel: &str, full_path: &Path, writes: &mut Writes) -> Result<(), Diagnostic> {
        let dest_str = format!("~/{rel}");
        let dest = Destination::new(&dest_str).map_err(|why| {
            Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("`{dest_str}` is not a valid destination: {}", why.0),
            )
            .help("rename the file so its path is a valid destination under `~/`")
        })?;

        // Determine planned mode and workspace source path.
        let (planned_mode, ws_rel) = self.source_of(rel, &dest)?;

        // Observe live object (without following symlink at leaf).
        let (live, raw_file) = observe_live_target(self.fs, full_path, &dest, self.state_path)?;

        let current_entry = self.current_slots.get(dest.as_str());
        let source = observe_workspace_source(self.fs, &self.ws.dir, &ws_rel, raw_file.as_ref());
        let want = match planned_mode {
            Some(KernelMode::Copy) => Want::Copy,
            Some(KernelMode::Link) | None => {
                if self.copy_mode {
                    Want::Copy
                } else {
                    Want::Link
                }
            }
            Some(KernelMode::Block | KernelMode::Patch | KernelMode::Seed | KernelMode::Absent) => {
                Want::Link
            }
        };

        let overwrite = match kernel::decide(planned_mode, current_entry, &live, source, want) {
            Adopt::Nothing => {
                writes.unchanged = writes.unchanged.saturating_add(1);
                return Ok(());
            }
            Adopt::CopyIn => false,
            Adopt::Overwrite => true,
            Adopt::Refuse(why) => {
                return Err(refusal_diagnostic(
                    why,
                    &dest,
                    &ws_rel,
                    raw_file.as_ref().map(|(_, _, p)| *p),
                ));
            }
        };
        if let Some((bytes, executable, _perm)) = raw_file {
            let will_copy = self.copy_mode || matches!(planned_mode, Some(KernelMode::Copy));
            writes.planned.push(PlannedWrite {
                dest,
                ws_rel,
                bytes,
                executable,
                overwrite,
                add_copy_rule: !overwrite && self.copy_mode && planned_mode.is_none(),
                will_copy,
            });
        }
        Ok(())
    }

    /// The mode the plan already deploys `dest` with, if it does, and the
    /// workspace path its content lives at.
    fn source_of(
        &self,
        rel: &str,
        dest: &Destination,
    ) -> Result<(Option<KernelMode>, RelPath), Diagnostic> {
        let Some(dp) = self.planned_by_dest.get(dest.as_str()) else {
            let target_rel = format!("{}/{rel}", self.layer_prefix);
            return match RelPath::new(&target_rel) {
                Ok(p) => Ok((None, p)),
                Err(why) => Err(Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("`{target_rel}` is not a valid workspace path: {}", why.0),
                )),
            };
        };
        match &dp.content {
            Content::File { path, .. } => {
                let km = match dp.mode {
                    HomeMode::Link => KernelMode::Link,
                    HomeMode::Copy => KernelMode::Copy,
                    HomeMode::Block => KernelMode::Block,
                    HomeMode::Patch => KernelMode::Patch,
                    HomeMode::Seed => KernelMode::Seed,
                    HomeMode::Absent => KernelMode::Absent,
                };
                Ok((Some(km), path.clone()))
            }
            Content::Absent
            | Content::Patch { .. }
            | Content::Tool { .. }
            | Content::External { .. }
            | Content::Launcher { .. }
            | Content::WholeTree { .. } => Err(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!(
                    "`{dest}` is managed as absent, a patch, a command, a tool or an external link and cannot be adopted"
                ),
            )
            .help("only workspace files can be adopted; edit `gripsack.toml` instead")),
        }
    }
}

fn refusal_diagnostic(
    why: Why,
    dest: &Destination,
    ws_rel: &RelPath,
    perm: Option<u16>,
) -> Diagnostic {
    match why {
        Why::Missing => Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{dest}` does not exist"),
        )
        .help("pass the path of an existing file or directory under `~`"),
        Why::NotAFile => Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{dest}` is not a regular file"),
        )
        .help("adopt regular files directly, or declare symlinks explicitly in `[files]`"),
        Why::Private => {
            let mode_text = perm.map_or_else(String::new, |p| format!(" (mode `{p:04o}`)"));
            Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!(
                    "`{dest}` is private{mode_text} and cannot be linked through the shared store"
                ),
            )
            .help(format!("run `grip adopt --copy {dest}`"))
        }
        Why::SourceDiffers => Diagnostic::new(
            Code::Command(CommandCode::AdoptConflict),
            format!(
                "`{ws_rel}` already exists in the workspace with different content from `{dest}`"
            ),
        )
        .help(format!(
            "compare `{ws_rel}` and `{dest}`, then remove or update `{ws_rel}` before adopting"
        )),
        Why::NotWorkspace => Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{dest}` is a `block` destination and cannot be adopted"),
        )
        .help("edit the block's workspace source file by hand"),
    }
}
