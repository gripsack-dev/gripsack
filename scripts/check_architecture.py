#!/usr/bin/env python3
"""Enforce the six-crate layout, its rings, its closed third-party dependency
lists and its Tauten 2.0 configuration (docs/spec/architecture.md, #853).

Dependencies point down the ring table only: `gripsack` (the binary, wiring) ->
`gripsack-cli` (4, pure, never the host) and `gripsack-host` (3) ->
`gripsack-engine` (2) -> `gripsack-manifest` (1) -> `gripsack-kernel` (0).
Every workspace member declares only the workspace crates in `INWARD` and only
the third-party dependencies in its closed row of "Third-party dependencies" in
docs/spec/architecture.md (D-0023). No member may pull an openssl/native-tls
stack (rustls only, AGENTS.md), no legacy 0.x `[workspace/package.metadata.tauten]`
section may reappear, `tauten.v2.toml` locks the pure rings (`gripsack_kernel`,
`gripsack_manifest`, `gripsack_engine`, `gripsack_cli`) to `effects = []` with
inward `allowed_deps` and enables protocol checks, and no file of `gripsack-cli`
names `gripsack-host` or ambient authority (docs/spec/cli.md, CLI-3).
"""
from __future__ import annotations

import argparse
import json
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
# Crate name -> Tauten 2.0 component key in `tauten.v2.toml`.
COMPONENT_KEY: dict[str, str] = {
    "gripsack-kernel": "gripsack_kernel",
    "gripsack-manifest": "gripsack_manifest",
    "gripsack-engine": "gripsack_engine",
    "gripsack-host": "gripsack_host",
    "gripsack-cli": "gripsack_cli",
    "gripsack": "grip",
    "gripsack-fuzz": "gripsack_fuzz",
}
# The pure part of a crate that has effects (D-0122): its component, whose parent
# is the crate's own, and the inward components it may name.
PURE_PARTS: dict[str, tuple[str, frozenset[str]]] = {
    "host_pure": ("gripsack_host", frozenset({"gripsack_kernel", "engine_port"})),
    "fuzz_checks": ("gripsack_fuzz", frozenset({"gripsack_manifest", "gripsack_engine", "engine_fetch"})),
}
# Rings that must stay effect-free (`effects = []`, `allow_unsafe = false`).
PURE_COMPONENTS = frozenset({
    "gripsack_kernel",
    "gripsack_manifest",
    "gripsack_engine",
    "gripsack_cli",
})
# The spec that holds each crate's third-party list, and the heading of its table.
ARCHITECTURE = Path("docs/spec/architecture.md")
TAUTEN_CONFIG = Path("tauten.v2.toml")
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
    if "tauten" in manifest.get("package", {}).get("metadata", {}):
        issues.append(f"{crate}: legacy [package.metadata.tauten] must be removed; configure {TAUTEN_CONFIG}")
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
            declared_external.add(package)
            if allowed is not None and package not in allowed.admitted:
                issues.append(
                    f"{crate} {section}: {package} is not in the crate's row of {ARCHITECTURE}"
                )
    if allowed is not None:
        for package in sorted(allowed.required - declared_external):
            issues.append(
                f"{crate}: {ARCHITECTURE} lists {package}, which the crate does not declare;"
                " remove it from the table"
            )
    return issues


def check_tauten_config(root: Path) -> list[str]:
    """Verify `tauten.v2.toml` locks the pure rings and inward boundaries."""
    path = root / TAUTEN_CONFIG
    if not path.is_file():
        return [f"{TAUTEN_CONFIG}: missing Tauten 2.0 configuration"]
    with path.open("rb") as handle:
        cfg = tomllib.load(handle)
    issues: list[str] = []
    components = cfg.get("components", {})
    engine_subs = {
        key for key, comp in components.items()
        if key.startswith("engine_")
        and isinstance(comp, dict)
        and all(
            isinstance(pat, str) and pat.startswith("gripsack_engine::")
            for pat in comp.get("match", [])
        )
    }
    for sub_key in sorted(engine_subs):
        sub = components[sub_key]
        if sub.get("effects") != []:
            issues.append(f"{TAUTEN_CONFIG}: [components.{sub_key}] must lock effects = []")
        if sub.get("allow_unsafe", False):
            issues.append(f"{TAUTEN_CONFIG}: pure sub-component {sub_key} must not set allow_unsafe = true")
        sub_deps = sub.get("allowed_deps")
        legal_sub_deps = {"gripsack_kernel", "gripsack_manifest", "gripsack_engine"} | engine_subs
        if not isinstance(sub_deps, list) or not set(sub_deps).issubset(legal_sub_deps):
            issues.append(
                f"{TAUTEN_CONFIG}: [components.{sub_key}].allowed_deps may only name inward pure components"
            )
    for part, (parent, inward) in PURE_PARTS.items():
        comp = components.get(part)
        if not isinstance(comp, dict):
            issues.append(f"{TAUTEN_CONFIG}: missing [components.{part}], the pure part of {parent}")
            continue
        if comp.get("effects") != [] or comp.get("allow_unsafe", False):
            issues.append(f"{TAUTEN_CONFIG}: [components.{part}] must lock effects = [] without allow_unsafe")
        patterns = comp.get("match", [])
        if not patterns or not all(str(pattern).startswith(f"{parent}::") for pattern in patterns):
            issues.append(f"{TAUTEN_CONFIG}: [components.{part}] must match modules of {parent}")
        part_deps = comp.get("allowed_deps")
        if not isinstance(part_deps, list) or not set(part_deps) <= inward:
            issues.append(f"{TAUTEN_CONFIG}: [components.{part}].allowed_deps may only name {sorted(inward)}")
    for crate, comp_key in COMPONENT_KEY.items():
        comp = components.get(comp_key)
        if not isinstance(comp, dict):
            issues.append(f"{TAUTEN_CONFIG}: missing [components.{comp_key}] for {crate}")
            continue
        if comp_key in PURE_COMPONENTS:
            if comp.get("effects") != []:
                issues.append(f"{TAUTEN_CONFIG}: [components.{comp_key}] must lock effects = []")
            if comp.get("allow_unsafe", False):
                issues.append(f"{TAUTEN_CONFIG}: pure component {comp_key} must not set allow_unsafe = true")
        allowed_deps = comp.get("allowed_deps")
        expected_deps = {COMPONENT_KEY[dep] for dep in INWARD[crate]}
        if not isinstance(allowed_deps, list):
            issues.append(
                f"{TAUTEN_CONFIG}: [components.{comp_key}].allowed_deps must equal {sorted(expected_deps)}"
            )
            continue
        # Intra-crate `engine_*` sub-components are allowed wherever
        # `gripsack_engine` itself is an inward dependency (or within
        # `gripsack_engine` itself) (#906).
        own_parts = {part for part, (parent, _) in PURE_PARTS.items() if parent == comp_key}
        top_deps = {d for d in allowed_deps if d not in engine_subs | own_parts}
        used_subs = {d for d in allowed_deps if d in engine_subs}
        may_use_engine_subs = comp_key == "gripsack_engine" or "gripsack_engine" in expected_deps
        if top_deps != expected_deps or (used_subs and not may_use_engine_subs):
            issues.append(
                f"{TAUTEN_CONFIG}: [components.{comp_key}].allowed_deps must equal {sorted(expected_deps)}"
            )
    protocol = cfg.get("protocol", {})
    if protocol.get("deny_join_handle_drop") is not True:
        issues.append(f"{TAUTEN_CONFIG}: [protocol].deny_join_handle_drop must be true")
    if protocol.get("deny_extern_c_unwind") is not True:
        issues.append(f"{TAUTEN_CONFIG}: [protocol].deny_extern_c_unwind must be true")
    startup = cfg.get("startup", {})
    if startup.get("strict_ambient") is not True or "ratchet_file" in startup:
        issues.append(f"{TAUTEN_CONFIG}: [startup].strict_ambient must be true, without a ratchet_file (D-0118)")
    for name, comp in components.items():
        if isinstance(comp, dict) and "strict_ambient" in comp:
            issues.append(f"{TAUTEN_CONFIG}: [components.{name}] must not override strict_ambient (D-0118)")
    persisted = cfg.get("persisted", {})
    if (persisted.get("require_boundary_annotations") is not True
            or persisted.get("warn_only", False) or "ratchet_file" in persisted):
        issues.append(
            f"{TAUTEN_CONFIG}: [persisted].require_boundary_annotations must be true,"
            " without warn_only or a ratchet_file (D-0118)"
        )
    return issues


def member_manifests(root: Path) -> tuple[list[Path], list[str]]:
    """Manifest of every cargo workspace member, from the root
    `[workspace]` membership globs (with `exclude` applied)."""
    root_manifest_path = root / "Cargo.toml"
    with root_manifest_path.open("rb") as manifest_file:
        root_manifest = tomllib.load(manifest_file)
    issues: list[str] = []
    workspace = root_manifest.get("workspace", {})
    if "tauten" in workspace.get("metadata", {}):
        issues.append(f"Cargo.toml: legacy [workspace.metadata.tauten] must be removed; configure {TAUTEN_CONFIG}")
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
    return sorted(set(manifests)), issues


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
    manifests, root_issues = member_manifests(root)
    issues.extend(root_issues)
    members: set[str] = set()
    for manifest_path in manifests:
        with manifest_path.open("rb") as manifest_file:
            manifest = tomllib.load(manifest_file)
        crate = manifest["package"]["name"]
        members.add(crate)
        issues.extend(violations(manifest, crate, allowlists.get(crate), dev))
    for required in INWARD:
        if required not in members:
            issues.append(f"required crate missing from workspace members: {required}")
    issues.extend(check_tauten_config(root))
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


def write_crate(directory: Path, name: str, extra: str = "") -> None:
    """One scratch crate manifest; `extra` is verbatim TOML appended
    after the package header (dependency sections under test)."""
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "0.0.0"\n{extra}'
    )


def write_tauten_config(root: Path, overrides: dict[str, dict] | None = None, *,
                        protocol: dict | None = None, startup: dict | None = None,
                        persisted: dict | None = None) -> None:
    lines: list[str] = []
    overrides = overrides or {}
    for crate, comp_key in COMPONENT_KEY.items():
        base = {
            "match": [comp_key],
            "effects": [] if comp_key in PURE_COMPONENTS else ["env"],
            "allowed_deps": sorted(COMPONENT_KEY[dep] for dep in INWARD[crate]),
        }
        entry = {**base, **overrides.get(comp_key, {})}
        lines.append(f"[components.{comp_key}]")
        lines.append(f'match = {entry["match"]!r}'.replace("'", '"'))
        lines.append(f'effects = {entry["effects"]!r}'.replace("'", '"'))
        if entry.get("allow_unsafe"):
            lines.append("allow_unsafe = true")
        if "strict_ambient" in entry:
            lines.append(f"strict_ambient = {str(entry['strict_ambient']).lower()}")
        lines.append(f'allowed_deps = {entry["allowed_deps"]!r}'.replace("'", '"'))
        lines.append("")
    for part, (parent, _) in PURE_PARTS.items():
        entry = {"match": [f"{parent}::pure"], "effects": [], "allowed_deps": [], **overrides.get(part, {})}
        lines.append(f"[components.{part}]")
        lines.extend(f"{key} = {json.dumps(value)}" for key, value in entry.items())
        lines.append("")
    proto = {"deny_join_handle_drop": True, "deny_extern_c_unwind": True, **(protocol or {})}
    lines.append("[protocol]")
    for k, v in proto.items():
        lines.append(f"{k} = {'true' if v else 'false'}")
    for section, flags in {
        "startup": {"strict_ambient": True, **(startup or {})},
        "persisted": {"require_boundary_annotations": True, **(persisted or {})},
    }.items():
        lines.append(f"[{section}]")
        for k, v in flags.items():
            lines.append(f"{k} = " + (("true" if v else "false") if isinstance(v, bool) else f'"{v}"'))
    (root / TAUTEN_CONFIG).write_text("\n".join(lines) + "\n")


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
    tauten_overrides: dict[str, dict] | None = None,
    protocol: dict | None = None,
    startup: dict | None = None,
    persisted: dict | None = None,
    root_extra: str = "",
) -> None:
    """A minimal mirror of the real workspace shape."""
    extra = {**SCRATCH_EXTRA, **(extra or {})}
    root.mkdir(parents=True, exist_ok=True)
    table = {crate: ("—", "—", "—") for crate in INWARD} | SCRATCH_ROWS | (rows or {})
    write_architecture(root, {crate: cells for crate, cells in table.items() if cells is not None}, heading=heading)
    (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*", "fuzz"]\n' + root_extra)
    write_tauten_config(root, tauten_overrides, protocol=protocol, startup=startup, persisted=persisted)
    for name in crates:
        directory = root / "fuzz" if name == "gripsack-fuzz" else root / "crates" / name
        write_crate(directory, name, extra.get(name, ""))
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
        return {"package": {"name": name}, "dependencies": deps}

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
    expect("unlisted third-party dependency admitted",
           violations(crate("gripsack-manifest", serde_json="1"), "gripsack-manifest"),
           "not in the crate's row")
    expect("dev-dependency admitted in the kernel",
           violations({**crate("gripsack-kernel"), "dev-dependencies": {"tempfile": "3"}}, "gripsack-kernel"),
           "crosses the protected domain boundary")
    expect("openssl admitted under a renamed dependency alias",
           violations(crate("gripsack-host", tls={"package": "openssl", "version": "0.10"}), "gripsack-host"),
           "rustls-only")
    legacy_pkg = {"package": {"name": "gripsack-engine", "metadata": {"tauten": {"tier": "core"}}}}
    expect("legacy package.metadata.tauten admitted", violations(legacy_pkg, "gripsack-engine"), "legacy [package.metadata.tauten]")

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

        def table_case(label: str, needle: str, **changes) -> None:
            tree = base / f"table{len(list(base.iterdir()))}"
            scratch_workspace(tree, **changes)
            expect(label, check(tree), needle)

        table_case("a third-party dep outside the row admitted", "serde_json is not in the crate's row",
                   extra={"gripsack-manifest": '[dependencies]\ntoml = "0.9"\nsha2 = "0.11"\nserde_json = "1"\n'})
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
        table_case("legacy workspace.metadata.tauten admitted", "legacy [workspace.metadata.tauten]",
                   root_extra='\n[workspace.metadata.tauten]\nlayers = ["kernel"]\n')
        table_case("pure engine granted fs.read in tauten.v2.toml", "must lock effects = []",
                   tauten_overrides={"gripsack_engine": {"effects": ["fs.read"]}})
        table_case("pure manifest granted allow_unsafe in tauten.v2.toml", "must not set allow_unsafe = true",
                   tauten_overrides={"gripsack_manifest": {"allow_unsafe": True}})
        table_case("tauten.v2.toml allowed_deps widened outward", "allowed_deps must equal",
                   tauten_overrides={"gripsack_engine": {"allowed_deps": ["gripsack_kernel", "gripsack_manifest", "gripsack_host"]}})
        table_case("the host's pure part granted fs.read", "must lock effects = []",
                   tauten_overrides={"host_pure": {"effects": ["fs.read"]}})
        table_case("the host's pure part granted unsafe", "must lock effects = []",
                   tauten_overrides={"host_pure": {"allow_unsafe": True}})
        table_case("the host's pure part naming the adapters", "may only name",
                   tauten_overrides={"host_pure": {"allowed_deps": ["gripsack_host"]}})
        table_case("a pure part that matches nothing", "must match modules of gripsack_host",
                   tauten_overrides={"host_pure": {"match": []}})
        table_case("another crate naming the host's pure part", "allowed_deps must equal",
                   tauten_overrides={"gripsack_cli": {"allowed_deps": ["gripsack_kernel", "gripsack_manifest", "gripsack_engine", "host_pure"]}})
        table_case("deny_join_handle_drop disabled", "deny_join_handle_drop must be true",
                   protocol={"deny_join_handle_drop": False})
        table_case("strict_ambient disabled", "strict_ambient must be true",
                   startup={"strict_ambient": False})
        table_case("ratcheted ambient authority", "strict_ambient must be true",
                   startup={"ratchet_file": "tauten-startup-ratchet.toml"})
        table_case("a component that opts out of strict_ambient", "must not override strict_ambient",
                   tauten_overrides={"gripsack_host": {"strict_ambient": False}})
        table_case("unlocked serde boundaries admitted", "require_boundary_annotations must be true",
                   persisted={"require_boundary_annotations": False})
        table_case("serde boundaries only warned about", "require_boundary_annotations must be true",
                   persisted={"warn_only": True})

        no_spec = base / "no_spec"
        scratch_workspace(no_spec)
        (no_spec / ARCHITECTURE).unlink()
        expect("a workspace without architecture.md admitted", check(no_spec), "missing; it holds")

        no_tauten = base / "no_tauten"
        scratch_workspace(no_tauten)
        (no_tauten / TAUTEN_CONFIG).unlink()
        expect("a workspace without tauten.v2.toml admitted", check(no_tauten), "missing Tauten 2.0 configuration")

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
        print("ok: direction, third-party lists, tauten.v2.toml, dev-dependency, retired, undeclared, rustls-only, member-discovery, missing-crate and command-authority negatives all rejected")
    print("ok: six crates, dependencies flow inward (gripsack -> cli|host -> engine -> manifest -> kernel), third-party lists match architecture.md, pure rings locked in tauten.v2.toml")
    return 0


if __name__ == "__main__":
    sys.exit(main())
