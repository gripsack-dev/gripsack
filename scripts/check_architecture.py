#!/usr/bin/env python3
"""Enforce the six-crate layout and its rings (docs/spec/architecture.md, as
amended by the Tauten layout: authority-free code is a core-tier crate and the
binary holds only `main` and wiring).

Dependencies point down the ring table only: `gripsack` (the binary, wiring) ->
`gripsack-cli` (4, core tier, never the host) and `gripsack-host` (3) ->
`gripsack-engine` (2) -> `gripsack-manifest` (1) -> `gripsack-kernel` (0).
Every workspace member declares the workspace crates it may depend on
(`INWARD`); an edge outside that set, an undeclared member, or a crate of an
earlier layout (`RETIRED`) reappearing as a member or a dependency is a
violation. Every crate has a closed and exact third-party list in the table
"Third-party dependencies" of docs/spec/architecture.md (D-0023). That a crate
depends on nothing outside its list is `cargo tauten check`'s to decide
(TAU-T003, over the crate's `allowed-deps`), not this script's. What is checked
here is what Tauten does not see: that `allowed-deps` is the crate's row of the
table and nothing else, that a name under "In use" or "Carried" is still
declared, and the dev-dependencies. No member may pull an openssl/native-tls
stack (rustls only, AGENTS.md), every crate declares the Tauten tier and layer
the spec gives it, and no file of `gripsack-cli` names `gripsack-host` or
ambient authority (docs/spec/cli.md, CLI-3). The checked universe
comes from the root `[workspace]` membership globs, never a `crates/`
directory listing, so members outside `crates/` (the fuzz crate) cannot escape
any rule. Manifest parsing (including renamed and target-specific
dependencies) avoids a source-text grep.
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass
from pathlib import Path

# The workspace crates each member may depend on. New edges require a
# deliberate reviewed update of this map.
INWARD: dict[str, frozenset[str]] = {
    "gripsack-kernel": frozenset(),
    "gripsack-manifest": frozenset({"gripsack-kernel"}),
    "gripsack-engine": frozenset({"gripsack-kernel", "gripsack-manifest"}),
    "gripsack-host": frozenset({"gripsack-kernel", "gripsack-engine"}),
    "gripsack-cli": frozenset({"gripsack-kernel", "gripsack-manifest", "gripsack-engine"}),
    "gripsack": frozenset({
        "gripsack-kernel", "gripsack-manifest", "gripsack-engine", "gripsack-host", "gripsack-cli",
    }),
    # The fuzz harness drives the engine's readers through the host's adapters.
    "gripsack-fuzz": frozenset({"gripsack-manifest", "gripsack-engine", "gripsack-host"}),
}
# Crates of earlier layouts (0.63 and before); none may come back.
RETIRED = frozenset({
    "gripsack-ir", "gripsack-config", "gripsack-exec", "gripsack-fetch", "gripsack-conda",
    "gripsack-trace", "gripsack-fs", "gripsack-policy", "gripsack-process", "gripsack-store",
})
# Tauten tier and layer per crate (`[package.metadata.tauten]`). Tauten checks
# the code against the tier a crate declares; this is the tier it must declare.
TAUTEN: dict[str, tuple[str, str]] = {
    "gripsack-kernel": ("kernel", "kernel"),
    "gripsack-manifest": ("core", "model"),
    "gripsack-engine": ("core", "engine"),
    "gripsack-host": ("edge", "host"),
    "gripsack-cli": ("core", "cli"),
    "gripsack": ("edge", "main"),
    "gripsack-fuzz": ("edge", "host"),
}
# The spec that holds each crate's third-party list, and the heading of its table.
ARCHITECTURE = Path("docs/spec/architecture.md")
DEPENDENCY_HEADING = "### Third-party dependencies"
DEV_BULLET = "- **Dev-dependencies:**"
TICKED = re.compile(r"`([^`]+)`")


@dataclass(frozen=True)
class Allowed:
    """One crate's row: what it uses, what it may come to use, and what it
    still carries from 0.63 (debt, with the issue that removes it)."""
    in_use: frozenset[str] = frozenset()
    planned: frozenset[str] = frozenset()
    carried: frozenset[str] = frozenset()

    @property
    def required(self) -> frozenset[str]:
        return self.in_use | self.carried

    @property
    def admitted(self) -> frozenset[str]:
        return self.in_use | self.planned | self.carried


def read_allowlists(root: Path) -> tuple[dict[str, Allowed], frozenset[str], list[str]]:
    """(row per crate, dev-dependencies any crate but the kernel may have,
    problems with the table itself), from architecture.md."""
    path = root / ARCHITECTURE
    if not path.is_file():
        return {}, frozenset(), [f"{ARCHITECTURE}: missing; it holds every crate's third-party list"]
    lines = path.read_text().splitlines()
    if DEPENDENCY_HEADING not in lines:
        return {}, frozenset(), [f"{ARCHITECTURE}: no section {DEPENDENCY_HEADING!r}"]
    rows: dict[str, Allowed] = {}
    dev: frozenset[str] = frozenset()
    issues: list[str] = []
    for line in lines[lines.index(DEPENDENCY_HEADING) + 1:]:
        if line.startswith("#"):
            break
        if line.startswith(DEV_BULLET):
            dev = frozenset(TICKED.findall(line))
        if not line.startswith("| `"):
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        crate = cells[0].strip("`")
        if len(cells) != 4:
            issues.append(f"{ARCHITECTURE}: the row of {crate} has {len(cells)} cells, not crate, in use, planned, carried")
            continue
        in_use, planned, carried = (frozenset(TICKED.findall(cell)) for cell in cells[1:])
        if crate in rows:
            issues.append(f"{ARCHITECTURE}: {crate} has two dependency rows")
        if carried and not re.search(r"#\d+", cells[3]):
            issues.append(f"{ARCHITECTURE}: {crate} carries dependencies without the issue that removes them")
        for name in sorted((in_use & planned) | (in_use & carried) | (planned & carried)):
            issues.append(f"{ARCHITECTURE}: {crate} lists {name} in two columns")
        rows[crate] = Allowed(in_use, planned, carried)
    for crate in sorted(set(rows) - set(INWARD)):
        issues.append(f"{ARCHITECTURE}: dependency row for {crate}, which is not a crate of the layout")
    for crate in sorted(set(INWARD) - set(rows)):
        issues.append(f"{ARCHITECTURE}: no dependency row for {crate}")
    return rows, dev, issues


# Nothing in the authority-free CLI crate names the host adapters or ambient
# authority (CLI-3); `std::process::ExitCode` is a value, not an effect.
# `self-update` is carried in the binary until it moves behind the engine's ports.
COMMANDS_DIR = Path("crates/gripsack-cli/src")
COMMAND_BANS = (
    (re.compile(r"\bgripsack_host\b"), "gripsack-cli must not import gripsack-host"),
    (re.compile(r"\bstd::(fs|net|env)\b"), "gripsack-cli must not name std::fs, std::net or std::env"),
    (re.compile(r"\bstd::process\b(?!::ExitCode\b)"), "gripsack-cli must not name std::process (but ExitCode)"),
)
WORKSPACE = frozenset(INWARD) | RETIRED
FORBIDDEN_TLS = frozenset({"openssl", "openssl-sys", "native-tls"})
SECTIONS = ("dependencies", "build-dependencies", "dev-dependencies")


def dependencies(manifest: dict) -> list[tuple[str, str]]:
    """(section, actual Cargo package) across ordinary and target deps."""
    seen: list[tuple[str, str]] = []

    def collect(group: dict, prefix: str) -> None:
        for section in SECTIONS:
            for alias, spec in group.get(section, {}).items():
                package = spec.get("package", alias) if isinstance(spec, dict) else alias
                seen.append((f"{prefix}{section}", package))

    collect(manifest, "")
    for target, sections in manifest.get("target", {}).items():
        collect(sections, f"target.{target}.")
    return seen


def violations(
    manifest: dict, crate: str, allowed: Allowed | None = Allowed(), dev: frozenset[str] = frozenset(),
) -> list[str]:
    """`allowed` is the crate's row of the architecture table; None when the
    table has no row for it (reported once, by `read_allowlists`)."""
    issues: list[str] = []
    if crate in RETIRED:
        issues.append(f"{crate}: retired crate is a workspace member again")
    elif crate not in INWARD:
        issues.append(f"{crate}: workspace member has no declared ring in INWARD")
    inward = INWARD.get(crate, frozenset())
    declared = manifest.get("package", {}).get("metadata", {}).get("tauten", {})
    wanted = TAUTEN.get(crate)
    if wanted and (declared.get("tier"), declared.get("layer")) != wanted:
        issues.append(f"{crate}: [package.metadata.tauten] must be tier={wanted[0]!r}, layer={wanted[1]!r}")
    if allowed is not None:
        listed = declared.get("allowed-deps")
        if not isinstance(listed, list) or not all(isinstance(name, str) for name in listed):
            issues.append(
                f"{crate}: [package.metadata.tauten] has no allowed-deps list;"
                f" it is the crate's row of {ARCHITECTURE}, which `cargo tauten check` then enforces"
            )
        else:
            for name in sorted(set(listed) - allowed.admitted):
                issues.append(f"{crate}: allowed-deps names {name}, which the crate's row of {ARCHITECTURE} does not")
            for name in sorted(allowed.admitted - set(listed)):
                issues.append(f"{crate}: allowed-deps lacks {name}, which the crate's row of {ARCHITECTURE} names")
            for name in sorted({name for name in listed if listed.count(name) > 1}):
                issues.append(f"{crate}: allowed-deps names {name} twice")
    declared_external: set[str] = set()
    for section, package in dependencies(manifest):
        if package in FORBIDDEN_TLS:
            issues.append(f"{crate} {section}: {package} violates rustls-only policy")
        elif package in RETIRED:
            issues.append(f"{crate} {section}: {package} is a retired crate")
        elif package in WORKSPACE:
            if package not in inward:
                issues.append(f"{crate} {section}: {package} breaks the inward dependency direction")
        elif section.endswith("dev-dependencies"):
            if crate == "gripsack-kernel" or (package not in dev and (allowed is None or package not in allowed.admitted)):
                issues.append(f"{crate} {section}: {package} crosses the protected domain boundary")
        else:
            # Whether the crate may have it is TAU-T003's decision.
            declared_external.add(package)
    if allowed is not None:
        for package in sorted(allowed.required - declared_external):
            issues.append(
                f"{crate}: {ARCHITECTURE} lists {package}, which the crate does not declare;"
                " remove it from the table"
            )
    return issues


def member_manifests(root: Path) -> list[Path]:
    """Manifest of every cargo workspace member, from the root
    `[workspace]` membership globs (with `exclude` applied).

    A bare `crates/` listing would silently skip members declared
    elsewhere — `members = ["crates/*", "fuzz"]` today — leaving them
    outside the rustls-only and protected-boundary rules.
    """
    root_manifest_path = root / "Cargo.toml"
    with root_manifest_path.open("rb") as manifest_file:
        root_manifest = tomllib.load(manifest_file)
    workspace = root_manifest.get("workspace", {})
    excluded = {
        entry for pattern in workspace.get("exclude", []) for entry in root.glob(pattern)
    }
    manifests: list[Path] = []
    for pattern in workspace.get("members", []):
        for member in sorted(root.glob(pattern)):
            if member in excluded:
                continue
            manifest_path = member / "Cargo.toml"
            if manifest_path.is_file():
                manifests.append(manifest_path)
    if "package" in root_manifest:
        manifests.append(root_manifest_path)
    return sorted(set(manifests))


def commands_do_not_import_host(root: Path) -> list[str]:
    """claim: CLI-3. Nothing in gripsack-cli names `gripsack_host`; only `main` builds adapters."""
    directory = root / COMMANDS_DIR
    issues: list[str] = []
    if not directory.is_dir():
        return issues
    for path in sorted(directory.rglob("*.rs")):
        text = path.read_text()
        for pattern, message in COMMAND_BANS:
            if pattern.search(text):
                issues.append(f"{path.relative_to(root)}: {message}")
    return issues


def check(root: Path) -> list[str]:
    allowlists, dev, issues = read_allowlists(root)
    members: set[str] = set()
    for manifest_path in member_manifests(root):
        with manifest_path.open("rb") as manifest_file:
            manifest = tomllib.load(manifest_file)
        crate = manifest["package"]["name"]
        members.add(crate)
        issues.extend(violations(manifest, crate, allowlists.get(crate), dev))
    for required in INWARD:
        if required not in members:
            issues.append(f"required crate missing from workspace members: {required}")
    issues.extend(commands_do_not_import_host(root))
    return issues


def resolved_tls(manifest: Path, target: str | None) -> list[str]:
    """Check Cargo's active normal/build graph, including optional-helper deps."""
    command = ["cargo", "tree", "--locked", "--manifest-path", str(manifest),
               "--edges", "normal,build", "--prefix", "none", "--format", "{p}"]
    if target:
        command.extend(["--target", target])
    listing = subprocess.check_output(command, text=True)
    packages = {line.split()[0] for line in listing.splitlines() if line.strip()}
    return [f"{manifest}: active {package} violates rustls-only policy"
            for package in sorted(packages & FORBIDDEN_TLS)]


def write_crate(directory: Path, name: str, extra: str = "", listed: list[str] | None = None) -> None:
    """One scratch crate manifest; `extra` is verbatim TOML appended
    after the package header (dependency sections under test); `listed` is
    its `allowed-deps`, or None for a crate that declares no list."""
    directory.mkdir(parents=True, exist_ok=True)
    tauten = ""
    if name in TAUTEN:
        tier, layer = TAUTEN[name]
        tauten = f'\n[package.metadata.tauten]\ntier = "{tier}"\nlayer = "{layer}"\n'
        if listed is not None:
            tauten += f"allowed-deps = {listed!r}\n".replace("'", '"')
    (directory / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "0.0.0"\n{tauten}{extra}'
    )


# The clean scratch workspace: one crate with dependencies in use, one with a
# planned name it does not declare yet, one with carried debt and its issue.
SCRATCH_ROWS = {
    "gripsack-manifest": ("`toml`, `sha2`", "—", "—"),
    "gripsack-cli": ("`clap`", "`annotate-snippets` (#474)", "—"),
    "gripsack": ("—", "—", "#501: `tar`"),
}
SCRATCH_EXTRA = {
    "gripsack-manifest": '[dependencies]\ntoml = "0.9"\nsha2 = "0.11"\n',
    "gripsack-engine": '[dev-dependencies]\nlibc = "0.2"\n',
    "gripsack-cli": '[dependencies]\nclap = "4"\n',
    "gripsack": '[dependencies]\ntar = "0.4"\n',
}


def write_architecture(root: Path, rows: dict[str, tuple[str, str, str]], *, heading: str = DEPENDENCY_HEADING) -> None:
    lines = ["# Architecture", "", heading, "", "| Crate | In use | Planned | Carried |", "|---|---|---|---|"]
    lines += [f"| `{crate}` | {' | '.join(cells)} |" for crate, cells in rows.items()]
    lines += ["", f"{DEV_BULLET} `tempfile` and `libc`, in any crate but the kernel.", "", "## Next", ""]
    path = root / ARCHITECTURE
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(lines))


def scratch_workspace(
    root: Path,
    *,
    crates: tuple[str, ...] = tuple(INWARD),
    extra: dict[str, str] | None = None,
    command: str = "use std::process::ExitCode;\n",
    rows: dict[str, tuple[str, str, str]] | None = None,
    heading: str = DEPENDENCY_HEADING,
    lists: dict[str, list[str] | None] | None = None,
) -> None:
    """A minimal mirror of the real workspace shape: crates under `crates/`
    plus the fuzz member outside it, so calibration exercises member-glob
    discovery rather than a directory listing. Each crate's `allowed-deps` is
    its row of the table unless `lists` says otherwise."""
    extra = {**SCRATCH_EXTRA, **(extra or {})}
    root.mkdir(parents=True, exist_ok=True)
    table = {crate: ("—", "—", "—") for crate in INWARD} | SCRATCH_ROWS | (rows or {})
    write_architecture(root, {crate: cells for crate, cells in table.items() if cells is not None}, heading=heading)
    (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*", "fuzz"]\n')
    lists = lists or {}
    for name in crates:
        cells = table.get(name) or ()
        listed = lists[name] if name in lists else sorted(set(TICKED.findall(" ".join(cells))))
        directory = root / "fuzz" if name == "gripsack-fuzz" else root / "crates" / name
        write_crate(directory, name, extra.get(name, ""), listed)
    commands = root / COMMANDS_DIR
    commands.mkdir(parents=True, exist_ok=True)
    (commands / "check.rs").write_text(command)


def self_check() -> list[str]:
    """Negative calibration: every mutated workspace must fail for the
    named property; the clean control must pass, or the harness itself
    is blind."""
    failures: list[str] = []

    def expect(label: str, issues: list[str], needle: str) -> None:
        if not any(needle in issue for issue in issues):
            failures.append(f"calibration failed: {label}")

    def crate(name: str, **deps: dict) -> dict:
        tier, layer = TAUTEN[name]
        return {"package": {"name": name, "metadata": {"tauten": {"tier": tier, "layer": layer, "allowed-deps": []}}},
                "dependencies": deps}

    # Rule-level calibration against synthetic manifests.
    expect("outward engine -> host edge admitted",
           violations(crate("gripsack-engine", **{"gripsack-host": {"path": "../h"}}), "gripsack-engine"),
           "breaks the inward dependency direction")
    expect("outward manifest -> engine edge admitted",
           violations(crate("gripsack-manifest", **{"gripsack-engine": {"path": "../e"}}), "gripsack-manifest"),
           "breaks the inward dependency direction")
    expect("kernel -> manifest edge admitted",
           violations(crate("gripsack-kernel", **{"gripsack-manifest": {"path": "../m"}}), "gripsack-kernel"),
           "breaks the inward dependency direction")
    expect("host -> CLI edge admitted",
           violations(crate("gripsack-host", **{"gripsack": {"path": "../g"}}), "gripsack-host"),
           "breaks the inward dependency direction")
    renamed = crate("gripsack-host")
    renamed["target"] = {"cfg(unix)": {"dependencies": {"alias": {"package": "gripsack", "path": "../g"}}}}
    expect("renamed target-specific host -> CLI edge admitted",
           violations(renamed, "gripsack-host"), "breaks the inward dependency direction")
    expect("retired crate admitted as a dependency",
           violations(crate("gripsack-engine", **{"gripsack-fetch": {"path": "../f"}}), "gripsack-engine"),
           "retired crate")
    no_list = crate("gripsack-engine")
    del no_list["package"]["metadata"]["tauten"]["allowed-deps"]
    expect("a crate without an allowed-deps list admitted", violations(no_list, "gripsack-engine"), "no allowed-deps list")
    unreadable = crate("gripsack-engine")
    unreadable["package"]["metadata"]["tauten"]["allowed-deps"] = "sha2"
    expect("an allowed-deps that is not a list admitted", violations(unreadable, "gripsack-engine"), "no allowed-deps list")
    expect("dev-dependency admitted in the kernel",
           violations({**crate("gripsack-kernel"), "dev-dependencies": {"tempfile": "3"}}, "gripsack-kernel"),
           "crosses the protected domain boundary")
    expect("openssl admitted under a renamed dependency alias",
           violations(crate("gripsack-host", tls={"package": "openssl", "version": "0.10"}), "gripsack-host"),
           "rustls-only")
    wrong_tier = crate("gripsack-engine")
    wrong_tier["package"]["metadata"]["tauten"]["tier"] = "edge"
    expect("engine declared as an edge crate", violations(wrong_tier, "gripsack-engine"), "tauten")

    # End-to-end calibration through check(): real TOML on scratch trees
    # exercises member-glob discovery, tomllib parsing, the required-crate rule
    # and the command-file scan, not just violations().
    with tempfile.TemporaryDirectory() as scratch:
        base = Path(scratch)

        clean = base / "clean"
        scratch_workspace(clean)
        control_issues = check(clean)
        if control_issues:
            failures.append(f"calibration failed: clean workspace control rejected: {control_issues}")

        fuzz_tls = base / "fuzz_tls"
        scratch_workspace(fuzz_tls, extra={"gripsack-fuzz": '[dependencies]\nopenssl = "0.10"\n'})
        expect("openssl admitted in the fuzz workspace member (outside crates/)",
               check(fuzz_tls), "rustls-only")

        host_build_edge = base / "host_build_edge"
        scratch_workspace(host_build_edge, extra={
            "gripsack-host": "[target.'cfg(unix)'.build-dependencies]\ngripsack = { path = \"../gripsack\" }\n"})
        expect("CLI edge admitted through a target-specific build-dependency",
               check(host_build_edge), "breaks the inward dependency direction")

        revived = base / "revived"
        scratch_workspace(revived, crates=(*INWARD, "gripsack-exec"))
        expect("retired crate admitted as a workspace member",
               check(revived), "retired crate is a workspace member again")

        undeclared = base / "undeclared"
        scratch_workspace(undeclared, crates=(*INWARD, "gripsack-sources"))
        expect("workspace member without a declared ring admitted", check(undeclared), "no declared ring")

        missing = base / "missing"
        scratch_workspace(missing, crates=("gripsack-kernel", "gripsack-manifest"))
        expect("workspace without the engine crate admitted", check(missing), "required crate missing")

        imports = base / "imports"
        scratch_workspace(imports, command="use gripsack_host::fs::Dir;\n")
        expect("command file importing the host admitted", check(imports), "must not import gripsack-host")

        for label, command, needle in (
            ("std::fs", "fn f() { let _ = std::fs::read(\"x\"); }\n", "must not name std::fs"),
            ("std::env", "use std::env;\n", "must not name std::fs, std::net or std::env"),
            ("std::net", "use std::net::TcpStream;\n", "must not name std::fs, std::net"),
            ("std::process::Command", "use std::process::Command;\n", "must not name std::process"),
            ("std::process", "use std::process;\n", "must not name std::process"),
        ):
            authority = base / f"authority_{label.replace(':', '_')}"
            scratch_workspace(authority, command=command)
            expect(f"command file naming {label} admitted", check(authority), needle)

        # The closed and exact third-party lists of architecture.md.
        def table_case(label: str, needle: str, **changes) -> None:
            tree = base / f"table{len(list(base.iterdir()))}"
            scratch_workspace(tree, **changes)
            expect(label, check(tree), needle)

        table_case("an allowed-deps wider than the row admitted", "allowed-deps names serde_json, which the crate's row",
                   lists={"gripsack-manifest": ["toml", "sha2", "serde_json"]})
        table_case("an allowed-deps narrower than the row admitted", "allowed-deps lacks annotate-snippets",
                   lists={"gripsack-cli": ["clap"]})
        table_case("a name twice in allowed-deps admitted", "allowed-deps names toml twice",
                   lists={"gripsack-manifest": ["toml", "sha2", "toml"]})
        table_case("a kernel with a dependency list of its own admitted", "allowed-deps names serde",
                   lists={"gripsack-kernel": ["serde"]})
        table_case("a crate that declares no allowed-deps admitted", "no allowed-deps list",
                   lists={"gripsack-host": None})
        table_case("a dev-dependency outside the dev list admitted", "rand crosses the protected domain boundary",
                   extra={"gripsack-engine": '[dev-dependencies]\nrand = "0.9"\n'})
        table_case("a listed dependency the crate no longer declares admitted", "lists sha2, which the crate does not declare",
                   extra={"gripsack-manifest": '[dependencies]\ntoml = "0.9"\n'})
        table_case("a carried dependency the crate no longer declares admitted", "lists tar, which the crate does not declare",
                   extra={"gripsack": ""})
        table_case("carried debt without an issue admitted", "without the issue that removes them",
                   rows={"gripsack": ("—", "—", "`tar`")})
        table_case("a name in two columns admitted", "lists clap in two columns",
                   rows={"gripsack-cli": ("`clap`", "`clap`", "—")})
        table_case("a crate without a dependency row admitted", "no dependency row for gripsack-engine",
                   rows={"gripsack-engine": None})
        table_case("a row for a crate outside the layout admitted", "which is not a crate of the layout",
                   rows={"gripsack-sources": ("—", "—", "—")})
        table_case("an architecture spec without the table admitted", "no section", heading="### Elsewhere")
        no_spec = base / "no_spec"
        scratch_workspace(no_spec)
        (no_spec / ARCHITECTURE).unlink()
        expect("a workspace without architecture.md admitted", check(no_spec), "missing; it holds")

        # The planned name is declared: still clean.
        adopted = base / "adopted"
        scratch_workspace(adopted, extra={"gripsack-cli": '[dependencies]\nclap = "4"\nannotate-snippets = "0.11"\n'})
        adopted_issues = check(adopted)
        if adopted_issues:
            failures.append(f"calibration failed: a declared planned dependency is rejected: {adopted_issues}")

    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    parser.add_argument("--self-check", action="store_true", help="calibrate forbidden dependency rejection")
    parser.add_argument("--resolved-manifest", action="append", type=Path, default=[],
                        help="also inspect this Cargo manifest's active normal/build graph")
    parser.add_argument("--target", help="target triple for resolved dependency checks")
    args = parser.parse_args()
    issues = check(args.root)
    for manifest in args.resolved_manifest:
        issues.extend(resolved_tls(manifest, args.target))
    if issues:
        for issue in issues:
            print(f"architecture violation: {issue}", file=sys.stderr)
        return 1
    if args.self_check:
        failures = self_check()
        if failures:
            for failure in failures:
                print(failure, file=sys.stderr)
            return 1
        print("ok: direction, allowed-deps, exact-list, dev-dependency, retired, undeclared, tier, rustls-only, member-discovery, missing-crate and command-authority negatives all rejected")
    print("ok: six crates, dependencies flow inward (gripsack -> cli|host -> engine -> manifest -> kernel), every allowed-deps is its row of architecture.md")
    return 0


if __name__ == "__main__":
    sys.exit(main())
