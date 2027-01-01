//! Spec: docs/spec/authoring.md
//!
//! What `adopt` does with each candidate, and the refusals, all decided
//! before the first write.

use super::AdoptMode;
use super::observe::{compared, observe_live_target};
use super::part;
use crate::port::FsRead;
use crate::workspace::Workspace;
use gripsack_kernel::adopt::{self as kernel, Adopt, Want, Why};
use gripsack_kernel::deploy::{Entry, Mode as KernelMode};
use gripsack_manifest::diag::{Code, CommandCode, Diagnostic, Report};
use gripsack_manifest::document::Format;
use gripsack_manifest::edit::FileValue;
use gripsack_manifest::home::{self, Content, Mode as HomeMode};
use gripsack_manifest::model::PatchKeys;
use gripsack_manifest::names::{Destination, RelPath};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(super) struct PlannedWrite {
    pub(super) dest: Destination,
    pub(super) ws_rel: RelPath,
    pub(super) bytes: Vec<u8>,
    pub(super) executable: bool,
    pub(super) overwrite: bool,
    /// The entry it needs.
    pub(super) rule: Option<FileValue>,
    /// How it will be deployed.
    pub(super) mode: KernelMode,
}

/// What every candidate is decided against.
pub(super) struct Deciding<'a, F: FsRead> {
    pub(super) fs: &'a F,
    pub(super) ws: &'a Workspace<F::Dir>,
    pub(super) state_path: Option<&'a Path>,
    pub(super) planned_by_dest: BTreeMap<&'a str, &'a home::DestinationPlan>,
    pub(super) current_slots: BTreeMap<String, Entry>,
    pub(super) layer_prefix: &'a str,
    /// Of an environment, `.NAME`.
    pub(super) layer_suffix: &'a str,
    pub(super) mode: Option<&'a AdoptMode>,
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

        let from = self.source_of(rel, &dest)?;
        let ws_rel = &from.path;

        // Observe live object (without following symlink at leaf).
        let mut found = observe_live_target(self.fs, full_path, &dest, self.state_path)?;
        let perm = found.file.as_ref().map(|file| file.perm);

        let current_entry = self.current_slots.get(dest.as_str());
        let (want, mode) = self.want(from.mode);
        let dir = &self.ws.dir;
        let source = match (&want, from.format) {
            (Want::Block, _) => part::block_of(self.fs, dir, ws_rel, &dest, &mut found)?,
            (Want::Patch, Some(format)) => {
                let asked = self.mode.map(AdoptMode::keys).unwrap_or_default();
                let at = (ws_rel, format);
                part::keys_of(self.fs, dir, at, &dest, asked, &mut found)?
            }
            (Want::Link | Want::Copy | Want::Seed | Want::Patch, _) => {
                compared(self.fs, dir, ws_rel, found.file.as_ref())
            }
        };

        let overwrite = match kernel::decide(from.mode, current_entry, &found.live, source, want) {
            // The file is there, and the entry that names it is not.
            Adopt::Nothing if from.mode.is_none() && self.mode.is_some() => true,
            Adopt::Nothing => {
                writes.unchanged = writes.unchanged.saturating_add(1);
                return Ok(());
            }
            Adopt::CopyIn => false,
            Adopt::Overwrite => true,
            Adopt::Refuse(why) => {
                return Err(refusal_diagnostic(why, &dest, &from, &mode, perm));
            }
        };
        if let Some(file) = found.file {
            let rule = match (from.mode, self.mode) {
                (Some(_), _) | (None, None) => None,
                (None, Some(AdoptMode::Copy)) => Some(FileValue::Copy),
                (None, Some(AdoptMode::Seed)) => Some(FileValue::Seed),
                (None, Some(AdoptMode::Block)) => Some(FileValue::Block),
                (None, Some(AdoptMode::Patch(_))) => Some(FileValue::Patch(from.path.clone())),
            };
            writes.planned.push(PlannedWrite {
                dest,
                ws_rel: from.path,
                bytes: file.bytes,
                executable: file.executable,
                overwrite,
                rule,
                mode,
            });
        }
        Ok(())
    }

    /// How the path is to be deployed: as asked, or else as it is planned.
    fn want(&self, planned: Option<KernelMode>) -> (Want, KernelMode) {
        match self.mode {
            Some(AdoptMode::Copy) => (Want::Copy, KernelMode::Copy),
            Some(AdoptMode::Seed) => (Want::Seed, KernelMode::Seed),
            Some(AdoptMode::Block) => (Want::Block, KernelMode::Block),
            Some(AdoptMode::Patch(_)) => (Want::Patch, KernelMode::Patch),
            None => match planned {
                Some(KernelMode::Copy) => (Want::Copy, KernelMode::Copy),
                Some(KernelMode::Seed) => (Want::Seed, KernelMode::Seed),
                Some(KernelMode::Block) => (Want::Block, KernelMode::Block),
                Some(KernelMode::Patch) => (Want::Patch, KernelMode::Patch),
                Some(KernelMode::Link | KernelMode::Absent) | None => {
                    (Want::Link, KernelMode::Link)
                }
            },
        }
    }

    /// Where the content of `dest` is, or is to be, in the workspace.
    fn source_of(&self, rel: &str, dest: &Destination) -> Result<From, Diagnostic> {
        let Some(dp) = self.planned_by_dest.get(dest.as_str()) else {
            let patch = matches!(self.mode, Some(AdoptMode::Patch(_)));
            let target_rel = if patch {
                // Beside `home/`: a file there is deployed whole.
                format!("files{}/{rel}", self.layer_suffix)
            } else {
                format!("{}/{rel}", self.layer_prefix)
            };
            let path = RelPath::new(&target_rel).map_err(|why| {
                Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("`{target_rel}` is not a valid workspace path: {}", why.0),
                )
            })?;
            let name = rel.rsplit('/').next().unwrap_or(rel);
            let format = Format::of_name(name).filter(|_| patch);
            if patch && format.is_none() {
                return Err(Diagnostic::new(
                    Code::Command(CommandCode::AdoptRefused),
                    format!("the name of `{dest}` does not say what format the file has"),
                )
                .help(format!(
                    "write the keys into a file of the workspace and add `\"{dest}\" = {{ patch = \"{target_rel}\", format = \"ini\" }}` under `[files]`"
                )));
            }
            return Ok(From {
                mode: None,
                path,
                format,
            });
        };
        // Under `home/` with no entry and never applied: the mode asked for is
        // still to be written, as after an `adopt` that was cut short.
        let undecided = dp.span.is_none()
            && matches!(self.mode, Some(AdoptMode::Copy | AdoptMode::Seed))
            && !self.current_slots.contains_key(dest.as_str());
        match &dp.content {
            Content::File { path, .. } if undecided => Ok(From {
                mode: None,
                path: path.clone(),
                format: None,
            }),
            Content::File { path, .. } => Ok(From {
                mode: Some(match dp.mode {
                    HomeMode::Link => KernelMode::Link,
                    HomeMode::Copy => KernelMode::Copy,
                    HomeMode::Block => KernelMode::Block,
                    HomeMode::Patch => KernelMode::Patch,
                    HomeMode::Seed => KernelMode::Seed,
                    HomeMode::Absent => KernelMode::Absent,
                }),
                path: path.clone(),
                format: None,
            }),
            Content::Patch {
                format,
                keys: PatchKeys::File(path),
            } => Ok(From {
                mode: Some(KernelMode::Patch),
                path: path.clone(),
                format: Some(*format),
            }),
            Content::Patch {
                keys: PatchKeys::Inline(_),
                ..
            } => Err(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!("the keys of `{dest}` are written in its entry of `gripsack.toml`"),
            )
            .help(format!(
                "change the values there, or keep them in a file: `\"{dest}\" = {{ patch = \"files/{rel}\" }}`"
            ))),
            Content::Absent
            | Content::Tool { .. }
            | Content::External { .. }
            | Content::Launcher { .. }
            | Content::WholeTree { .. } => Err(Diagnostic::new(
                Code::Command(CommandCode::AdoptRefused),
                format!(
                    "`{dest}` is managed as absent, a command, a tool, a whole directory or an external link and cannot be adopted"
                ),
            )
            .help("only workspace files can be adopted; edit `gripsack.toml` instead")),
        }
    }
}

/// Where the content of a destination is, or is to be, in the workspace.
struct From {
    /// The mode it is planned with; none for one that is not planned.
    mode: Option<KernelMode>,
    path: RelPath,
    /// Of a patch.
    format: Option<Format>,
}

fn word(mode: &KernelMode) -> &'static str {
    match mode {
        KernelMode::Link => "link",
        KernelMode::Copy => "copy",
        KernelMode::Block => "block",
        KernelMode::Patch => "patch",
        KernelMode::Seed => "seed",
        KernelMode::Absent => "absent",
    }
}

fn refusal_diagnostic(
    why: Why,
    dest: &Destination,
    from: &From,
    wanted: &KernelMode,
    perm: Option<u16>,
) -> Diagnostic {
    let ws_rel = &from.path;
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
            .help(match wanted {
                KernelMode::Seed => format!(
                    "copy it into the workspace and add `\"{dest}\" = {{ seed = \"PATH\", private = true }}` under `[files]`"
                ),
                KernelMode::Link
                | KernelMode::Copy
                | KernelMode::Block
                | KernelMode::Patch
                | KernelMode::Absent => format!("run `grip adopt --copy {dest}`"),
            })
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
        Why::NoPart => Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!("`{dest}` has no {} of Gripsack's", word(wanted)),
        )
        .help(format!(
            "write the lines into a file of the workspace and add `\"{dest}\" = {{ block = \"PATH\" }}` under `[files]`; `grip apply` puts the markers in"
        )),
        Why::NotWorkspace => Diagnostic::new(
            Code::Command(CommandCode::AdoptRefused),
            format!(
                "`{dest}` is managed as `{}` and cannot be adopted as `{}`",
                from.mode.as_ref().map_or("absent", word),
                word(wanted)
            ),
        )
        .help(format!(
            "run `grip adopt {dest}` to keep it as it is managed, or change its entry in `gripsack.toml` first"
        )),
    }
}
