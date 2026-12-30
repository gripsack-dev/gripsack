//! Spec: docs/spec/env.md
//!
//! The `[env]` variables of an environment, resolved against its tools.

use super::EnvError;
use crate::port::FsRead;
use crate::session::{ResolvedPart, ResolvedVar};
use crate::store::entry::resolve_tool_entry;
use gripsack_manifest::model::{EnvPart, EnvValue, Map};
use gripsack_manifest::names::{Glob, ToolName, VarName};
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
    let at = Paths {
        fs,
        tools,
        state,
        workspace,
    };
    let mut out = Vec::with_capacity(vars.len());
    for (name, value) in vars.iter() {
        let var = name.as_str().to_owned();
        let resolved = match value {
            EnvValue::Literal(text) => ResolvedVar::Literal(text.clone()),
            EnvValue::UnderHome(rest) => ResolvedVar::UnderHome(rest.clone()),
            EnvValue::Tool { tool, path } => {
                ResolvedVar::Literal(at.entry(&var, &tool.value, path.as_ref())?)
            }
            EnvValue::List(parts) => {
                let mut resolved_parts = Vec::with_capacity(parts.len());
                for part in parts {
                    resolved_parts.push(at.member(&var, part)?);
                }
                joined(resolved_parts)
            }
        };
        out.push((var, resolved));
    }
    Ok(out)
}

/// What a tool's path in a variable is resolved against.
struct Paths<'a, F> {
    fs: &'a F,
    tools: &'a [ResolvedTool],
    state: &'a Path,
    workspace: &'a Path,
}

impl<F: FsRead> Paths<'_, F> {
    /// The one entry of `tool`'s tree that `path` names, as text.
    fn entry(&self, var: &str, tool: &ToolName, path: Option<&Glob>) -> Result<String, EnvError> {
        let (_, full, _) =
            resolve_tool_entry(self.fs, self.tools, tool, path, self.state, self.workspace)
                .map_err(|why| EnvError::EnvValue {
                    var: var.to_owned(),
                    why,
                })?;
        Ok(full.to_string_lossy().into_owned())
    }

    /// One member of a list, which may not hold the separator.
    fn member(&self, var: &str, part: &EnvPart) -> Result<ResolvedPart, EnvError> {
        let refused = |why: String| EnvError::EnvValue {
            var: var.to_owned(),
            why,
        };
        match part {
            EnvPart::Literal(text) => {
                if text.contains(':') {
                    return Err(refused(format!("list member `{text}` contains `:`")));
                }
                Ok(ResolvedPart::Literal(text.clone()))
            }
            EnvPart::UnderHome(rest) => {
                if rest.contains(':') {
                    return Err(refused(format!("list member `~/{rest}` contains `:`")));
                }
                Ok(ResolvedPart::UnderHome(rest.clone()))
            }
            EnvPart::Tool { tool, path } => {
                let text = self.entry(var, &tool.value, path.as_ref())?;
                if text.contains(':') {
                    return Err(refused(format!("resolved path `{text}` contains `:`")));
                }
                Ok(ResolvedPart::Literal(text))
            }
        }
    }
}

/// A list with a member under `HOME` is joined at launch; one without is
/// joined now.
#[tauten::pure]
fn joined(parts: Vec<ResolvedPart>) -> ResolvedVar {
    let any_home = parts
        .iter()
        .any(|part| matches!(part, ResolvedPart::UnderHome(_)));
    if any_home {
        return ResolvedVar::Joined(parts);
    }
    let joined: Vec<String> = parts
        .into_iter()
        .filter_map(|p| match p {
            ResolvedPart::Literal(s) => Some(s),
            ResolvedPart::UnderHome(_) => None,
        })
        .collect();
    ResolvedVar::Literal(joined.join(":"))
}
