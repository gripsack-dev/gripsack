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

And the corpora of `tests/corpus/assets/` and `tests/corpus/trees/` are well
formed and append-only (SEL-9): every row of `expected.tsv` is covered by a
seal in `sealed.txt`, and a seal no longer matches once a row under it, or
the list a row names, is changed, moved or removed. `--seal` prints the line
that seals new rows.

Evidence or code that does not exist yet is listed in `docs/spec/pending.txt`
as `ID-or-path #issue`. An entry whose evidence or path exists, or that names
nothing a spec states, is an error, so the file can only shrink.

Rules 3 and 8, the mutant half of rule 2 and the closed-issue rule for pending
entries are not checked here yet.
"""
from __future__ import annotations

import argparse
import hashlib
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
ASSET_CORPUS = Path("tests/corpus/assets")
TREE_CORPUS = Path("tests/corpus/trees")
ASSET_COLUMNS = ["release", "repo", "tag", "result", "pin", "asset"]
TREE_COLUMNS = ["release", "repo", "tag", "asset", "strip", "commands", "pin_strip", "pin_commands"]
TREE_KINDS = ("dir", "program", "script", "library", "other")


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


def glob_matches(pattern: str, name: str) -> bool:
    """The glob of select.md: `*` is any run, `?` is one byte, all else is literal."""
    parts = (".*" if char == "*" else "." if char == "?" else re.escape(char) for char in pattern)
    return re.fullmatch("".join(parts), name, re.S) is not None


def asset_row(fields: list[str], names: list[str]) -> list[str]:
    """What is wrong with one row of the asset corpus, given its release's names."""
    _, _, _, result, pin, asset = fields
    wrong: list[str] = []
    if any(not name or name != name.strip() or len(name.split()) != 1 for name in names) or len(set(names)) != len(names):
        wrong.append("its list has an empty, repeated or spaced name")
    picked = result.split(" ")
    if result == "NONE":
        picked = []
    elif picked[0] == "MANY":
        picked = picked[1:]
        if len(picked) < 2:
            wrong.append("MANY needs at least two candidates")
    elif len(picked) != 1:
        wrong.append(f"result {result!r} is not a name, NONE or MANY with candidates")
    wrong.extend(f"result names {name}, which its list does not have" for name in picked if name not in names)
    if pin != "-" and pin not in names:
        wrong.append(f"pin {pin} is not in its list")
    if asset != "-":
        matched = [name for name in names if glob_matches(asset, name)]
        if pin == "-" or matched != [pin]:
            wrong.append(f"asset {asset!r} must match the pin and nothing else; it matches {matched}")
    elif pin != "-" and result != pin:
        wrong.append("the pick is not the pin, so the row must give the `asset` line that selects the pin")
    return wrong


def tree_row(fields: list[str], lines: list[str]) -> list[str]:
    """What is wrong with one row of the tree corpus, given its archive's listing."""
    wrong: list[str] = []
    kinds: dict[str, str] = {}
    for line in lines:
        kind, _, path = line.partition("\t")
        if kind not in TREE_KINDS or not path or path in kinds:
            wrong.append(f"listing line {line!r} is not `KIND<tab>PATH` with a new path and a kind of {', '.join(TREE_KINDS)}")
        kinds[path] = kind
    top = next(iter(kinds), "").split("/")[0]
    for strip, commands, programs in ((fields[4], fields[5], True), (fields[6], fields[7], False)):
        if strip not in ("0", "1"):
            wrong.append(f"strip {strip!r} is not 0 or 1")
        for command in [] if commands == "NONE" else commands.split(" "):
            kind = kinds.get(f"{top}/{command}" if strip == "1" else command)
            if kind is None or (programs and kind not in ("program", "script")):
                wrong.append(f"command {command} is not {'a program or script' if programs else 'an entry'} of its listing")
    return wrong


CORPORA = ((ASSET_CORPUS, ASSET_COLUMNS, asset_row), (TREE_CORPUS, TREE_COLUMNS, tree_row))


def corpus_rows(root: Path, corpus: Path) -> tuple[list[tuple[str, bytes]], list[str]]:
    """The rows of `expected.tsv`, each with the bytes of the list it names."""
    columns, validate = next((columns, validate) for path, columns, validate in CORPORA if path == corpus)
    issues: list[str] = []
    rows: list[tuple[str, bytes]] = []
    expected = root / corpus / "expected.tsv"
    if not expected.is_file():
        return rows, [f"{corpus}/expected.tsv does not exist"]
    lines = expected.read_text().split("\n")
    if lines[0] != "# " + "\t".join(columns) or lines[-1] != "":
        issues.append(f"{corpus}/expected.tsv: the first line is the header `# {' '.join(columns)}` and the last ends in a newline")
    seen: set[str] = set()
    for number, line in enumerate(lines[1:-1], 2):
        where = f"{corpus}/expected.tsv:{number}"
        fields = line.split("\t")
        if len(fields) != len(columns) or not all(fields):
            issues.append(f"{where}: a row has the {len(columns)} tab-separated fields of the header")
            continue
        release = fields[0]
        listing = root / corpus / f"{release}.txt"
        if not re.fullmatch(r"[a-z]+/[A-Za-z0-9._-]+", release) or release in seen:
            issues.append(f"{where}: release {release!r} is repeated or is not GROUP/NAME")
        elif not listing.is_file():
            issues.append(f"{where}: {corpus}/{release}.txt does not exist")
        else:
            seen.add(release)
            content = listing.read_bytes()
            rows.append((line, content))
            names = content.decode(errors="replace").split("\n")
            if names.pop() != "":
                issues.append(f"{where}: {corpus}/{release}.txt does not end in a newline")
            issues.extend(f"{where}: {reason}" for reason in validate(fields, names))
    for path in sorted((root / corpus).rglob("*.txt")):
        release = path.relative_to(root / corpus).with_suffix("").as_posix()
        if release != "sealed" and release not in seen:
            issues.append(f"{corpus}/{release}.txt is named by no row of expected.tsv")
    return rows, issues


def corpus_seal(rows: list[tuple[str, bytes]]) -> str:
    """One digest over rows and the lists they name, in order."""
    digest = hashlib.sha256()
    for line, content in rows:
        digest.update(line.encode() + b"\n" + hashlib.sha256(content).hexdigest().encode() + b"\n")
    return digest.hexdigest()


# claim: SEL-9
def corpus_append_only(root: Path) -> list[str]:
    """A recorded result never changes: every seal still matches the rows it
    was made over, and the last seal covers every row. To add releases, append
    rows and then the line `--seal` prints; never edit either file above that."""
    return [issue for corpus, _, _ in CORPORA for issue in sealed_corpus(root, corpus)]


def sealed_corpus(root: Path, corpus: Path) -> list[str]:
    rows, issues = corpus_rows(root, corpus)
    sealed = root / corpus / "sealed.txt"
    covered = 0
    for number, line in enumerate(sealed.read_text().splitlines() if sealed.is_file() else [], 1):
        where = f"{corpus}/sealed.txt:{number}"
        seal = re.fullmatch(r"(\d+) ([0-9a-f]{64})", line)
        if not seal or int(seal.group(1)) <= covered:
            issues.append(f"{where}: expected `ROWS SHA256` with more rows than the line before")
            continue
        covered = int(seal.group(1))
        if covered > len(rows) or corpus_seal(rows[:covered]) != seal.group(2):
            issues.append(
                f"{where}: the first {covered} rows of expected.tsv or their lists are not what was sealed; "
                "the corpus is append-only (SEL-9): restore them"
            )
    if covered < len(rows):
        issues.append(
            f"{corpus}/sealed.txt: rows {covered + 1} to {len(rows)} of expected.tsv are not sealed; "
            f"append `{len(rows)} {corpus_seal(rows)}` (scripts/check_spec.py --seal)"
        )
    return issues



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
    issues.extend(corpus_append_only(root))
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
SCRATCH_EXPECTED = "".join("\t".join(row) + "\n" for row in [
    ["# release", "repo", "tag", "result", "pin", "asset"],
    ["tools/toy", "o/toy", "v1", "toy-linux-x64-musl.tar.gz", "toy-linux-x64-gnu.tar.gz", "*-gnu.tar.gz"],
    ["sample/a__b", "a/b", "v2", "b-linux-amd64", "-", "-"],
    ["sample/c__d", "c/d", "v3", "NONE", "-", "-"],
])
SCRATCH_TREES = "".join("\t".join(row) + "\n" for row in [
    ["# release", "repo", "tag", "asset", "strip", "commands", "pin_strip", "pin_commands"],
    ["tools/toy", "o/toy", "v1", "toy-linux-x64-musl.tar.gz", "1", "bin/toy", "1", "bin/toy"],
])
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
    "tests/corpus/assets/tools/toy.txt": "toy-linux-x64-gnu.tar.gz\ntoy-linux-x64-musl.tar.gz\ntoy.sha256\n",
    "tests/corpus/assets/sample/a__b.txt": "b-linux-amd64\nb-cli-linux-amd64\nb-lsp-linux-amd64\n",
    "tests/corpus/assets/sample/c__d.txt": "d-darwin.zip\n",
    "tests/corpus/assets/expected.tsv": SCRATCH_EXPECTED,
    "tests/corpus/trees/tools/toy.txt": "dir\ttoy-1\ndir\ttoy-1/bin\nprogram\ttoy-1/bin/toy\nlibrary\ttoy-1/bin/libtoy.so\nother\ttoy-1/README\n",
    "tests/corpus/trees/expected.tsv": SCRATCH_TREES,
}


def scratch_tree(root: Path) -> None:
    for name, text in SCRATCH_FILES.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    # Sealed in two steps, as a corpus that has been appended to once.
    rows, _ = corpus_rows(root, ASSET_CORPUS)
    (root / ASSET_CORPUS / "sealed.txt").write_text(f"2 {corpus_seal(rows[:2])}\n3 {corpus_seal(rows)}\n")
    rows, _ = corpus_rows(root, TREE_CORPUS)
    (root / TREE_CORPUS / "sealed.txt").write_text(f"1 {corpus_seal(rows)}\n")


def _reseal(root: Path) -> None:
    """What someone does to hide a change: drop the seals and make one anew."""
    for corpus, _, _ in CORPORA:
        rows, _ = corpus_rows(root, corpus)
        (root / corpus / "sealed.txt").write_text(f"{len(rows)} {corpus_seal(rows)}\n")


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
LISTS = "tests/corpus/assets/"
TREES = "tests/corpus/trees/"
EXPECTED = LISTS + "expected.tsv"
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
    ("a recorded pick that changed", _replace(EXPECTED, "b-linux-amd64\t", "b-cli-linux-amd64\t"), "sealed.txt:1: the first 2 rows"),
    ("a recorded refusal that became a pick", _replace(EXPECTED, "NONE", "d-darwin.zip"), "sealed.txt:2: the first 3 rows"),
    ("a recorded row that was removed", _replace(EXPECTED, "sample/a__b\ta/b\tv2\tb-linux-amd64\t-\t-\n", ""), "are not what was sealed"),
    ("recorded rows in another order",
     _replace(EXPECTED, SCRATCH_EXPECTED.split("\n", 1)[1], "".join(reversed(SCRATCH_EXPECTED.split("\n", 1)[1].splitlines(True)))),
     "are not what was sealed"),
    ("a recorded asset list that changed", _replace(LISTS + "sample/c__d.txt", "d-darwin.zip", "d-linux-x64.zip"),
     "sealed.txt:2: the first 3 rows"),
    ("a row that no seal covers",
     _both(_write(LISTS + "sample/e__f.txt", "f-linux-x64\n"),
           _replace(EXPECTED, "\tNONE\t-\t-\n", "\tNONE\t-\t-\nsample/e__f\te/f\tv4\tf-linux-x64\t-\t-\n")),
     "rows 4 to 4 of expected.tsv are not sealed"),
    ("a seal that is not `ROWS SHA256`", _replace(LISTS + "sealed.txt", "\n3 ", "\n1 "), "more rows than the line before"),
    ("a pick the list does not have",
     _both(_replace(EXPECTED, "\tb-linux-amd64\t", "\tb-linux-arm64\t"), _reseal), "which its list does not have"),
    ("a pin the pick misses without an asset line", _both(_replace(EXPECTED, "*-gnu.tar.gz", "-"), _reseal),
     "must give the `asset` line"),
    ("an asset line that matches two names", _both(_replace(EXPECTED, "*-gnu.tar.gz", "*.tar.gz"), _reseal), "must match the pin and nothing else"),
    ("MANY with one candidate", _both(_replace(EXPECTED, "\tb-linux-amd64\t", "\tMANY b-linux-amd64\t"), _reseal), "MANY needs at least two"),
    ("a list no row names", _write(LISTS + "sample/stray.txt", "x\n"), "stray.txt is named by no row"),
    ("a row whose list is missing", _remove(LISTS + "sample/c__d.txt"), "sample/c__d.txt does not exist"),
    ("a corpus without its expected file", _remove(EXPECTED), "expected.tsv does not exist"),
    ("recorded commands that changed", _replace(TREES + "expected.tsv", "1\tbin/toy\t1", "1\tNONE\t1"), "trees/sealed.txt:1: the first 1 rows"),
    ("a recorded listing that changed", _replace(TREES + "tools/toy.txt", "library", "program"), "trees/sealed.txt:1: the first 1 rows"),
    ("a library recorded as a command",
     _both(_replace(TREES + "expected.tsv", "1\tbin/toy\t1", "1\tbin/toy bin/libtoy.so\t1"), _reseal),
     "command bin/libtoy.so is not a program or script"),
    ("a strip that is not 0 or 1", _both(_replace(TREES + "expected.tsv", "\t1\tbin/toy\t1\t", "\t2\tbin/toy\t1\t"), _reseal), "strip '2' is not 0 or 1"),
    ("a listing line without a kind", _both(_replace(TREES + "tools/toy.txt", "other\t", "file\t"), _reseal), "is not `KIND<tab>PATH`"),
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
    parser.add_argument("--seal", action="store_true", help="print the line that seals the rows appended to the corpus")
    args = parser.parse_args()
    if args.seal:
        status = 0
        for corpus, _, _ in CORPORA:
            rows, issues = corpus_rows(args.root, corpus)
            for issue in issues:
                print(f"spec drift: {issue}", file=sys.stderr)
            if issues:
                status = 1
            else:
                print(f"{corpus}/sealed.txt: {len(rows)} {corpus_seal(rows)}")
        return status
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
    print("ok: specs, claims, proofs, tests, module headers and the corpus agree")
    return 0


if __name__ == "__main__":
    sys.exit(main())
