#!/usr/bin/env python3
"""Fail when the specs, the proofs, the tests and the code drift apart
(docs/spec/README.md, "Drift is a failed check").

Standard library only. The rules, by their README row:

1. Claim IDs are unique; a claim has exactly one kind (lean, tlc, type, test or
   assume) and evidence. A claim row outside a claims table is an error.
2. A `lean` claim names theorems that are declared under `proofs/`, listed
   in the `claims` of `proofs/Audit.lean`, and calibrated by a `ClaimSpec`
   in `proofs/Audit.lean` (`Tauten.Calibrate`).
3. Every theorem of `claims` is cited by a claim, and every `ClaimSpec`
   calibrates at least one theorem that a cited claim reaches.
4. A `tlc` claim names a model that exists and an invariant its `.cfg` lists.
5. A `test` claim names a file and a function that exist, and the file carries
   the marker `claim: ID`.
6. Every `claim: ID` marker in the repository names a claim some spec defines.
7. Every Rust file under `crates/` starts with `//! Spec: docs/spec/NAME.md`,
   that spec exists and, for a file under `src/`, lists it under **Code**;
   every path a spec lists under **Code** exists.
8. Every `Code` of `gripsack-manifest::diag` is in the table of codes of
   `docs/spec/cli.md` and has a fixture under
   `crates/gripsack/tests/fixtures/diagnostics/`; every code of that table is
   a `Code`.

A theorem reaches the theorems its statement and proof name, resolved in its
namespaces as Lean does, and, when its proof uses the `step` tactic, every
`@[step]` theorem of its file and the files that file imports; then
transitively. This over-approximates what the proof term uses and needs no
Lean: the `proofs` gate builds every mutant and checks where it fails.

And the corpora of `tests/corpus/assets/` and `tests/corpus/trees/` are well
formed and append-only (SEL-9): every row of `expected.tsv` is covered by a
seal in `sealed.txt`, and a seal no longer matches once a row under it, or
the list a row names, is changed, moved or removed. `--seal` prints the line
that seals new rows.

Evidence, code or a code of the table that does not exist yet is listed in
`docs/spec/pending.txt` as `ID-or-path-or-code #issue`. An entry whose
evidence, path or code exists, or that names nothing a spec states, is an
error, so the file can only shrink. With `--issues FILE`, a list of the
numbers of closed issues (one a line, as `gh issue list --state closed --json
number --jq '.[].number'` prints them), an entry whose issue is closed is an
error too. The gate runs offline and does not pass the list; `python3
scripts/local_ci.py test` fetches it on the host and runs this script with it.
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
AUDIT = Path("proofs/Audit.lean")
DIAG = Path("crates/gripsack-manifest/src/diag/code.rs")
CODES_SPEC = SPEC_DIR / "cli.md"
FIXTURES = Path("crates/gripsack/tests/fixtures/diagnostics")
DIAG_CODE = re.compile(r"\b([EW]\d{4})\b")
LEAN_DECLARATION = re.compile(
    r"^\s*(?:@\[([^\]]*)\]\s*)?(?:(?:private|protected|noncomputable|partial|unsafe)\s+)*"
    r"(theorem|lemma|def|abbrev|instance|structure|inductive|class|opaque|axiom|example)\b\s*([^\s({:\[]+)?"
)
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


@dataclass
class Theorem:
    module: str
    namespaces: list[str]
    body: list[str]
    step: bool  # tagged `@[step]`, so the `step` tactic may use it unnamed


def lean_declarations(root: Path) -> tuple[dict[str, Theorem], dict[str, list[str]]]:
    """The theorems under proofs/ with their text, and each file's imports."""
    theorems: dict[str, Theorem] = {}
    imports: dict[str, list[str]] = {}
    for path in walk(root, "proofs", {".lean"}):
        module = ".".join(path.relative_to(root / "proofs").with_suffix("").parts)
        imports[module] = []
        stack: list[str] = []
        current: Theorem | None = None
        attributes = ""
        for line in path.read_text().splitlines():
            imported = re.match(r"import\s+(\S+)", line)
            opened = re.match(r"\s*namespace\s+(\S+)", line)
            closed = re.match(r"\s*end\s+(\S+)", line)
            alone = re.fullmatch(r"\s*@\[([^\]]*)\]\s*", line)
            declared = LEAN_DECLARATION.match(line)
            if imported:
                imports[module].append(imported.group(1))
            elif alone:
                attributes += "," + alone.group(1)
            elif opened:
                stack.append(opened.group(1))
                current, attributes = None, ""
            elif closed and stack and stack[-1] == closed.group(1):
                stack.pop()
                current, attributes = None, ""
            elif declared:
                tags = {tag.strip() for tag in f"{declared.group(1) or ''},{attributes}".split(",")}
                current, attributes = None, ""
                if declared.group(2) in ("theorem", "lemma") and declared.group(3):
                    current = Theorem(module, list(stack), [line[declared.end():]], "step" in tags)
                    theorems[".".join([*stack, declared.group(3)])] = current
            elif current is not None:
                current.body.append(line)
    return theorems, imports


def reach_map(root: Path) -> dict[str, set[str]]:
    """Every theorem under proofs/ with the theorems it reaches, itself included."""
    theorems, imports = lean_declarations(root)

    def imported(module: str) -> set[str]:
        seen, todo = {module}, [module]
        while todo:
            for other in imports.get(todo.pop(), []):
                if other not in seen:
                    seen.add(other)
                    todo.append(other)
        return seen

    named: dict[str, set[str]] = {}
    for name, theorem in theorems.items():
        text = "\n".join(theorem.body)
        found: set[str] = set()
        for token in set(re.findall(r"[A-Za-z_][\w'.]*", text)):
            token = token.strip(".")
            for depth in range(len(theorem.namespaces), -1, -1):
                candidate = ".".join([*theorem.namespaces[:depth], token])
                if candidate in theorems:
                    found.add(candidate)
                    break
        if re.search(r"\bstep\b", text):
            modules = imported(theorem.module)
            found |= {other for other, it in theorems.items() if it.step and it.module in modules}
        named[name] = found
    reach: dict[str, set[str]] = {}
    for name in theorems:
        seen, todo = {name}, [name]
        while todo:
            for other in named.get(todo.pop(), ()):
                if other not in seen:
                    seen.add(other)
                    todo.append(other)
        reach[name] = seen
    return reach


def read_calibrations(root: Path) -> tuple[dict[str, tuple[str, ...]], list[str]]:
    """Every `ClaimSpec` in `proofs/Audit.lean`'s `*CalibrationSpecs` /
    `calibrationSpecs` lists: each entry's key with the theorems it calibrates."""
    path = root / AUDIT
    if not path.is_file():
        return {}, []
    text = path.read_text()
    specs: dict[str, tuple[str, ...]] = {}
    issues: list[str] = []
    block_re = re.compile(r"def\s+(\w*[Cc]alibrationSpecs)\b[^\[]*\[(.*?)\n\]", re.S)
    entry_re = re.compile(r"\{([^{}]*)\}", re.S)
    for block in block_re.finditer(text):
        list_name = block.group(1)
        for index, entry in enumerate(entry_re.finditer(block.group(2)), 1):
            body = entry.group(1)
            fn_match = re.search(r"\bfn\s*:=\s*`+([\w.]+)", body)
            thms_match = re.search(r"\btheorems\s*:=\s*\[(.*?)\]", body, re.S)
            if not fn_match or not thms_match:
                issues.append(f"{AUDIT}: {list_name}[{index}] is missing `fn` or `theorems`")
                continue
            thms = tuple(re.findall(r"`+([\w.]+)", thms_match.group(1)))
            if not thms:
                issues.append(f"{AUDIT}: {list_name}[{index}] ({fn_match.group(1)}) has no theorems")
                continue
            key = f"{list_name}:{fn_match.group(1)}"
            if key in specs:
                key = f"{key}#{index}"
            specs[key] = thms
    return specs, issues


def code_table(text: str) -> set[str]:
    """The codes of the table under `## Codes`; `A` to `B` is every code between."""
    lines = text.splitlines()
    try:
        start = lines.index("## Codes") + 1
    except ValueError:
        return set()
    section = []
    for line in lines[start:]:
        if line.startswith("## "):
            break
        section.append(line)
    body = "\n".join(section)
    codes = set(DIAG_CODE.findall(body))
    for first, last in re.findall(r"`([EW]\d{4})` to `([EW]\d{4})`", body):
        codes |= {f"{first[0]}{number:04d}" for number in range(int(first[1:]), int(last[1:]) + 1)}
    return codes


def code_enum(root: Path) -> tuple[dict[str, str], list[str]]:
    """Each numbered variant by its code, from the doc line above it that starts with the code.

    `Code` holds one enum for each area; every `pub enum NAMECode` of the file is read."""
    path = root / DIAG
    text = path.read_text()
    wrapper = re.search(r"^pub enum Code \{\n(.*?)^\}", text, re.M | re.S)
    if wrapper is None:
        return {}, [f"{DIAG}: no `pub enum Code`"]
    areas = dict(re.findall(r"^pub enum (\w+Code) \{\n(.*?)^\}", text, re.M | re.S))
    codes: dict[str, str] = {}
    issues = [f"{DIAG}: `{name}` is no area of `Code`" for name in areas
              if not re.search(rf"^\s*\w+\({name}\),", wrapper.group(1), re.M)]
    body = "\n".join(areas.values())
    documented = re.compile(r"///\s*`([EW]\d{4})`[^\n]*\n(?:\s*///[^\n]*\n|\s*#\[[^\n]*\n)*\s*(\w+)\s*=\s*(\d+),")
    found = {match.group(2): match for match in documented.finditer(body)}
    for variant, number in re.findall(r"^\s*(\w+)\s*=\s*(\d+),", body, re.M):
        match = found.get(variant)
        if match is None or int(match.group(1)[1:]) != int(number):
            issues.append(f"{DIAG}: `{variant} = {number}` is not under a `/// `E{int(number):04d}`:` or `W` line of its number")
        else:
            codes[match.group(1)] = variant
    return codes, issues


def read_closed(path: Path) -> set[str]:
    """`#N` for each number of the list of closed issues."""
    return {f"#{match.group(1)}" for match in re.finditer(r"^\s*#?(\d+)\s*$", path.read_text(), re.M)}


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


@dataclass(frozen=True)
class Proofs:
    theorems: set[str]                      # declared under proofs/
    audit: set[str]                         # the claims list of proofs/Audit.lean
    reach: dict[str, set[str]]              # theorem -> the theorems it reaches
    calibrations: dict[str, tuple[str, ...]]  # ClaimSpec key -> theorems calibrated

    def reached(self, names: list[str]) -> set[str]:
        return set().union(*(self.reach.get(name, {name}) for name in names))


def missing_evidence(claim: Claim, root: Path, proofs: Proofs) -> list[str]:
    """What the claim's primary evidence names and the tree does not have."""
    names = primary(claim.evidence)
    missing: list[str] = []
    if claim.kind == "lean":
        cited = [name for name in names if name.startswith("Gripsack.")]
        if not cited:
            missing.append("no theorem named (a full name starting with `Gripsack.`)")
        for name in cited:
            if name not in proofs.theorems:
                missing.append(f"theorem {name} is not declared under proofs/")
            elif name not in proofs.audit:
                missing.append(f"theorem {name} is not in the claims list of proofs/Audit.lean")
        reached = proofs.reached(cited)
        if cited and not missing and not any(reached & set(thms) for thms in proofs.calibrations.values()):
            missing.append(f"no calibrationSpec of {AUDIT} covers a theorem that {', '.join(cited)} reaches")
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



def check(root: Path, closed: set[str] | None = None) -> list[str]:
    """Every drift in the tree at `root`; `closed` is the issues known to be closed."""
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
    calibrations, calibration_issues = read_calibrations(root)
    issues.extend(calibration_issues)
    proofs = Proofs(lean_theorems(root), audited(root), reach_map(root), calibrations)
    for name, text in specs.items():
        found, table_issues = read_claims(text, str(SPEC_DIR / name))
        issues.extend(table_issues)
        for claim in found:
            if claim.id in claims:
                issues.append(f"{claim.where}: claim {claim.id} is already defined at {claims[claim.id].where}")
                continue
            claims[claim.id] = claim
            if claim.kind in ("lean", "tlc", "test") and claim.evidence.strip():
                settle(claim.id, missing_evidence(claim, root, proofs), claim.where, f"claim {claim.id}")

    # Rule 3: a theorem is cited when a claim's evidence names it, the weaker
    # evidence after a semicolon included.
    cited = {name for claim in claims.values() for name in TICKED.findall(claim.evidence) if name.startswith("Gripsack.")}
    for name in sorted(proofs.audit - cited):
        issues.append(f"proofs/Audit.lean: theorem {name} is in the claims list and cited by no claim of {SPEC_DIR}")
    reached = proofs.reached(sorted(cited))
    for spec_name, thms in proofs.calibrations.items():
        if not reached & set(thms):
            issues.append(
                f"{AUDIT}: calibrationSpec {spec_name} covers {', '.join(thms) or 'nothing'}, "
                "which no theorem a claim cites reaches"
            )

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

    # Rule 8.
    if (root / DIAG).is_file():
        enum, enum_issues = code_enum(root)
        issues.extend(enum_issues)
        table = code_table(specs.get(CODES_SPEC.name, ""))
        fixtures = {path.name.split("-", 1)[0] for path in (root / FIXTURES).iterdir()} if (root / FIXTURES).is_dir() else set()
        for code, variant in sorted(enum.items()):
            if code not in table:
                issues.append(f"{DIAG}: `{code}` (`Code::{variant}`) is not in the table of codes of {CODES_SPEC}")
            if code not in fixtures:
                issues.append(f"{DIAG}: `{code}` (`Code::{variant}`) has no fixture `{FIXTURES}/{code}-WHAT/`")
        for code in sorted(table):
            settle(code, [] if code in enum else ["it is no variant of `Code`"], str(CODES_SPEC), f"code {code}")

    for key in sorted(set(pending) - used):
        issues.append(f"{PENDING}: {key} is not a claim with checked evidence, a Code path of any spec or a code of {CODES_SPEC}")
    if closed is not None:
        for key, issue in sorted(pending.items()):
            if issue in closed:
                issues.append(f"{PENDING}: {key} waits for {issue}, which is closed; name the open issue that delivers it, or deliver it")
    issues.extend(corpus_append_only(root))
    return issues


# --- self-check -----------------------------------------------------------

SCRATCH_SPEC = """# Toy

## Code

`gripsack-kernel`: `toy.rs`, `later.rs`. `gripsack-manifest`: `diag/code.rs`. Model: `models/Toy.tla`.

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
SCRATCH_CLI = """# Toy commands

## Codes

| Range | Codes |
|---|---|
| `E01xx` | `E0101` bad · `W0102` odd |

## Next
"""
SCRATCH_DIAG = """//! Spec: docs/spec/toy.md
pub enum Code {
    /// Toys.
    Toy(ToyCode),
}
pub enum ToyCode {
    /// `E0101`: bad.
    Bad = 101,
    /// `W0102`: odd.
    #[doc(alias = "odd")]
    Odd = 102,
}
"""
SCRATCH_AUDIT = """def claims : List Name := [
  ``Gripsack.Kernel.Toy.holds
]

def calibrationSpecs : List ClaimSpec := [
  { fn := `gripsack_kernel.toy.toy,
    theorems := [``Gripsack.Kernel.Toy.helper] },
]
"""
# The closed issues the self-check knows of.
SCRATCH_CLOSED = {"#2"}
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
    "proofs/Kernel/Toy.lean": (
        "namespace Gripsack.Kernel.Toy\ntheorem helper : True := trivial\n"
        "theorem holds : True := by\n  exact helper\nend Gripsack.Kernel.Toy\n"
    ),
    "docs/spec/cli.md": SCRATCH_CLI,
    "crates/gripsack-manifest/src/diag/code.rs": SCRATCH_DIAG,
    "crates/gripsack/tests/fixtures/diagnostics/E0101-bad/args": "check\n",
    "crates/gripsack/tests/fixtures/diagnostics/W0102-odd/args": "check\n",
    "proofs/Audit.lean": SCRATCH_AUDIT,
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
    def mutate(root: Path) -> None:
        path = root / name
        if path.is_dir():
            for child in path.iterdir():
                child.unlink()
            path.rmdir()
        else:
            path.unlink()
    return mutate


def _calibration(fn: str, theorem: str):
    """Another ClaimSpec in proofs/Audit.lean calibrating `theorem`."""
    return _replace(
        "proofs/Audit.lean",
        "\n]\n",
        f'\n  {{ fn := `{fn}, theorems := [``{theorem}] }},\n]\n',
    )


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
     _both(_both(_replace("proofs/Kernel/Toy.lean", "theorem holds", "theorem later : True := trivial\ntheorem holds"),
                 _replace("proofs/Audit.lean", "``Gripsack.Kernel.Toy.holds\n", "``Gripsack.Kernel.Toy.holds,\n  ``Gripsack.Kernel.Toy.later\n")),
           _replace("proofs/Audit.lean", "theorems := [``Gripsack.Kernel.Toy.helper] },", "theorems := [``Gripsack.Kernel.Toy.helper] },\n  { fn := `gripsack_kernel.toy.later, theorems := [``Gripsack.Kernel.Toy.later] },")),
     "TOY-5 is listed as pending but exists"),
    ("a lean claim whose theorems no calibrationSpec reaches", _replace("proofs/Kernel/Toy.lean", "exact helper", "trivial"),
     "no calibrationSpec of proofs/Audit.lean covers a theorem that Gripsack.Kernel.Toy.holds reaches"),
    ("a lean claim whose only calibrationSpec is deleted",
     _replace("proofs/Audit.lean", "  { fn := `gripsack_kernel.toy.toy,\n    theorems := [``Gripsack.Kernel.Toy.helper] },\n", ""),
     "no calibrationSpec of proofs/Audit.lean covers"),
    ("an audited theorem no claim cites",
     _replace("proofs/Audit.lean", "``Gripsack.Kernel.Toy.holds\n", "``Gripsack.Kernel.Toy.holds,\n  ``Gripsack.Kernel.Toy.helper\n"),
     "theorem Gripsack.Kernel.Toy.helper is in the claims list and cited by no claim"),
    ("a calibrationSpec covering no cited theorem",
     _both(_replace("proofs/Kernel/Toy.lean", "theorem holds", "theorem orphan : True := trivial\ntheorem holds"),
           _replace("proofs/Audit.lean", "theorems := [``Gripsack.Kernel.Toy.helper] },", "theorems := [``Gripsack.Kernel.Toy.helper] },\n  { fn := `gripsack_kernel.toy.orphan, theorems := [``Gripsack.Kernel.Toy.orphan] },")),
     "calibrationSpec calibrationSpecs:gripsack_kernel.toy.orphan covers Gripsack.Kernel.Toy.orphan, which no theorem a claim cites reaches"),
    ("a calibrationSpec missing theorems",
     _replace("proofs/Audit.lean", "theorems := [``Gripsack.Kernel.Toy.helper]", "theorems := []"),
     "has no theorems"),
    ("a Code missing from the table of codes", _replace("docs/spec/cli.md", " · `W0102` odd", ""),
     "`W0102` (`Code::Odd`) is not in the table of codes"),
    ("a code of the table that is no Code", _replace("docs/spec/cli.md", "`W0102` odd", "`W0102` odd · `E0103` to `E0104` new"),
     "code E0104: it is no variant of `Code`"),
    ("a Code without a fixture", _remove("crates/gripsack/tests/fixtures/diagnostics/E0101-bad"),
     "`E0101` (`Code::Bad`) has no fixture"),
    ("a Code under the doc line of another number", _replace("crates/gripsack-manifest/src/diag/code.rs", "`E0101`", "`E0109`"),
     "`Bad = 101` is not under"),
    ("an area that `Code` does not hold", _replace("crates/gripsack-manifest/src/diag/code.rs", "    Toy(ToyCode),\n", ""),
     "`ToyCode` is no area of `Code`"),
    ("a pending code that exists", _replace("docs/spec/pending.txt", "TOY-5 #1", "TOY-5 #1\nE0101 #1"),
     "E0101 is listed as pending but exists"),
    ("a pending entry whose issue is closed", _replace("docs/spec/pending.txt", "TOY-5 #1", "TOY-5 #2"),
     "TOY-5 waits for #2, which is closed"),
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
        control = check(clean, SCRATCH_CLOSED)
        if control:
            failures.append(f"self-check failed: the clean tree is rejected: {control}")
        for number, (label, mutate, needle) in enumerate(CASES):
            root = Path(scratch) / f"case{number}"
            scratch_tree(root)
            mutate(root)
            if not any(needle in issue for issue in check(root, SCRATCH_CLOSED)):
                failures.append(f"self-check failed: {label} is not reported")
    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--self-check", action="store_true", help="plant one violation of each rule and require its report")
    parser.add_argument("--seal", action="store_true", help="print the line that seals the rows appended to the corpus")
    parser.add_argument("--issues", type=Path, metavar="FILE",
                        help="the numbers of the closed issues, one a line: a pending entry naming one fails")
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
    closed = read_closed(args.issues) if args.issues else None
    issues = check(args.root, closed)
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
    if closed is None:
        print(f"note: no --issues FILE, so no entry of {PENDING} was checked against closed issues "
              "(the gate is offline; `python3 scripts/local_ci.py test` checks it on the host)")
    print("ok: specs, claims, proofs, calibrations, codes, tests, module headers and the corpus agree")
    return 0


if __name__ == "__main__":
    sys.exit(main())
