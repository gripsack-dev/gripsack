//! Spec: docs/spec/deploy.md
//!
//! Why `plan`, `apply` and `rollback` stop: the code, the message and the help
//! of an engine failure, and what a command without a state directory says.

use crate::commands::state_help;
use gripsack_engine::deploy::{self, DeployError, InTheWay, Unpatched, Unreleasable};
use gripsack_engine::port::Host;
use gripsack_engine::store::{DAMAGED_HELP, INTERNAL_HELP, PREDATES_HELP, StoreError};
use gripsack_manifest::diag::{Code, DeployCode, Diagnostic, Report, WorkspaceCode};
use std::path::PathBuf;

/// The code an engine failure names.
fn code(error: &DeployError) -> Code {
    let named = error.code();
    Code::ALL
        .iter()
        .copied()
        .find(|code| code.to_string() == named)
        .unwrap_or(Code::Deploy(DeployCode::StateDirectory))
}

/// Why the deployment stopped.
#[tauten::pure]
pub(in crate::commands) fn failure(error: &DeployError) -> Report {
    let owned;
    let help = match error {
        DeployError::NoEarlierGeneration => "`grip apply` makes a generation; a rollback needs two",
        DeployError::NoSuchGeneration(_) => {
            "name a generation that exists: they are numbered under `generations/` of the state directory"
        }
        DeployError::MalformedBlock(_) => {
            "repair or remove the markers of the managed block, then apply again"
        }
        DeployError::NotAFile(_) => {
            "for a non-block directory use --take-over PATH to keep a visible backup; otherwise move the object aside or remove the workspace entry"
        }
        DeployError::Inside(_) => {
            "a destination cannot be in the workspace or the state directory: change the entry"
        }
        DeployError::MissingObject { .. } => {
            "apply the workspace again to put the object back, or roll back to another generation"
        }
        DeployError::NoInterpreter { .. } => {
            "install the interpreter, or change the first line of the hook"
        }
        DeployError::ExternalTarget { .. } => {
            "name a path outside the state directory that is not the destination; for a tool of the store use `{ tool = \"NAME\" }`"
        }
        DeployError::Blocked { why, .. } => match why {
            InTheWay::Origin => {
                "`grip apply --take-over` keeps that file in the state directory instead, and `grip status` lists it"
            }
            InTheWay::Theirs => "move it aside, or deploy to another path",
            InTheWay::Spelling => "spell both the same, or apply once without either destination",
        },
        DeployError::Unpatched { why, .. } => match why {
            Unpatched::Document(_) => {
                "repair the file, or take the key out of the `patch`; nothing was changed"
            }
            Unpatched::NotAFile => {
                "a patch changes a file where it is: put the file itself there, or move aside what is"
            }
            Unpatched::Mode { .. } => {
                "apply once without the entry, then add it as it is to be: whose the rest of the file is changes with it"
            }
        },
        DeployError::Unreleasable { why, .. } => match why {
            Unreleasable::Command => {
                "copy the program to another place, or remove the tool with `grip remove`"
            }
            Unreleasable::Directory => {
                "deploy it file by file first: name it with `copy`, or drop `whole`, and apply; then release it"
            }
        },
        DeployError::PatchSource { .. } => {
            "a patch file holds the keys to own and their values, in the format of the file it is for"
        }
        DeployError::UnsafeWholeTree { .. } => {
            "replace absolute, escaping, dangling, or cyclic symlinks inside the directory with internal relative links, or exclude them with `exclude`"
        }
        DeployError::InvalidWholePath { .. } => {
            "rename the entry to valid displayable UTF-8, or leave it out with `exclude`"
        }
        DeployError::Launcher { .. } => {
            "check that the launcher's program is an executable file and every referenced path exists inside its tool tree"
        }
        DeployError::ToolCopySource { .. } => {
            "check `path` and `exclude` on the tool entry; the tool's tree must be present and yield at least one file"
        }
        DeployError::ToolCopyClash { .. } => {
            "exclude one of the two case-colliding paths with `exclude = [...]` on the tool entry"
        }
        DeployError::EnvValue { .. } => {
            "check the tool path glob (it must match one entry) and ensure no list member contains `:`"
        }
        DeployError::State(StoreError::DamagedState) => DAMAGED_HELP,
        DeployError::State(StoreError::Predates { .. }) => PREDATES_HELP,
        DeployError::State(StoreError::Internal(_)) | DeployError::Internal(_) => INTERNAL_HELP,
        DeployError::State(state) if state.chmod().is_some() => {
            owned = state_help(state);
            &owned
        }
        DeployError::Io(error)
            if error
                .get_ref()
                .is_some_and(|cause| cause.is::<deploy::retained::Inspect>()) =>
        {
            "use `grip status` or `grip doctor` to inspect the paths; move the live occupant aside by hand before retrying"
        }
        DeployError::State(_) | DeployError::Halted(_) | DeployError::Io(_) => {
            "check the state directory's mode and the space left, and run the command again: it finishes what was started"
        }
    };
    Report::one(Diagnostic::new(code(error), error.to_string()).help(help))
}

/// `E0509`: the machine names no state directory or no home.
pub(in crate::commands) fn no_state() -> Report {
    Report::one(
        Diagnostic::new(
            Code::Deploy(DeployCode::StateDirectory),
            "there is no state directory: neither `GRIPSACK_HOME` nor `HOME` is an absolute path",
        )
        .help("set `GRIPSACK_HOME` to an absolute path of a directory only you can write"),
    )
}

/// `$HOME`, which every destination is under.
pub(in crate::commands) fn home_of(host: &Host) -> Result<PathBuf, Report> {
    host.var("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(no_state)
}

/// The engine's failure as a report, for a `?`.
pub(super) fn engine<T>(result: Result<T, DeployError>) -> Result<T, Report> {
    result.map_err(|error| failure(&error))
}

/// What a workspace that cannot be read says when its readers said nothing.
pub(super) fn unreadable() -> Report {
    Report::one(Diagnostic::new(
        Code::Workspace(WorkspaceCode::NoWorkspace),
        "the workspace cannot be read",
    ))
}
