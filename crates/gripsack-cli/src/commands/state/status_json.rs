//! Spec: docs/spec/deploy.md
//!
//! The object `status` gives under `--json`, format 1.

use super::env_name;
use super::home::{HomeDetails, HomeSummary, StatusDrift, StatusForeign};
use super::kept::kept_record_json;
use super::lock::{LockSummary, lock_action_word, pin_json};
use super::status::View;
use crate::render;
use gripsack_engine::deploy::Phase;
use std::path::Path;

#[tauten::pure]
pub(super) fn status_json(view: &View) -> String {
    let (gen_num, gen_env, made) = generation_json(view);
    let pending = match view.overview.as_ref().map(|o| o.phase) {
        Some(Phase::Converging { from, to }) => format!("{{\"from\":{from},\"to\":{to}}}"),
        _ => "null".to_owned(),
    };
    let lock_json = lock_json(&view.lock);
    let pin_rows: Vec<String> = view.pins.iter().map(pin_json).collect();
    let home_json = home_json(view.home.as_ref());
    let details = view.home.as_ref().and_then(HomeSummary::details);
    let drifted_rows = rows(details, |d: &HomeDetails| {
        d.drifted.iter().map(drifted_json).collect()
    });
    let foreign_rows = rows(details, |d: &HomeDetails| {
        d.foreign.iter().map(foreign_json).collect()
    });
    let best_effort_rows = rows(details, |d: &HomeDetails| {
        d.best_effort
            .iter()
            .map(|dest| render::quoted(dest))
            .collect()
    });
    let kept_rows: Vec<String> = match &view.overview {
        Some(overview) => view
            .records()
            .iter()
            .map(|r| kept_record_json(r, &overview.path, &view.retained.captured, true))
            .collect(),
        None => Vec::new(),
    };
    let retained_rows: Vec<String> = view
        .retained
        .other
        .iter()
        .map(|(path, detail)| retained_json(path, detail))
        .collect();
    format!(
        "{{\"format\":1,\"generation\":{gen_num},\"environment\":{gen_env},\"made\":{made},\"pending\":{pending},\"lock\":{lock_json},\"pins\":[{}],\"home\":{home_json},\"drifted\":[{}],\"foreign\":[{}],\"best_effort\":[{}],\"kept\":[{}],\"retained\":[{}]}}",
        pin_rows.join(","),
        drifted_rows.join(","),
        foreign_rows.join(","),
        best_effort_rows.join(","),
        kept_rows.join(","),
        retained_rows.join(","),
    )
}

/// The `generation`, `environment` and `made` members.
fn generation_json(view: &View) -> (String, String, String) {
    let overview = view.overview.as_ref();
    match overview.and_then(|overview| overview.current.as_ref()) {
        Some((number, generation)) => (
            number.to_string(),
            render::quoted(env_name(generation.env.as_deref())),
            overview
                .and_then(|o| o.current_made)
                .map_or_else(|| "null".to_owned(), |t| t.to_string()),
        ),
        None => ("null".to_owned(), "null".to_owned(), "null".to_owned()),
    }
}

fn lock_json(lock: &LockSummary) -> String {
    match lock {
        LockSummary::None => "{\"state\":\"none\",\"pending\":[]}".to_owned(),
        LockSummary::Unreadable => "{\"state\":\"unreadable\",\"pending\":[]}".to_owned(),
        LockSummary::Settled => "{\"state\":\"settled\",\"pending\":[]}".to_owned(),
        LockSummary::Pending(items) => {
            let rows: Vec<String> = items
                .iter()
                .map(|(name, action)| {
                    format!(
                        "{{\"name\":{},\"action\":\"{}\"}}",
                        render::quoted(name),
                        lock_action_word(action),
                    )
                })
                .collect();
            format!("{{\"state\":\"pending\",\"pending\":[{}]}}", rows.join(","))
        }
    }
}

fn home_json(home: Option<&HomeSummary>) -> String {
    match home {
        None => "null".to_owned(),
        Some(HomeSummary::Unreadable) => {
            "{\"state\":\"unreadable\",\"new_generation\":false,\"pending\":false,\"changed\":0,\"hooks\":0}".to_owned()
        }
        Some(HomeSummary::Settled { .. }) => {
            "{\"state\":\"settled\",\"new_generation\":false,\"pending\":false,\"changed\":0,\"hooks\":0}".to_owned()
        }
        Some(HomeSummary::Changes {
            new_generation,
            pending,
            changed,
            hooks,
            ..
        }) => format!(
            "{{\"state\":\"changes\",\"new_generation\":{new_generation},\"pending\":{pending},\"changed\":{changed},\"hooks\":{hooks}}}"
        ),
    }
}

/// The rows of one list of the details; none without a planned home.
fn rows(
    details: Option<&HomeDetails>,
    each: impl FnOnce(&HomeDetails) -> Vec<String>,
) -> Vec<String> {
    details.map(each).unwrap_or_default()
}

fn remedies_json(remedies: Vec<String>) -> String {
    let quoted: Vec<String> = remedies.iter().map(|r| render::quoted(r)).collect();
    quoted.join(",")
}

fn drifted_json(item: &StatusDrift) -> String {
    let remedies = remedies_json(item.remedies());
    let source = item
        .source
        .as_ref()
        .map(|p| render::quoted(&p.to_string_lossy()))
        .unwrap_or_else(|| "null".to_owned());
    format!(
        "{{\"destination\":{},\"mode\":{},\"link_replaced_by_file\":{},\"source\":{source},\"remedies\":[{}]}}",
        render::quoted(&item.destination),
        render::quoted(item.mode.word()),
        item.link_replaced_by_file,
        remedies,
    )
}

fn foreign_json(item: &StatusForeign) -> String {
    format!(
        "{{\"destination\":{},\"mode\":{},\"remedies\":[{}]}}",
        render::quoted(&item.destination),
        render::quoted(item.mode.word()),
        remedies_json(item.remedies()),
    )
}

fn retained_json(path: &Path, detail: &str) -> String {
    format!(
        "{{\"path\":{},\"detail\":{}}}",
        render::quoted(&path.to_string_lossy()),
        render::quoted(detail),
    )
}
