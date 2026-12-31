//! Spec: docs/spec/authoring.md
//!
//! Span-insensitive equality of two models.

use crate::diag::Spanned;
use crate::model::{
    EnvPart, EnvValue, Environment, FileRule, HookValue, InputSelector, Manifest, Map, Removals,
    Tool,
};
use crate::names::ToolName;
use std::collections::BTreeMap;

#[tauten::pure]
pub(super) fn tools_map_eq(
    expected: &BTreeMap<ToolName, Tool>,
    actual: &Map<ToolName, Spanned<Tool>>,
) -> bool {
    expected.len() == actual.len()
        && expected
            .iter()
            .all(|(k, v)| actual.get(k).is_some_and(|a| &a.value == v))
}

fn spanned_opt_eq<T: PartialEq>(a: Option<&Spanned<T>>, b: Option<&Spanned<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.value == y.value,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

fn spanned_vec_eq<T: PartialEq>(a: &[Spanned<T>], b: &[Spanned<T>]) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.value == y.value)
}

fn env_value_eq(a: &EnvValue, b: &EnvValue) -> bool {
    match (a, b) {
        (EnvValue::Literal(x), EnvValue::Literal(y)) => x == y,
        (EnvValue::UnderHome(x), EnvValue::UnderHome(y)) => x == y,
        (EnvValue::Tool { tool: t1, path: p1 }, EnvValue::Tool { tool: t2, path: p2 }) => {
            t1.value == t2.value && p1 == p2
        }
        (EnvValue::List(l1), EnvValue::List(l2)) => {
            l1.len() == l2.len()
                && l1.iter().zip(l2.iter()).all(|(x, y)| match (x, y) {
                    (EnvPart::Literal(a), EnvPart::Literal(b)) => a == b,
                    (EnvPart::UnderHome(a), EnvPart::UnderHome(b)) => a == b,
                    (
                        EnvPart::Tool { tool: t1, path: p1 },
                        EnvPart::Tool { tool: t2, path: p2 },
                    ) => t1.value == t2.value && p1 == p2,
                    (EnvPart::Literal(_), EnvPart::UnderHome(_) | EnvPart::Tool { .. })
                    | (EnvPart::UnderHome(_), EnvPart::Literal(_) | EnvPart::Tool { .. })
                    | (EnvPart::Tool { .. }, EnvPart::Literal(_) | EnvPart::UnderHome(_)) => false,
                })
        }
        (
            EnvValue::Literal(_),
            EnvValue::UnderHome(_) | EnvValue::Tool { .. } | EnvValue::List(_),
        )
        | (
            EnvValue::UnderHome(_),
            EnvValue::Literal(_) | EnvValue::Tool { .. } | EnvValue::List(_),
        )
        | (
            EnvValue::Tool { .. },
            EnvValue::Literal(_) | EnvValue::UnderHome(_) | EnvValue::List(_),
        )
        | (
            EnvValue::List(_),
            EnvValue::Literal(_) | EnvValue::UnderHome(_) | EnvValue::Tool { .. },
        ) => false,
    }
}

fn file_rule_eq(a: &FileRule, b: &FileRule) -> bool {
    match (a, b) {
        (FileRule::Link(x), FileRule::Link(y)) => x == y,
        (
            FileRule::WholeLink {
                path: p1,
                exclude: e1,
            },
            FileRule::WholeLink {
                path: p2,
                exclude: e2,
            },
        ) => p1 == p2 && e1 == e2,
        (FileRule::Copy(x), FileRule::Copy(y)) => x == y,
        (FileRule::Block(x), FileRule::Block(y)) => x == y,
        (
            FileRule::Tool {
                tool: t1,
                path: p1,
                mode: m1,
                exclude: e1,
            },
            FileRule::Tool {
                tool: t2,
                path: p2,
                mode: m2,
                exclude: e2,
            },
        ) => t1.value == t2.value && p1 == p2 && m1 == m2 && e1 == e2,
        (FileRule::Symlink(x), FileRule::Symlink(y)) => x == y,
        (
            FileRule::Link(_),
            FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::WholeLink { .. },
            FileRule::Link(_)
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Copy(_),
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Block(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Block(_),
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Tool { .. }
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Tool { .. },
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Symlink(_),
        )
        | (
            FileRule::Symlink(_),
            FileRule::Link(_)
            | FileRule::WholeLink { .. }
            | FileRule::Copy(_)
            | FileRule::Block(_)
            | FileRule::Tool { .. },
        ) => false,
    }
}

fn hook_eq(a: &crate::model::Hook, b: &crate::model::Hook) -> bool {
    if a.run != b.run || a.env.len() != b.env.len() || a.inputs.len() != b.inputs.len() {
        return false;
    }
    let env_ok = a.env.iter().all(|(k, v)| {
        b.env.get(k).is_some_and(|w| match (&v.value, &w.value) {
            (HookValue::Literal(x), HookValue::Literal(y)) => env_value_eq(x, y),
            (HookValue::Tool { tool: t1, path: p1 }, HookValue::Tool { tool: t2, path: p2 }) => {
                t1.value == t2.value && p1 == p2
            }
            (HookValue::Destination(d1), HookValue::Destination(d2)) => d1.value == d2.value,
            (HookValue::Literal(_), HookValue::Tool { .. } | HookValue::Destination(_))
            | (HookValue::Tool { .. }, HookValue::Literal(_) | HookValue::Destination(_))
            | (HookValue::Destination(_), HookValue::Literal(_) | HookValue::Tool { .. }) => false,
        })
    });
    let inputs_ok = a
        .inputs
        .iter()
        .zip(b.inputs.iter())
        .all(|(x, y)| match (&x.value, &y.value) {
            (InputSelector::Workspace(g1), InputSelector::Workspace(g2)) => g1 == g2,
            (InputSelector::Destination(g1), InputSelector::Destination(g2)) => g1 == g2,
            (InputSelector::Variable(v1), InputSelector::Variable(v2)) => v1 == v2,
            (
                InputSelector::Tool { tool: t1, path: p1 },
                InputSelector::Tool { tool: t2, path: p2 },
            ) => t1.value == t2.value && p1 == p2,
            (InputSelector::Hook(h1), InputSelector::Hook(h2)) => h1 == h2,
            (
                InputSelector::Workspace(_),
                InputSelector::Destination(_)
                | InputSelector::Variable(_)
                | InputSelector::Tool { .. }
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Destination(_),
                InputSelector::Workspace(_)
                | InputSelector::Variable(_)
                | InputSelector::Tool { .. }
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Variable(_),
                InputSelector::Workspace(_)
                | InputSelector::Destination(_)
                | InputSelector::Tool { .. }
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Tool { .. },
                InputSelector::Workspace(_)
                | InputSelector::Destination(_)
                | InputSelector::Variable(_)
                | InputSelector::Hook(_),
            )
            | (
                InputSelector::Hook(_),
                InputSelector::Workspace(_)
                | InputSelector::Destination(_)
                | InputSelector::Variable(_)
                | InputSelector::Tool { .. },
            ) => false,
        });
    env_ok && inputs_ok
}

fn map_eq_by<K: Ord, V>(
    a: &Map<K, Spanned<V>>,
    b: &Map<K, Spanned<V>>,
    eq: impl Fn(&V, &V) -> bool,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(k, v)| b.get(k).is_some_and(|w| eq(&v.value, &w.value)))
}

#[tauten::pure]
pub(super) fn env_non_tools_eq(a: &Environment, b: &Environment) -> bool {
    spanned_vec_eq(&a.extends, &b.extends)
        && spanned_opt_eq(a.glibc.as_ref(), b.glibc.as_ref())
        && map_eq_by(&a.env, &b.env, env_value_eq)
        && map_eq_by(&a.files, &b.files, file_rule_eq)
        && map_eq_by(&a.hooks, &b.hooks, hook_eq)
        && map_eq_by(&a.mirrors, &b.mirrors, |x, y| x == y)
        && spanned_opt_eq(a.bin.as_ref(), b.bin.as_ref())
        && spanned_vec_eq(&a.activate_in, &b.activate_in)
        && removals_eq(&a.removed, &b.removed)
}

/// The same keys removed, wherever they are written.
fn removals_eq(a: &Removals, b: &Removals) -> bool {
    a.tools.keys().eq(b.tools.keys())
        && a.env.keys().eq(b.env.keys())
        && a.files.keys().eq(b.files.keys())
        && a.hooks.keys().eq(b.hooks.keys())
        && a.mirrors.keys().eq(b.mirrors.keys())
}

#[tauten::pure]
pub(super) fn non_tool_fields_match(a: &Manifest, b: &Manifest) -> bool {
    spanned_opt_eq(a.name(), b.name())
        && a.tool_paths() == b.tool_paths()
        && spanned_opt_eq(a.defaults().libc.as_ref(), b.defaults().libc.as_ref())
        && spanned_opt_eq(a.defaults().glibc.as_ref(), b.defaults().glibc.as_ref())
        && map_eq_by(a.env(), b.env(), env_value_eq)
        && map_eq_by(a.files(), b.files(), file_rule_eq)
        && spanned_vec_eq(a.files_exclude(), b.files_exclude())
        && map_eq_by(a.mirrors(), b.mirrors(), |x, y| x == y)
        && map_eq_by(a.hooks(), b.hooks(), hook_eq)
        && spanned_opt_eq(
            a.home().keep_generations.as_ref(),
            b.home().keep_generations.as_ref(),
        )
        && spanned_vec_eq(&a.home().exclude, &b.home().exclude)
        && spanned_opt_eq(a.home().bin.as_ref(), b.home().bin.as_ref())
}
