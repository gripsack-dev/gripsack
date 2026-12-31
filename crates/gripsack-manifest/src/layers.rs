//! Spec: docs/spec/machines.md
//!
//! Layers: the order of an environment's layers, the folds over them and the
//! choice of the environment to apply. All pure. The order is the kernel's
//! `layer_dag::linearize` (#941); which layer supplies a key is its
//! `overlay::resolve_layers` (`MACH-1` to `MACH-3`, #840), for which `fold`
//! interns the keys.

use crate::diag::{Span, Spanned};
use crate::model::{Declaration, EnvExpr, FileRule, Hook, Manifest, Map, Tool};
use crate::names::{Destination, EnvName, HookName, ToolName, UrlPrefix, VarName, Version};
use crate::value;
use gripsack_kernel::layer_dag::{DagError, linearize};
use gripsack_kernel::overlay::{EntryKind, Mask, OverlayClaim, resolve_layers};
use std::collections::BTreeMap;

/// The layers of `env`, first to last: the default (`None`), then every
/// environment it extends, each after those it extends itself, then `env`.
/// Of two paths to one layer the first counts, so one level of `extends` is
/// the list as written. An environment the file does not have contributes
/// nothing; `resolve` refuses it first.
#[tauten::pure]
pub fn order(m: &Manifest, env: Option<&EnvName>) -> Vec<Option<EnvName>> {
    let mut layers = vec![None];
    if let Some(name) = env {
        let names: Vec<&EnvName> = m.environments().keys().collect();
        let graph: Vec<(&str, Vec<&str>)> = m
            .environments()
            .iter()
            .map(|(name, e)| {
                let extends = e.extends.iter().map(|layer| layer.value.as_str());
                (name.as_str(), extends.collect())
            })
            .collect();
        match linear(&graph, name.as_str()) {
            Ok(found) => layers.extend(
                found
                    .into_iter()
                    .filter_map(|index| names.get(index).map(|name| Some((*name).clone()))),
            ),
            // Not of the file, or in a cycle the reader refuses.
            Err(_) => layers.push(Some(name.clone())),
        }
    }
    layers
}

/// The layers of `target` as positions in `graph`, which holds each
/// environment with what it extends, ascending by name; a name that is not in
/// the graph is left out.
///
/// # Errors
///
/// The cycle `target` reaches, each environment extending the next and the
/// last the first. Empty when `target` is not in the graph.
#[tauten::pure]
pub(crate) fn linear(graph: &[(&str, Vec<&str>)], target: &str) -> Result<Vec<usize>, Vec<usize>> {
    let id = |name: &str| {
        let index = graph
            .binary_search_by(|(other, _)| (*other).cmp(name))
            .ok()?;
        u32::try_from(index).ok()
    };
    let edges: Vec<(u32, u32)> = graph
        .iter()
        .flat_map(|(name, extends)| {
            extends
                .iter()
                .filter_map(|layer| Some((id(name)?, id(layer)?)))
        })
        .collect();
    let positions = |ids: Vec<u32>| -> Vec<usize> {
        ids.into_iter()
            .filter_map(|id| usize::try_from(id).ok())
            .collect()
    };
    let Some(target) = id(target) else {
        return Err(Vec::new());
    };
    match linearize(graph.len(), &edges, target) {
        Ok(order) => Ok(positions(order)),
        Err(DagError::Unknown) => Err(Vec::new()),
        Err(DagError::Cycle { path, back_to }) => Err(positions(
            path.into_iter().skip_while(|id| *id != back_to).collect(),
        )),
    }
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

/// One of the tables of a layer, with the keys the layer takes away.
type Table<'m, K, V> = (&'m Map<K, V>, Option<&'m Map<K, Span>>);

/// The layers of an environment in order, each with one of its tables, when
/// the file has that layer.
type Layers<'m, K, V> = Vec<(Option<EnvName>, Option<Table<'m, K, V>>)>;

/// Gives each key to the latest layer that has it, unless a later one takes
/// it away, as `overlay::resolve_layers` decides. Ascending by key.
fn fold<'m, K: Ord, V>(layers: Layers<'m, K, V>) -> Vec<Supplied<'m, K, V>> {
    let mut keys: Vec<&K> = layers
        .iter()
        .filter_map(|(_, table)| *table)
        .flat_map(|(map, _)| map.keys())
        .collect();
    keys.sort();
    keys.dedup();
    let id = |index: usize| u32::try_from(index).ok();
    let mut claims: Vec<OverlayClaim> = Vec::new();
    let mut masks: Vec<Mask> = Vec::new();
    for (layer, (_, table)) in layers.iter().enumerate() {
        let (Some(layer), Some((map, removed))) = (id(layer), *table) else {
            continue;
        };
        let key_id = |key: &K| id(keys.binary_search(&key).ok()?);
        claims.extend(map.keys().filter_map(key_id).map(|key| OverlayClaim {
            path: vec![key],
            case_key: vec![key],
            layer,
            kind: EntryKind::Scalar,
            payload: key,
        }));
        let removed = removed.into_iter().flat_map(Map::keys);
        masks.extend(removed.filter_map(key_id).map(|key| Mask {
            case_key: vec![key],
            layer,
        }));
    }
    claims.sort_by(|a, b| {
        a.case_key
            .cmp(&b.case_key)
            .then_with(|| a.layer.cmp(&b.layer))
    });
    let Ok(won) = resolve_layers(&claims, &masks) else {
        return Vec::new();
    };
    won.into_iter()
        .filter_map(|entry| {
            let key = keys.get(usize::try_from(entry.payload).ok()?)?;
            let (name, table) = layers.get(usize::try_from(entry.layer).ok()?)?;
            let (key, value) = (*table)?.0.get_key_value(key)?;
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
    part: impl Fn(&'m Manifest, Option<&EnvName>) -> Option<Table<'m, K, V>>,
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

/// A destination a layer removes, with all below it.
pub(crate) struct RemovedFile<'m> {
    pub(crate) destination: &'m Destination,
    pub(crate) span: Span,
    folded: String,
}

impl RemovedFile<'_> {
    /// Whether the destination spelled `folded` in one case is it or lies below it.
    pub(crate) fn covers(&self, folded: &str) -> bool {
        folded
            .strip_prefix(self.folded.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

/// The destinations one layer removes: none for the default.
pub(crate) fn removed_files<'m>(m: &'m Manifest, layer: Option<&EnvName>) -> Vec<RemovedFile<'m>> {
    layer
        .and_then(|name| m.environments().get(name))
        .into_iter()
        .flat_map(|e| e.removed.files.iter())
        .map(|(destination, span)| RemovedFile {
            destination,
            span: *span,
            folded: destination.folded(),
        })
        .collect()
}

/// Every layer that comes before the environment `layer` in an environment
/// of the file: what `layer` can remove from.
pub(crate) fn before(m: &Manifest, layer: &EnvName) -> Vec<Option<EnvName>> {
    let mut found = Vec::new();
    for env in m.environments().keys() {
        let order = order(m, Some(env));
        let at = order.iter().position(|other| other.as_ref() == Some(layer));
        found.extend(order.into_iter().take(at.unwrap_or(0)));
    }
    found.sort();
    found.dedup();
    found
}

/// The tools of `env`: of one name, the declaration of the latest layer.
#[tauten::pure]
pub fn tools<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, ToolName, Spanned<Tool>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some((m.tools(), None)),
        Some(name) => {
            let e = m.environments().get(name)?;
            Some((&e.tools, Some(&e.removed.tools)))
        }
    }))
}

impl<'m> Supplied<'m, ToolName, Spanned<Tool>> {
    /// The declaration that supplies the tool.
    pub fn declaration(&self) -> Declaration<'_> {
        Declaration {
            layer: self.layer.as_ref(),
            name: self.key,
            tool: self.value,
        }
    }
}

/// One variable of an environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable<'m> {
    /// Its name.
    pub name: &'m VarName,
    /// What the layers make of it, together.
    pub value: EnvExpr,
    /// The last layer that says something of it; `None` is the default.
    pub layer: Option<EnvName>,
}

/// The variables of `env`, ascending by name: each is what `value::fold`
/// makes of the layers that name it, where a later one may set, extend,
/// unset or remove what is there.
pub fn variables<'m>(m: &'m Manifest, env: Option<&EnvName>) -> Vec<Variable<'m>> {
    let layers = tables(m, env, |m, layer| match layer {
        None => Some((m.env(), None)),
        Some(name) => {
            let e = m.environments().get(name)?;
            Some((&e.env, Some(&e.removed.env)))
        }
    });
    let mut said: BTreeMap<&'m VarName, Saying<'m>> = BTreeMap::new();
    for (layer, table) in layers {
        let Some((map, removed)) = table else {
            continue;
        };
        for name in removed.into_iter().flat_map(Map::keys) {
            said.entry(name).or_default().0.push(None);
        }
        for (name, value) in map.iter() {
            let (values, last) = said.entry(name).or_default();
            values.push(Some(&value.value));
            last.clone_from(&layer);
        }
    }
    said.into_iter()
        .filter_map(|(name, (values, layer))| {
            let value = value::fold(values)?;
            Some(Variable { name, value, layer })
        })
        .collect()
}

/// What the layers say of one variable, first to last, `None` for a removal;
/// and the last that gives it a value.
type Saying<'m> = (Vec<Option<&'m EnvExpr>>, Option<EnvName>);

/// The hooks of `env`: the later layer wins.
pub fn hooks<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, HookName, Spanned<Hook>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some((m.hooks(), None)),
        Some(name) => {
            let e = m.environments().get(name)?;
            Some((&e.hooks, Some(&e.removed.hooks)))
        }
    }))
}

/// The download mirrors of `env`, by upstream prefix: the later layer wins.
pub fn mirrors<'m>(
    m: &'m Manifest,
    env: Option<&EnvName>,
) -> Vec<Supplied<'m, UrlPrefix, Spanned<UrlPrefix>>> {
    fold(tables(m, env, |m, layer| match layer {
        None => Some((m.mirrors(), None)),
        Some(name) => {
            let e = m.environments().get(name)?;
            Some((&e.mirrors, Some(&e.removed.mirrors)))
        }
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
    let Ok(won) = resolve_layers(&claims, &[]) else {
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

/// The glibc a declaration is held to (#632): its own `glibc`; else the least
/// glibc of the environments that contain it, `default` first and then by
/// name, the first of equals winning; else `None`, which is the locking
/// machine's. An environment contains a declaration when its layer is the one
/// that supplies the tool there. Pure: no host fact enters it, so `check` gives the
/// same answer on every machine.
pub fn stated_glibc(m: &Manifest, declaration: &Declaration<'_>) -> Option<Stated> {
    if let Some(own) = declaration.tool.value.glibc {
        return Some(Stated {
            version: own,
            bound: Bound::Tool,
        });
    }
    let environments = std::iter::once(None).chain(m.environments().keys().map(Some));
    let mut least: Option<Stated> = None;
    for env in environments {
        if !tools(m, env)
            .iter()
            .any(|supplied| supplied.declaration().is(declaration))
        {
            continue;
        }
        if let Some(glibc) = environment_glibc(m, env) {
            least = lesser(least, glibc);
        }
    }
    least
}

/// The lesser of two stated glibc, the first of equals.
pub(crate) fn lesser(held: Option<Stated>, other: Stated) -> Option<Stated> {
    match held {
        Some(held) if held.version <= other.version => Some(held),
        Some(_) | None => Some(other),
    }
}
