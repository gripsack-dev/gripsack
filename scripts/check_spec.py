#!/usr/bin/env python3
"""Fail when the specs, the proofs, the tests and the code drift apart
(docs/spec/README.md, "Drift is a failed check").

Standard library only. The rules, by their README row:

1. Claim IDs are unique; a claim has exactly one kind (lean, tlc, type, test or
   assume) and evidence. A claim row outside a claims table is an error.
2. A `lean` claim names theorems that are declared under `proofs/` and listed
   in the `claims` of `proofs/Audit.lean`.
4. A `tlc` claim names a model that exists and an invariant its `.cfg` lists.
5. A `test` claim names a file and a function that exist, and the file carries
   the marker `claim: ID`.
6. Every `claim: ID` marker in the repository names a claim some spec defines.
7. Every Rust file under `crates/` starts with `//! Spec: docs/spec/NAME.md`,
   that spec exists and, for a file under `src/`, lists it under **Code**;
   every path a spec lists under **Code** exists.

Evidence or code that does not exist yet is listed in `docs/spec/pending.txt`
as `ID-or-path #issue`. An entry whose evidence or path exists, or that names
nothing a spec states, is an error, so the file can only shrink.

Rules 3 and 8, the mutant half of rule 2, the closed-issue rule for pending
entries and the append-only corpus (SEL-9) are not checked here yet.
"""
from __future__ import annotations

import argparse
import re
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

KINDS = ("lean", "tlc", "type", "test", "assume")
SPEC_DIR = Path("docs/spec")
PENDING = SPEC_DIR / "pending.txt"
CLAIM_ID = re.compile(r"(?:[A-Z]{2,}-\d+|T[1-7])")
CLAIMS_HEADER = ["ID", "Statement", "Kind", "Evidence"]
MARKER = re.compile(rf"\bclaim: ({CLAIM_ID.pattern})\b")
HEADER = re.compile(r"//! Spec: (docs/spec/[A-Za-z0-9_.-]+\.md)\s*$")
TICKED = re.compile(r"`([^`]+)`")
THEOREM = re.compile(r"^\s*(?:@\[[^\]]*\]\s*)?(?:private\s+|protected\s+)?theorem\s+([^\s({:\[]+)")
# Top-level directories a spec may name directly; anything else under **Code**
# is relative to the `src/` of the crate named before it.
REPO_PREFIXES = ("crates/", "models/", "proofs/", "fuzz/", "e2e/", "scripts/", "tools/")
# Where `claim:` markers are looked for.
MARKER_ROOTS = ("crates", "fuzz", "e2e", "proofs", "models", "scripts", "tools/conda-helper/src")
MARKER_SUFFIXES = {".rs", ".py", ".lean", ".tla", ".cfg", ".sh"}
SKIPPED_DIRS = {"target", ".lake", ".venv", "__pycache__", "node_modules", "vendor", "Extracted"}
# These two quote markers as examples and plant them in scratch trees.
MARKER_EXEMPT = {"scripts/check_spec.py", "scripts/test_check_spec.py"}


@dataclass(frozen=True)
class Claim:
    id: str
    kind: str
    evidence: str
    where: str  # "docs/spec/NAME.md:LINE"


def cells(line: str) -> list[str] | None:
    """The cells of one Markdown table row, or None. A `|` inside a code span
    or after a backslash does not end a cell."""
    text = line.strip()
    if not text.startswith("|"):
        return None
    out: list[str] = []
    current: list[str] = []
    ticked = False
    escaped = False
    for char in text[1:]:
        if escaped:
            current.append(char)
            escaped = False
        elif char == "\\":
            current.append(char)
            escaped = True
        elif char == "`":
            ticked = not ticked
            current.append(char)
        elif char == "|" and not ticked:
            out.append("".join(current).strip())
            current = []
        else:
            current.append(char)
    if "".join(current).strip():
        out.append("".join(current).strip())
    return out


def bare(cell: str) -> str:
    return cell.strip().strip("`").strip()


def read_claims(text: str, name: str) -> tuple[list[Claim], list[str]]:
    """Rows of every `| ID | Statement | Kind | Evidence |` table."""
    claims: list[Claim] = []
    issues: list[str] = []
    inside = False
    for number, line in enumerate(text.splitlines(), 1):
        row = cells(line)
        where = f"{name}:{number}"
        if row is None:
            inside = False
            continue
        if row == CLAIMS_HEADER:
            inside = True
            continue
        if all(set(cell) <= set("-: ") for cell in row):
            continue
        if not inside:
            if len(row) == 4 and CLAIM_ID.fullmatch(bare(row[0])) and row[0].startswith("`"):
                issues.append(f"{where}: claim {bare(row[0])} is outside a claims table (a blank line ends a table)")
            continue
        if len(row) != 4:
            issues.append(f"{where}: a claims row has {len(row)} cells, not ID, statement, kind and evidence")
            continue
        identifier, statement, kind, evidence = bare(row[0]), row[1], bare(row[2]), row[3]
        if not CLAIM_ID.fullmatch(identifier):
            issues.append(f"{where}: {identifier!r} is not a claim ID")
            continue
        if kind not in KINDS:
            issues.append(f"{where}: claim {identifier} has kind {kind!r}; exactly one of {', '.join(KINDS)}")
        if not statement.strip():
            issues.append(f"{where}: claim {identifier} has no statement")
        if not evidence.strip():
            issues.append(f"{where}: claim {identifier} has no evidence")
        claims.append(Claim(identifier, kind, evidence, where))
    return claims, issues


def primary(evidence: str) -> list[str]:
    """Code spans of the strongest evidence: what precedes the first `;`."""
    return TICKED.findall(evidence.split(";", 1)[0])


def code_paths(text: str) -> list[str]:
    """Repository paths named by the first paragraph under `## Code`."""
    lines = text.splitlines()
    try:
        start = lines.index("## Code") + 1
    except ValueError:
        return []
    paragraph: list[str] = []
    for line in lines[start:]:
        if line.startswith("## "):
            break
        if line.strip():
            paragraph.append(line)
        elif paragraph:
            break
    body = " ".join(paragraph)
    paths: list[str] = []
    crate = None
    for match in TICKED.finditer(body):
        token = match.group(1)
        if re.fullmatch(r"gripsack(-[a-z]+)?", token) and body[match.end():match.end() + 1] == ":":
            crate = token
        elif token.startswith(REPO_PREFIXES):
            paths.append(token)
        elif crate and re.fullmatch(r"[a-z0-9_/]+(\.rs|/)", token):
            paths.append(f"crates/{crate}/src/{token}")
    return paths


def walk(root: Path, top: str, suffixes: set[str]) -> list[Path]:
    base = root / top
    if not base.is_dir():
        return []
    found = []
    for path in sorted(base.rglob("*")):
        if path.suffix in suffixes and path.is_file() and not SKIPPED_DIRS & set(path.relative_to(root).parts):
            found.append(path)
    return found


def lean_theorems(root: Path) -> set[str]:
    """Full names of the theorems declared in the Lean sources under proofs/."""
    names: set[str] = set()
    for path in walk(root, "proofs", {".lean"}):
        stack: list[str] = []
        for line in path.read_text().splitlines():
            opened = re.match(r"\s*namespace\s+(\S+)", line)
            closed = re.match(r"\s*end\s+(\S+)", line)
            declared = THEOREM.match(line)
            if opened:
                stack.append(opened.group(1))
            elif closed and stack and stack[-1] == closed.group(1):
                stack.pop()
            elif declared:
                names.add(".".join([*stack, declared.group(1)]))
    return names


def audited(root: Path) -> set[str]:
    """The `claims` list of proofs/Audit.lean."""
    path = root / "proofs" / "Audit.lean"
    if not path.is_file():
        return set()
    listed = re.search(r"def claims\b[^\[]*\[(.*?)\]", path.read_text(), re.S)
    return set(re.findall(r"``([\w.]+)", listed.group(1))) if listed else set()


def read_pending(root: Path) -> tuple[dict[str, str], list[str]]:
    entries: dict[str, str] = {}
    issues: list[str] = []
    path = root / PENDING
    if not path.is_file():
        return entries, issues
    for number, line in enumerate(path.read_text().splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        fields = line.split()
        where = f"{PENDING}:{number}"
        if len(fields) != 2 or not re.fullmatch(r"#\d+", fields[1]):
            issues.append(f"{where}: expected `ID-or-path #issue`")
        elif fields[0] in entries:
            issues.append(f"{where}: {fields[0]} is listed twice")
        else:
            entries[fields[0]] = fields[1]
    return entries, issues


def missing_evidence(claim: Claim, root: Path, theorems: set[str], audit: set[str]) -> list[str]:
    """What the claim's primary evidence names and the tree does not have."""
    names = primary(claim.evidence)
    missing: list[str] = []
    if claim.kind == "lean":
        cited = [name for name in names if name.startswith("Gripsack.")]
        if not cited:
            missing.append("no theorem named (a full name starting with `Gripsack.`)")
        for name in cited:
            if name not in theorems:
                missing.append(f"theorem {name} is not declared under proofs/")
            elif name not in audit:
                missing.append(f"theorem {name} is not in the claims list of proofs/Audit.lean")
    elif claim.kind == "tlc":
        cited = [name for name in names if name.startswith("models/")]
        if not cited:
            missing.append("no model named (`models/FILE.tla:Invariant`)")
        for name in cited:
            model, _, invariant = name.partition(":")
            if not (root / model).is_file():
                missing.append(f"model {model} does not exist")
            elif invariant:
                cfg = (root / model).with_suffix(".cfg")
                if not cfg.is_file() or not re.search(rf"\b{re.escape(invariant)}\b", cfg.read_text()):
                    missing.append(f"{cfg.relative_to(root)} does not check {invariant}")
    elif claim.kind == "test":
        cited = [name for name in names if name.startswith(REPO_PREFIXES)]
        if not cited:
            missing.append("no test named (`PATH::NAME` from the repository root)")
        for name in cited:
            file, _, function = name.partition("::")
            path = root / file
            if not path.is_file():
                missing.append(f"{file} does not exist")
                continue
            text = path.read_text()
            if function:
                prefix = r"def\s+(?:test_)?" if path.suffix == ".py" else r"fn\s+"
                if not re.search(rf"\b{prefix}{re.escape(function)}\b", text):
                    missing.append(f"{file} has no test {function}")
                    continue
            if not re.search(rf"\bclaim: {re.escape(claim.id)}\b", text):
                missing.append(f"{file} does not carry the marker `claim: {claim.id}`")
    return missing


def check(root: Path) -> list[str]:
    issues: list[str] = []
    spec_dir = root / SPEC_DIR
    specs = {path.name: path.read_text() for path in sorted(spec_dir.glob("*.md"))} if spec_dir.is_dir() else {}
    if not specs:
        return [f"{SPEC_DIR}: no specs found"]
    pending, pending_issues = read_pending(root)
    issues.extend(pending_issues)
    used: set[str] = set()

    def settle(key: str, missing: list[str], where: str, what: str) -> None:
        """Absent and pending is fine; absent and unlisted, or present and listed, is not."""
        if missing and key in pending:
            used.add(key)
        elif missing:
            for reason in missing:
                issues.append(f"{where}: {what}: {reason} (or list `{key} #issue` in {PENDING})")
        elif key in pending:
            used.add(key)
            issues.append(f"{PENDING}: {key} is listed as pending but exists; delete the line")

    # Rules 1, 2, 4, 5.
    claims: dict[str, Claim] = {}
    theorems, audit = lean_theorems(root), audited(root)
    for name, text in specs.items():
        found, table_issues = read_claims(text, str(SPEC_DIR / name))
        issues.extend(table_issues)
        for claim in found:
            if claim.id in claims:
                issues.append(f"{claim.where}: claim {claim.id} is already defined at {claims[claim.id].where}")
                continue
            claims[claim.id] = claim
            if claim.kind in ("lean", "tlc", "test") and claim.evidence.strip():
                settle(claim.id, missing_evidence(claim, root, theorems, audit), claim.where, f"claim {claim.id}")

    # Rule 6.
    for top in MARKER_ROOTS:
        for path in walk(root, top, MARKER_SUFFIXES):
            relative = path.relative_to(root).as_posix()
            if relative in MARKER_EXEMPT:
                continue
            for number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
                for identifier in MARKER.findall(line):
                    if identifier not in claims:
                        issues.append(f"{relative}:{number}: marker `claim: {identifier}` names a claim no spec defines")

    # Rule 7.
    listed = {name: code_paths(text) for name, text in specs.items()}
    for name, paths in listed.items():
        for path in paths:
            exists = (root / path).is_dir() if path.endswith("/") else (root / path).is_file()
            settle(path, [] if exists else ["it does not exist"], str(SPEC_DIR / name), f"Code path {path}")
    for path in walk(root, "crates", {".rs"}):
        relative = path.relative_to(root).as_posix()
        with path.open(errors="replace") as source:
            header = HEADER.match(source.readline())
        if not header:
            issues.append(f"{relative}: the first line must be `//! Spec: docs/spec/NAME.md`")
            continue
        spec = Path(header.group(1)).name
        if spec not in specs:
            issues.append(f"{relative}: the header names {header.group(1)}, which does not exist")
        elif "/src/" in relative and not any(
            relative == entry or (entry.endswith("/") and relative.startswith(entry)) for entry in listed[spec]
        ):
            issues.append(f"{relative}: {header.group(1)} does not list this file under Code")

    for key in sorted(set(pending) - used):
        issues.append(f"{PENDING}: {key} is not a claim with checked evidence or a Code path of any spec")
    return issues


# --- self-check -----------------------------------------------------------

SCRATCH_SPEC = """# Toy

## Code

`gripsack-kernel`: `toy.rs`, `later.rs`. Model: `models/Toy.tla`.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `TOY-1` | It holds | lean | `Gripsack.Kernel.Toy.holds` |
| `TOY-2` | It runs | test | `crates/gripsack-kernel/tests/toy.rs::runs` |
| `TOY-3` | It cannot be built wrong | type | `Toy` has no public constructor |
| `TOY-4` | It never breaks | tlc | `models/Toy.tla:Safe` |
| `TOY-5` | It will hold | lean | `Gripsack.Kernel.Toy.later` |
| `TOY-6` | It is checked end to end | test | `e2e/test_toy.py::flow`; `crates/gripsack-kernel/tests/toy.rs::runs` |
"""
SCRATCH_FILES = {
    "docs/spec/toy.md": SCRATCH_SPEC,
    "docs/spec/pending.txt": "# later\nTOY-5 #1\ncrates/gripsack-kernel/src/later.rs #1\n",
    "crates/gripsack-kernel/src/toy.rs": "//! Spec: docs/spec/toy.md\n/// claim: TOY-1\npub fn toy() {}\n",
    "crates/gripsack-kernel/tests/toy.rs": "//! Spec: docs/spec/toy.md\n// claim: TOY-2\n#[test]\nfn runs() {}\n",
    "e2e/test_toy.py": "# claim: TOY-6\ndef test_flow():\n    pass\n",
    "models/Toy.tla": "---- MODULE Toy ----\n====\n",
    "models/Toy.cfg": "INVARIANT Safe\n",
    "proofs/Kernel/Toy.lean": "namespace Gripsack.Kernel.Toy\ntheorem holds : True := trivial\nend Gripsack.Kernel.Toy\n",
    "proofs/Audit.lean": "def claims : List Name := [\n  ``Gripsack.Kernel.Toy.holds\n]\n",
}


def scratch_tree(root: Path) -> None:
    for name, text in SCRATCH_FILES.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


def _replace(name: str, old: str, new: str):
    def mutate(root: Path) -> None:
        path = root / name
        text = path.read_text()
        if old not in text:
            raise AssertionError(f"self-check mutation does not apply: {old!r} in {name}")
        path.write_text(text.replace(old, new))
    return mutate


def _write(name: str, text: str):
    def mutate(root: Path) -> None:
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    return mutate


def _remove(name: str):
    return lambda root: (root / name).unlink()


def _both(first, second):
    def mutate(root: Path) -> None:
        first(root)
        second(root)
    return mutate


SPEC, TEST = "docs/spec/toy.md", "crates/gripsack-kernel/tests/toy.rs"
# (what is planted, how, a fragment of the report it must cause)
CASES = [
    ("a duplicate claim ID", _replace(SPEC, "| `TOY-3` | It cannot", "| `TOY-2` | It cannot"), "TOY-2 is already defined"),
    ("two kinds on one claim", _replace(SPEC, "| type |", "| type, test |"), "has kind 'type, test'"),
    ("an unknown kind", _replace(SPEC, "| type |", "| proved |"), "has kind 'proved'"),
    ("a claim without evidence", _replace(SPEC, "`Toy` has no public constructor", " "), "TOY-3 has no evidence"),
    ("a claim row after a blank line", _replace(SPEC, "| `TOY-4`", "\n| `TOY-4`"), "TOY-4 is outside a claims table"),
    ("a theorem deleted from the Lean sources", _replace("proofs/Kernel/Toy.lean", "theorem holds", "def holds"),
     "theorem Gripsack.Kernel.Toy.holds is not declared"),
    ("a theorem deleted from Audit.lean", _replace("proofs/Audit.lean", "``Gripsack.Kernel.Toy.holds", ""),
     "is not in the claims list of proofs/Audit.lean"),
    ("a renamed test", _replace(TEST, "fn runs", "fn walks"), "has no test runs"),
    ("a deleted test file", _remove(TEST), "tests/toy.rs does not exist"),
    ("a test without its marker", _replace(TEST, "// claim: TOY-2\n", ""), "does not carry the marker `claim: TOY-2`"),
    ("a renamed Python test", _replace("e2e/test_toy.py", "test_flow", "test_other"), "has no test flow"),
    ("an invariant the cfg does not check", _replace("models/Toy.cfg", "Safe", "Live"), "does not check Safe"),
    ("a deleted model", _remove("models/Toy.tla"), "models/Toy.tla does not exist"),
    ("a marker for an undefined claim", _replace(TEST, "fn runs", "// claim: TOY-9\nfn runs"), "names a claim no spec defines"),
    ("a module without a header", _replace("crates/gripsack-kernel/src/toy.rs", "//! Spec: docs/spec/toy.md\n", ""),
     "the first line must be"),
    ("a header naming a missing spec", _replace(TEST, "docs/spec/toy.md", "docs/spec/gone.md"), "which does not exist"),
    ("a module no spec lists", _write("crates/gripsack-kernel/src/stray.rs", "//! Spec: docs/spec/toy.md\n"),
     "does not list this file under Code"),
    ("a Code path that does not exist", _remove("crates/gripsack-kernel/src/toy.rs"), "Code path crates/gripsack-kernel/src/toy.rs"),
    ("a pending claim whose evidence exists",
     _both(_replace("proofs/Kernel/Toy.lean", "theorem holds", "theorem later : True := trivial\ntheorem holds"),
           _replace("proofs/Audit.lean", "holds\n", "holds,\n  ``Gripsack.Kernel.Toy.later\n")),
     "TOY-5 is listed as pending but exists"),
    ("a pending path that exists", _write("crates/gripsack-kernel/src/later.rs", "//! Spec: docs/spec/toy.md\n"),
     "later.rs is listed as pending but exists"),
    ("a pending entry that names nothing", _replace("docs/spec/pending.txt", "TOY-5 #1", "TOY-5 #1\nTOY-8 #1"),
     "TOY-8 is not a claim"),
    ("a pending entry without an issue", _replace("docs/spec/pending.txt", "TOY-5 #1", "TOY-5"), "expected `ID-or-path #issue`"),
]


def self_check() -> list[str]:
    """The clean scratch tree passes; each planted violation is reported."""
    failures: list[str] = []
    with tempfile.TemporaryDirectory() as scratch:
        clean = Path(scratch) / "clean"
        scratch_tree(clean)
        control = check(clean)
        if control:
            failures.append(f"self-check failed: the clean tree is rejected: {control}")
        for number, (label, mutate, needle) in enumerate(CASES):
            root = Path(scratch) / f"case{number}"
            scratch_tree(root)
            mutate(root)
            if not any(needle in issue for issue in check(root)):
                failures.append(f"self-check failed: {label} is not reported")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--self-check", action="store_true", help="plant one violation of each rule and require its report")
    args = parser.parse_args()
    issues = check(args.root)
    if issues:
        for issue in issues:
            print(f"spec drift: {issue}", file=sys.stderr)
        return 1
    if args.self_check:
        failures = self_check()
        if failures:
            for failure in failures:
                print(failure, file=sys.stderr)
            return 1
        print(f"ok: {len(CASES)} planted violations all reported")
    print("ok: specs, claims, proofs, tests and module headers agree")
    return 0


if __name__ == "__main__":
    sys.exit(main())
