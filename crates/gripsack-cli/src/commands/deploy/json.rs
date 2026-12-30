//! Spec: docs/spec/deploy.md
//!
//! The objects `apply` and `rollback` give under `--json`, format 1
//! (docs/spec/cli.md).

use crate::render;
use gripsack_engine::deploy::hooks::Ran;
use gripsack_engine::deploy::{self, Left, RestoredKind};

fn restored_json(items: &[deploy::Restored]) -> String {
    let rows: Vec<String> = items
        .iter()
        .map(|item| match &item.kind {
            RestoredKind::File => format!(
                "{{\"destination\":{},\"kind\":\"file\",\"target\":null}}",
                render::quoted(&item.destination),
            ),
            RestoredKind::Link(target) => format!(
                "{{\"destination\":{},\"kind\":\"link\",\"target\":{}}}",
                render::quoted(&item.destination),
                render::quoted(&target.to_string_lossy()),
            ),
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn drifted_left_json(left: &[Left]) -> String {
    let rows: Vec<String> = left
        .iter()
        .filter_map(|item| match item {
            Left::Drift(dest) => Some(render::quoted(dest)),
            Left::Raced(_) => None,
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn hooks_ran_json(ran: &Ran) -> String {
    let succeeded: Vec<String> = ran.succeeded.iter().map(|n| render::quoted(n)).collect();
    let failed: Vec<String> = ran
        .failed
        .iter()
        .map(|f| {
            format!(
                "{{\"name\":{},\"why\":{}}}",
                render::quoted(&f.name),
                render::quoted(&f.why),
            )
        })
        .collect();
    let blocked: Vec<String> = ran
        .blocked
        .iter()
        .map(|b| {
            format!(
                "{{\"name\":{},\"failed_predecessor\":{}}}",
                render::quoted(&b.name),
                render::quoted(&b.failed_predecessor),
            )
        })
        .collect();
    format!(
        "{{\"succeeded\":[{}],\"failed\":[{}],\"blocked\":[{}]}}",
        succeeded.join(","),
        failed.join(","),
        blocked.join(","),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "renders the flat format-1 `apply` JSON object from its computed pieces"
)]
#[tauten::pure]
pub(super) fn apply_json(
    environment: &str,
    outcome: &str,
    generation: Option<u64>,
    staged: Option<u64>,
    pruned: &[u64],
    restored: &[deploy::Restored],
    left: &[Left],
    ran: &Ran,
) -> String {
    let opt_u64 = |n: Option<u64>| n.map_or_else(|| "null".to_owned(), |v| v.to_string());
    let pruned: Vec<String> = pruned.iter().map(ToString::to_string).collect();
    format!(
        "{{\"format\":1,\"environment\":{},\"outcome\":\"{outcome}\",\"generation\":{},\"staged\":{},\"pruned\":[{}],\"restored\":{},\"drifted\":{},\"hooks\":{}}}",
        render::quoted(environment),
        opt_u64(generation),
        opt_u64(staged),
        pruned.join(","),
        restored_json(restored),
        drifted_left_json(left),
        hooks_ran_json(ran),
    )
}

#[tauten::pure]
pub(super) fn rollback_json(
    generation: Option<u64>,
    restored: &[deploy::Restored],
    left: &[Left],
    ran: &Ran,
) -> String {
    let gen_str = generation.map_or_else(|| "null".to_owned(), |v| v.to_string());
    format!(
        "{{\"format\":1,\"generation\":{gen_str},\"restored\":{},\"drifted\":{},\"hooks\":{}}}",
        restored_json(restored),
        drifted_left_json(left),
        hooks_ran_json(ran),
    )
}
