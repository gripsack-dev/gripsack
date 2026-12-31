//! Spec: docs/spec/deploy.md
//!
//! The `[env]` values of the planned generation, and the tool links they are
//! served through (#539).

use super::super::DeployError;
use super::plan::Roots;
use crate::port::FsRead;
use crate::session::{self, ResolvedVar};
use gripsack_manifest::model::{EnvAtom, EnvExpr, ValueAtom};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// `(name, value, whether the value is under `$HOME`)`.
type Var = (String, String, bool);

/// The variables of a generation and what serves them.
#[derive(Default)]
pub(super) struct Vars {
    /// Those with a value of their own.
    pub plain: Vec<Var>,
    /// Those the caller's value is a part of, or that are taken away.
    pub over: Vec<(String, ResolvedVar)>,
    /// The links `generations/N/tools/` needs: `(tool name, tool root)`.
    pub tool_links: Vec<(String, PathBuf)>,
}

/// Every variable resolved.
pub(super) fn vars_of<F: FsRead>(fs: &F, roots: &Roots<'_>) -> Result<Vars, DeployError> {
    let Roots { plan, home, .. } = *roots;
    let mut links: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut vars = Vars::default();
    for (name, value) in plan.vars.iter() {
        let var = name.to_string();
        if let EnvExpr::Value(EnvAtom::Value(ValueAtom::Home(rest))) = value {
            vars.plain.push((var, rest.clone(), true));
            continue;
        }
        let resolved = session::resolve(
            value,
            |at| {
                through_current(
                    fs,
                    roots,
                    &var,
                    &at.tool.value,
                    at.path.as_ref(),
                    &mut links,
                )
            },
            |why| DeployError::EnvValue {
                var: var.clone(),
                why,
            },
        )?;
        if resolved.depends_on_the_caller() {
            vars.over.push((var, resolved));
        } else if let Some(text) = resolved.evaluate(Some(home), None) {
            vars.plain
                .push((var, text.to_string_lossy().into_owned(), false));
        }
    }
    vars.tool_links = links.into_iter().collect();
    Ok(vars)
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
