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
violation. Every crate has a closed third-party allowlist (`EXTERNAL`), no
member may pull an openssl/native-tls stack (rustls only, AGENTS.md), every
crate declares its Tauten tier and layer, and no file of `gripsack-cli` imports
`gripsack-host` (docs/spec/cli.md, CLI-3). The checked universe
comes from the root `[workspace]` membership globs, never a `crates/`
directory listing, so members outside `crates/` (the fuzz crate) cannot escape
any rule. Manifest parsing (including renamed and target-specific
dependencies) avoids a source-text grep.
"""
from __future__ import annotations

import argparse
import copy
import subprocess
import sys
import tempfile
import tomllib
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
    "gripsack-fuzz": frozenset({"gripsack-engine", "gripsack-host"}),
}
# Crates of earlier layouts (0.63 and before); none may come back.
RETIRED = frozenset({
    "gripsack-ir", "gripsack-config", "gripsack-exec", "gripsack-fetch", "gripsack-conda",
    "gripsack-trace", "gripsack-fs", "gripsack-policy", "gripsack-process", "gripsack-store",
})
# Tauten tier and layer per crate (`[package.metadata.tauten]`).
TAUTEN: dict[str, tuple[str, str]] = {
    "gripsack-kernel": ("kernel", "kernel"),
    "gripsack-manifest": ("core", "model"),
    "gripsack-engine": ("core", "engine"),
    "gripsack-host": ("edge", "host"),
    "gripsack-cli": ("core", "cli"),
    "gripsack": ("edge", "main"),
    "gripsack-fuzz": ("edge", "host"),
}
# Closed third-party allowlists. The first set of each crate is the spec's
# (architecture.md); CARRIED are what the modules moved by #497 still need, each
# removed when the module that needs it is replaced.
_SPEC = {
    "gripsack-kernel": frozenset(),
    "gripsack-manifest": frozenset({"toml", "sha2"}),
    "gripsack-engine": frozenset({"sha2", "tar", "zip", "flate2", "xz2", "bzip2", "zstd"}),
    "gripsack-host": frozenset({"cap-std", "rustix", "libc", "ureq", "rustls"}),
    "gripsack-cli": frozenset({"clap", "annotate-snippets", "owo-colors"}),
    "gripsack": frozenset({"clap"}),
    "gripsack-fuzz": frozenset({"libfuzzer-sys"}),
}
_CARRIED = {
    # Typed errors and data; the Conda helper path (Rattler's record parser, uv
    # wheel metadata) shared with tools/conda-helper.
    "gripsack-engine": frozenset({
        "serde", "serde_json", "thiserror", "rattler_conda_types", "rattler_digest", "jiff",
        "archspec", "url", "csv", "base64", "hex", "uv-distribution-filename", "uv-pypi-types",
        "uv-pep440", "astral-ini", "uv-platform-tags", "pep508_rs", "mailparse", "uv-shell",
        "crc32fast", "tempfile",  # tempfile goes with the carried wheel admission
    }),
    # Bounded HTTPS (rustls roots, proxies, dates), temp files for spools.
    "gripsack-host": frozenset({
        "serde", "serde_json", "thiserror", "sha2", "tempfile", "getrandom",
        "rustls-native-certs", "webpki-roots", "url", "httpdate", "parking_lot",
    }),
    # `self-update` keeps its own HTTP stack until it moves behind `Net` (#501).
    "gripsack": frozenset({
        "owo-colors", "sha2", "flate2", "tar", "ureq", "rustls", "rustls-native-certs", "url", "libc", "rustix",
        "tempfile",
    }),
    "gripsack-fuzz": frozenset({"tempfile"}),
}
EXTERNAL: dict[str, frozenset[str]] = {
    crate: _SPEC[crate] | _CARRIED.get(crate, frozenset()) for crate in _SPEC
}
# Dev-dependencies for tests: scratch directories and syscalls, never the kernel.
DEV_EXTERNAL = frozenset({"tempfile", "libc"})
# Nothing in the authority-free CLI crate imports the host adapters (CLI-3).
# `self-update` is carried in the binary until it moves behind the engine's ports.
COMMANDS_DIR = Path("crates/gripsack-cli/src")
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


def violations(manifest: dict, crate: str) -> list[str]:
    issues: list[str] = []
    if crate in RETIRED:
        issues.append(f"{crate}: retired crate is a workspace member again")
    elif crate not in INWARD:
        issues.append(f"{crate}: workspace member has no declared ring in INWARD")
    inward = INWARD.get(crate, frozenset())
    external = EXTERNAL.get(crate)
    declared = manifest.get("package", {}).get("metadata", {}).get("tauten", {})
    wanted = TAUTEN.get(crate)
    if wanted and (declared.get("tier"), declared.get("layer")) != wanted:
        issues.append(f"{crate}: [package.metadata.tauten] must be tier={wanted[0]!r}, layer={wanted[1]!r}")
    for section, package in dependencies(manifest):
        if package in FORBIDDEN_TLS:
            issues.append(f"{crate} {section}: {package} violates rustls-only policy")
        elif package in RETIRED:
            issues.append(f"{crate} {section}: {package} is a retired crate")
        elif package in WORKSPACE:
            if package not in inward:
                issues.append(f"{crate} {section}: {package} breaks the inward dependency direction")
        elif external is not None and package not in external and not (
            section.endswith("dev-dependencies") and crate != "gripsack-kernel" and package in DEV_EXTERNAL
        ):
            issues.append(f"{crate} {section}: {package} crosses the protected domain boundary")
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
        if "gripsack_host" in path.read_text():
            issues.append(f"{path.relative_to(root)}: gripsack-cli must not import gripsack-host")
    return issues


def check(root: Path) -> list[str]:
    issues: list[str] = []
    members: set[str] = set()
    for manifest_path in member_manifests(root):
        with manifest_path.open("rb") as manifest_file:
            manifest = tomllib.load(manifest_file)
        crate = manifest["package"]["name"]
        members.add(crate)
        issues.extend(violations(manifest, crate))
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


def write_crate(directory: Path, name: str, extra: str = "") -> None:
    """One scratch crate manifest; `extra` is verbatim TOML appended
    after the package header (dependency sections under test)."""
    directory.mkdir(parents=True, exist_ok=True)
    tauten = ""
    if name in TAUTEN:
        tier, layer = TAUTEN[name]
        tauten = f'\n[package.metadata.tauten]\ntier = "{tier}"\nlayer = "{layer}"\n'
    (directory / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "0.0.0"\n{tauten}{extra}'
    )


def scratch_workspace(
    root: Path,
    *,
    crates: tuple[str, ...] = tuple(INWARD),
    extra: dict[str, str] | None = None,
    command: str = "",
) -> None:
    """A minimal mirror of the real workspace shape: crates under `crates/`
    plus the fuzz member outside it, so calibration exercises member-glob
    discovery rather than a directory listing."""
    extra = extra or {}
    root.mkdir(parents=True, exist_ok=True)
    (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*", "fuzz"]\n')
    for name in crates:
        if name == "gripsack-fuzz":
            write_crate(root / "fuzz", name, extra.get(name, ""))
        else:
            write_crate(root / "crates" / name, name, extra.get(name, ""))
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
        return {"package": {"name": name, "metadata": {"tauten": {"tier": tier, "layer": layer}}},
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
    expect("network client admitted in the engine",
           violations(crate("gripsack-engine", ureq={"version": "2"}), "gripsack-engine"),
           "crosses the protected domain boundary")
    expect("third-party dependency admitted in the kernel",
           violations(crate("gripsack-kernel", serde={"workspace": True}), "gripsack-kernel"),
           "crosses the protected domain boundary")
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
        print("ok: direction, boundary, retired, undeclared, tier, rustls-only, member-discovery, missing-crate and command-import negatives all rejected")
    print("ok: six crates, dependencies flow inward (gripsack -> cli|host -> engine -> manifest -> kernel)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
