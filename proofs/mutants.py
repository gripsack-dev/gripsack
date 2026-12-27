#!/usr/bin/env python3
"""Mutant calibration for the `proofs` gate.

Every moved kernel function gets at least one semantic mutation of its Rust
source. For each: copy the crate, apply the mutation, translate it exactly as
the gate does (proofs/extract.sh), build the theorems against the mutated
translation in a scratch copy of the lake project, and require the build to
FAIL inside the named theorem(s) — no other theorem may fail, and the
translation itself must still type-check. Interpreted barrier mutants instead
use the checked-in translation and must also exhibit the specified crash cut.

A scratch build covers the theorem files that can tell the mutant from the
committed kernel, plus the files declaring the mutant's named theorems, which
are always built. proofs/Depends.lean reads, from the gate's own full build,
which constants of the translation each theorem file reaches (through types,
values, constructors, recursor rules and auxiliary constants, transitively
over the translation and the theorem files), and from each translation a
fingerprint of every constant's whole declaration (binder names and kinds,
universe parameters, metadata, reducibility hints included). A constant also
counts as changed when the attributes the generated source gives it differ.
A theorem file that reaches no changed constant keeps every proof term the
full build checked, over the same definitions, so it is not built again.
Every file is built when the analysis cannot bound what changed: the
translation's frame (imports, options, namespaces) differs, it gains a
constant other than an auxiliary of a changed one, or a changed constant is
in an attribute set tactics consult by name (`global_simps`). Theorem files
with commands that declare nothing (`example`, `#eval`) are always built.

PROOF_MUTANT_FULL=1 builds every file for every mutant. `mutants.py
--self-check [names]` runs mutants (default: the first of each kernel source
file) both ways and requires the same verdicts; gate.sh runs it when
PROOF_MUTANT_SELFCHECK=1.
"""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent.parent
PROOFS = ROOT / "proofs"
KERNEL = ROOT / "crates" / "gripsack-kernel"


@dataclass(frozen=True)
class Mutant:
    name: str
    file: str
    before: str
    after: str
    fails: tuple[str, ...]


MUTANTS = (
    Mutant("prefix-skip-rewritten", "prefix.rs",
           "Arrival::Rewritten => true", "Arrival::Rewritten => false",
           ("Gripsack.Kernel.Prefix.skip_iff", "Gripsack.Kernel.Prefix.files_spec")),
    Mutant("prefix-publish-before-dirs", "prefix.rs",
           "directories(children),\n            then(Steps::One(Command::SyncRoot), Steps::One(Command::Publish))",
           "Steps::One(Command::Publish),\n            then(directories(children), Steps::One(Command::SyncRoot))",
           ("Gripsack.Kernel.Prefix.plan_spec",)),
    Mutant("prefix-drop-empty-child", "prefix.rs",
           "Forest::Directory(id, children) => then(",
           "Forest::Directory(_, children) if matches!(children.as_ref(), Forest::Empty) => Steps::None,\n        Forest::Directory(id, children) => then(",
           ("Gripsack.Kernel.Prefix.directories_spec",)),
    Mutant("admission-ignores-area", "admission.rs",
           "if *held == private && digest.same(tree)", "if digest.same(tree)",
           ("Gripsack.Kernel.Admission.decide_spec",)),
    Mutant("admission-ignores-digest", "admission.rs",
           "if *held == private && digest.same(tree)", "if *held == private",
           ("Gripsack.Kernel.Admission.decide_spec",)),
    Mutant("repair-wrong-tree-exchanged", "repair.rs",
           "Decision::WrongTree", "Decision::Exchange",
           ("Gripsack.Kernel.Repair.decide_spec",)),
    Mutant("unknown-script-silenced", "script_notice.rs",
           "Evidence::OtherOrUnknown => Notice::Report", "Evidence::OtherOrUnknown => Notice::Quiet",
           ("Gripsack.Kernel.ScriptNotice.decide_spec",)),
    Mutant("pin-publishes-after-first-refusal", "lock.rs",
           "prior_refusals == 0", "prior_refusals <= 1",
           ("Gripsack.Kernel.Lock.publish_pin_spec",)),
    Mutant("cooldown-relaxes-unknown", "cooldown.rs",
           "old_known && (!new_known || new_later)", "!new_known || new_later",
           ("Gripsack.Kernel.Cooldown.replace_spec",)),
    Mutant("capture-before-intent-sync", "capture.rs",
           "Phase::Candidate if consented => Command::ArchiveAndPlan,",
           "Phase::Candidate if consented => Command::RenameNoReplace,",
           ("Gripsack.Kernel.Capture.step_authority",)),
    Mutant("capture-without-consent", "capture.rs",
           "Phase::IntentSynced if consented => Command::RenameNoReplace,",
           "Phase::IntentSynced if !consented => Command::RenameNoReplace,",
           ("Gripsack.Kernel.Capture.step_authority",)),
    Mutant("capture-replan-after-collision", "capture.rs",
           "Phase::IntentSynced\n        | Phase::MovedAndSynced\n        | Phase::Collision",
           "Phase::Collision => Command::ArchiveAndPlan,\n        Phase::IntentSynced\n        | Phase::MovedAndSynced",
           ("Gripsack.Kernel.Capture.step_spent",)),
    Mutant("capture-resume-occupied", "capture.rs",
           "Phase::RecoveredVacant\n        | Phase::Retained",
           "Phase::RecoveredIntent | Phase::RecoveredVacant\n        | Phase::Retained",
           ("Gripsack.Kernel.Capture.step_spent",)),
    Mutant("transaction-identity-prefix", "selection.rs",
           "        while i < TRANSACTION_ID_BYTES {\n            if self.bytes[i] != other.bytes[i] {",
           "        while i + 1 < TRANSACTION_ID_BYTES {\n            if self.bytes[i] != other.bytes[i] {",
           ("Gripsack.Kernel.TransactionId.same_loop_spec",)),
    Mutant("generation-duplicate", "generation.rs",
           "        if ids[i - 1].number >= ids[i].number {",
           "        if ids[i - 1].number > ids[i].number {",
           ("Gripsack.Kernel.strictly_ascending_loop_spec",)),
    Mutant("flip-reused-transaction", "selection.rs",
           "            }) => !transaction.same(replaced),",
           "            }) => true,",
           ("Gripsack.Kernel.fresh_spec",)),
    Mutant("block-splice-drops-tail", "block.rs",
           "    out.extend_from_slice(&text[cursor..]);\n    out\n}",
           "    out\n}",
           # the loop no longer hands back its cursor, so its lemma breaks too
           ("Gripsack.Kernel.Block.splice_loop_ok", "Gripsack.Kernel.Block.splice_ok",
            "Gripsack.Kernel.Block.splice_single")),
    Mutant("block-splice-every-span", "block.rs",
           "        if i == 0 {\n            out.extend_from_slice(replacement);",
           "        if i < blocks.len() {\n            out.extend_from_slice(replacement);",
           ("Gripsack.Kernel.Block.splice_loop_ok",)),
    Mutant("block-append-no-separator", "block.rs",
           "    if text.len() > 0 && text[text.len() - 1] != b'\\n' {",
           "    if false {",
           ("Gripsack.Kernel.Block.append_ok",)),
    Mutant("block-overlapping-spans", "block.rs",
           "        if span.start < cursor || span.end <= span.start || span.end > len {",
           "        if span.end <= span.start || span.end > len {",
           ("Gripsack.Kernel.Block.ordered_ok",)),
    Mutant("block-upsert-unchecked", "block.rs",
           "    if settled(&out, owner, &rendered, &normalized, &newline, &sha, mode) {",
           "    if true {",
           ("Gripsack.Kernel.Block.upsert_ok",)),
    Mutant("block-settled-ignores-bytes", "block.rs",
           "    if !holds(out, found.start, found.end, rendered) || !newline_of(out).same(newline) {",
           "    if !newline_of(out).same(newline) {",
           ("Gripsack.Kernel.Block.settled_ok",)),
    Mutant("block-edited-intact", "block.rs",
           "        && same_digest(&record.hash, &only.content)\n        && only.marked",
           "        && same_digest(&record.hash, &only.content)",
           ("Gripsack.Kernel.Block.intact_true",)),
    Mutant("block-mode-evidence-ignored", "block.rs",
           "        if other_mode(&blocks[i].mode, live) {\n            return true;",
           "        if false {\n            return true;",
           ("Gripsack.Kernel.Block.mode_conflict_false",)),
    Mutant("block-foreign-written", "block.rs",
           "        Host::Foreign => BlockDecision::Refuse(BlockRefusal::Foreign),",
           "        Host::Foreign => BlockDecision::Write,",
           ("Gripsack.Kernel.Block.deploy_facts",)),
    Mutant("block-restore-mismatch-written", "block.rs",
           "BlockDecision::Write => BlockDecision::Refuse(BlockRefusal::Unrestorable),",
           "BlockDecision::Write => BlockDecision::Write,",
           ("Gripsack.Kernel.Block.decide_block_restore_exact",)),
    Mutant("publication-allocate-ignores-floor", "publication.rs",
           "    match later(later(observed.current, observed.newest), observed.floor) {",
           "    match later(observed.current, observed.newest) {",
           ("Gripsack.Kernel.Publication.allocate_exceeds_floor",)),
    Mutant("publication-floor-lowered", "publication.rs",
           "    match later(observed, retained) {",
           "    match retained {",
           ("Gripsack.Kernel.Publication.floor_never_lowers",)),
    Mutant("publication-vacuous-touched", "publication.rs",
           "        Some(_) => facts.unchanged && !facts.touched,",
           "        Some(_) => facts.unchanged,",
           ("Gripsack.Kernel.Publication.vacuous_spec",)),
    Mutant("publication-overwrites-published", "publication.rs",
           "    } else if facts.exists {",
           "    } else if false {",
           ("Gripsack.Kernel.Publication.admit_publication_spec",)),
    Mutant("publication-below-floor", "publication.rs",
           "    } else if !above(facts.allocated, facts.floor) {",
           "    } else if false {",
           ("Gripsack.Kernel.Publication.admit_publication_spec",)),
    Mutant("publication-unchecked-transaction", "publication.rs",
           "    if !fresh(&facts.reserved, &facts.previous) {",
           "    if false {",
           ("Gripsack.Kernel.Publication.admit_publication_spec",)),
    Mutant("select-subset-not-strict", "select.rs",
           "    within(&a.body, &b.body) && !within(&b.body, &a.body)\n}",
           "    within(&a.body, &b.body)\n}",
           ("Gripsack.Kernel.Select.beats_eq",)),
    Mutant("select-lone-unbeaten-wins", "select.rs",
           "            if open.len() == 1 && !beats_every(&facts, preference, open[0]) {",
           "            if false {",
           ("Gripsack.Kernel.Select.select_infer_spec",)),
    Mutant("select-admits-junk", "select.rs",
           "    facts.linux && facts.x64 && !facts.junk",
           "    facts.linux && facts.x64",
           ("Gripsack.Kernel.Select.candidate_spec",)),
    Mutant("select-first-of-several", "select.rs",
           "    if found.len() == 1 {\n        Pick::One(found[0])",
           "    if found.len() >= 1 {\n        Pick::One(found[0])",
           ("Gripsack.Kernel.Select.settle_spec",)),
    Mutant("select-named-skips-last", "select.rs",
           "    while i < names.len() {\n        if glob::matches(&asset.pattern, &names[i]) {",
           "    while i + 1 < names.len() {\n        if glob::matches(&asset.pattern, &names[i]) {",
           ("Gripsack.Kernel.Select.matching_spec",)),
    Mutant("select-libc-ignored", "select.rs",
           "    let libc = if preferred(&facts.libc, preference) {\n        0\n    } else {\n        2\n    };",
           "    let libc = if preferred(&facts.libc, preference) {\n        0\n    } else {\n        0\n    };",
           ("Gripsack.Kernel.Select.rank_spec",)),
    Mutant("select-noncandidate-open", "select.rs",
           "    candidate(&facts[i]) && !beaten(facts, preference, i)",
           "    !beaten(facts, preference, i)",
           ("Gripsack.Kernel.Select.open_spec",)),
    Mutant("select-beaten-by-noncandidate", "select.rs",
           "    j != i && candidate(&facts[j]) && beats(&facts[j], &facts[i], preference)",
           "    j != i && beats(&facts[j], &facts[i], preference)",
           ("Gripsack.Kernel.Select.outranks_spec",)),
    # SEL-12, SEL-13: `within` leaves out the last token, so `beats` has a
    # cycle (a 3-cycle of names with one shared token each) and `Infer`
    # returns None with three candidates
    Mutant("select-within-skips-last", "select.rs",
           "    while i < a.len() {\n        if stray(&a[i], b) {",
           "    while i + 1 < a.len() {\n        if stray(&a[i], b) {",
           ("Gripsack.Kernel.Select.within_total", "Gripsack.Kernel.Select.within_spec")),
    # SEL-13: the last unbeaten candidate is not collected, so a release whose
    # only candidate is its last name gives None
    Mutant("select-unbeaten-skips-last", "select.rs",
           "    while i < facts.len() {\n        if open(facts, preference, i) {",
           "    while i + 1 < facts.len() {\n        if open(facts, preference, i) {",
           ("Gripsack.Kernel.Select.unbeaten_spec",)),
    # SEL-13: several give an empty Many
    Mutant("select-many-empty", "select.rs",
           "    } else {\n        Pick::Many(found)\n    }",
           "    } else {\n        Pick::Many(Vec::new())\n    }",
           ("Gripsack.Kernel.Select.settle_spec",)),
    Mutant("select-lowercase-overflows", "select.rs",
           "        byte + 32\n",
           "        byte + 200\n",
           ("Gripsack.Kernel.Select.lower_total",)),
    Mutant("glob-star-stalls", "glob.rs",
           "                mark += 1;\n                n = mark;",
           "                mark += 0;\n                n = mark;",
           ("Gripsack.Kernel.Glob.matches_total",)),
    # TREE-6..8 (#633): placements are every entry once; clashes refuse.
    Mutant("parts-drop-last-part", "parts.rs",
           "    let mut i = 0;\n    while i < items.len() {\n        place(",
           "    let mut i = 0;\n    while i + 1 < items.len() {\n        place(",
           ("Gripsack.Kernel.Parts.assemble_loop_spec",)),
    Mutant("parts-prefix-accepted", "parts.rs",
           "    if a.len() > b.len() {",
           "    if a.len() != b.len() {",
           ("Gripsack.Kernel.Parts.leads_spec",)),
    Mutant("parts-later-overwrites", "parts.rs",
           "    while i < items.len() {\n        place(&mut out, i, items[i].entries);",
           "    while i < items.len() {\n        if i > 0 {\n            out = Vec::new();\n        }\n        place(&mut out, i, items[i].entries);",
           ("Gripsack.Kernel.Parts.assemble_loop_spec",)),
    Mutant("parts-case-sensitive", "parts.rs",
           "        if fold(a[i]) != fold(b[i]) {",
           "        if a[i] != b[i] {",
           ("Gripsack.Kernel.Parts.same_folded_spec",)),
    Mutant("tree-strips-lone-file", "tree.rs",
           "        i += 1;\n    }\n    below\n}",
           "        i += 1;\n    }\n    true\n}",
           ("Gripsack.Kernel.Tree.rooted_spec",)),
    Mutant("tree-library-is-command", "tree.rs",
           "        Kind::Program | Kind::Script => true,\n        Kind::Dir | Kind::Library | Kind::Other => false,",
           "        Kind::Program | Kind::Script | Kind::Library => true,\n        Kind::Dir | Kind::Other => false,",
           ("Gripsack.Kernel.Tree.executable_spec",)),
    Mutant("tree-bin-tier-skipped", "tree.rs",
           "    let bin = tier(entries, strip, &Tier::Bin);\n    if !bin.is_empty() {",
           "    let bin = tier(entries, strip, &Tier::Bin);\n    if false {",
           ("Gripsack.Kernel.Tree.commands_spec",)),
    # MACH-1: both claims of one key are kept
    Mutant("layer-crosses-group-boundary", "layer.rs",
           "Some(last) if last.key == claim.key => later(last, claim)",
           "Some(last) if last.key <= claim.key => later(last, claim)",
           ("Gripsack.Kernel.Layer.grouped_loop_spec",)),
    Mutant("layer-keeps-both-claims", "layer.rs",
           "            out.push(later(held, claim));",
           "            out.push(held);\n            out.push(claim);",
           ("Gripsack.Kernel.Layer.place_loop_spec",)),
    # MACH-1: a claim on a key greater than every key so far is dropped
    Mutant("layer-drops-last-key", "layer.rs",
           "    if !placed {\n        out.push(claim);\n    }",
           "    if false {\n        out.push(claim);\n    }",
           # the loop no longer hands the claim back, so its lemma breaks too
           ("Gripsack.Kernel.Layer.place_loop_spec", "Gripsack.Kernel.Layer.place_spec")),
    # MACH-2: the earliest layer wins
    Mutant("layer-earliest-layer", "layer.rs",
           "    if a.layer < b.layer { b } else { a }",
           "    if a.layer < b.layer { a } else { b }",
           ("Gripsack.Kernel.Layer.later_spec",)),
    # MACH-3: the first claim seen for a key wins
    Mutant("layer-first-claim-seen", "layer.rs",
           "            out.push(later(held, claim));",
           "            out.push(held);",
           ("Gripsack.Kernel.Layer.place_loop_spec",)),
    Mutant("mirror-prefix-short-by-one", "mirror.rs",
           "    while i < prefix.len() {\n        if url[i] != prefix[i] {",
           "    while i + 1 < prefix.len() {\n        if url[i] != prefix[i] {",
           ("Gripsack.Kernel.Mirror.starts_loop_spec",)),
    # MIR-1: the first matching rule, then the shortest
    Mutant("mirror-first-match", "mirror.rs",
           "            if rules[held].from.len() < rules[candidate].from.len() {",
           "            if false {",
           ("Gripsack.Kernel.Mirror.prefer_spec",)),
    Mutant("mirror-shortest-match", "mirror.rs",
           "            if rules[held].from.len() < rules[candidate].from.len() {",
           "            if rules[held].from.len() > rules[candidate].from.len() {",
           ("Gripsack.Kernel.Mirror.prefer_spec",)),
    # MIR-2: a URL no rule matches is changed; a byte of the rest is lost
    Mutant("mirror-rewrites-unmatched", "mirror.rs",
           "        None => out.extend_from_slice(url),",
           "        None => {}",
           ("Gripsack.Kernel.Mirror.rewrite_identity",)),
    Mutant("mirror-drops-a-byte", "mirror.rs",
           "            out.extend_from_slice(&url[rules[index].from.len()..]);",
           "            out.extend_from_slice(&url[rules[index].from.len() + 1..]);",
           ("Gripsack.Kernel.Mirror.rewrite_keeps_rest",)),
    # MIR-2, MIR-3: the result is rewritten again; the digest is not the argument
    Mutant("mirror-rewrites-twice", "mirror.rs",
           "        url: rewrite(rules, url),",
           "        url: rewrite(rules, &rewrite(rules, url)),",
           ("Gripsack.Kernel.Mirror.route_keeps_digest",)),
    Mutant("mirror-other-digest", "mirror.rs",
           "        url: rewrite(rules, url),\n        sha256,",
           "        url: rewrite(rules, url),\n        sha256: Digest::from_bytes([0; 32]),",
           ("Gripsack.Kernel.Mirror.route_keeps_digest",)),
    # NET-1: a token for a prefix that does not start the URL; an empty prefix
    Mutant("bearer-ignores-prefix", "mirror.rs",
           "    if holders[candidate].is_empty() || !starts(url, &holders[candidate]) {",
           "    if holders[candidate].is_empty() {",
           ("Gripsack.Kernel.Mirror.hold_spec",)),
    Mutant("bearer-empty-prefix", "mirror.rs",
           "    if holders[candidate].is_empty() || !starts(url, &holders[candidate]) {",
           "    if !starts(url, &holders[candidate]) {",
           ("Gripsack.Kernel.Mirror.hold_spec",)),
    # a redirect gains a token: the one for the hop, not the one the caller named
    Mutant("sent-gains-a-token", "mirror.rs",
           "                if found == index {\n                    Some(index)\n                } else {\n                    None\n                }",
           "                if found == index {\n                    Some(index)\n                } else {\n                    Some(found)\n                }",
           ("Gripsack.Kernel.Mirror.sent_never_gains",)),
    Mutant("sent-keeps-a-token", "mirror.rs",
           "            None => None,\n        },\n        None => None,",
           "            None => Some(index),\n        },\n        None => None,",
           ("Gripsack.Kernel.Mirror.sent_never_gains",)),
    # LOCK-1: the last declared tool gets no action
    Mutant("lock-drops-a-declared-tool", "lock.rs",
           "    while i < declared.len() {\n        let (name, spec) = declared[i];",
           "    while i + 1 < declared.len() {\n        let (name, spec) = declared[i];",
           ("Gripsack.Kernel.Lock.plan_loop0_spec",)),
    # LOCK-1: a tool that left the file stays in the lock
    Mutant("lock-keeps-an-undeclared-tool", "lock.rs",
           "        if find(declared, name).is_none() {\n            out.push((name, Action::Drop));\n        }",
           "        if find(declared, name).is_none() {\n            out.push((name, Action::Keep));\n        }",
           ("Gripsack.Kernel.Lock.plan_loop1_spec",)),
    # LOCK-2: `Update(names)` moves a tool it does not name; `Complete` moves a pin
    Mutant("lock-update-moves-unnamed", "lock.rs",
           "        Request::Update(names) => named(names, name),",
           "        Request::Update(_) => true,",
           ("Gripsack.Kernel.Lock.moves_spec",)),
    Mutant("lock-complete-moves", "lock.rs",
           "        Request::Complete => false,\n        Request::UpdateAll => true,",
           "        Request::Complete => true,\n        Request::UpdateAll => true,",
           ("Gripsack.Kernel.Lock.moves_spec",)),
    # LOCK-2: a changed declaration keeps its old pin
    Mutant("lock-keeps-a-changed-spec", "lock.rs",
           "            if held != spec {\n                Action::Resolve\n            } else if moved {",
           "            if false {\n                Action::Resolve\n            } else if moved {",
           ("Gripsack.Kernel.Lock.decide_spec",)),
    # LOCK-3: a lock with a tool that left the file counts as settled
    Mutant("lock-drop-is-settled", "lock.rs",
           "            Action::Keep => {}\n            Action::Resolve | Action::Move | Action::Drop => return false,",
           "            Action::Keep | Action::Drop => {}\n            Action::Resolve | Action::Move => return false,",
           ("Gripsack.Kernel.Lock.settled_loop_spec",)),
    # E0221: a declared name is reported as unknown
    Mutant("lock-unknown-reports-declared", "lock.rs",
           "                if find(declared, names[i]).is_none() {\n                    out.push(names[i]);\n                }",
           "                out.push(names[i]);",
           # `declared` leaves the loop's signature, so the top-level proof breaks too
           ("Gripsack.Kernel.Lock.unknown_loop_spec", "Gripsack.Kernel.Lock.unknown_spec")),
    # LOCK-4: a pre-release is chosen; a tag that is not a version is chosen
    Mutant("version-accepts-prerelease", "version.rs",
           "    !tag.prerelease && !tag.parts.is_empty() && starts(&tag.parts, wanted)",
           "    !tag.parts.is_empty() && starts(&tag.parts, wanted)",
           ("Gripsack.Kernel.Version.eligible_spec",)),
    Mutant("version-accepts-a-non-version", "version.rs",
           "    !tag.prerelease && !tag.parts.is_empty() && starts(&tag.parts, wanted)",
           "    !tag.prerelease && starts(&tag.parts, wanted)",
           ("Gripsack.Kernel.Version.eligible_spec",)),
    # LOCK-4, LOCK-11: only the first part is compared, so 2.9 equals 2.28
    Mutant("version-compares-first-part-only", "version.rs",
           "            return a[i] > b[i];\n        }\n        i += 1;",
           "            return a[i] > b[i];\n        }\n        return false;",
           # the loop no longer takes a second turn, so its translation and the proof over it change shape
           ("Gripsack.Kernel.Version.greater_loop_spec", "Gripsack.Kernel.Version.greater_spec")),
    # LOCK-4: the later of two equal versions; the requirement is not a prefix
    Mutant("version-latest-of-equals", "version.rs",
           "            if greater(&tags[candidate].parts, &tags[held].parts) {",
           "            if !greater(&tags[held].parts, &tags[candidate].parts) {",
           ("Gripsack.Kernel.Version.better_spec",)),
    Mutant("version-requirement-short-by-one", "version.rs",
           "    while i < wanted.len() {\n        if parts[i] != wanted[i] {",
           "    while i + 1 < wanted.len() {\n        if parts[i] != wanted[i] {",
           ("Gripsack.Kernel.Version.starts_loop_spec",)),
    # LOCK-11: the comparison the other way round: 2.28 admits what needs 2.34
    Mutant("version-admits-reversed", "version.rs",
           "    !greater(needs, target)",
           "    !greater(target, needs)",
           ("Gripsack.Kernel.Version.admits_iff_le",)),
    # --- the deployment decision (docs/spec/deploy.md). Where a TLC mutant of
    # models/mutants/ has a kernel form, the mutant here has its name.
    # DEP-1: a foreign object is installed over
    Mutant("decide-drift-installs", "deploy.rs",
           "            } else {\n                Action::Drift\n            }",
           "            } else {\n                Action::Install\n            }",
           ("Gripsack.Kernel.Deploy.decide_writes_only", "Gripsack.Kernel.Deploy.decide_bits_are_identity")),
    # DEP-2, Lifecycle-restored-unrecognized: the file that was put back is not done
    Mutant("restored-unrecognized", "deploy.rs",
           "                    if exactly(kept, live) {\n                        Action::Nothing\n                    } else if absent(live) || own(from, live) {",
           "                    if absent(live) || own(from, live) {",
           ("Gripsack.Kernel.Deploy.decide_idempotent",)),
    # DEP-10, Lifecycle-examine-ignores-bits: a file is what it is by its bytes alone
    Mutant("examine-ignores-bits", "deploy.rs",
           "        Live::Node { object, perm } => entry.object.same(object) && private(*perm) == entry.private,",
           "        Live::Node { object, perm: _ } => entry.object.same(object),",
           ("Gripsack.Kernel.Deploy.identical_spec",)),
    # Lifecycle-displaced-two-bits, Splice-splice-compares-bytes: what was
    # displaced, or what a splice read, is compared without its twelve bits
    Mutant("exactly-ignores-bits", "deploy.rs",
           "        Live::Node { object, perm } => kept.object.same(object) && kept.perm == *perm,",
           "        Live::Node { object, perm: _ } => kept.object.same(object),",
           ("Gripsack.Kernel.Deploy.exactly_spec",)),
    # DEP-10: the private bit is read from the group's bits only
    Mutant("private-reads-one-class", "deploy.rs",
           "    perm / 64 * 64 == perm",
           "    perm / 8 * 8 == perm",
           ("Gripsack.Kernel.Deploy.private_spec",)),
    # DEP-9: others get the group's bits; Lifecycle-install-keeps-bits: a
    # copy lands with whatever private bit stands there
    Mutant("adoption-treats-managed-as-new", "deploy.rs",
           "first && same_bytes &&", "same_bytes &&",
           ("Gripsack.Kernel.Deploy.copy_admission_spec",)),
    Mutant("adoption-skips-preimage-check", "deploy.rs",
           "&& taken(entry, live)", "&& true",
           ("Gripsack.Kernel.Converge.switch_action_spec",)),
    Mutant("adoption-skips-mode-base", "deploy.rs",
           "Some(perm) if to.admitting => Some(adoption_base(perm))", "Some(perm) if to.admitting => Some(perm)",
           ("Gripsack.Kernel.Deploy.copy_base_spec",)),
    Mutant("adoption-keeps-other-write", "deploy.rs",
           "perm - (perm / 2 % 2) * 2", "perm",
           ("Gripsack.Kernel.Deploy.adoption_base_spec",)),
    Mutant("landing-widens", "deploy.rs",
           "            let others = class(perm % 8, exec);",
           "            let others = class(perm / 8 % 8, exec);",
           ("Gripsack.Kernel.Deploy.landing_never_widens",)),
    Mutant("install-keeps-bits", "deploy.rs",
           "    if executable(landed) == to.exec && private(landed) == to.private {",
           "    if executable(landed) == to.exec {",
           ("Gripsack.Kernel.Deploy.written_is_the_entry",)),
    # DEP-4: a path that stays managed forgets what it displaced
    Mutant("carry-drops-displaced", "deploy.rs",
           "            displaced: from.displaced,",
           "            displaced: to.displaced,",
           ("Gripsack.Kernel.Deploy.carry_keeps_displaced",)),
    # DEP-5, Lifecycle-worklist-skips-links: a destination in both generations is left out
    Mutant("worklist-skips-links", "deploy.rs",
           "        out.push(to.slots[j].dest);\n        j += 1;",
           "        if lacks(&from.slots, to.slots[j].dest) {\n            out.push(to.slots[j].dest);\n        }\n        j += 1;",
           ("Gripsack.Kernel.Deploy.worklist_complete", "Gripsack.Kernel.Deploy.worklist_removes_first")),
    # DEP-11: what only `from` has is withdrawn last
    Mutant("worklist-installs-first", "deploy.rs",
           "    let mut i = 0;\n    while i < from.slots.len() {\n        let dest = from.slots[i].dest;\n        if lacks(&to.slots, dest) {\n            out.push(dest);\n        }\n        i += 1;\n    }\n    let mut j = 0;\n    while j < to.slots.len() {\n        out.push(to.slots[j].dest);\n        j += 1;\n    }",
           "    let mut j = 0;\n    while j < to.slots.len() {\n        out.push(to.slots[j].dest);\n        j += 1;\n    }\n    let mut i = 0;\n    while i < from.slots.len() {\n        let dest = from.slots[i].dest;\n        if lacks(&to.slots, dest) {\n            out.push(dest);\n        }\n        i += 1;\n    }",
           ("Gripsack.Kernel.Deploy.worklist_complete", "Gripsack.Kernel.Deploy.worklist_removes_first")),
    # PRIV-2: a copy's object is published under the shared root
    Mutant("area-copy-shared", "deploy.rs",
           "        Mode::Link => Area::Shared,\n        Mode::Copy | Mode::Block => Area::Private,",
           "        Mode::Link | Mode::Copy => Area::Shared,\n        Mode::Block => Area::Private,",
           ("Gripsack.Kernel.Deploy.area_shared_iff_link",)),
    # DEP-7: at a block destination the user's file is taken for known
    Mutant("known-at-a-block", "deploy.rs",
           "    if block(from) || block(to) {\n        return false;\n    }\n",
           "",
           ("Gripsack.Kernel.Deploy.known_spec",)),
    # DEP-42: a name that is planned is used although something stands under it
    Mutant("slot-reuses-occupied", "converge.rs",
           "    if planned && vacant {",
           "    if planned {",
           ("Gripsack.Kernel.Converge.slot_spec",)),
    # --- the converge machine. DEP-7, first sentence.
    # Lifecycle-exchange-unexamined: what an exchange returns is discarded unexamined
    Mutant("exchange-unexamined", "converge.rs",
           "    if known(asked(&turn.from), asked(&turn.to), out) {",
           "    if known(asked(&turn.from), asked(&turn.to), out) || true {",
           ("Gripsack.Kernel.Converge.step_discards_only_known",)),
    # Lifecycle-recovery-drops-temporaries, Splice-stale-dropped: the temporary
    # a kill left beside a destination is removed unexamined
    Mutant("recovery-drops-temporaries", "converge.rs",
           "            Some(stale) => examine(state, turn, &stale, Then::Again),",
           "            Some(_) => (\n                set(state, Phase::Discarding(Then::Again)),\n                Command::Discard(turn.dest),\n            ),",
           ("Gripsack.Kernel.Converge.step_discards_only_known",)),
    # what a splice took out is discarded whatever it read
    Mutant("splice-unexamined", "converge.rs",
           "            if exactly(&read, &out) {",
           "            if exactly(&read, &out) || true {",
           ("Gripsack.Kernel.Converge.step_discards_only_known",)),
    # Splice-back-by-value: equal bytes and bits are taken for the splice's own file
    Mutant("back-by-value", "converge.rs",
           "            if ours && exactly(wrote, &out) {",
           "            if exactly(wrote, &out) {",
           ("Gripsack.Kernel.Converge.step_discards_only_known",)),
    # Splice-back-unexamined: what the exchange back returns is not compared
    Mutant("back-unexamined", "converge.rs",
           "            if ours && exactly(wrote, &out) {",
           "            if ours {",
           ("Gripsack.Kernel.Converge.step_discards_only_known",)),
    # DEP-28: a manifest that differs only in its rest (a hook) is the same
    Mutant("same-ignores-rest", "deploy.rs",
           "    if a.vacant != b.vacant || !a.rest.same(&b.rest) || a.slots.len() != b.slots.len() {",
           "    if a.vacant != b.vacant || a.slots.len() != b.slots.len() {",
           ("Gripsack.Kernel.Deploy.same_spec",)),
    # DEP-48: Drift alone triggers a repair and forgets hook records (#805)
    Mutant("settle-drift-repairs", "deploy.rs",
           "            Action::Drift | Action::Unrestored(_) => {\n                drifted = true;\n            }",
           "            Action::Drift => return Settle::Repair,\n            Action::Unrestored(_) => {\n                drifted = true;\n            }",
           ("Gripsack.Kernel.Deploy.settle_loop_spec",)),
    # DEP-7, second sentence. Lifecycle-forsake-unrecorded: Unrestored is
    # reported and what `from` displaced has no record
    Mutant("forsake-unrecorded", "converge.rs",
           "        Action::Unrestored(_) => forsaken(turn),",
           "        Action::Unrestored(_) => dropped(asked(&turn.from), asked(&turn.to)),",
           ("Gripsack.Kernel.Converge.step_records_before_leaving",)),
    # the machine leaves a destination and what `to` dropped there has no record
    Mutant("leave-unrecorded", "converge.rs",
           "    match outstanding(&state, dropped(asked(&turn.from), asked(&turn.to))) {\n        Some(kept) => record(state, turn.dest, kept),",
           "    match outstanding(&state, dropped(asked(&turn.from), asked(&turn.to))) {\n        Some(_) => advance(state),",
           ("Gripsack.Kernel.Converge.step_records_before_leaving",)),
    # a lost race gives up on a destination without the record
    Mutant("race-unrecorded", "converge.rs",
           "    match outstanding(&state, forsaken(turn)) {\n        Some(kept) => record(state, turn.dest, kept),",
           "    match outstanding(&state, forsaken(turn)) {\n        Some(_) => report(state, turn.dest, Note::Raced, Then::Next),",
           ("Gripsack.Kernel.Converge.step_records_before_leaving",)),
    # a block that displaced a file is cut out of the user's file, and what
    # was displaced has no record
    Mutant("block-cut-unrecorded", "converge.rs",
           "            if occupied(turn, live) {\n                forsaken(turn)\n            } else {\n                dropped(asked(&turn.from), asked(&turn.to))\n            }",
           "            dropped(asked(&turn.from), asked(&turn.to))",
           ("Gripsack.Kernel.Converge.step_records_before_leaving",)),
    # the record counts before it is acknowledged
    Mutant("record-unacknowledged", "converge.rs",
           "fn record(state: Converge, dest: DestId, kept: Kept) -> (Converge, Command) {\n    (set(state, Phase::Recording), Command::Record(dest, kept))",
           "fn record(state: Converge, dest: DestId, kept: Kept) -> (Converge, Command) {\n    (\n        Converge {\n            recorded: true,\n            phase: Phase::Recording,\n            ..state\n        },\n        Command::Record(dest, kept),\n    )",
           ("Gripsack.Kernel.Converge.record_spec",)),
    # DEP-7, third sentence. Lifecycle-clear-before-sync: `pending` is removed
    # before the home is synced
    Mutant("clear-before-sync", "converge.rs",
           "        (set(state, Phase::Syncing), Command::Sync)",
           "        (set(state, Phase::Clearing), Command::ClearPending)",
           ("Gripsack.Kernel.Converge.step_clears_after_sync",)),
    # Lifecycle-switch-unsynced, Lifecycle-clear-unsynced: the machine goes on
    # before the sync is acknowledged; it settles without removing `pending`
    Mutant("sync-unacknowledged", "converge.rs",
           "            if !synced {\n                halt(state, End::Refused)\n            } else if state.forget {",
           "            if state.forget {",
           ("Gripsack.Kernel.Converge.step_clears_after_sync",)),
    Mutant("settled-without-clearing", "converge.rs",
           "                (set(state, Phase::Clearing), Command::ClearPending)\n            } else {",
           "                halt(state, End::Settled)\n            } else {",
           ("Gripsack.Kernel.Converge.step_clears_after_sync",)),
    # a converge that started from a generation forgets its hooks' records
    Mutant("forgets-hooks-always", "converge.rs",
           "            } else if state.forget {",
           "            } else if state.forget || true {",
           ("Gripsack.Kernel.Converge.step_clears_after_sync",)),
    # DEP-2, DEP-14. Lifecycle-withdraw-then-create: a restore over an object
    # begins with a withdrawal
    Mutant("withdraw-then-create", "converge.rs",
           "                put(\n                    state,\n                    turn.dest,\n                    live,\n                    Fill::Node {\n                        object: kept.object,\n                        perm: kept.perm,\n                    },\n                )",
           "                if absent(live) {\n                    put(\n                        state,\n                        turn.dest,\n                        live,\n                        Fill::Node {\n                            object: kept.object,\n                            perm: kept.perm,\n                        },\n                    )\n                } else {\n                    (set(state, Phase::Taking), Command::Withdraw(turn.dest))\n                }",
           ("Gripsack.Kernel.Converge.step_writes_as_decided",)),
    # Lifecycle-restore-default-bits: what was displaced comes back 0644
    Mutant("restore-default-bits", "converge.rs",
           "                        object: kept.object,\n                        perm: kept.perm,",
           "                        object: kept.object,\n                        perm: 0o644,",
           ("Gripsack.Kernel.Converge.step_writes_as_decided",)),
    # DEP-9, DEP-12: a copy over a standing file lands as into absence
    Mutant("install-forgets-standing-bits", "converge.rs",
           "            let perm = written(to, copy_base(to, standing(live)));",
           "            let perm = written(to, None);",
           ("Gripsack.Kernel.Converge.step_writes_as_decided",)),
    # Drift is written over
    Mutant("drift-is-installed", "converge.rs",
           "        Action::Drift => report(state, turn.dest, Note::Drift, Then::Next),",
           "        Action::Drift => splice(state, turn.dest, Cut::Upsert),",
           ("Gripsack.Kernel.Converge.step_writes_as_decided",)),
    # an object is renamed over instead of exchanged out
    Mutant("create-over-an-object", "converge.rs",
           "    if absent(live) {\n        (set(state, Phase::Creating), Command::Create(dest, fill))",
           "    if absent(live) || true {\n        (set(state, Phase::Creating), Command::Create(dest, fill))",
           ("Gripsack.Kernel.Converge.step_writes_as_decided",)),
    # T5: what a manifest displaced is not live
    Mutant("gc-displaced-not-live", "retention.rs",
           "            && (contains_digest(&pins.entries, digest) || contains_digest(&pins.displaced, digest))",
           "            && contains_digest(&pins.entries, digest)",
           ("Gripsack.Kernel.Retention.pinned_loop_spec",)),
    # T5: the roots are ignored
    Mutant("gc-roots-ignored", "retention.rs",
           "    contains_digest(&inv.roots, digest) || pinned(inv, pruned, digest)",
           "    pinned(inv, pruned, digest)",
           ("Gripsack.Kernel.Retention.live_spec",)),
    # GC-1: `pending` is pruned
    Mutant("gc-prunes-pending", "retention.rs",
           "        || names_generation(inv.current, candidate)\n        || names_generation(inv.pending, candidate)",
           "        || names_generation(inv.current, candidate)",
           ("Gripsack.Kernel.Retention.retained_spec",)),
    # GC-1: the newest are pruned instead of the oldest
    Mutant("gc-prunes-newest", "retention.rs",
           "        if n - i <= keep && generations[i].same(candidate) {",
           "        if i < keep && generations[i].same(candidate) {",
           ("Gripsack.Kernel.Retention.newest_loop_spec",)),
    # GC-2: a digest that is not an object is deleted (the roots)
    Mutant("gc-deletes-outside-inventory", "retention.rs",
           "        if !live(inv, pruned, &digest) {\n            out.push(digest);\n        }\n        i += 1;\n    }\n    out",
           "        if !live(inv, pruned, &digest) {\n            out.push(digest);\n        }\n        i += 1;\n    }\n    let mut j = 0;\n    while j < inv.roots.len() {\n        out.push(inv.roots[j]);\n        j += 1;\n    }\n    out",
           # a second loop: Aeneas renames both, so the loop lemma breaks too
           ("Gripsack.Kernel.Retention.unreferenced_loop_spec",
            "Gripsack.Kernel.Retention.unreferenced_spec")),
)

# lake reports `error: <path>.lean:<line>:<col>: <message>`
ERROR = re.compile(r"^error:\s*(?P<file>[^\s:]+\.lean):(?P<line>\d+):(?P<col>\d+):", re.M)
DECLARATION = re.compile(r"^(?:@\[[^\]]*\]\s*)?(?:private\s+|protected\s+)?(?:theorem|lemma|def|abbrev|instance)\s+(?P<name>[^\s:(]+)", re.M)
NAMESPACE = re.compile(r"^namespace\s+(?P<name>\S+)", re.M)


def declarations(path: Path) -> list[tuple[int, str]]:
    """(line, fully qualified name) of every declaration in a theorem file."""
    namespace = ""
    found = []
    for number, line in enumerate(path.read_text().splitlines(), start=1):
        if match := NAMESPACE.match(line):
            namespace = match.group("name") + "."
            continue
        # `end <namespace>` closes it; `end <section>` (e.g. `end helpers`) does not
        if line.startswith("end ") and line[4:].strip() + "." == namespace:
            namespace = ""
            continue
        if match := DECLARATION.match(line):
            found.append((number, namespace + match.group("name")))
    return found


def attribute(file: Path, line: int) -> str | None:
    enclosing = None
    for start, name in declarations(file):
        if start <= line:
            enclosing = name
    return enclosing


def failing_theorems(output: str, project: Path) -> tuple[set[str], list[str]]:
    failures: set[str] = set()
    unattributed: list[str] = []
    for match in ERROR.finditer(output):
        file = (project / match.group("file")).resolve()
        try:
            relative = file.relative_to(project)
        except ValueError:
            unattributed.append(match.group(0))
            continue
        if relative.parts[0] not in ("Kernel",) or not file.is_file():
            unattributed.append(str(relative))
            continue
        name = attribute(file, int(match.group("line")))
        if name is None:
            unattributed.append(str(relative))
        else:
            failures.add(name)
    return failures, unattributed


class Slots:
    """A counting lock: `take(n)` waits until `n` of the slots are free."""

    def __init__(self, count: int):
        self.count = count
        self.free = count
        self.changed = threading.Condition()

    def take(self, wanted: int):
        slots, wanted = self, max(1, min(wanted, self.count))

        class Held:
            def __enter__(self):
                with slots.changed:
                    slots.changed.wait_for(lambda: slots.free >= wanted)
                    slots.free -= wanted

            def __exit__(self, *exc):
                with slots.changed:
                    slots.free += wanted
                    slots.changed.notify_all()

        return Held()


# A command of the translation at column 0 that declares a constant; anything
# else at column 0 (bar comments, attributes and constructor lines) is part of
# its frame: imports, options, namespaces.
DECLARES = re.compile(r"^(?:(?:private|protected|noncomputable|partial|unsafe)\s+)*"
                      r"(?:def|theorem|abbrev|opaque|axiom|instance|inductive|structure|class)\s+(?P<name>[^\s:(]+)")
ATTRIBUTE = re.compile(r"^@\[[^\]]*\]\s*")
# Commands that elaborate without declaring a constant: Depends.lean cannot
# see what they use, so a theorem file with one is always built.
UNNAMED = re.compile(r"^(?:example\b|#[a-z_]+\b|run_cmd\b|run_tac\b|run_elab\b|run_meta\b)", re.M)


@dataclass(frozen=True)
class Surface:
    """What the translation's source gives the environment besides constants:
    its frame, and the attributes each declaration carries."""
    frame: tuple[str, ...]
    attributes: dict[str, str]    # constant -> its attribute lines


def surface(extracted: Path) -> Surface:
    frame: list[str] = []
    attributes: dict[str, str] = {}
    for path in sorted(extracted.rglob("*.lean")):
        frame.append(f"file {path.relative_to(extracted)}")
        scopes: list[list[str]] = []   # namespace components each open scope adds
        pending: list[str] = []
        comment = False
        for line in path.read_text().splitlines():
            if comment:
                comment = "-/" not in line
                continue
            if not line or line[0].isspace() or line.startswith("--") or line.startswith("|"):
                continue
            if line.startswith("/-"):
                comment = "-/" not in line
                continue
            while match := ATTRIBUTE.match(line):
                pending.append(match.group(0).strip())
                line = line[match.end():]
            if not line:
                continue
            if match := DECLARES.match(line):
                attributes[".".join([*sum(scopes, []), match.group("name")])] = " ".join(pending)
            else:
                frame.append(" ".join([*pending, line]))
                words = line.split()
                if words[0] == "namespace":
                    scopes.append(words[1].split("."))
                elif "section" in words:
                    scopes.append([])
                elif words[0] == "end" and scopes:
                    scopes.pop()
            pending = []
    return Surface(tuple(frame), attributes)


# A constant in one of these attribute sets is reached by every theorem file:
# Aeneas's tactics may consult the set by its name, so a member can shape a
# proof without the proof term naming it.
GLOBAL_SETS = ("global_simps",)


@dataclass(frozen=True)
class Baseline:
    """What the full build of the committed kernel says about the theorem files."""
    prints: dict[str, str]        # constant of the translation -> fingerprint of its declaration
    reach: dict[str, frozenset]   # theorem file (module) -> constants of the translation it refers to
    surface: Surface              # the committed translation's frame and attributes
    always: frozenset             # theorem files with commands that declare nothing
    homes: dict[str, str]         # theorem -> the theorem file (module) declaring it
    builds: "Slots"               # theorem files being built, over all mutants


def run(command: list[str], cwd: Path) -> subprocess.CompletedProcess:
    return subprocess.run(command, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          text=True, timeout=1800)


class Calibration(Exception):
    """One mutant's verdict: the message is the gate line, `log` the tool output."""

    def __init__(self, message: str, log: str = ""):
        super().__init__(message)
        self.log = log


def depends(mode: str, project: Path) -> list[list[str]]:
    """The lines of proofs/Depends.lean over the `.olean` files `project` has built."""
    result = subprocess.run(["lean", "--run", "Depends.lean", mode, str(project / ".lake" / "build" / "lib" / "lean")],
                            cwd=project, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=600)
    if result.returncode != 0 or not result.stdout:
        raise Calibration(f"FAIL: Depends.lean {mode} in {project}", result.stdout + result.stderr)
    return [line.split(" ") for line in result.stdout.splitlines()]


def fingerprints(project: Path) -> dict[str, str]:
    return {name: digest for _, digest, name in depends("fingerprint", project)}


def module(path: Path) -> str:
    return ".".join(path.relative_to(PROOFS).with_suffix("").parts)


def baseline() -> Baseline:
    """Read the committed kernel's build; `lake build` first, so it is whole and current."""
    build = run(["lake", "build", "Extracted", "Kernel"], PROOFS)
    if build.returncode != 0:
        raise SystemExit(build.stdout + "\nFAIL: the unmutated proofs do not build")
    reach: dict[str, set] = {}
    for line in depends("reach", PROOFS):
        reach.setdefault(line[1], set())
        if line[0] == "R":
            reach[line[1]].add(line[2])
    prints = fingerprints(PROOFS)
    unknown = set().union(*reach.values()) - set(prints)
    if unknown:
        raise SystemExit(f"FAIL: theorem files refer to constants the translation does not have: {sorted(unknown)}")
    committed = surface(PROOFS / "Extracted")
    if not set(committed.attributes) <= set(prints):
        raise SystemExit("FAIL: the translation's source declares constants its build does not have: "
                         f"{sorted(set(committed.attributes) - set(prints))[:10]}")
    files = sorted((PROOFS / "Kernel").rglob("*.lean"))
    always = frozenset(module(path) for path in files if UNNAMED.search(path.read_text()))
    homes = {name: module(path) for path in files for _, name in declarations(path)}
    cores = os.cpu_count() or 4
    return Baseline(prints, {name: frozenset(names) for name, names in reach.items()}, committed,
                    always, homes, Slots(max(4, cores // 2)))


def affected(mutant: Mutant, project: Path, base: Baseline) -> list[str] | None:
    """The theorem files that can tell the mutated translation from the
    committed one, or None when all can.

    A constant changed if its declaration differs (or is gone), or its
    attributes do. A theorem file can tell only if it reaches a changed
    constant; a changed member of a global attribute set is reached by all.
    A constant the mutation adds can be found by name or dot notation from
    any file, so unless it extends the name of a changed constant (`f.match_1`
    of a changed `f`) every file is built; so too if the frame changed.
    """
    translation = run(["lake", "build", "Extracted"], project)
    if translation.returncode != 0:
        raise Calibration(f"FAIL {mutant.name}: errors outside the theorem files: the mutated translation does not build",
                          translation.stdout)
    mutated = fingerprints(project)
    shape = surface(project / "Extracted")
    if shape.frame != base.surface.frame:
        return None
    changed = {name for name, digest in base.prints.items() if mutated.get(name) != digest}
    changed |= {name for name in set(base.surface.attributes) | set(shape.attributes)
                if base.surface.attributes.get(name) != shape.attributes.get(name)}
    added = set(mutated) - set(base.prints)
    if any(not any(prefix in changed for prefix in prefixes(name)) for name in added):
        return None
    members = {name for attributes in (base.surface.attributes, shape.attributes)
               for name, line in attributes.items() if any(s in line for s in GLOBAL_SETS)}
    if changed & members:
        return None
    return sorted(name for name, names in base.reach.items() if names & changed)


def prefixes(name: str) -> list[str]:
    parts = name.split(".")
    return [".".join(parts[:i]) for i in range(1, len(parts))]


def apply_mutation(mutant: Mutant, source: Path) -> None:
    text = source.read_text()
    if text.count(mutant.before) != 1:
        raise Calibration(f"FAIL {mutant.name}: mutation site does not match exactly once")
    source.write_text(text.replace(mutant.before, mutant.after))


def calibrate(mutant: Mutant, scratch: Path, base: Baseline, whole: bool) -> str:
    """Return the calibration line, or raise `Calibration` with the evidence."""
    project = scratch / "proofs"
    project.mkdir()
    for name in ("lakefile.toml", "lean-toolchain", "lake-manifest.json", "Kernel.lean", "Audit.lean", "Depends.lean"):
        shutil.copy2(PROOFS / name, project / name)
    shutil.copytree(PROOFS / "Kernel", project / "Kernel")
    (project / ".lake").mkdir()
    os.symlink(PROOFS / ".lake" / "packages", project / ".lake" / "packages")

    started = time.monotonic()
    crate = scratch / "crate"
    shutil.copytree(KERNEL, crate, ignore=shutil.ignore_patterns("target"))
    apply_mutation(mutant, crate / "src" / mutant.file)
    extraction = run(["sh", str(PROOFS / "extract.sh"), str(crate), str(project / "Extracted")], ROOT)
    if extraction.returncode != 0:
        raise Calibration(f"FAIL {mutant.name}: the mutated kernel did not translate", extraction.stdout)

    # Rust source mutants face every theorem file that can tell the mutated
    # translation from the committed one, and the files declaring the named
    # theorems whatever the analysis says, as far as their imports still
    # build: the files that can fail in the ordinary full gate.
    homes = {base.homes.get(name) for name in mutant.fails}
    if None in homes:
        raise Calibration(f"FAIL {mutant.name}: no theorem file declares {sorted(n for n in mutant.fails if n not in base.homes)}")
    extracted = time.monotonic()
    targets = None if whole else affected(mutant, project, base)
    analysed = time.monotonic()
    if targets is None:
        command, weight = ["lake", "build"], len(base.reach)
    else:
        targets = sorted(set(targets) | homes | base.always)
        command, weight = ["lake", "build", *targets], len(targets)
    with base.builds.take(weight):
        building = time.monotonic()
        build = run(command, project)
    scope = (f"translated in {extracted - started:.0f}s, analysed in {analysed - extracted:.0f}s, "
             f"built {'every theorem file' if targets is None else ', '.join(targets)} "
             f"in {time.monotonic() - building:.0f}s (waited {building - analysed:.0f}s)")
    if build.returncode == 0:
        raise Calibration(f"FAIL {mutant.name}: the proofs still build after mutation")
    failures, unattributed = failing_theorems(build.stdout, project)
    if unattributed:
        raise Calibration(f"FAIL {mutant.name}: errors outside the theorem files: {unattributed}", build.stdout)
    expected = set(mutant.fails)
    if not failures or not expected <= failures:
        raise Calibration(f"FAIL {mutant.name}: expected {sorted(expected)} to fail, got {sorted(failures)}",
                          build.stdout + f"\nattributed failures: {sorted(failures)}")
    if failures - expected:
        raise Calibration(f"FAIL {mutant.name}: unexpected failing theorems {sorted(failures - expected)}",
                          build.stdout)
    return f"  {mutant.name}: {scope}\ncalibration: {mutant.name} rejected by {', '.join(sorted(failures))}"


def verdict(mutant: Mutant, base: Baseline, whole: bool) -> tuple[bool, str]:
    """(calibrated, text to print) for one mutant, in its own scratch directory;
    `whole` builds every theorem file."""
    with tempfile.TemporaryDirectory(prefix=f"mutant-{mutant.name}-") as directory:
        try:
            return True, calibrate(mutant, Path(directory), base, whole)
        except Calibration as error:
            return False, (error.log + "\n" if error.log else "") + str(error)


def jobs(count: int) -> int:
    """Concurrent calibrations (plan/0057 D5): each is one Charon/Aeneas run
    (single-threaded, proofs/extract.sh) plus scratch `lake build`s.
    PROOF_MUTANT_JOBS overrides the default: a third of the cores, at least 4
    and at most 12, so a shared host keeps most of its cores. The theorem
    files the scratch builds elaborate at once are bounded apart from this
    (`Baseline.builds`), at half the cores."""
    configured = os.environ.get("PROOF_MUTANT_JOBS")
    cores = os.cpu_count() or 4
    return max(1, min(count, int(configured) if configured else max(4, min(12, cores // 3))))


def sample() -> list[Mutant]:
    """The self-check's default mutants: the first of each kernel source file."""
    first: dict[str, Mutant] = {}
    for mutant in MUTANTS:
        first.setdefault(mutant.file, mutant)
    return list(first.values())


def main() -> None:
    arguments = sys.argv[1:]
    check = "--self-check" in arguments
    selected = set(arguments) - {"--self-check"}
    mutants = [m for m in MUTANTS if not selected or m.name in selected]
    if selected and len(mutants) != len(selected):
        raise SystemExit(f"unknown mutant(s): {sorted(selected - {m.name for m in mutants})}")
    if check and not selected:
        mutants = sample()
    try:
        base = baseline()
    except Calibration as error:
        raise SystemExit(error.log + "\n" + str(error))
    # Every mutant runs even after a failure, so one gate run reports them all;
    # verdicts are printed in declaration order whatever order they finish in.
    failed: list[str] = []
    with ThreadPoolExecutor(max_workers=jobs(len(mutants))) as pool:
        if check:
            # --self-check: each mutant both ways, the verdicts compared.
            selective = pool.map(lambda m: verdict(m, base, False), mutants)
            whole = pool.map(lambda m: verdict(m, base, True), mutants)
            for mutant, mine, theirs in zip(mutants, selective, whole):
                same = mine[0] == theirs[0] and mine[1].splitlines()[-1] == theirs[1].splitlines()[-1]
                print(f"self-check: {mutant.name}: {'same' if same else 'DIFFERENT'}: "
                      f"{mine[1].splitlines()[-1]}" + ("" if same else f" / full build: {theirs[1].splitlines()[-1]}"),
                      flush=True)
                if not same:
                    failed.append(mutant.name)
            if failed:
                raise SystemExit(f"FAIL: the selective build disagrees with the full build for {failed}")
            print(f"PROOF_SELF_CHECKS={len(mutants)}", flush=True)
            return
        whole = os.environ.get("PROOF_MUTANT_FULL", "") not in ("", "0")
        # The converge machine's files take the longest to build, so the
        # mutants that reach them start first rather than make the run's tail.
        first = {"converge.rs": 0, "deploy.rs": 1}
        started = {m.name: pool.submit(verdict, m, base, whole)
                   for m in sorted(mutants, key=lambda m: first.get(m.file, 2))}
        for mutant, (calibrated, text) in ((m, started[m.name].result()) for m in mutants):
            print(text, flush=True)
            if calibrated:
                # the result line `cargo tauten proofs` reads: calibration
                # holds exactly when the failing theorems are `fails`
                print("TAUTEN-PROOFS " + json.dumps({"mutant": mutant.name, "status": "killed",
                                                     "broken": sorted(mutant.fails)}), flush=True)
            else:
                failed.append(mutant.name)
    if failed:
        raise SystemExit(f"FAIL: {len(failed)} mutant(s) not calibrated: {failed}")
    print(f"PROOF_CALIBRATIONS={len(mutants)}", flush=True)


if __name__ == "__main__":
    main()
