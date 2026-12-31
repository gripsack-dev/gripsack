//! Spec: docs/spec/env.md
//!
//! What the layers of an environment say of one variable, folded into one
//! expression (#942). An atom is a number: a literal, a tool's path, a path
//! under the home directory or the caller's value, which only the manifest
//! can tell apart.
//!
//! An expression is a function of the value before it. `compose` is the
//! function that applies `first` and then `second`
//! (`env_expr_compose_meaning`), so layers associate (`env_expr_assoc`), an
//! empty extension is the identity (`env_expr_id`), nothing before an `Unset`
//! or a `Set` is left (`env_expr_unset_clears`), and a later `Extend` lies
//! outside an earlier one (`env_expr_prepend_order`): proofs/Kernel/EnvExpr.lean.

use alloc::vec::Vec;

/// What a layer, or some layers folded, makes of a variable.
pub enum EnvExpr {
    /// These atoms, whatever was there.
    Set(Vec<u32>),
    /// What was there, between these.
    Extend { prepend: Vec<u32>, append: Vec<u32> },
    /// No variable.
    Unset,
}

/// `out` with `atoms` after it.
fn push_all(out: Vec<u32>, atoms: &[u32]) -> Vec<u32> {
    let mut out = out;
    let mut i = 0;
    while i < atoms.len() {
        out.push(atoms[i]);
        i += 1;
    }
    out
}

/// `a`, then `b`.
fn concat(a: &[u32], b: &[u32]) -> Vec<u32> {
    push_all(push_all(Vec::new(), a), b)
}

fn copy(expr: &EnvExpr) -> EnvExpr {
    match expr {
        EnvExpr::Set(atoms) => EnvExpr::Set(push_all(Vec::new(), atoms)),
        EnvExpr::Extend { prepend, append } => EnvExpr::Extend {
            prepend: push_all(Vec::new(), prepend),
            append: push_all(Vec::new(), append),
        },
        EnvExpr::Unset => EnvExpr::Unset,
    }
}

/// `prepend` and `append` around what `first` leaves.
fn extend(first: &EnvExpr, prepend: &[u32], append: &[u32]) -> EnvExpr {
    match first {
        EnvExpr::Set(atoms) => EnvExpr::Set(concat(&concat(prepend, atoms), append)),
        EnvExpr::Extend {
            prepend: inner_prepend,
            append: inner_append,
        } => EnvExpr::Extend {
            prepend: concat(prepend, inner_prepend),
            append: concat(inner_append, append),
        },
        EnvExpr::Unset => {
            let atoms = concat(prepend, append);
            if atoms.is_empty() {
                EnvExpr::Unset
            } else {
                EnvExpr::Set(atoms)
            }
        }
    }
}

/// `first`, then `second` of a later layer.
pub fn compose(first: &EnvExpr, second: &EnvExpr) -> EnvExpr {
    match second {
        EnvExpr::Set(_) | EnvExpr::Unset => copy(second),
        EnvExpr::Extend { prepend, append } => extend(first, prepend, append),
    }
}

/// What the layers make of a variable, first to last.
pub fn compose_env(layers: &[EnvExpr]) -> EnvExpr {
    let mut out = EnvExpr::Extend {
        prepend: Vec::new(),
        append: Vec::new(),
    };
    let mut i = 0;
    while i < layers.len() {
        out = compose(&out, &layers[i]);
        i += 1;
    }
    out
}
