//! Spec: docs/spec/deploy.md
//!
//! Why a generation differs from the current one (`CLI-15`).

use super::super::generation::{self, Generation, Hook, Slot};
use super::decide::Reason;
use crate::session::ResolvedVar;
use crate::store::Sha256;
use gripsack_kernel::deploy as kernel;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

/// Whether `slot` is a command link of `generation` (either under `~/.local/bin`
/// or the environment's custom `bin` directory).
fn is_command_slot(slot: &Slot, bin_dir: Option<&str>) -> bool {
    if slot.command {
        return true;
    }
    if let Some(dir) = bin_dir {
        let prefix = dir.trim_end_matches('/');
        if let Some(rest) = slot.destination.strip_prefix(prefix)
            && let Some(leaf) = rest.strip_prefix('/')
        {
            return !leaf.is_empty() && !leaf.contains('/');
        }
    }
    false
}

/// Compute ordered reasons explaining why `to` differs from `from`
/// (`#793`, `#794`, `CLI-15`).
///
/// Uses the Lean-proved `gripsack_kernel::deploy::changed` for slot
/// differences and destructures `Generation` exhaustively without a rest
/// pattern so adding any new field forces adding its reason here.
#[tauten::pure]
pub fn diff_reasons(
    from: Option<&Generation>,
    to: &Generation,
    non_nothing: &BTreeSet<&str>,
) -> Vec<Reason> {
    if from.is_some_and(|prev| prev == to) {
        return Vec::new();
    }
    // Exhaustive destructure of `Generation` (no `..`): adding a member fails
    // to compile until it has a reason below.
    let Generation {
        format: to_format,
        env: to_env,
        mirrors: to_mirrors,
        tools: to_tools,
        vars: to_vars,
        over: to_over,
        hooks: to_hooks,
        bin: to_bin,
        slots: to_slots,
    } = to;
    let _ = to_format;
    let _ = to_slots;

    let mut out = Vec::new();
    let tools = ToolChanges::between(from, to_tools);
    let changed_dests = changed_destinations(from, to);
    let commands = tools.attribute(from, to, &changed_dests, non_nothing);

    // Order per RFC Part 1: content, command, tool, hook, env, environment, mirrors, bin, record.
    out.extend(commands.content);
    let mut command_reasons = commands.command;
    command_reasons.sort_by(|a, b| match (a, b) {
        (
            Reason::Command {
                command: ca,
                tool: ta,
            },
            Reason::Command {
                command: cb,
                tool: tb,
            },
        ) => (ca, ta).cmp(&(cb, tb)),
        _ => std::cmp::Ordering::Equal,
    });
    command_reasons.dedup();
    out.extend(command_reasons);

    for tool in &tools.changed {
        if !commands.explained.contains(*tool) {
            out.push(Reason::Tool((*tool).to_owned()));
        }
    }

    // Hooks
    let from_hooks: BTreeMap<&str, &Hook> = from
        .map(|prev| {
            prev.hooks
                .iter()
                .map(|h| (h.name.as_str(), h))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let to_hooks_map: BTreeMap<&str, &Hook> =
        to_hooks.iter().map(|h| (h.name.as_str(), h)).collect();
    out.extend(
        changed_keys(&from_hooks, &to_hooks_map)
            .into_iter()
            .map(|name| Reason::Hook(name.to_owned())),
    );

    // Variables (names only, never values)
    let from_vars: BTreeMap<&str, (&str, bool)> = from
        .map(|prev| {
            prev.vars
                .iter()
                .map(|(k, v, uh)| (k.as_str(), (v.as_str(), *uh)))
                .collect::<BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    let to_vars_map: BTreeMap<&str, (&str, bool)> = to_vars
        .iter()
        .map(|(k, v, uh)| (k.as_str(), (v.as_str(), *uh)))
        .collect();

    let from_over: BTreeMap<&str, &ResolvedVar> = from
        .into_iter()
        .flat_map(|prev| prev.over.iter().map(|(name, value)| (name.as_str(), value)))
        .collect();
    let to_over: BTreeMap<&str, &ResolvedVar> = to_over
        .iter()
        .map(|(name, value)| (name.as_str(), value))
        .collect();
    let mut changed: BTreeSet<&str> = changed_keys(&from_vars, &to_vars_map).into_iter().collect();
    changed.extend(changed_keys(&from_over, &to_over));
    out.extend(changed.into_iter().map(|name| Reason::Env(name.to_owned())));

    // Environment name
    if let Some(prev) = from
        && prev.env != *to_env
    {
        out.push(Reason::Environment {
            from: prev.env.as_deref().unwrap_or("default").to_owned(),
            to: to_env.as_deref().unwrap_or("default").to_owned(),
        });
    }

    // Mirrors
    let from_mirrors = from.map_or(&[][..], |prev| prev.mirrors.as_slice());
    if from_mirrors != to_mirrors.as_slice() {
        out.push(Reason::Mirrors);
    }

    // Command directory
    let from_bin = from.and_then(|prev| prev.bin.as_deref());
    if from_bin != to_bin.as_deref() {
        out.push(Reason::Bin);
    }

    // Guarantee: a generation is never proposed without a printed reason.
    if out.is_empty() && non_nothing.is_empty() {
        out.push(Reason::Record);
    }
    out
}

/// The keys of either map whose values differ, ascending.
fn changed_keys<'a, V: PartialEq>(
    from: &BTreeMap<&'a str, V>,
    to: &BTreeMap<&'a str, V>,
) -> Vec<&'a str> {
    from.keys()
        .chain(to.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|name| from.get(name) != to.get(name))
        .collect()
}

/// Slot differences via proved `gripsack_kernel::deploy::changed`.
fn changed_destinations(from: Option<&Generation>, to: &Generation) -> Vec<String> {
    let gens: Vec<&Generation> = from.into_iter().chain(std::iter::once(to)).collect();
    let interned = generation::Interned::new(gens);
    match (interned.manifest(from), interned.manifest(Some(to))) {
        (Ok(fm), Ok(tm)) => kernel::changed(&fm, &tm)
            .into_iter()
            .filter_map(|id| interned.path(id).map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// The tools whose trees differ, and each side's store digests by tool.
struct ToolChanges<'a> {
    changed: BTreeSet<&'a str>,
    digest_to_tool: BTreeMap<Sha256, &'a str>,
}

/// What the changed destinations explain.
struct SlotReasons {
    content: Vec<Reason>,
    command: Vec<Reason>,
    /// The tools a command reason names.
    explained: BTreeSet<String>,
}

impl<'a> ToolChanges<'a> {
    /// Map tool names to their tree digests on each side, and reverse-map
    /// store digests to tool names so changed command links attribute to tools.
    fn between(from: Option<&'a Generation>, to_tools: &'a [(String, Option<Sha256>)]) -> Self {
        let mut from_tools_map: BTreeMap<&str, Option<Sha256>> = BTreeMap::new();
        let mut digest_to_tool: BTreeMap<Sha256, &str> = BTreeMap::new();
        if let Some(prev) = from {
            for (name, tree) in &prev.tools {
                from_tools_map.insert(name.as_str(), *tree);
                if let Some(sha) = tree {
                    digest_to_tool.insert(*sha, name.as_str());
                }
            }
        }
        let mut to_tools_map: BTreeMap<&str, Option<Sha256>> = BTreeMap::new();
        for (name, tree) in to_tools {
            to_tools_map.insert(name.as_str(), *tree);
            if let Some(sha) = tree {
                digest_to_tool.insert(*sha, name.as_str());
            }
        }
        Self {
            changed: changed_keys(&from_tools_map, &to_tools_map)
                .into_iter()
                .collect(),
            digest_to_tool,
        }
    }

    /// The changed tool a command link's source belongs to.
    fn behind(&self, slots: [Option<&Slot>; 2]) -> Option<&'a str> {
        for slot in slots.into_iter().flatten() {
            if let Some(src) = &slot.source {
                for sha in store_digests_in(src) {
                    if let Some(&tool) = self.digest_to_tool.get(&sha)
                        && self.changed.contains(tool)
                    {
                        return Some(tool);
                    }
                }
            }
        }
        None
    }

    fn attribute(
        &self,
        from: Option<&Generation>,
        to: &Generation,
        changed_dests: &[String],
        non_nothing: &BTreeSet<&str>,
    ) -> SlotReasons {
        let mut reasons = SlotReasons {
            content: Vec::new(),
            command: Vec::new(),
            explained: BTreeSet::new(),
        };
        let from_bin_dir = from.and_then(|prev| prev.bin.as_deref());
        let to_bin_dir = to.bin.as_deref();
        for dest in changed_dests {
            let from_slot = from.and_then(|prev| prev.slot(dest));
            let to_slot = to.slot(dest);
            let is_cmd = to_slot.is_some_and(|s| is_command_slot(s, to_bin_dir))
                || from_slot.is_some_and(|s| is_command_slot(s, from_bin_dir));
            let matched_tool = if is_cmd {
                self.behind([to_slot, from_slot])
            } else {
                None
            };
            if let Some(tool) = matched_tool {
                let cmd = dest.rsplit('/').next().unwrap_or(dest).to_owned();
                reasons.explained.insert(tool.to_owned());
                reasons.command.push(Reason::Command {
                    command: cmd,
                    tool: tool.to_owned(),
                });
                continue;
            }
            if non_nothing.contains(dest.as_str()) {
                continue;
            }
            if let (Some(f_slot), Some(t_slot)) = (from_slot, to_slot)
                && f_slot.object != t_slot.object
            {
                reasons.content.push(Reason::Content {
                    destination: dest.clone(),
                    mode: t_slot.mode,
                });
            }
        }
        reasons
    }
}

/// Extract store/private object digests referenced by a path (such as
/// `private/HEX/NAME` or `<state>/store/HEX/...`).
#[tauten::pure]
pub(super) fn store_digests_in(path: &str) -> Vec<Sha256> {
    let parts: Vec<&str> = Path::new(path)
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            Component::RootDir
            | Component::CurDir
            | Component::ParentDir
            | Component::Prefix(_) => None,
        })
        .collect();
    parts
        .windows(2)
        .filter_map(|pair| match pair {
            [root, hex] if *root == "store" || *root == "private" => Sha256::from_hex(hex),
            _ => None,
        })
        .collect()
}
