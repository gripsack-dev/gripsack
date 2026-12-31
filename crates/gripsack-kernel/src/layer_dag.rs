//! Spec: docs/spec/machines.md
//!
//! The order of an environment's layers when `extends` is any graph without
//! a cycle (#941). An environment is a number below `count`; `edges` holds
//! `(environment, layer it extends)` in the order the file gives them.
//!
//! The walk goes depth first: a layer is placed once everything it extends
//! is placed, and where two paths lead to one layer the first one places it.
//! With no nesting that is the list as written, as in 1.x.
//!
//! Proved (proofs/Kernel/LayerDag.lean): `linearize` is total; what it
//! returns has no layer twice (`layer_dag_unique`), every layer after all it
//! extends (`layer_dag_topological`) and `target` last; a reachable cycle is
//! refused (`layer_dag_rejects_cycles`), a refusal shows a real one
//! (`linearize_spec`), and one level of `extends` gives the list as
//! written (`layer_dag_depth1_compat`).

use alloc::vec::Vec;

/// Why the layers of an environment have no order.
pub enum DagError {
    /// `target` or an end of an edge is not below `count`.
    Unknown,
    /// A walk along `extends` from `target`, whose last environment extends
    /// `back_to`, which is on it.
    Cycle { path: Vec<u32>, back_to: u32 },
}

/// Whether `id` is in `ids`.
fn contains(ids: &[u32], id: u32) -> bool {
    let mut i = 0;
    while i < ids.len() {
        if ids[i] == id {
            return true;
        }
        i += 1;
    }
    false
}

fn in_range(count: usize, edges: &[(u32, u32)]) -> bool {
    let mut i = 0;
    while i < edges.len() {
        let (from, to) = edges[i];
        if (from as usize) >= count || (to as usize) >= count {
            return false;
        }
        i += 1;
    }
    true
}

/// The first layer `node` extends that is not in `placed`.
fn next_layer(edges: &[(u32, u32)], node: u32, placed: &[u32]) -> Option<u32> {
    let mut i = 0;
    while i < edges.len() {
        let (from, to) = edges[i];
        if from == node && !contains(placed, to) {
            return Some(to);
        }
        i += 1;
    }
    None
}

/// `ids` without its last element.
fn without_last(ids: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut i = 1;
    while i < ids.len() {
        out.push(ids[i - 1]);
        i += 1;
    }
    out
}

/// The layers of `target`, first to last, `target` itself the last.
pub fn linearize(count: usize, edges: &[(u32, u32)], target: u32) -> Result<Vec<u32>, DagError> {
    if (target as usize) >= count || !in_range(count, edges) {
        return Err(DagError::Unknown);
    }
    let mut placed: Vec<u32> = Vec::new();
    // From `target` down to the layer being placed, each extending the next.
    let mut path: Vec<u32> = Vec::new();
    path.push(target);
    while !path.is_empty() {
        let node = path[path.len() - 1];
        match next_layer(edges, node, &placed) {
            Some(layer) => {
                if contains(&path, layer) {
                    return Err(DagError::Cycle {
                        path,
                        back_to: layer,
                    });
                }
                path.push(layer);
            }
            None => {
                placed.push(node);
                path = without_last(&path);
            }
        }
    }
    Ok(placed)
}
