//! Spec: docs/spec/machines.md
//!
//! Layers: the order of an environment's layers, the folds over them and the
//! choice of the environment to apply. All pure. Which layer supplies a key
//! is the kernel's `overlay::resolve_overlay` (`MACH-1` to `MACH-3`, `#840`);
//! `fold` interns the keys for it.

use crate::diag::{Span, Spanned};
use crate::model::{EnvValue, FileRule, Hook, Manifest, Map, Tool};
use crate::names::{Destination, EnvName, HookName, ToolName, UrlPrefix, VarName, Version};
use gripsack_kernel::overlay::{EntryKind, OverlayClaim, resolve_overlay_sorted};

/// The layers of `env`, first to last: the default (`None`), each environment
/// in its `extends` as written, then the environment itself. An environment
/// the file does not have contributes nothing; `resolve` refuses it first.
#[tauten::pure]
pub fn order(m: &Manifest, env: Option<&EnvName>) -> Vec<Option<EnvName>> {
    let mut layers = vec![None];
    if let Some(name) = env {
        let extends = m.environments().get(name).map(|e| e.extends.as_slice());
        layers.extend(
            extends
                .unwrap_or_default()
                .iter()
                .map(|layer| Some(layer.value.clone())),
        );
        layers.push(Some(name.clone()));
    }
    layers
}

/// What `plan` and `apply` were told: no argument, `default`, or a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// No argument: the environment of the current generation.
    Remembered,
    /// `default`: the top-level tables alone, with no environment.
    Default,
    /// An environment named in `[environments.NAME]`.
    Named(EnvName),
}

/// The environment to plan or apply, given the one of the current
/// generation. `None` is the default.
#[tauten::pure]
pub fn choose(selector: &Selector, current: Option<&EnvName>) -> Option<EnvName> {
    match selector {
        Selector::Remembered => current.cloned(),
        Selector::Default => None,
        Selector::Named(name) => Some(name.clone()),
    }
}

/// One key of a fold with the layer that supplies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Supplied<'m, K, V> {
    /// The key of the table entry.
    pub key: &'m K,
    /// The value the entry holds in the layer that supplies it.
    pub value: &'m V,
    /// `None` is the default.
    pub layer: Option<EnvName>,
}

/// The layers of an environment in order, each with one of its tables, when
/// the file has that layer.
type Layers<'m, K, V> = Vec<(Option<EnvName>, Option<&'m Map<K, V>>)>;

/// Gives each key to the latest layer that has it, as `overlay::resolve_overlay`
/// decides. Ascending by key.
fn fold<'m, K: Ord, V>(layers: Layers<'m, K, V>) -> Vec<Supplied<'m, K, V>> {
    let mut keys: Vec<&K> = layers
        .iter()
        .filter_map(|(_, map)| *map)
        .flat_map(|map| map.keys())
        .collect();
    keys.sort();
    keys.dedup();
    let id = |index: usize| u32::try_from(index).ok();
    let mut claims: Vec<OverlayClaim> = layers
        .iter()
        .enumerate()
        .filter_map(|(layer, (_, map))| Some((id(layer)?, (*map)?)))
        .flat_map(|(layer, map)| {
            let keys = &keys;
            map.keys().filter_map(move |key| {
                let key_id = id(keys.binary_search(&key).ok()?)?;
                Some(OverlayClaim {
                    path: vec![key_id],
                    case_key: vec![key_id],
                    layer,
                    kind: EntryKind::Scalar,
                    payload: key_id,
                })
            })
        })
        .collect();
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.layer.cmp(&b.layer))
    });
    let Ok(won) = resolve_overlay_sorted(&claims) else {
        return Vec::new();
    };
    won.into_iter()
        .filter_map(|entry| {
            let key = keys.get(usize::try_from(entry.payload).ok()?)?;
            let (name, map) = layers.get(usize::try_from(entry.layer).ok()?)?;
            let (key, value) = (*map)?.get_key_value(key)?;
            Some(Supplied {
                key,
                value,
                layer: name.clone(),
            })
        })
        .collect()
}

/// The layers of `env`, each with the table `part` picks from it.
fn tables<'m, K, V>(
    m: &'m Manifest,
    env: Option<&EnvName>,
    part: impl Fn(&'m Manifest, Option<&EnvName>) -> Option<&'m Map<K, V>>,
) -> Layers<'m, K, V> {
    order(m, env)
        .into_iter()
        .map(|layer| {
            let table = part(m, layer.as_ref());
            (layer, table)
        })
        .collect()
}

/// The `[files]` table of one layer.
pub(crate) fn files_of<'m>(
    m: &'m Manifest,
    layer: Option<&EnvName>,
) -> Option<&'m Map<Destination, Spanned<FileRule>>> {
    match layer {
        None => Some(m.files()),
        Some(name) => m.environments().get(name).map(|e| &e.files),
    }
}

/// The tools of `env`. Names are unique in the file, so layers only add.
#[tauten::pure]
pub fn tools<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, ToolName, Spanned<Tool>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some(m.tools()),
        Some(name) => m.environments().get(name).map(|e| &e.tools),
    }))
}

/// The variables of `env`: the later layer wins.
pub fn variables<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, VarName, Spanned<EnvValue>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some(m.env()),
        Some(name) => m.environments().get(name).map(|e| &e.env),
    }))
}

/// The hooks of `env`: the later layer wins.
pub fn hooks<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, HookName, Spanned<Hook>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some(m.hooks()),
        Some(name) => m.environments().get(name).map(|e| &e.hooks),
    }))
}

/// The `[files]` entries of `env` as written: the later layer wins, as a
/// whole entry. Expanding a tree to its files, and laying the result over the
/// home trees, is `home_plan`'s, which has the listing.
pub fn files<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, Destination, Spanned<FileRule>>> {
    fold(tables(m, env, files_of))
}

/// The download mirrors of `env`, by upstream prefix: the later layer wins.
pub fn mirrors<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, UrlPrefix, Spanned<UrlPrefix>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some(m.mirrors()),
        Some(name) => m.environments().get(name).map(|e| &e.mirrors),
    }))
}

/// The command directory of `env` and the layer that states it: the `bin`
/// of the last layer that has one, `[home] bin` being the default layer's,
/// as `layer::winners` decides for one key (docs/spec/machines.md). `None`
/// when no layer states one: `~/.local/bin`.
#[tauten::pure]
pub fn bin(m: &Manifest, env: Option<&EnvName>) -> Option<(Spanned<Destination>, Option<EnvName>)> {
    let layers: Vec<(Option<EnvName>, Option<&Spanned<Destination>>)> = order(m, env)
        .into_iter()
        .map(|layer| {
            let stated = match layer.as_ref() {
                None => m.home().bin.as_ref(),
                Some(name) => m.environments().get(name).and_then(|e| e.bin.as_ref()),
            };
            (layer, stated)
        })
        .collect();
    let claims: Vec<OverlayClaim> = layers
        .iter()
        .enumerate()
        .filter(|(_, (_, stated))| stated.is_some())
        .filter_map(|(layer, _)| {
            let layer = u32::try_from(layer).ok()?;
            Some(OverlayClaim {
                path: vec![0],
                case_key: vec![0],
                layer,
                kind: EntryKind::Scalar,
                payload: layer,
            })
        })
        .collect();
    let Ok(won) = resolve_overlay_sorted(&claims) else {
        return None;
    };
    let [winner] = won.as_slice() else {
        return None;
    };
    let (layer, stated) = layers.get(usize::try_from(winner.layer).ok()?)?;
    Some(((*stated)?.clone(), layer.clone()))
}

/// Where the glibc a tool is held to is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    /// The tool's own `glibc`.
    Tool,
    /// `[environments.NAME] glibc`, at its span.
    Environment(EnvName, Span),
    /// `[defaults] glibc`, at its span.
    Defaults(Span),
}

/// The glibc a tool is held to, and the line that says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stated {
    pub version: Version,
    pub bound: Bound,
}

/// The glibc of `env`: the latest of its layers that states one, the
/// default layer's being `[defaults] glibc` (docs/spec/machines.md, Fold).
#[tauten::pure]
pub fn environment_glibc(m: &Manifest, env: Option<&EnvName>) -> Option<Stated> {
    order(m, env).iter().rev().find_map(|layer| match layer {
        None => m.defaults().glibc.as_ref().map(|glibc| Stated {
            version: glibc.value,
            bound: Bound::Defaults(glibc.span),
        }),
        Some(name) => m
            .environments()
            .get(name)
            .and_then(|e| e.glibc.as_ref())
            .map(|glibc| Stated {
                version: glibc.value,
                bound: Bound::Environment(name.clone(), glibc.span),
            }),
    })
}

/// The glibc `name` is held to (#632): its own `glibc`; else the least
/// glibc of the environments that contain it, `default` first and then by
/// name, the first of equals winning; else `None`, which is the locking
/// machine's. An environment contains a tool when the layer that declares it
/// is one of its layers. Pure: no host fact enters it, so `check` gives the
/// same answer on every machine.
pub fn stated_glibc(m: &Manifest, name: &ToolName) -> Option<Stated> {
    let (declared, tool) = declaring(m, name)?;
    if let Some(own) = tool.value.glibc {
        return Some(Stated {
            version: own,
            bound: Bound::Tool,
        });
    }
    let environments = std::iter::once(None).chain(m.environments().keys().map(Some));
    let mut least: Option<Stated> = None;
    for env in environments {
        if !order(m, env).contains(&declared) {
            continue;
        }
        if let Some(glibc) = environment_glibc(m, env)
            && least
                .as_ref()
                .is_none_or(|held| glibc.version < held.version)
        {
            least = Some(glibc);
        }
    }
    least
}

/// The layer that declares `name`, and its declaration. Tool names are
/// unique in the file.
fn declaring<'m>(m: &'m Manifest, name: &ToolName) -> Option<(Option<EnvName>, &'m Spanned<Tool>)> {
    if let Some(tool) = m.tools().get(name) {
        return Some((None, tool));
    }
    m.environments()
        .iter()
        .find_map(|(env, e)| e.tools.get(name).map(|tool| (Some(env.clone()), tool)))
}
