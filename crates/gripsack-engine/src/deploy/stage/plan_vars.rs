//! Spec: docs/spec/deploy.md
//!
//! The `[env]` values of the planned generation, and the tool links they are
//! served through (#539).

use super::super::DeployError;
use super::plan::Roots;
use crate::port::FsRead;
use gripsack_manifest::model::{EnvPart, EnvValue};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// `(name, value, whether the value is under `$HOME`)`.
type Var = (String, String, bool);

/// `(tool name, tool root)`.
type ToolLinks = Vec<(String, PathBuf)>;

/// Every variable resolved, and the links `generations/N/tools/` needs.
pub(super) fn vars_of<F: FsRead>(
    fs: &F,
    roots: &Roots<'_>,
) -> Result<(Vec<Var>, ToolLinks), DeployError> {
    let Roots { plan, home, .. } = *roots;
    let mut tool_links_map: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut resolved_vars: Vec<Var> = Vec::with_capacity(plan.vars.len());
    for (name, value) in plan.vars.iter() {
        let var = name.to_string();
        match value {
            EnvValue::Literal(text) => resolved_vars.push((var, text.clone(), false)),
            EnvValue::UnderHome(rest) => resolved_vars.push((var, rest.clone(), true)),
            EnvValue::Tool { tool, path } => {
                let full = through_current(
                    fs,
                    roots,
                    &var,
                    &tool.value,
                    path.as_ref(),
                    &mut tool_links_map,
                )?;
                resolved_vars.push((var, full, false));
            }
            EnvValue::List(parts) => {
                let mut joined = Vec::with_capacity(parts.len());
                for part in parts {
                    let member = match part {
                        EnvPart::Literal(text) => text.clone(),
                        EnvPart::UnderHome(rest) => home.join(rest).to_string_lossy().into_owned(),
                        EnvPart::Tool { tool, path } => through_current(
                            fs,
                            roots,
                            &var,
                            &tool.value,
                            path.as_ref(),
                            &mut tool_links_map,
                        )?,
                    };
                    if member.contains(':') {
                        return Err(DeployError::EnvValue {
                            var,
                            why: format!("resolved list member `{member}` contains `:`"),
                        });
                    }
                    joined.push(member);
                }
                resolved_vars.push((var, joined.join(":"), false));
            }
        }
    }
    let tool_links: Vec<(String, PathBuf)> = tool_links_map.into_iter().collect();
    Ok((resolved_vars, tool_links))
}

/// The path of a tool reference through `current/tools/NAME`, noting the link
/// that serves it.
fn through_current<F: FsRead>(
    fs: &F,
    roots: &Roots<'_>,
    var: &str,
    tool: &gripsack_manifest::names::ToolName,
    path: Option<&gripsack_manifest::names::Glob>,
    tool_links_map: &mut BTreeMap<String, PathBuf>,
) -> Result<String, DeployError> {
    let (tool_root, _, rel) = crate::store::entry::resolve_tool_entry(
        fs,
        &roots.plan.tools,
        tool,
        path,
        roots.state,
        roots.workspace,
    )
    .map_err(|why| DeployError::EnvValue {
        var: var.to_owned(),
        why,
    })?;
    tool_links_map.insert(tool.to_string(), tool_root);
    let base = roots
        .state
        .join("current")
        .join("tools")
        .join(tool.as_str());
    let full = if rel.is_empty() {
        base
    } else {
        base.join(&rel)
    };
    Ok(full.to_string_lossy().into_owned())
}
