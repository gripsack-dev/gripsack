//! Spec: docs/spec/deploy.md
//!
//! The hooks of the planned generation: each one's script, program and digest.

use super::super::DeployError;
use super::super::generation::{Hook, Slot};
use super::super::inputs::{self, HookBuildContext, ToolCache, WorkspaceCache};
use super::locate::executable;
use super::plan::{Payloads, Roots};
use super::publish::{Body, Publish, entry_path};
use super::source::{Opened, open_source};
use crate::port::{FsRead, Name};
use crate::store::Area;
use gripsack_manifest::home::{HookPlan, Interpreter, ToolPath};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// The hooks in the plan's order, which schedules a predecessor first.
pub(super) fn hooks_of<F: FsRead>(
    fs: &F,
    roots: &Roots<'_>,
    slots: &[Slot],
    payloads: &mut Payloads<'_>,
) -> Result<Vec<Hook>, DeployError> {
    let Roots {
        plan,
        state,
        home,
        workspace,
    } = *roots;
    let workspace_cache = WorkspaceCache::scan(fs, workspace, state, &plan.hooks)?;
    let mut hook_ctx = HookBuildContext {
        plan,
        slots,
        state,
        home,
        workspace,
        workspace_cache: &workspace_cache,
        tool_cache: ToolCache::default(),
        hook_digests: BTreeMap::new(),
    };
    let mut hooks = Vec::with_capacity(plan.hooks.len());
    for hook in &plan.hooks {
        let script = script_of(fs, workspace, hook)?;
        let program = program_of(fs, roots, &mut hook_ctx.tool_cache, hook, payloads)?;
        let tree = script.digest();
        let computed = inputs::compute_hook(fs, &mut hook_ctx, hook, tree).map_err(|error| {
            DeployError::Io(io::Error::new(
                error.kind(),
                format!("hook `{}`: {error}", hook.name),
            ))
        })?;
        hooks.push(Hook {
            name: hook.name.to_string(),
            digest: computed.digest,
            atoms: computed.atoms,
            after: hook.predecessors.iter().map(ToString::to_string).collect(),
            script: script.path_with_tree(tree),
            program: program.path,
            argument: program.argument,
            machine: program.machine,
            env: computed.env,
            over: computed.over,
        });
        if let Payloads::Capture(publish) = payloads {
            publish.push(script);
        }
    }
    Ok(hooks)
}

/// The script of `hook`, as the private object stage publishes.
fn script_of<F: FsRead>(fs: &F, workspace: &Path, hook: &HookPlan) -> Result<Publish, DeployError> {
    let script_path = workspace.join(hook.script.as_str());
    let Opened::File { file, .. } = open_source(fs, &script_path, &mut None)? else {
        return Err(DeployError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the script of hook `{}` is a link", hook.name),
        )));
    };
    let bytes = fs.read_file(&file)?;
    drop(file);
    let script_name = Name::new(
        script_path
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
    )
    .map_err(io::Error::from)?;
    Ok(Publish {
        area: Area::Private,
        name: script_name,
        body: Body::File {
            bytes,
            executable: false,
        },
    })
}

/// What a hook's script is run with.
struct Program {
    path: String,
    argument: Option<String>,
    /// The machine's program, outside the store.
    machine: bool,
}

fn program_of<F: FsRead>(
    fs: &F,
    roots: &Roots<'_>,
    tool_cache: &mut ToolCache,
    hook: &HookPlan,
    payloads: &mut Payloads<'_>,
) -> Result<Program, DeployError> {
    let Roots {
        plan,
        state,
        workspace,
        ..
    } = *roots;
    Ok(match &hook.interpreter {
        Interpreter::Environment { tool, path } => Program {
            path: tool_cache
                .resolve_one(
                    fs,
                    plan,
                    tool,
                    &ToolPath::Path(path.clone()),
                    state,
                    workspace,
                )?
                .host_path
                .to_string_lossy()
                .into_owned(),
            argument: None,
            machine: false,
        },
        Interpreter::Launcher {
            command, launcher, ..
        } => {
            let verify = matches!(payloads, Payloads::Capture(_));
            let (bytes, digest) = crate::store::launcher::build_script(
                fs,
                command,
                launcher,
                &plan.tools,
                state,
                workspace,
                verify,
            )
            .map_err(|why| DeployError::Launcher {
                command: command.to_string(),
                why,
            })?;
            let cmd_name = Name::new(command.as_str()).map_err(io::Error::from)?;
            let program = state
                .join(entry_path("store", digest, &cmd_name))
                .to_string_lossy()
                .into_owned();
            if let Payloads::Capture(publish) = payloads {
                publish.push(Publish {
                    area: Area::Shared,
                    name: cmd_name,
                    body: Body::File {
                        bytes,
                        executable: true,
                    },
                });
            }
            Program {
                path: program,
                argument: None,
                machine: false,
            }
        }
        Interpreter::Machine { program, argument } => {
            if !executable(fs, Path::new(program))? {
                return Err(DeployError::NoInterpreter {
                    hook: hook.name.to_string(),
                    program: program.clone(),
                });
            }
            Program {
                path: program.clone(),
                argument: argument.clone(),
                machine: true,
            }
        }
    })
}
