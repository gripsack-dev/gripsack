//! Spec: docs/spec/env.md
//!
//! The `[env]` variables of an environment, resolved against its tools.

use super::EnvError;
use crate::port::FsRead;
use crate::session::{self, ResolvedVar};
use crate::store::entry::resolve_tool_entry;
use gripsack_manifest::model::{EnvExpr, Map};
use gripsack_manifest::names::VarName;
use gripsack_manifest::resolve::ResolvedTool;
use std::path::Path;

/// Resolve `[env]` variables to concrete store/prefix/workspace paths (`#539`).
pub(crate) fn resolve_env_vars<F: FsRead>(
    fs: &F,
    tools: &[ResolvedTool],
    vars: &Map<VarName, EnvExpr>,
    state: &Path,
    workspace: &Path,
) -> Result<Vec<(String, ResolvedVar)>, EnvError> {
    vars.iter()
        .map(|(name, value)| {
            let refused = |why| EnvError::EnvValue {
                var: name.as_str().to_owned(),
                why,
            };
            let resolved = session::resolve(
                value,
                |at| {
                    let tool = &at.tool.value;
                    resolve_tool_entry(fs, tools, tool, at.path.as_ref(), state, workspace)
                        .map(|(_, full, _)| full.to_string_lossy().into_owned())
                        .map_err(refused)
                },
                refused,
            )?;
            Ok((name.as_str().to_owned(), resolved))
        })
        .collect()
}
