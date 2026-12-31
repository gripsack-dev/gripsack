//! Spec: docs/spec/authoring.md
//!
//! The `EDIT-1` self-check: `read` accepts the edited file and gives exactly
//! the expected model.

use super::ParsedSpec;
use super::emit::uneditable;
use super::equal::{env_non_tools_eq, non_tool_fields_match, tools_map_eq};
use crate::diag::{FileId, Report, Spanned};
use crate::model::{Manifest, Map, Tool};
use crate::names::{EnvName, ToolName};
use std::collections::{BTreeMap, BTreeSet};

#[tauten::pure]
pub(super) fn verify_add_model(
    file: FileId,
    old: &Manifest,
    new_text: &str,
    env: Option<&EnvName>,
    specs: &[ParsedSpec],
    header: &str,
    manual: &str,
) -> Result<(), Report> {
    let new = crate::read(file, new_text).map_err(|_| {
        Report::one(uneditable(
            header,
            "the edited file failed validation",
            manual,
            None,
        ))
    })?;
    if !non_tool_fields_match(old, &new) {
        return Err(Report::one(uneditable(
            header,
            "editing changed an unrelated section of the file",
            manual,
            None,
        )));
    }
    // Check default tools.
    let expected_default =
        expected_tools_after_add(old.tools(), if env.is_none() { specs } else { &[] });
    if !tools_map_eq(&expected_default, new.tools()) {
        return Err(Report::one(uneditable(
            header,
            "the edited `[tools]` model did not match expectations",
            manual,
            None,
        )));
    }
    // Check environments.
    let mut expected_env_names: BTreeSet<&EnvName> = old.environments().keys().collect();
    if let Some(e) = env {
        expected_env_names.insert(e);
    }
    let actual_env_names: BTreeSet<&EnvName> = new.environments().keys().collect();
    if expected_env_names != actual_env_names {
        return Err(Report::one(uneditable(
            header,
            "the edited environments did not match expectations",
            manual,
            None,
        )));
    }
    for env_name in expected_env_names {
        let Some(new_env) = new.environments().get(env_name) else {
            return Err(Report::one(uneditable(
                header,
                "missing environment",
                manual,
                None,
            )));
        };
        let specs_for = if env == Some(env_name) { specs } else { &[] };
        match old.environments().get(env_name) {
            Some(old_env) => {
                if !env_non_tools_eq(old_env, new_env)
                    || !tools_map_eq(
                        &expected_tools_after_add(&old_env.tools, specs_for),
                        &new_env.tools,
                    )
                {
                    return Err(Report::one(uneditable(
                        header,
                        "the edited environment model did not match expectations",
                        manual,
                        None,
                    )));
                }
            }
            None => {
                let empty = Map::new();
                if !new_env.extends.is_empty()
                    || new_env.glibc.is_some()
                    || !new_env.env.is_empty()
                    || !new_env.files.is_empty()
                    || !new_env.hooks.is_empty()
                    || !new_env.mirrors.is_empty()
                    || new_env.bin.is_some()
                    || !new_env.activate_in.is_empty()
                    || !new_env.removed.is_empty()
                    || !tools_map_eq(&expected_tools_after_add(&empty, specs_for), &new_env.tools)
                {
                    return Err(Report::one(uneditable(
                        header,
                        "the newly created environment did not match expectations",
                        manual,
                        None,
                    )));
                }
            }
        }
    }
    Ok(())
}

#[tauten::pure]
pub(super) fn verify_remove_model(
    file: FileId,
    old: &Manifest,
    new_text: &str,
    removed: &BTreeSet<ToolName>,
) -> Result<(), Report> {
    let manual = "edit `gripsack.toml` by hand to remove the tool";
    let new = crate::read(file, new_text).map_err(|_| {
        Report::one(uneditable(
            "[tools]",
            "the edited file failed validation",
            manual,
            None,
        ))
    })?;
    if !non_tool_fields_match(old, &new) {
        return Err(Report::one(uneditable(
            "[tools]",
            "editing changed an unrelated section of the file",
            manual,
            None,
        )));
    }
    if !tools_map_eq(
        &expected_tools_after_remove(old.tools(), removed),
        new.tools(),
    ) {
        return Err(Report::one(uneditable(
            "[tools]",
            "the edited `[tools]` model did not match expectations",
            manual,
            None,
        )));
    }
    let old_names: BTreeSet<&EnvName> = old.environments().keys().collect();
    let new_names: BTreeSet<&EnvName> = new.environments().keys().collect();
    if old_names != new_names {
        return Err(Report::one(uneditable(
            "[tools]",
            "editing changed the declared environments",
            manual,
            None,
        )));
    }
    for env_name in old_names {
        let (Some(old_env), Some(new_env)) = (
            old.environments().get(env_name),
            new.environments().get(env_name),
        ) else {
            return Err(Report::one(uneditable(
                "[tools]",
                "missing environment",
                manual,
                None,
            )));
        };
        if !env_non_tools_eq(old_env, new_env)
            || !tools_map_eq(
                &expected_tools_after_remove(&old_env.tools, removed),
                &new_env.tools,
            )
        {
            return Err(Report::one(uneditable(
                "[tools]",
                "the edited environment model did not match expectations",
                manual,
                None,
            )));
        }
    }
    Ok(())
}

fn expected_tools_after_add(
    old: &Map<ToolName, Spanned<Tool>>,
    specs: &[ParsedSpec],
) -> BTreeMap<ToolName, Tool> {
    let mut map: BTreeMap<ToolName, Tool> = old
        .iter()
        .map(|(k, v)| (k.clone(), v.value.clone()))
        .collect();
    for spec in specs {
        if let Some(existing) = map.get_mut(&spec.name) {
            existing.version = spec.tool.version.clone();
        } else {
            map.insert(spec.name.clone(), spec.tool.clone());
        }
    }
    map
}

fn expected_tools_after_remove(
    old: &Map<ToolName, Spanned<Tool>>,
    removed: &BTreeSet<ToolName>,
) -> BTreeMap<ToolName, Tool> {
    old.iter()
        .filter(|(k, _)| !removed.contains(*k))
        .map(|(k, v)| (k.clone(), v.value.clone()))
        .collect()
}
