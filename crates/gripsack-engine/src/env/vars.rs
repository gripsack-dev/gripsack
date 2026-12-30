//! Spec: docs/spec/env.md
//!
//! The `[env]` variables of an environment, resolved against its tools.

use super::EnvError;
use crate::port::FsRead;
use crate::session::{ResolvedPart, ResolvedVar};
use crate::store::entry::resolve_tool_entry;
use gripsack_manifest::model::{EnvPart, EnvValue, Map};
use gripsack_manifest::names::VarName;
use gripsack_manifest::resolve::ResolvedTool;
use std::path::Path;

/// Resolve `[env]` variables to concrete store/prefix/workspace paths (`#539`).
pub(crate) fn resolve_env_vars<F: FsRead>(
    fs: &F,
    tools: &[ResolvedTool],
    vars: &Map<VarName, EnvValue>,
    state: &Path,
    workspace: &Path,
) -> Result<Vec<(String, ResolvedVar)>, EnvError> {
    let mut out = Vec::with_capacity(vars.len());
    for (name, value) in vars.iter() {
        let var = name.as_str().to_owned();
        let resolved = match value {
            EnvValue::Literal(text) => ResolvedVar::Literal(text.clone()),
            EnvValue::UnderHome(rest) => ResolvedVar::UnderHome(rest.clone()),
            EnvValue::Tool { tool, path } => {
                let (_, full, _) =
                    resolve_tool_entry(fs, tools, &tool.value, path.as_ref(), state, workspace)
                        .map_err(|why| EnvError::EnvValue {
                            var: var.clone(),
                            why,
                        })?;
                ResolvedVar::Literal(full.to_string_lossy().into_owned())
            }
            EnvValue::List(parts) => {
                let mut resolved_parts = Vec::with_capacity(parts.len());
                let mut any_home = false;
                for part in parts {
                    match part {
                        EnvPart::Literal(text) => {
                            if text.contains(':') {
                                return Err(EnvError::EnvValue {
                                    var,
                                    why: format!("list member `{text}` contains `:`"),
                                });
                            }
                            resolved_parts.push(ResolvedPart::Literal(text.clone()));
                        }
                        EnvPart::UnderHome(rest) => {
                            if rest.contains(':') {
                                return Err(EnvError::EnvValue {
                                    var,
                                    why: format!("list member `~/{rest}` contains `:`"),
                                });
                            }
                            any_home = true;
                            resolved_parts.push(ResolvedPart::UnderHome(rest.clone()));
                        }
                        EnvPart::Tool { tool, path } => {
                            let (_, full, _) = resolve_tool_entry(
                                fs,
                                tools,
                                &tool.value,
                                path.as_ref(),
                                state,
                                workspace,
                            )
                            .map_err(|why| EnvError::EnvValue {
                                var: var.clone(),
                                why,
                            })?;
                            let text = full.to_string_lossy().into_owned();
                            if text.contains(':') {
                                return Err(EnvError::EnvValue {
                                    var,
                                    why: format!("resolved path `{text}` contains `:`"),
                                });
                            }
                            resolved_parts.push(ResolvedPart::Literal(text));
                        }
                    }
                }
                if any_home {
                    ResolvedVar::Joined(resolved_parts)
                } else {
                    let joined: Vec<String> = resolved_parts
                        .into_iter()
                        .filter_map(|p| match p {
                            ResolvedPart::Literal(s) => Some(s),
                            ResolvedPart::UnderHome(_) => None,
                        })
                        .collect();
                    ResolvedVar::Literal(joined.join(":"))
                }
            }
        };
        out.push((var, resolved));
    }
    Ok(out)
}
