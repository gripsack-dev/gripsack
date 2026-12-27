#!/usr/bin/env python3
"""Split Aeneas's single-file translation into one Lean module per kernel
module (#810, adapted from writfold 3b49ee6f + #362 + #388 + #402).

    python3 proofs/split.py DIR        # DIR/GripsackKernel.lean, as Aeneas wrote it
    python3 proofs/split.py --self-test
    python3 proofs/split.py --imports proofs/Extracted proofs/Kernel/*.lean proofs/Kernel/*/*.lean
                                       # narrow `import Extracted.GripsackKernel` to the modules named

Aeneas writes every declaration of the kernel into one file, so a mutant
anywhere re-elaborates every theorem. This rewrites DIR/GripsackKernel.lean
into DIR/GripsackKernel/<Module>.lean, one per kernel module, a Rust
submodule in its own file (`foo::bar` in `Foo/Bar.lean`; a group of modules if
they import each other, named after the one that is an ancestor of the others),
each importing only the modules its declarations name, and leaves
DIR/GripsackKernel.lean importing them all so existing imports of it keep
working. A parent module's file imports a submodule's only when its
declarations name one of the submodule's, so a new submodule kernel adds files
and changes none but the umbrella.

Discriminant enums go to types files: `GripsackKernel/Types.lean` for those
whose last component another enum shares, `GripsackKernel/<Module>/Types.lean`
(`<Module>/<Sub>/Types.lean` for a submodule's) for the others, so a new kernel
module with fresh names adds files and changes none but DIR/GripsackKernel.lean.

The output does not depend on the order Aeneas wrote the declarations in: a
module's declarations are in the order of their Rust source, each after the
declarations it names (enums that share a last component keep Aeneas's order
among themselves, which their instance names depend on), and imports are listed
by name. So a new kernel module that makes Aeneas move unchanged declarations
of another module changes no byte of that module's file.

Conservation is checked on every run, before anything is written: every
declaration is kept byte for byte, each module's declarations come after every
declaration of it they name, in that canonical order, no module needs one
written after it, and every discriminant instance gets the name it has in the
single file. Lean's elaboration in the gate's `lake build` is the final check
that each declaration only names what its imports provide.
"""
from __future__ import annotations

import heapq
from pathlib import Path
import re
import sys

DECL = re.compile(r"^/-- \[([a-z_][a-z0-9_]*)::", re.M)
NAME = re.compile(r"^(?:@\[[^\]]*\]\s*)?(?:def|impl_def|inductive|structure|abbrev|theorem|opaque|axiom)\s+([\w.]+)", re.M)
WORD = re.compile(r"[A-Za-z_][\w.]*")
FOOTER = "end gripsack_kernel\n"
SOURCE = re.compile(r"Source: '([^']*)', lines (\d+):(\d+)-(\d+):(\d+)")
TYPES = "types"
EXTERN = "extern"
OWN = "::types"
IMPORT = "public import Aeneas\n"


class Refused(Exception):
    pass


PATH = re.compile(r"^/-- \[gripsack_kernel::([^\]\n]*)\]")
MODULE = re.compile(r"[a-z_][a-z0-9_]*")


def module_of(declaration: str) -> str:
    """The Rust module path of a declaration, from Aeneas's doc comment
    (`[gripsack_kernel::foo::bar::f]` -> `foo::bar`). External std/alloc
    helper declarations (`[alloc::...]`, `[core::...]`) go to `extern`."""
    found = PATH.match(declaration)
    if not found:
        return EXTERN
    parts, depth, current = [], 0, ""
    inner = found.group(1)
    at = 0
    while at < len(inner):
        if depth == 0 and inner.startswith("::", at):
            parts.append(current)
            current, at = "", at + 2
            continue
        depth += {"{": 1, "}": -1}.get(inner[at], 0)
        current, at = current + inner[at], at + 1
    parts.append(current)
    modules = []
    for part in parts[:-1]:
        if not MODULE.fullmatch(part):
            break
        modules.append(part)
    return "::".join(modules) or DECL.match(declaration).group(1)


def parse(text: str) -> tuple[str, list[tuple[str, str]]]:
    """The header and each declaration as (module path, text), in file order."""
    starts = [m.start() for m in DECL.finditer(text)]
    if not starts or not text.endswith("\n" + FOOTER) or text.count(IMPORT) != 1:
        raise Refused("not a single-file Aeneas translation of gripsack_kernel")
    end = len(text) - len(FOOTER)
    decls = [(module_of(d), d) for d in (text[a:b] for a, b in zip(starts, starts[1:] + [end]))]
    if any(TYPES in module.split("::") or EXTERN in module.split("::") for module, d in decls if PATH.match(d)):
        raise Refused(f"a kernel module uses a reserved name (`{TYPES}` or `{EXTERN}`)")
    names = {name for _, d in decls for name in NAME.findall(d)}
    nested = sorted({m for m, _ in decls if "::" in m and m.replace("::", ".") in names})
    if nested:
        raise Refused(f"a module path names a declaration, not a module: {nested}")
    return text[:starts[0]], decls


def references(decls: list[tuple[str, str]]) -> list[set[int]]:
    """For each declaration, the other declarations it names."""
    owner = {}
    for i, (_, text) in enumerate(decls):
        for name in NAME.findall(text):
            owner[name] = i
    out = []
    for i, (_, text) in enumerate(decls):
        found = set()
        for word in set(WORD.findall(text.split("-/", 1)[1])):
            parts = word.split(".")
            for k in range(len(parts), 0, -1):
                j = owner.get(".".join(parts[:k]))
                if j is not None:
                    if j != i:
                        found.add(j)
                    break
        out.append(found)
    return out


DISCRIMINANT = re.compile(r"^@\[discriminant \w+\]\s*\ninductive ([\w.]+)", re.M)
SCALAR = re.compile(r"^@\[discriminant (?P<ty>\w+)\]\s*\ninductive (?P<name>[\w.]+)", re.M)


def last(text: str) -> str:
    """The last component of a discriminant enum's name: what its instance is named after."""
    return DISCRIMINANT.search(text).group(1).rsplit(".", 1)[-1]


def classify(decls: list[tuple[str, str]]) -> list[tuple[str, str]]:
    """Move every discriminant enum that names only other such enums to a
    types file: `Types` when another discriminant enum of the crate shares
    its last component, else its own module's (`<module>::types`). One that
    carries another module's type stays in its module."""
    refs = references(decls)
    enums = {i for i, (_, text) in enumerate(decls) if DISCRIMINANT.search(text)}
    chosen = set(enums)
    while True:
        keep = {i for i in chosen if refs[i] <= chosen}
        if keep == chosen:
            break
        chosen = keep
    uses: dict[str, int] = {}
    for i in enums:
        uses[last(decls[i][1])] = uses.get(last(decls[i][1]), 0) + 1

    def place(i: int, module: str) -> str:
        if i not in chosen:
            return module
        return TYPES if uses[last(decls[i][1])] > 1 else module + OWN
    return [(place(i, module), text) for i, (module, text) in enumerate(decls)]


def dependencies(decls: list[tuple[str, str]]) -> dict[str, set[str]]:
    """Module to the other modules its declarations name."""
    needs: dict[str, set[str]] = {module: set() for module, _ in decls}
    for (module, _), refs in zip(decls, references(decls)):
        needs[module] |= {decls[j][0] for j in refs} - {module}
    return needs


def groups(needs: dict[str, set[str]], order: list[str]) -> list[list[str]]:
    """Strongly connected groups of modules, dependencies first; ties in `order`."""
    index: dict[str, int] = {}
    low: dict[str, int] = {}
    stack: list[str] = []
    found: list[list[str]] = []

    def visit(v: str) -> None:
        index[v] = low[v] = len(index)
        stack.append(v)
        for w in sorted(needs[v], key=order.index):
            if w not in index:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in stack:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            group = []
            while True:
                w = stack.pop()
                group.append(w)
                if w == v:
                    break
            found.append(sorted(group, key=order.index))

    for v in order:
        if v not in index:
            visit(v)
    return found


def lean_name(module: str) -> str:
    """`foo::bar` -> `Foo.Bar`, `script_notice` -> `ScriptNotice`."""
    return ".".join("".join(word.capitalize() for word in part.split("_")) for part in module.split("::"))


def camel(group: list[str]) -> str:
    """A group's Lean module name under `Extracted.GripsackKernel`."""
    if TYPES in group:
        return "Types"
    own = all(m.endswith(OWN) for m in group)
    modules = [m.removesuffix(OWN) for m in group]
    top = [m for m in modules if all(o == m or o.startswith(m + "::") for o in modules)]
    words = lean_name(top[0]) if top else "".join(lean_name(m).replace(".", "") for m in modules)
    return words + ".Types" if own else words


def path_of(group: str) -> str:
    return f"GripsackKernel/{group.replace('.', '/')}.lean"


def shared_names(decls: list[tuple[str, str]], name: dict[str, str], order: list[str]) -> dict[str, set[str]]:
    """Extra imports so generated discriminant instance names stay unique."""
    users: dict[str, list[str]] = {}
    for module, text in decls:
        for full in DISCRIMINANT.findall(text):
            group = name[module]
            seen = users.setdefault(full.rsplit(".", 1)[-1], [])
            if group not in seen:
                seen.append(group)
    extra: dict[str, set[str]] = {group: set() for group in order}
    for groups_ in users.values():
        ordered = sorted(groups_, key=order.index)
        for earlier, later in zip(ordered, ordered[1:]):
            extra[later].add(earlier)
    return extra


def position(text: str) -> tuple[str, int, int, int, int]:
    """Where a declaration's Rust source is, from Aeneas's doc comment."""
    found = SOURCE.search(text.split("-/", 1)[0])
    if not found:
        return ("", 0, 0, 0, 0)
    return (found.group(1), *(int(found.group(k)) for k in range(2, 6)))


def constraints(decls: list[tuple[str, str]]) -> list[set[int]]:
    """For each declaration, those that must be written before it in its file."""
    before = references(decls)
    same: dict[str, int] = {}
    for i, (_, text) in enumerate(decls):
        if DISCRIMINANT.search(text):
            if last(text) in same:
                before[i] = before[i] | {same[last(text)]}
            same[last(text)] = i
    return before


def canonical(decls: list[tuple[str, str]], before: list[set[int]], members: list[int]) -> list[str]:
    """Order `members` by Rust source position, respecting intra-file dependencies."""
    inside = set(members)
    waits = {i: before[i] & inside for i in members}
    users: dict[int, list[int]] = {i: [] for i in members}
    for i in members:
        for j in waits[i]:
            users[j].append(i)
    ready = [((position(decls[i][1]), decls[i][1]), i) for i in members if not waits[i]]
    heapq.heapify(ready)
    out: list[int] = []
    while ready:
        _, first = heapq.heappop(ready)
        out.append(first)
        for user in users[first]:
            waits[user].discard(first)
            if not waits[user]:
                heapq.heappush(ready, ((position(decls[user][1]), decls[user][1]), user))
    if len(out) < len(members):
        raise Refused("declarations of one module name each other in a cycle")
    return [decls[i][1] for i in out]


def enum_texts(text: str) -> list[str]:
    return [m.group(0) for m in SCALAR.finditer(text)]


def instances(enums: list[str], taken: set[str]) -> dict[str, str]:
    """The instance name Lean gives each discriminant enum's, in order."""
    out = {}
    for text in enums:
        match = SCALAR.search(text)
        base = f"instDiscriminant{match.group('name').rsplit('.', 1)[-1]}{match.group('ty').capitalize()}"
        name, index = base, 1
        while name in taken:
            name, index = f"{base}_{index}", index + 1
        taken.add(name)
        out[match.group("name")] = name
    return out


def split_instances(files: dict[str, str], order: list[str]) -> dict[str, str]:
    """The instance names of the split across transitive imports."""
    seen: dict[str, set[str]] = {}
    out: dict[str, str] = {}
    for group in order:
        text = files[path_of(group)]
        visible: set[str] = set()
        todo = re.findall(r"^public import Extracted\.GripsackKernel\.([\w.]+)$", text, re.M)
        done: set[str] = set()
        while todo:
            imported = todo.pop()
            if imported in done:
                continue
            done.add(imported)
            visible |= seen.get(imported, set())
            todo += re.findall(r"^public import Extracted\.GripsackKernel\.([\w.]+)$", files[path_of(imported)], re.M)
        own = instances(enum_texts(text), set(visible))
        seen[group] = set(own.values())
        out.update(own)
    return out


def check(text: str, files: dict[str, str], order: list[str], name: dict[str, str]) -> None:
    """Conservation check: every declaration kept byte for byte in valid order."""
    header, decls = parse(text)
    decls = classify(decls)
    group_of = {d: name[m] for m, d in decls}
    index = {d: i for i, (_, d) in enumerate(decls)}
    before = constraints(decls)
    seen: list[tuple[str, str]] = []
    for pos, group in enumerate(order):
        own_header, own = parse(files[path_of(group)])
        imported = re.findall(r"^public import Extracted\.GripsackKernel\.([\w.]+)$", own_header, re.M)
        if set(imported) & set(order[pos:]):
            raise Refused(f"{group} imports itself or a module written after it")
        if re.sub(r"public import Extracted\.GripsackKernel\.[\w.]+\n", "", own_header) != header:
            raise Refused(f"{group} has a header other than Aeneas's")
        if any(group_of.get(d) != group for _, d in own):
            raise Refused(f"{group} holds another module's declaration")
        written: set[int] = set()
        for _, d in own:
            if any(group_of[decls[j][1]] == group and j not in written for j in before[index[d]]):
                raise Refused(f"{group} writes a declaration before one it names")
            written.add(index[d])
        if [d for _, d in own] != canonical(decls, before, [i for i, (m, _) in enumerate(decls) if name[m] == group]):
            raise Refused(f"{group} does not keep its declarations in source order")
        seen.extend(own)
    if sorted(d for _, d in seen) != sorted(d for _, d in decls):
        raise Refused("the split does not keep every declaration byte for byte")
    single = instances(enum_texts(text), set())
    split_ = split_instances(files, order)
    if set(single) != set(split_):
        raise Refused(f"the split lost or added discriminant enums: {sorted(set(single) ^ set(split_))}")
    by_inst: dict[str, list[str]] = {}
    for enum_name, inst_name in split_.items():
        by_inst.setdefault(inst_name, []).append(enum_name)
    dupes = {k: v for k, v in by_inst.items() if len(v) > 1}
    if dupes:
        raise Refused(f"the split creates colliding discriminant instances: {dupes}")


def split(text: str) -> dict[str, str]:
    """Relative path to contents of every file the split writes."""
    header, decls = parse(text)
    decls = classify(decls)
    order = sorted(dict.fromkeys(module for module, _ in decls))
    needs = dependencies(decls)
    found = groups(needs, order)
    name = {module: camel(group) for group in found for module in group}
    if len({camel(g) for g in found}) != len(found):
        raise Refused("two module groups would share a file name")
    shared = shared_names(decls, name, [camel(g) for g in found])
    files = {}
    before = constraints(decls)
    for group in found:
        deps = sorted(({name[d] for m in group for d in needs[m]} | shared[camel(group)]) - {camel(group)})
        imports = IMPORT + "".join(f"public import Extracted.GripsackKernel.{d}\n" for d in deps)
        body = "".join(d for d in canonical(decls, before, [i for i, (m, _) in enumerate(decls) if m in group]))
        files[path_of(camel(group))] = header.replace(IMPORT, imports) + body + FOOTER
    umbrella = ("-- THIS FILE WAS AUTOMATICALLY GENERATED BY proofs/split.py FROM AENEAS'S OUTPUT\n"
                "-- [gripsack_kernel]: every module of the translation\nmodule\n"
                + "".join(f"public import Extracted.GripsackKernel.{n}\n" for n in sorted(camel(g) for g in found)))
    files["GripsackKernel.lean"] = umbrella
    check(text, files, [camel(g) for g in found], name)
    return files


def write(directory: Path) -> None:
    source = directory / "GripsackKernel.lean"
    files = split(source.read_text())
    source.unlink()
    (directory / "GripsackKernel").mkdir(exist_ok=False)
    for path, content in files.items():
        (directory / path).parent.mkdir(parents=True, exist_ok=True)
        (directory / path).write_text(content)
    print(f"split: {len(files) - 1} modules")


SAMPLE = """-- THIS FILE WAS AUTOMATICALLY GENERATED BY AENEAS
module
public import Aeneas
@[expose] public section
namespace gripsack_kernel

/-- [gripsack_kernel::b::B]
    Visibility: public -/
inductive b.B where
| X : b.B

/-- [gripsack_kernel::a::f]
    Visibility: public -/
def a.f (x : b.B) : Result Bool := ok true

/-- [gripsack_kernel::b::g]
    Visibility: public -/
@[reducible] def b.g (x : b.B) : Result Bool := a.f x

/-- [gripsack_kernel::c::h]
    Visibility: public -/
def c.h : Result Bool := ok false

end gripsack_kernel
"""


def item(path: str, text: str, source: str = "") -> str:
    where = f"    Source: '{source}', lines 1:0-2:1\n" if source else ""
    return f"/-- [gripsack_kernel::{path}]\n{where}    Visibility: public -/\n{text}\n\n"


def sourced(order: list[str]) -> str:
    decls = {
        "v.E": "/-- [gripsack_kernel::v::E]\n    Source: 'src/v.rs', lines 10:0-12:1\n    Visibility: public -/\n"
               "inductive v.E where\n| X : v.E\n\n",
        "v.q": "/-- [gripsack_kernel::v::q]\n    Source: 'src/v.rs', lines 20:0-22:1\n    Visibility: public -/\n"
               "def v.q : Result Bool := ok true\n\n",
        "v.p": "/-- [gripsack_kernel::v::p]\n    Source: 'src/v.rs', lines 5:0-8:1\n    Visibility: public -/\n"
               "def v.p (x : v.E) : Result Bool := ok true\n\n",
        "w.k": "/-- [gripsack_kernel::w::k]\n    Source: 'src/w.rs', lines 1:0-3:1\n    Visibility: public -/\n"
               "def w.k (x : v.E) : Result Bool := v.q\n\n",
        "u.D": "/-- [gripsack_kernel::u::D]\n    Source: 'src/u.rs', lines 1:0-1:9\n    Visibility: public -/\n"
               "@[discriminant isize]\ninductive u.D where\n| Y : u.D\n\n",
        "u.k": "/-- [gripsack_kernel::u::k]\n    Source: 'src/u.rs', lines 3:0-3:9\n    Visibility: public -/\n"
               "def u.k (x : u.D) (y : v.E) : Result Bool := ok true\n\n",
    }
    head = "-- THIS FILE WAS AUTOMATICALLY GENERATED BY AENEAS\nmodule\npublic import Aeneas\nnamespace gripsack_kernel\n\n"
    return head + "".join(decls[n] for n in order) + FOOTER


def stable_order() -> None:
    aeneas = sourced(["v.E", "v.p", "v.q", "w.k", "u.D", "u.k"])
    files = split(aeneas)
    v = files["GripsackKernel/V.lean"]
    assert v.index("inductive v.E") < v.index("def v.p") < v.index("def v.q"), v
    assert files["GripsackKernel/U.lean"].index("public import Extracted.GripsackKernel.U.Types\n") < \
        files["GripsackKernel/U.lean"].index("public import Extracted.GripsackKernel.V\n")
    for order in (["v.q", "u.D", "v.E", "w.k", "v.p", "u.k"], ["u.D", "v.E", "u.k", "v.q", "v.p", "w.k"]):
        assert split(sourced(order)) == files, order
    swapped = dict(files)
    e_text = aeneas[aeneas.index("/-- [gripsack_kernel::v::E]"):aeneas.index("/-- [gripsack_kernel::v::p]")]
    p_text = aeneas[aeneas.index("/-- [gripsack_kernel::v::p]"):aeneas.index("/-- [gripsack_kernel::v::q]")]
    swapped["GripsackKernel/V.lean"] = v.replace(e_text + p_text, p_text + e_text)
    assert swapped["GripsackKernel/V.lean"] != v
    header, decls = parse(aeneas)
    name = {m: m.capitalize() if m != "u::types" else "U.Types" for m, _ in classify(decls)}
    order = ["V", "U.Types", "U", "W"]
    check(aeneas, files, order, name)
    try:
        check(aeneas, swapped, order, name)
        raise AssertionError("a declaration written before one it names was accepted")
    except Refused as refusal:
        assert "before one it names" in str(refusal), refusal


def submodules() -> None:
    assert module_of(item("deploy::sub::every", "")) == "deploy::sub"
    assert module_of(item("deploy::sub::every", "").replace("]\n", "]: loop 0: body\n", 1)) == "deploy::sub"
    assert module_of(item("deploy::State", "")) == "deploy"
    assert module_of(item("deploy::{gripsack_kernel::deploy::Standing}::met", "")) == "deploy"
    head = "-- THIS FILE WAS AUTOMATICALLY GENERATED BY AENEAS\nmodule\npublic import Aeneas\nnamespace gripsack_kernel\n\n"
    gate = (item("gate::Kind", "inductive gate.Kind where\n| A : gate.Kind\n| B : gate.Kind", "src/gate.rs")
            + item("gate::kind", "def gate.kind (b : Bool) : Result gate.Kind := ok .A", "src/gate.rs"))
    premise = item("gate::premise::pin", "def gate.premise.pin (k : gate.Kind) : Result Bool := ok true",
                   "src/gate/premise.rs")
    other = item("pin::same", "def pin.same : Result Bool := gate.premise.pin .A", "src/pin.rs")
    base = split(head + gate + premise + other + FOOTER)
    assert sorted(base) == ["GripsackKernel.lean", "GripsackKernel/Gate.lean", "GripsackKernel/Gate/Premise.lean",
                            "GripsackKernel/Pin.lean"], sorted(base)
    assert "public import Extracted.GripsackKernel.Gate\n" in base["GripsackKernel/Gate/Premise.lean"]
    assert "Extracted.GripsackKernel.Gate.Premise" not in base["GripsackKernel/Gate.lean"]
    assert "public import Extracted.GripsackKernel.Gate.Premise\n" in base["GripsackKernel/Pin.lean"]
    assert "public import Extracted.GripsackKernel.Gate\n" not in base["GripsackKernel/Pin.lean"]


def self_test() -> None:
    files = split(SAMPLE)
    assert sorted(files) == ["GripsackKernel.lean", "GripsackKernel/AB.lean", "GripsackKernel/C.lean"], sorted(files)
    ab = files["GripsackKernel/AB.lean"]
    assert ab.index("inductive b.B") < ab.index("def a.f") < ab.index("def b.g"), ab
    assert "public import Extracted" not in files["GripsackKernel/C.lean"]
    acyclic = SAMPLE.replace("a.f x", "ok true")
    files = split(acyclic)
    assert sorted(files) == ["GripsackKernel.lean", "GripsackKernel/A.lean",
                             "GripsackKernel/B.lean", "GripsackKernel/C.lean"], sorted(files)
    assert "public import Extracted.GripsackKernel.B\n" in files["GripsackKernel/A.lean"]
    for bad in (SAMPLE.replace(FOOTER, ""), SAMPLE.replace(IMPORT, IMPORT * 2), "module\n"):
        try:
            split(bad)
        except Refused:
            continue
        raise AssertionError("a malformed translation was accepted")
    twins = SAMPLE.replace("a.f x", "ok true").replace(
        "/-- [gripsack_kernel::c::h]", "/-- [gripsack_kernel::c::B]\n    Visibility: public -/\n"
        "@[discriminant isize]\ninductive c.B where\n| Y : c.B\n\n/-- [gripsack_kernel::c::h]").replace(
        "inductive b.B where", "@[discriminant isize]\ninductive b.B where")
    files = split(twins)
    types = files["GripsackKernel/Types.lean"]
    assert types.index("inductive b.B") < types.index("inductive c.B"), types
    assert all("@[discriminant" not in v for k, v in files.items() if k != "GripsackKernel/Types.lean")
    assert "public import Extracted.GripsackKernel.Types\n" in files["GripsackKernel/B.lean"]
    own = SAMPLE.replace("inductive b.B where", "@[discriminant isize]\ninductive b.B where")
    files = split(own)
    assert sorted(files) == ["GripsackKernel.lean", "GripsackKernel/A.lean", "GripsackKernel/B.lean",
                             "GripsackKernel/B/Types.lean", "GripsackKernel/C.lean"], sorted(files)
    assert "inductive b.B" in files["GripsackKernel/B/Types.lean"]
    assert "public import Extracted.GripsackKernel.B.Types\n" in files["GripsackKernel/A.lean"]
    owner = {"b.B": "BA", "a.f": "BA", "c.h": "C"}
    assert named("theorem t : gripsack_kernel.c.h = ok false ∧ a.f x = y", owner) == ["BA", "C"]
    assert named("theorem t : b.B.X = b.B.X", owner) == ["BA"]
    # External std/alloc helper declarations (e.g. Box::as_ref) go to Extern,
    # never duplicated into the header of every module.
    ext_decl = ("/-- [alloc::boxed::{core::convert::AsRef<T> for alloc::boxed::Box<T>}::as_ref]\n"
                "    Visibility: public -/\n"
                "def Box.Insts.CoreConvertAsRef.as_ref (x : Bool) : Result Bool := ok x\n\n")
    with_ext = acyclic.replace("/-- [gripsack_kernel::b::B]", ext_decl + "/-- [gripsack_kernel::b::B]").replace(
        "def c.h : Result Bool := ok false", "def c.h : Result Bool := Box.Insts.CoreConvertAsRef.as_ref false")
    files = split(with_ext)
    assert "GripsackKernel/Extern.lean" in files, sorted(files)
    assert "def Box.Insts.CoreConvertAsRef.as_ref" in files["GripsackKernel/Extern.lean"]
    assert "def Box.Insts.CoreConvertAsRef.as_ref" not in files["GripsackKernel/A.lean"]
    assert "public import Extracted.GripsackKernel.Extern\n" in files["GripsackKernel/C.lean"]
    assert "Extracted.GripsackKernel.Extern" not in files["GripsackKernel/A.lean"]
    stable_order()
    submodules()
    print("split: self-test ok")


def named(text: str, owner: dict[str, str]) -> list[str]:
    """The split modules whose declarations a theorem file names, sorted."""
    found = set()
    for word in set(WORD.findall(text)):
        parts = word.removeprefix("gripsack_kernel.").split(".")
        for k in range(len(parts), 0, -1):
            if ".".join(parts[:k]) in owner:
                found.add(owner[".".join(parts[:k])])
                break
    return sorted(found)


def narrow(extracted: Path, theorems: list[Path]) -> None:
    """Give each theorem file the split modules it names, in place of any
    `import Extracted.GripsackKernel...` it had."""
    owner = {}
    for module in sorted((extracted / "GripsackKernel").rglob("*.lean")):
        dotted = module.relative_to(extracted / "GripsackKernel").with_suffix("").as_posix().replace("/", ".")
        for name in NAME.findall(module.read_text()):
            owner[name] = dotted
    pattern = re.compile(r"^import Extracted\.GripsackKernel(?:\.[\w.]+)?\n", re.M)
    for path in theorems:
        text = path.read_text()
        modules = named(text, owner)
        had = pattern.search(text)
        if not modules and not had:
            continue
        lines = "".join(f"import Extracted.GripsackKernel.{m}\n" for m in modules)
        if had:
            lines = lines or "import Aeneas\n"
            text = text[:had.start()] + lines + pattern.sub("", text[had.start():])
        else:
            first = re.search(r"^import ", text, re.M)
            at = first.start() if first else 0
            text = text[:at] + lines + text[at:]
        path.write_text(text)
        print(f"split: {path.name} imports {len(modules)} module(s)")


def main(argv: list[str]) -> int:
    try:
        if argv == ["--self-test"]:
            self_test()
        elif argv[:1] == ["--imports"] and len(argv) > 2:
            narrow(Path(argv[1]), [Path(a) for a in argv[2:]])
        elif len(argv) == 1:
            write(Path(argv[0]))
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except Refused as refusal:
        print(f"split: FAIL: {refusal}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
