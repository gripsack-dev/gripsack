//! Spec: docs/spec/machines.md
//!
//! Layers: the order of an environment's layers, the folds over them and the
//! choice of the environment to apply. All pure. Which layer supplies a key
//! is the kernel's `layer::winners` (`MACH-1` to `MACH-3`); `fold` interns the
//! keys for it.

use crate::diag::Spanned;
use crate::model::{EnvValue, FileRule, Hook, Manifest, Map, Tool};
use crate::names::{Destination, EnvName, HookName, ToolName, UrlPrefix, VarName};
use gripsack_kernel::layer::{Claim, winners};

/// The layers of `env`, first to last: the default (`None`), each environment
/// in its `extends` as written, then the environment itself. An environment
/// the file does not have contributes nothing; `resolve` refuses it first.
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

/// Gives each key to the latest layer that has it, as `layer::winners`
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
    let claims: Vec<Claim> = layers
        .iter()
        .enumerate()
        .filter_map(|(layer, (_, map))| Some((id(layer)?, (*map)?)))
        .flat_map(|(layer, map)| {
            let keys = &keys;
            map.keys().filter_map(move |key| {
                Some(Claim {
                    key: id(keys.binary_search(&key).ok()?)?,
                    layer,
                })
            })
        })
        .collect();
    winners(&claims)
        .into_iter()
        .filter_map(|claim| {
            let key = keys.get(usize::try_from(claim.key).ok()?)?;
            let (name, map) = layers.get(usize::try_from(claim.layer).ok()?)?;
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
    let claims: Vec<Claim> = layers
        .iter()
        .enumerate()
        .filter(|(_, (_, stated))| stated.is_some())
        .filter_map(|(layer, _)| {
            Some(Claim {
                key: 0,
                layer: u32::try_from(layer).ok()?,
            })
        })
        .collect();
    let won = winners(&claims);
    let [winner] = won.as_slice() else {
        return None;
    };
    let (layer, stated) = layers.get(usize::try_from(winner.layer).ok()?)?;
    Some(((*stated)?.clone(), layer.clone()))
}
