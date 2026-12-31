//! Spec: docs/spec/machines.md
//!
//! Overlay and conflict calculus (#840): one pure finite-map overlay and
//! path-tree conflict algebra over interned component IDs. Environment
//! layers (`Scalar`), `home/` and `home.NAME/` trees (`TreeLeaf`), `[files]`
//! rules (`FileRule`), environment command namespaces (`Command`), and
//! multi-part `url:` assemblies (`Part`) all lower into `resolve_overlay`.
//!
//! Proved (proofs/Kernel/Overlay.lean): `resolve_overlay` is total
//! (`overlay_total`), invariant under any permutation of its input
//! (`overlay_order_independent`), selects the highest layer per claimed key
//! without dropping any key (`overlay_latest_wins`), produces pairwise
//! distinct, prefix-free `case_key`s (`overlay_prefix_free`), and refuses
//! every same-layer clash, case-folding clash, strict prefix containment,
//! unique-kind collision, and hidden `TreeLeaf` (`overlay_complete_refusal`).
//!
//! A layer may also take away what earlier layers gave (#941): a `Mask` clears
//! every claim at or below its path from a layer before its own (`unmask`).
//! With that, layers form a monoid: folding some of them first changes nothing
//! (`overlay_monoid_assoc`), a layer without claims or masks is the identity
//! (`overlay_monoid_id`), a mask clears what is before it
//! (`overlay_mask_clears_prior`) and a claim after it stands
//! (`overlay_reput_after_mask`).

use alloc::vec::Vec;

/// What kind of entry a claim introduces into an overlay namespace.
pub enum EntryKind {
    /// A leaf discovered from a workspace `home/` or `home.NAME/` tree.
    TreeLeaf,
    /// An explicit `[files]` rule (`copy`, `link`, `block`, `target`, or whole-dir link).
    FileRule { whole_dir: bool },
    /// A public command exposed in an environment's command namespace (`#511`, `ENV-2`).
    Command,
    /// A part of a multi-part `url:` tool (`#633`, `TREE-6..8`).
    Part,
    /// A scalar keyed setting (environment variable, hook declaration, download mirror, tool, bin).
    Scalar,
}

/// One claim submitted to `resolve_overlay`.
pub struct OverlayClaim {
    /// Interned exact path components (a 1-element vector for `Scalar` and `Command`).
    pub path: Vec<u32>,
    /// Interned ASCII-case-folded component IDs (identical to `path` when case-exact).
    pub case_key: Vec<u32>,
    /// Layer ordinal: `0` is defaults, `1..` is `extends`, max is the target environment.
    pub layer: u32,
    /// Kind of entry this claim represents.
    pub kind: EntryKind,
    /// Caller-owned handle into Ring 1's span/value table.
    pub payload: u32,
}

/// Why an overlay cannot be resolved cleanly.
pub enum OverlayError {
    /// Two claims clash on `case_key` (case-folding mismatch, same-layer collision,
    /// non-overridable kind collision, or strict prefix containment).
    PathClash { first: u32, second: u32 },
    /// A `TreeLeaf` is shadowed by a `FileRule` at the same path (without a strictly
    /// later `FileRule` override) or under an ancestor `FileRule { whole_dir: true }`.
    HiddenLeaf { leaf: u32, rule: u32 },
}

/// One winning entry in the canonical resolved overlay, sorted ascending by `case_key`.
pub struct ResolvedEntry {
    pub path: Vec<u32>,
    pub case_key: Vec<u32>,
    pub layer: u32,
    pub kind: EntryKind,
    pub payload: u32,
}

/// `{ remove = true }` in one layer: a tombstone for what lies at or below
/// `case_key` in every earlier layer.
pub struct Mask {
    /// As `OverlayClaim::case_key`: one component for a scalar key.
    pub case_key: Vec<u32>,
    pub layer: u32,
}

/// Element-wise equality on interned ID paths.
pub fn same_ids(a: &[u32], b: &[u32]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Strict lexicographic order on interned ID paths.
pub fn lt_ids(a: &[u32], b: &[u32]) -> bool {
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

/// Whether `a` is a strict prefix of `b`: `a.len() < b.len()` and `a` matches
/// the leading components of `b`.
pub fn strict_prefix(a: &[u32], b: &[u32]) -> bool {
    if a.len() >= b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Copy a slice of interned IDs into a freshly allocated `Vec<u32>`.
fn clone_ids(src: &[u32]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < src.len() {
        out.push(src[i]);
        i += 1;
    }
    out
}

/// Explicit copy of `EntryKind` without trait impls inside the translated module.
fn copy_kind(kind: &EntryKind) -> EntryKind {
    match kind {
        EntryKind::TreeLeaf => EntryKind::TreeLeaf,
        EntryKind::FileRule { whole_dir } => EntryKind::FileRule {
            whole_dir: *whole_dir,
        },
        EntryKind::Command => EntryKind::Command,
        EntryKind::Part => EntryKind::Part,
        EntryKind::Scalar => EntryKind::Scalar,
    }
}

/// Whether two `EntryKind` values are equal.
pub fn same_kind(a: &EntryKind, b: &EntryKind) -> bool {
    match a {
        EntryKind::TreeLeaf => match b {
            EntryKind::TreeLeaf => true,
            EntryKind::FileRule { .. }
            | EntryKind::Command
            | EntryKind::Part
            | EntryKind::Scalar => false,
        },
        EntryKind::FileRule { whole_dir: wa } => match b {
            EntryKind::FileRule { whole_dir: wb } => *wa == *wb,
            EntryKind::TreeLeaf | EntryKind::Command | EntryKind::Part | EntryKind::Scalar => false,
        },
        EntryKind::Command => match b {
            EntryKind::Command => true,
            EntryKind::TreeLeaf
            | EntryKind::FileRule { .. }
            | EntryKind::Part
            | EntryKind::Scalar => false,
        },
        EntryKind::Part => match b {
            EntryKind::Part => true,
            EntryKind::TreeLeaf
            | EntryKind::FileRule { .. }
            | EntryKind::Command
            | EntryKind::Scalar => false,
        },
        EntryKind::Scalar => match b {
            EntryKind::Scalar => true,
            EntryKind::TreeLeaf
            | EntryKind::FileRule { .. }
            | EntryKind::Command
            | EntryKind::Part => false,
        },
    }
}

fn is_tree_leaf(kind: &EntryKind) -> bool {
    match kind {
        EntryKind::TreeLeaf => true,
        EntryKind::FileRule { .. } | EntryKind::Command | EntryKind::Part | EntryKind::Scalar => {
            false
        }
    }
}

fn is_file_rule(kind: &EntryKind) -> bool {
    match kind {
        EntryKind::FileRule { .. } => true,
        EntryKind::TreeLeaf | EntryKind::Command | EntryKind::Part | EntryKind::Scalar => false,
    }
}

fn is_whole_dir_rule(kind: &EntryKind) -> bool {
    match kind {
        EntryKind::FileRule { whole_dir } => *whole_dir,
        EntryKind::TreeLeaf | EntryKind::Command | EntryKind::Part | EntryKind::Scalar => false,
    }
}

fn is_scalar(kind: &EntryKind) -> bool {
    match kind {
        EntryKind::Scalar => true,
        EntryKind::TreeLeaf | EntryKind::FileRule { .. } | EntryKind::Command | EntryKind::Part => {
            false
        }
    }
}

fn is_unique_kind(kind: &EntryKind) -> bool {
    match kind {
        EntryKind::Command | EntryKind::Part => true,
        EntryKind::TreeLeaf | EntryKind::FileRule { .. } | EntryKind::Scalar => false,
    }
}

fn to_entry(claim: &OverlayClaim) -> ResolvedEntry {
    ResolvedEntry {
        path: clone_ids(&claim.path),
        case_key: clone_ids(&claim.case_key),
        layer: claim.layer,
        kind: copy_kind(&claim.kind),
        payload: claim.payload,
    }
}

fn clone_entry(entry: &ResolvedEntry) -> ResolvedEntry {
    ResolvedEntry {
        path: clone_ids(&entry.path),
        case_key: clone_ids(&entry.case_key),
        layer: entry.layer,
        kind: copy_kind(&entry.kind),
        payload: entry.payload,
    }
}

/// Symmetric pairwise conflict check for two claims sharing the same `case_key`.
fn same_key_conflict(a: &OverlayClaim, b: &OverlayClaim) -> Option<OverlayError> {
    if !same_ids(&a.path, &b.path) {
        return Some(OverlayError::PathClash {
            first: a.payload,
            second: b.payload,
        });
    }
    if is_unique_kind(&a.kind) || is_unique_kind(&b.kind) {
        return Some(OverlayError::PathClash {
            first: a.payload,
            second: b.payload,
        });
    }
    if is_scalar(&a.kind) != is_scalar(&b.kind) {
        return Some(OverlayError::PathClash {
            first: a.payload,
            second: b.payload,
        });
    }
    if a.layer == b.layer {
        if is_tree_leaf(&a.kind) && is_file_rule(&b.kind) {
            return Some(OverlayError::HiddenLeaf {
                leaf: a.payload,
                rule: b.payload,
            });
        }
        if is_file_rule(&a.kind) && is_tree_leaf(&b.kind) {
            return Some(OverlayError::HiddenLeaf {
                leaf: b.payload,
                rule: a.payload,
            });
        }
        return Some(OverlayError::PathClash {
            first: a.payload,
            second: b.payload,
        });
    }
    None
}

/// Check `claims[i]` against every later claim `claims[j]` (`j > i`) with the same `case_key`.
fn check_same_key_after(claims: &[OverlayClaim], i: usize) -> Option<OverlayError> {
    let mut j = i + 1;
    while j < claims.len() {
        if same_ids(&claims[i].case_key, &claims[j].case_key)
            && let Some(err) = same_key_conflict(&claims[i], &claims[j])
        {
            return Some(err);
        }
        j += 1;
    }
    None
}

/// Step 1: reject any pairwise conflict among claims sharing a `case_key`.
fn check_same_key_conflicts(claims: &[OverlayClaim]) -> Option<OverlayError> {
    if claims.len() < 2 {
        return None;
    }
    let limit = claims.len() - 1;
    let mut i = 0;
    while i < limit {
        if let Some(err) = check_same_key_after(claims, i) {
            return Some(err);
        }
        i += 1;
    }
    None
}

/// Of a held winner and an incoming claim on the same `case_key`, the one
/// from the greater layer.
fn later_entry(held: &ResolvedEntry, claim: &OverlayClaim) -> ResolvedEntry {
    if held.layer < claim.layer {
        to_entry(claim)
    } else {
        clone_entry(held)
    }
}

/// Insert `claim` into `won` (sorted strictly ascending by `case_key`),
/// keeping the greater `layer` when `case_key` is already present.
fn place_winner(won: &[ResolvedEntry], claim: &OverlayClaim) -> Vec<ResolvedEntry> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < won.len() {
        if !lt_ids(&won[i].case_key, &claim.case_key) {
            break;
        }
        out.push(clone_entry(&won[i]));
        i += 1;
    }
    let matched = if i < won.len() {
        same_ids(&won[i].case_key, &claim.case_key)
    } else {
        false
    };
    if matched {
        out.push(later_entry(&won[i], claim));
        i += 1;
    } else {
        out.push(to_entry(claim));
    }
    while i < won.len() {
        out.push(clone_entry(&won[i]));
        i += 1;
    }
    out
}

/// Step 2: fold `claims` into one winner per distinct `case_key`, sorted strictly
/// ascending by `case_key`.
fn collect_winners(claims: &[OverlayClaim]) -> Vec<ResolvedEntry> {
    let mut won: Vec<ResolvedEntry> = Vec::new();
    let mut i = 0;
    while i < claims.len() {
        won = place_winner(&won, &claims[i]);
        i += 1;
    }
    won
}

/// Find a `FileRule` claim in `claims` sharing `case_key`, if any.
fn find_file_rule_for_key(claims: &[OverlayClaim], case_key: &[u32]) -> Option<u32> {
    let mut j = 0;
    while j < claims.len() {
        if same_ids(&claims[j].case_key, case_key) && is_file_rule(&claims[j].kind) {
            return Some(claims[j].payload);
        }
        j += 1;
    }
    None
}

/// Step 3: reject any winning `TreeLeaf` whose `case_key` also has a `FileRule`
/// (which necessarily lies in an earlier layer once Step 1 has passed).
fn check_hidden_winners(
    winners: &[ResolvedEntry],
    claims: &[OverlayClaim],
) -> Option<OverlayError> {
    let mut i = 0;
    while i < winners.len() {
        if is_tree_leaf(&winners[i].kind)
            && let Some(rule) = find_file_rule_for_key(claims, &winners[i].case_key)
        {
            return Some(OverlayError::HiddenLeaf {
                leaf: winners[i].payload,
                rule,
            });
        }
        i += 1;
    }
    None
}

/// Step 4: reject any strict prefix containment among the `case_key`-sorted winners.
/// Because `winners` is strictly ascending under `lt_ids`, any strict prefix
/// pair witnesses an adjacent strict prefix pair.
fn check_prefixes(winners: &[ResolvedEntry]) -> Option<OverlayError> {
    if winners.len() < 2 {
        return None;
    }
    let limit = winners.len() - 1;
    let mut i = 0;
    while i < limit {
        let next = i + 1;
        if strict_prefix(&winners[i].case_key, &winners[next].case_key) {
            if is_whole_dir_rule(&winners[i].kind) && is_tree_leaf(&winners[next].kind) {
                return Some(OverlayError::HiddenLeaf {
                    leaf: winners[next].payload,
                    rule: winners[i].payload,
                });
            }
            return Some(OverlayError::PathClash {
                first: winners[i].payload,
                second: winners[next].payload,
            });
        }
        i = next;
    }
    None
}

/// Resolve `claims` into a canonical, prefix-free, order-independent overlay.
pub fn resolve_overlay(claims: &[OverlayClaim]) -> Result<Vec<ResolvedEntry>, OverlayError> {
    if let Some(err) = check_same_key_conflicts(claims) {
        return Err(err);
    }
    let winners = collect_winners(claims);
    if let Some(err) = check_hidden_winners(&winners, claims) {
        return Err(err);
    }
    if let Some(err) = check_prefixes(&winners) {
        return Err(err);
    }
    Ok(winners)
}

/// Whether `claims` is sorted non-decreasing by `case_key` under `lt_ids` (`#863`).
pub fn is_sorted_by_key(claims: &[OverlayClaim]) -> bool {
    let mut i = 1;
    while i < claims.len() {
        if lt_ids(&claims[i].case_key, &claims[i - 1].case_key) {
            return false;
        }
        i += 1;
    }
    true
}

/// End index (exclusive) of the contiguous run of claims sharing `claims[start].case_key`.
fn group_end(claims: &[OverlayClaim], start: usize) -> usize {
    let mut end = start + 1;
    while end < claims.len() && same_ids(&claims[start].case_key, &claims[end].case_key) {
        end += 1;
    }
    end
}

/// Check `claims[i]` against later claims in the same `case_key` group
/// when `claims` is sorted non-decreasing by `case_key` (`#863`).
fn check_sorted_same_key_after(claims: &[OverlayClaim], i: usize) -> Option<OverlayError> {
    let mut j = i + 1;
    while j < claims.len() && same_ids(&claims[i].case_key, &claims[j].case_key) {
        if let Some(err) = same_key_conflict(&claims[i], &claims[j]) {
            return Some(err);
        }
        j += 1;
    }
    None
}

/// Step 1 (sorted fast path): reject any pairwise conflict among claims sharing
/// a `case_key`, scanning only within each contiguous group (`#863`).
fn check_sorted_same_key_conflicts(claims: &[OverlayClaim]) -> Option<OverlayError> {
    if claims.len() < 2 {
        return None;
    }
    let limit = claims.len() - 1;
    let mut i = 0;
    while i < limit {
        if let Some(err) = check_sorted_same_key_after(claims, i) {
            return Some(err);
        }
        i += 1;
    }
    None
}

/// Index of the highest-layer claim in `claims[start..end]` (`start < end`).
fn best_in_group(claims: &[OverlayClaim], start: usize, end: usize) -> usize {
    let mut best = start;
    let mut i = start + 1;
    while i < end {
        if claims[best].layer < claims[i].layer {
            best = i;
        }
        i += 1;
    }
    best
}

/// First `FileRule` claim in `claims[start..end]`, if any.
fn find_file_rule_in_group(claims: &[OverlayClaim], start: usize, end: usize) -> Option<u32> {
    let mut i = start;
    while i < end {
        if is_file_rule(&claims[i].kind) {
            return Some(claims[i].payload);
        }
        i += 1;
    }
    None
}

/// Select the highest-layer winner in a conflict-free group `claims[start..end]`
/// (`start < end`), refusing a winning `TreeLeaf` if any `FileRule` stands in
/// the same group (`#863`).
fn resolve_group(
    claims: &[OverlayClaim],
    start: usize,
    end: usize,
) -> Result<ResolvedEntry, OverlayError> {
    let best = best_in_group(claims, start, end);
    if is_tree_leaf(&claims[best].kind)
        && let Some(rule) = find_file_rule_in_group(claims, start, end)
    {
        return Err(OverlayError::HiddenLeaf {
            leaf: claims[best].payload,
            rule,
        });
    }
    Ok(to_entry(&claims[best]))
}

/// Linear-time grouped overlay resolution for `case_key`-sorted claims (`#863`),
/// falling back to `resolve_overlay` if `claims` is unsorted. Proved in
/// `proofs/Kernel/Overlay.lean` (`resolve_overlay_sorted_equiv`) to equal
/// `resolve_overlay(claims)` on all inputs.
pub fn resolve_overlay_sorted(claims: &[OverlayClaim]) -> Result<Vec<ResolvedEntry>, OverlayError> {
    if !is_sorted_by_key(claims) {
        return resolve_overlay(claims);
    }
    if let Some(err) = check_sorted_same_key_conflicts(claims) {
        return Err(err);
    }
    let mut winners: Vec<ResolvedEntry> = Vec::new();
    let mut start = 0;
    while start < claims.len() {
        let end = group_end(claims, start);
        let winner = resolve_group(claims, start, end)?;
        winners.push(winner);
        start = end;
    }
    if let Some(err) = check_prefixes(&winners) {
        return Err(err);
    }
    Ok(winners)
}

/// Whether `mask` clears `claim`: it is of a later layer, and its path is
/// `claim`'s or leads to it.
pub fn clears(mask: &Mask, claim: &OverlayClaim) -> bool {
    claim.layer < mask.layer
        && (same_ids(&mask.case_key, &claim.case_key)
            || strict_prefix(&mask.case_key, &claim.case_key))
}

/// Whether one of `masks` clears `claim`.
pub fn is_masked(claim: &OverlayClaim, masks: &[Mask]) -> bool {
    let mut i = 0;
    while i < masks.len() {
        if clears(&masks[i], claim) {
            return true;
        }
        i += 1;
    }
    false
}

fn clone_claim(claim: &OverlayClaim) -> OverlayClaim {
    OverlayClaim {
        path: clone_ids(&claim.path),
        case_key: clone_ids(&claim.case_key),
        layer: claim.layer,
        kind: copy_kind(&claim.kind),
        payload: claim.payload,
    }
}

/// The claims no mask clears, in their order.
pub fn unmask(claims: &[OverlayClaim], masks: &[Mask]) -> Vec<OverlayClaim> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < claims.len() {
        if !is_masked(&claims[i], masks) {
            out.push(clone_claim(&claims[i]));
        }
        i += 1;
    }
    out
}

/// Resolve what the layers claim, less what later layers take away.
pub fn resolve_layers(
    claims: &[OverlayClaim],
    masks: &[Mask],
) -> Result<Vec<ResolvedEntry>, OverlayError> {
    resolve_overlay_sorted(&unmask(claims, masks))
}
