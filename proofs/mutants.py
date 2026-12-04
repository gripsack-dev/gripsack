#!/usr/bin/env python3
"""Mutant calibration for the `proofs` gate.

Every moved kernel function gets at least one semantic mutation of its Rust
source. For each: copy the crate, apply the mutation, translate it exactly as
the gate does (proofs/extract.sh), build the theorems against the mutated
translation in a scratch copy of the lake project, and require the build to
FAIL inside the named theorem(s) — no other theorem may fail, and the
translation itself must still type-check. Interpreted barrier mutants instead
use the checked-in translation and must also exhibit the specified crash cut.
"""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
import os
import re
import shutil
import subprocess
import sys
import tempfile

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
    Mutant("transaction-identity-prefix", "selection.rs",
           "        while i < TRANSACTION_ID_BYTES {\n            if self.bytes[i] != other.bytes[i] {",
           "        while i + 1 < TRANSACTION_ID_BYTES {\n            if self.bytes[i] != other.bytes[i] {",
           ("Gripsack.Kernel.TransactionId.same_loop_spec",)),
    Mutant("gc-recovery-pending-ignored", "retention.rs",
           "    if recovery_pending {\n        return GcAdmission::RecoveryPending;\n    }",
           "    if recovery_pending && current.is_none() {\n        return GcAdmission::RecoveryPending;\n    }",
           ("Gripsack.Kernel.admit_gc_spec",)),
    Mutant("gc-corrupt-current-admitted", "retention.rs",
           "            if contains_generation(inventory.as_slice(), current) {\n                GcAdmission::Admitted\n            } else {\n                GcAdmission::CorruptCurrent\n            }",
           "            if contains_generation(inventory.as_slice(), current) {\n                GcAdmission::Admitted\n            } else {\n                GcAdmission::Admitted\n            }",
           ("Gripsack.Kernel.admit_gc_spec",)),
    Mutant("gc-newest-prefix", "retention.rs",
           "        let candidate = generations[i];",
           "        let candidate = generations[generations.len() - 1 - i];",
           ("Gripsack.Kernel.plan_prune_loop_spec",)),
    Mutant("gc-prunes-current", "retention.rs",
           "        if !names_generation(current, candidate) {\n            pruned.push(candidate);\n        }",
           "        pruned.push(candidate);",
           # `current` leaves the loop's signature, so the top-level proof breaks too
           ("Gripsack.Kernel.plan_prune_loop_spec", "Gripsack.Kernel.plan_prune_spec")),
    Mutant("gc-roots-in-deletion", "retention.rs",
           "        if !rooted(manifests, external, candidates[i].path()) {",
           "        if rooted(manifests, external, candidates[i].path()) {",
           ("Gripsack.Kernel.plan_delete_loop_spec",)),
    Mutant("gc-external-roots-ignored", "retention.rs",
           "    pinned(manifests, path) || contains_bytes(external, path)",
           "    pinned(manifests, path)",
           ("Gripsack.Kernel.rooted_spec",)),
    Mutant("gc-closure-ignores-needed", "retention.rs",
           "            if required(manifests, generation) {\n                Some(Unclosed::Required { generation })",
           "            if false {\n                Some(Unclosed::Required { generation })",
           ("Gripsack.Kernel.closes_spec",)),
    Mutant("gc-closure-ignores-missing", "retention.rs",
           "            if known(&manifest.facts.predecessors, inventory) {",
           "            if true {",
           ("Gripsack.Kernel.closes_spec",)),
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
    Mutant("select-lowercase-overflows", "select.rs",
           "        byte + 32\n",
           "        byte + 200\n",
           ("Gripsack.Kernel.Select.lower_total",)),
    Mutant("glob-star-stalls", "glob.rs",
           "                mark += 1;\n                n = mark;",
           "                mark += 0;\n                n = mark;",
           ("Gripsack.Kernel.Glob.matches_total",)),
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


def run(command: list[str], cwd: Path) -> subprocess.CompletedProcess:
    return subprocess.run(command, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          text=True, timeout=1800)


class Calibration(Exception):
    """One mutant's verdict: the message is the gate line, `log` the tool output."""

    def __init__(self, message: str, log: str = ""):
        super().__init__(message)
        self.log = log


def apply_mutation(mutant: Mutant, source: Path) -> None:
    text = source.read_text()
    if text.count(mutant.before) != 1:
        raise Calibration(f"FAIL {mutant.name}: mutation site does not match exactly once")
    source.write_text(text.replace(mutant.before, mutant.after))


def calibrate(mutant: Mutant, scratch: Path) -> str:
    """Return the calibration line, or raise `Calibration` with the evidence."""
    project = scratch / "proofs"
    project.mkdir()
    for name in ("lakefile.toml", "lean-toolchain", "lake-manifest.json", "Kernel.lean", "Audit.lean"):
        shutil.copy2(PROOFS / name, project / name)
    shutil.copytree(PROOFS / "Kernel", project / "Kernel")
    (project / ".lake").mkdir()
    os.symlink(PROOFS / ".lake" / "packages", project / ".lake" / "packages")

    crate = scratch / "crate"
    shutil.copytree(KERNEL, crate, ignore=shutil.ignore_patterns("target"))
    apply_mutation(mutant, crate / "src" / mutant.file)
    extraction = run(["sh", str(PROOFS / "extract.sh"), str(crate), str(project / "Extracted")], ROOT)
    if extraction.returncode != 0:
        raise Calibration(f"FAIL {mutant.name}: the mutated kernel did not translate", extraction.stdout)

    # Rust source mutants face the ordinary full gate, including every positive
    # target whose imports still build.
    build = run(["lake", "build"], project)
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
    return f"calibration: {mutant.name} rejected by {', '.join(sorted(failures))}"


def verdict(mutant: Mutant) -> tuple[bool, str]:
    """(calibrated, text to print) for one mutant, in its own scratch directory."""
    with tempfile.TemporaryDirectory(prefix=f"mutant-{mutant.name}-") as directory:
        try:
            return True, calibrate(mutant, Path(directory))
        except Calibration as error:
            return False, (error.log + "\n" if error.log else "") + str(error)


def jobs(count: int) -> int:
    """Concurrent calibrations (plan/0057 D5): each is one Charon/Aeneas run plus
    a scratch `lake build`; PROOF_MUTANT_JOBS overrides the default of 4."""
    configured = os.environ.get("PROOF_MUTANT_JOBS")
    return max(1, min(count, int(configured) if configured else 4))


def main() -> None:
    selected = set(sys.argv[1:])
    mutants = [m for m in MUTANTS if not selected or m.name in selected]
    if selected and len(mutants) != len(selected):
        raise SystemExit(f"unknown mutant(s): {sorted(selected - {m.name for m in mutants})}")
    # Every mutant runs even after a failure, so one gate run reports them all;
    # verdicts are printed in declaration order whatever order they finish in.
    failed: list[str] = []
    with ThreadPoolExecutor(max_workers=jobs(len(mutants))) as pool:
        for mutant, (calibrated, text) in zip(mutants, pool.map(verdict, mutants)):
            print(text, flush=True)
            if not calibrated:
                failed.append(mutant.name)
    if failed:
        raise SystemExit(f"FAIL: {len(failed)} mutant(s) not calibrated: {failed}")
    print(f"PROOF_CALIBRATIONS={len(mutants)}", flush=True)


if __name__ == "__main__":
    main()
