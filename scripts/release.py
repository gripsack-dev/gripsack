#!/usr/bin/env python3
"""Build, verify and (only when told to) publish a coordinated gripsack release.

    release.py prepare [--helper-from DIR]   build every asset into ./dist via docker compose
    release.py verify [--dist DIR] [--site DIR]
                                             check the assets (and optionally a website checkout):
                                             static binary, embedded SBOM, versions, checksums,
                                             helper manifest, installer, site tables and examples
    release.py status CANDIDATE              post `local-practical-qualification` for a
                                             qualified Buildbot candidate's commit (host only)
    release.py publish CANDIDATE --notes F [--yes]
                                             publish that candidate's qualified bytes as
                                             GitHub release core-vX.Y.Z (dry run without --yes);
                                             a pre-release X.Y.Z-PRE comes from release/X.Y.Z

`prepare` and `verify` are the `package` and `smoke` gates of .ci/pilot.json, so a
green qualification has already run them on the exact source. `publish` never
rebuilds: it copies the qualified artifacts out of the ci-infra archive, checks
their recorded digests, re-runs the artifact checks and uploads them unchanged.
Core and Conda helper share one version; the tag is `core-vX.Y.Z`. A pre-release such as
`1.0.0-rc.1` carries its version unchanged in assets and tag, but is published from
origin/release/X.Y.Z (not main) as a GitHub pre-release that is never marked latest, so
`/releases/latest` (the installer and `self-update`) never offers it (D-0063).
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import re
import os
from pathlib import Path
import shlex
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import tomllib
import urllib.error
import urllib.request
import zlib

ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-unknown-linux-musl"
REPOSITORY = "gripsack-dev/gripsack"
CONTEXT = "local-practical-qualification"
CI_STATE = Path.home() / ".local/share/buildbot-ci"
HELPER_NOTICES = ("LICENSE-rattler",)


class ReleaseError(Exception):
    pass


def require(condition, message):
    if not condition:
        raise ReleaseError(message)


# --- pure logic (unit-tested in test_release.py) -----------------------------

def coordinated_version(core: str, helper: str) -> str:
    require(core == helper, f"core {core} and helper {helper} versions must match")
    return core


def asset_names(version: str) -> list[str]:
    """The published asset set, in upload order."""
    core = f"gripsack-{version}-{TARGET}.tar.gz"
    helper = f"gripsack-conda-{version}-{TARGET}"
    return [core, f"{core}.sha256", helper, f"{helper}.sha256", f"{helper}.manifest.json",
            *(f"{helper}.{notice}" for notice in HELPER_NOTICES), "install.sh"]


def sidecar_ok(text: str, name: str, digest: str) -> bool:
    return text == f"{digest}  {name}\n"


def tag_for(version: str) -> str:
    return f"core-v{version}"


RELEASE_VERSION = re.compile(r"(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.]+))?")


def publication(version: str) -> tuple[str, list[str]]:
    """The branch a version is published from and its extra `gh release create` flags.

    A release `X.Y.Z` comes from main and becomes the latest release. A pre-release
    `X.Y.Z-PRE` (a candidate, D-0063) comes from release/X.Y.Z and is marked a
    pre-release that is not latest, which GitHub's `/releases/latest` never resolves to."""
    match = RELEASE_VERSION.fullmatch(version)
    require(match is not None, f"{version!r} is not a release version (X.Y.Z or X.Y.Z-PRE)")
    major, minor, patch, pre = match.groups()
    if pre is None:
        return "main", []
    return f"release/{major}.{minor}.{patch}", ["--prerelease", "--latest=false"]


def elf_facts(data: bytes) -> dict:
    """Static-linkage and section facts from an x86_64 ELF64 image."""
    require(data[:6] == b"\x7fELF\x02\x01" and data[18:20] == b"\x3e\x00",
            "not a little-endian x86_64 ELF64 executable")
    phoff, shoff = struct.unpack_from("<QQ", data, 0x20)
    phentsize, phnum, shentsize, shnum, shstrndx = struct.unpack_from("<HHHHH", data, 0x36)
    segments = []
    for index in range(phnum):
        kind, _flags, offset, _vaddr, _paddr, filesz = struct.unpack_from(
            "<IIQQQQ", data, phoff + index * phentsize)
        segments.append((kind, offset, filesz))
    needed = 0
    for kind, offset, filesz in segments:
        if kind == 2:  # PT_DYNAMIC: static-pie keeps it, but must need nothing
            for entry in range(offset, offset + filesz, 16):
                tag, _value = struct.unpack_from("<qQ", data, entry)
                if tag == 0:
                    break
                needed += tag == 1  # DT_NEEDED
    sections = {}
    if shnum:
        str_offset = struct.unpack_from("<Q", data, shoff + shstrndx * shentsize + 0x18)[0]
        for index in range(shnum):
            base = shoff + index * shentsize
            name_offset = struct.unpack_from("<I", data, base)[0]
            offset, size = struct.unpack_from("<QQ", data, base + 0x18)
            start = str_offset + name_offset
            name = data[start:data.index(b"\0", start)].decode()
            sections[name] = data[offset:offset + size]
    return {"interp": any(kind == 3 for kind, _, _ in segments),
            "load": any(kind == 1 for kind, _, _ in segments),
            "needed": needed, "sections": sections}


def check_static(data: bytes, label: str) -> dict:
    facts = elf_facts(data)
    require(facts["load"] and not facts["interp"] and not facts["needed"],
            f"{label}: must be a static executable (no interpreter or shared libraries)")
    return facts


def embedded_sbom(facts: dict) -> dict:
    """cargo-auditable's dependency list (.dep-v0, zlib-compressed JSON)."""
    require(".dep-v0" in facts["sections"], "core binary has no embedded SBOM (.dep-v0)")
    sbom = json.loads(zlib.decompress(facts["sections"][".dep-v0"]))
    roots = [package for package in sbom.get("packages", []) if package.get("root")]
    require([package.get("name") for package in roots] == ["gripsack"],
            "embedded SBOM does not describe the gripsack crate")
    return sbom


def qualification_artifacts(qualification: dict, candidate: dict, candidate_id: str) -> list[dict]:
    """The qualified artifact records, checked against the frozen candidate."""
    require(qualification.get("kind") == "trusted-local-pilot-qualification"
            and qualification.get("candidate_id") == candidate_id
            and candidate.get("candidate_id") == candidate_id,
            "qualification record does not belong to this candidate")
    profile = candidate["inputs"]["profile"]
    require(profile["project"] == "gripsack", "candidate is not a gripsack candidate")
    require([gate["gate"] for gate in qualification["gates"]] == [gate["id"] for gate in profile["gates"]],
            "qualification does not cover every profile gate")
    expected = ["dist/" + name for name in asset_names(profile["version"])]
    actual = [item["source_path"] for item in qualification["artifacts"]]
    require(sorted(actual) == sorted(expected), f"qualified artifacts {actual} != release assets {expected}")
    return qualification["artifacts"]


# --- process helpers ----------------------------------------------------------

def run(argv, **kwargs):
    argv = [str(arg) for arg in argv]
    print("+ " + shlex.join(argv), flush=True)
    return subprocess.run(argv, check=True, cwd=kwargs.pop("cwd", ROOT), **kwargs)


def capture(argv, **kwargs) -> str:
    return run(argv, stdout=subprocess.PIPE, text=True, **kwargs).stdout.strip()


def compose(*args, profile=None):
    run(["docker", "compose", *(["--profile", profile] if profile else []), *args])


def compose_captured(*args, profile=None) -> str:
    """A compose run whose output is returned instead of streamed, for runs
    that happen concurrently: the log stays readable, one build after another."""
    argv = ["docker", "compose", *(["--profile", profile] if profile else []), *args]
    completed = subprocess.run([str(arg) for arg in argv], cwd=ROOT, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, text=True)
    text = "+ " + shlex.join(map(str, argv)) + "\n" + completed.stdout
    if completed.returncode:
        raise ReleaseError(f"{shlex.join(map(str, argv))} failed ({completed.returncode}):\n{text}")
    return text


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def workspace_version() -> str:
    core = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    helper = tomllib.loads((ROOT / "tools/conda-helper/Cargo.toml").read_text())["package"]["version"]
    return coordinated_version(core, helper)


def owner() -> list[str]:
    return ["-e", f"HOST_UID={os.getuid()}", "-e", f"HOST_GID={os.getgid()}"]


# --- prepare -------------------------------------------------------------------

def tag_published(version: str) -> bool:
    """Whether `version`'s release is public. Asked of GitHub over HTTPS, not
    `origin`: a qualification checkout's origin is a frozen bundle with no tags."""
    helper = asset_names(version)[2]
    url = f"https://github.com/{REPOSITORY}/releases/download/{tag_for(version)}/{helper}.sha256"
    request = urllib.request.Request(url, method="HEAD")
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.status == 200
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise


def pinned_helper_digest() -> str:
    text = (ROOT / "crates/gripsack-engine/src/fetch/conda/pins.rs").read_text()
    match = re.search(r"LinuxX86_64Musl,\s*\"([0-9a-f]{64})\"", text)
    require(match is not None, "no linux-x86_64-musl helper pin in conda/pins.rs")
    return match.group(1)


def fetch_published_helper(version: str, directory: Path):
    """Download the published helper set for `version`; require the pinned digest."""
    directory.mkdir(parents=True, exist_ok=True)
    base = f"https://github.com/{REPOSITORY}/releases/download/{tag_for(version)}"
    for name in asset_names(version)[2:8]:
        with urllib.request.urlopen(f"{base}/{name}", timeout=120) as response:
            (directory / name).write_bytes(response.read())
    helper = asset_names(version)[2]
    require(sha256(directory / helper) == pinned_helper_digest(),
            f"published {helper} does not match the committed pin")
    print(f"reusing published {helper} ({pinned_helper_digest()[:12]}…, matches the pin)")


def prepare(args):
    version = workspace_version()
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    for name in asset_names(version):
        try:
            (dist / name).unlink(missing_ok=True)
        except PermissionError:
            raise ReleaseError(f"dist/{name} is not removable (root-owned?); clean dist/ via docker")
    core = ["run", "--build", "--rm", "-e", f"VERSION={version}", "-e", f"TARGET={TARGET}", *owner(), "release"]
    helper = f"gripsack-conda-{version}-{TARGET}"
    helper_from = args.helper_from
    if not helper_from and tag_published(version):
        # Between releases the version's helper is already published and
        # pinned; main ships those bytes, so reuse them (pin-checked) rather
        # than rebuild. The `test` gate still builds, lints and tests the
        # helper source on every candidate. Only a release-bump candidate
        # (unpublished version) rebuilds and measures it (plan/0057).
        helper_from = ROOT / "dist" / ".published-helper"
        fetch_published_helper(version, helper_from)
    if helper_from:
        args.helper_from = helper_from
        compose(*core)
        # Reuse previously measured bytes; verify still checks them against the pin.
        for name in asset_names(version)[2:8]:
            shutil.copyfile(args.helper_from / name, dist / name)
        (dist / helper).chmod(0o755)
    elif not os.environ.get("GRIPSACK_RELEASE_PARALLEL"):
        # Default: one build at a time, so the gate's peak memory is one
        # cargo's worth (plan/0057 D6; two concurrent release builds are the
        # leading suspect for the measurement-host reboots recorded there).
        compose(*core)
        compose("run", "--build", "--rm", *owner(), "helper", profile="tools")
    else:
        # GRIPSACK_RELEASE_PARALLEL=1: the core and the helper are independent
        # images with independent outputs; build both at once and print both
        # logs in order. Both logs reach the evidence record even when one
        # build fails; the first failure is raised once both have been printed.
        with ThreadPoolExecutor(max_workers=2) as pool:
            builds = [pool.submit(compose_captured, *core),
                      pool.submit(compose_captured, "run", "--build", "--rm", *owner(), "helper", profile="tools")]
        failed = [build for build in builds if build.exception() is not None]
        for build in builds:
            print(build.result() if build not in failed else build.exception(), end="", flush=True)
        if failed:
            raise ReleaseError(f"{len(failed)} of the concurrent core/helper builds failed (logs above)")
    shutil.copyfile(ROOT / "install.sh", dist / "install.sh")
    print(f"prepared {len(asset_names(version))} assets for {version} in {dist}")


# --- verify --------------------------------------------------------------------

def verify_assets(dist: Path, version: str, installer: bytes):
    names = asset_names(version)
    present = sorted(path.name for path in dist.iterdir() if not path.name.startswith("."))
    require(present == sorted(names), f"dist inventory {present} != expected {sorted(names)}")
    for name in names:
        require((dist / name).is_file() and not (dist / name).is_symlink(), f"{name}: not a regular file")
    core, helper = names[0], names[2]
    for name in (core, helper):
        require(sidecar_ok((dist / f"{name}.sha256").read_text(), name, sha256(dist / name)),
                f"{name}: checksum sidecar mismatch")

    root = f"gripsack-{version}-{TARGET}"
    with tarfile.open(dist / core, "r:gz") as archive:
        members = archive.getmembers()
        require(sorted(member.name for member in members) in ([root, f"{root}/grip"], [f"{root}/grip"]),
                f"core tarball must contain only {root}/grip")
        entry = archive.getmember(f"{root}/grip")
        require(entry.isfile() and entry.mode & 0o111, "core tarball grip is not an executable file")
        grip = archive.extractfile(entry).read()
    sbom = embedded_sbom(check_static(grip, "grip"))
    with tempfile.TemporaryDirectory() as scratch:
        binary = Path(scratch) / "grip"
        binary.write_bytes(grip)
        binary.chmod(0o755)
        reported = capture([binary, "--version"])
    require(reported == f"grip {version}", f"core reports {reported!r}, want 'grip {version}'")

    check_static((dist / helper).read_bytes(), helper)
    manifest = json.loads((dist / f"{helper}.manifest.json").read_text())
    for key, value in {"version": version, "target": TARGET, "asset": helper,
                       "sha256": sha256(dist / helper), "bytes": (dist / helper).stat().st_size}.items():
        require(manifest.get(key) == value, f"helper manifest {key} mismatch")
    require(manifest.get("licenses") == {f"{helper}.{notice}": sha256(dist / f"{helper}.{notice}")
                                         for notice in HELPER_NOTICES}, "helper license inventory mismatch")

    require((dist / "install.sh").read_bytes() == installer, "install.sh differs from the source installer")
    print(f"verified {len(names)} assets for {version}: static core with "
          f"{len(sbom['packages'])}-package embedded SBOM, helper, installer")
    return grip


# --- site verification (#807) --------------------------------------------------

SITE_RELEASED_VER = re.compile(r"^\d+\.\d+(?:\.\d+)?(?:-[A-Za-z0-9.]+)?$")
SITE_FENCE = re.compile(r"^```toml\s*$")
SITE_FAILS = re.compile(r"<!-- example: fails ([EW]\d{4}) -->")
SITE_OTHER_FILE = re.compile(r"#\s*(\S+)")
SITE_DOCUMENTS = re.compile(r'^DOCUMENTS\s*=\s*"([^"]+)"')
SITE_HERO_VER = re.compile(r"Gripsack\s+(\d+\.\d+(?:\.\d+)?(?:-[A-Za-z0-9.]+)?)")
SITE_RELEASE_VER = re.compile(r"Release\s+(\d+\.\d+(?:\.\d+)?(?:-[A-Za-z0-9.]+)?)")


def _spec_exit_statuses(cli_spec: Path) -> set[int]:
    """Exit status integers documented in `docs/spec/cli.md`."""
    for line in cli_spec.read_text().splitlines():
        if line.startswith("**Exit status:**"):
            rest = line.removeprefix("**Exit status:**")
            return {int(m) for m in re.findall(r"(?:^|[;,])\s*(\d)\s+[a-z]", rest)}
    raise ReleaseError(f"{cli_spec}: missing `**Exit status:**` line")


def _site_command_table(reference_md: Path) -> tuple[int, dict[str, int]]:
    """Return (table_header_line, {command: line_no}) for commands marked released in reference.md."""
    lines = reference_md.read_text().splitlines()
    heading_idx = next(
        (i for i, line in enumerate(lines) if line.strip() == "## Commands"),
        None,
    )
    require(heading_idx is not None, f"{reference_md}:1: missing `## Commands` heading")
    table_start = next(
        (i for i in range(heading_idx + 1, len(lines)) if lines[i].lstrip().startswith("|")),
        None,
    )
    require(table_start is not None, f"{reference_md}:{heading_idx + 1}: missing commands table")
    released: dict[str, int] = {}
    for idx in range(table_start + 2, len(lines)):
        line = lines[idx]
        if not line.lstrip().startswith("|"):
            break
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) < 3:
            continue
        status_cell = cells[2]
        if not SITE_RELEASED_VER.fullmatch(status_cell):
            continue
        for synopsis in re.findall(r"`grip ([^`]+)`", cells[0]):
            cmd = synopsis.split()[0]
            released[cmd] = idx + 1
    return table_start + 1, released


def _site_exit_statuses(reference_md: Path) -> tuple[int, set[int]]:
    """Return (line_no, {exit_code, ...}) from `Exit status:` in reference.md."""
    for idx, line in enumerate(reference_md.read_text().splitlines(), 1):
        if line.startswith("Exit status:"):
            codes = {int(m) for m in re.findall(r"(?:^|[:,;])\s*(\d)\s+[a-z]", line)}
            return idx, codes
    raise ReleaseError(f"{reference_md}:1: missing `Exit status:` line")


def _site_toml_sources(manifest: dict) -> tuple[list[str], list[str], list[str]]:
    """Workspace files, whole-directory sources, and hook scripts declared by a manifest."""
    layers = [manifest, *manifest.get("environments", {}).values()]
    files, dirs, hooks = [], [], []
    for layer in layers:
        if not isinstance(layer, dict):
            continue
        for destination, rule in layer.get("files", {}).items():
            if isinstance(rule, str) and destination.startswith("~/"):
                files.append("home/" + destination.removeprefix("~/"))
            elif isinstance(rule, dict):
                if rule.get("whole") is True and "link" in rule:
                    dirs.append(rule["link"].rstrip("/"))
                else:
                    files.extend(rule[mode] for mode in ("copy", "link", "block") if mode in rule)
        for hook in layer.get("hooks", {}).values():
            hooks.append(hook if isinstance(hook, str) else hook["run"])
    return files, dirs, hooks


def _site_toml_blocks(site_dir: Path) -> list[tuple[str, str, str | None]]:
    """Collect (where, toml_text, expected_fail_code) from website/pages/*.md and website/examples/**/*.toml."""
    blocks: list[tuple[str, str, str | None]] = []
    pages_dir = site_dir / "website" / "pages"
    for page in sorted(pages_dir.glob("*.md")):
        lines = page.read_text().splitlines()
        rel = page.relative_to(site_dir).as_posix()
        number = 0
        while number < len(lines):
            if SITE_FENCE.match(lines[number]):
                end = next(k for k in range(number + 1, len(lines)) if lines[k].startswith("```"))
                body = lines[number + 1:end]
                before = [line for line in lines[:number] if line.strip()][-1:] or [""]
                first = SITE_OTHER_FILE.match(body[0]) if body else None
                if not (first and first.group(1).rstrip(",.") != "gripsack.toml"):
                    fails = SITE_FAILS.search(before[0])
                    blocks.append((f"{rel}:{number + 1}", "\n".join(body) + "\n",
                                   fails.group(1) if fails else None))
                number = end
            number += 1
    examples_dir = site_dir / "website" / "examples"
    if examples_dir.is_dir():
        for path in sorted(examples_dir.rglob("*.toml")):
            rel_parts = path.relative_to(examples_dir).parts
            if any(part == "home" or part.startswith("home.") for part in rel_parts):
                continue
            rel = path.relative_to(site_dir).as_posix()
            blocks.append((f"{rel}:1", path.read_text(), None))
    return blocks


def verify_site(site_dir: Path, version: str, grip_binary: Path,
                snapshots_dir: Path | None = None, cli_spec: Path | None = None) -> int:
    """Verify a website checkout against the candidate binary and specs (#807, CLI-6).

    Checks:
    1. Every command marked released in `website/pages/reference.md` matches the
       candidate's `snapshots/help/` set in both directions.
    2. Exit statuses listed in `website/pages/reference.md` match `docs/spec/cli.md`.
    3. Landing page / build version matches the candidate version.
    4. Every `gripsack.toml` block in `website/pages/*.md` and `website/examples/`
       passes `grip check` under the candidate binary.
    """
    snapshots_dir = snapshots_dir or (ROOT / "crates/gripsack/tests/snapshots/help")
    cli_spec = cli_spec or (ROOT / "docs/spec/cli.md")
    grip_binary = grip_binary.resolve()
    reference_md = site_dir / "website/pages/reference.md"
    require(reference_md.is_file(), f"{reference_md}: missing site reference page")

    # 1. Command table parity (both directions).
    table_line, site_cmds = _site_command_table(reference_md)
    candidate_cmds = {
        path.stem for path in snapshots_dir.glob("*.txt") if path.stem != "grip"
    }
    for cmd in sorted(set(site_cmds) - candidate_cmds):
        raise ReleaseError(
            f"website/pages/reference.md:{site_cmds[cmd]}: command `{cmd}` is marked released "
            f"on the site but has no candidate help snapshot in {snapshots_dir}"
        )
    for cmd in sorted(candidate_cmds - set(site_cmds)):
        raise ReleaseError(
            f"website/pages/reference.md:{table_line}: candidate command `{cmd}` is missing "
            f"or not marked released in the site command table"
        )

    # 2. Exit statuses parity against docs/spec/cli.md.
    spec_exits = _spec_exit_statuses(cli_spec)
    exit_line, site_exits = _site_exit_statuses(reference_md)
    require(
        site_exits == spec_exits,
        f"website/pages/reference.md:{exit_line}: site exit statuses {sorted(site_exits)} "
        f"!= cli.md exit statuses {sorted(spec_exits)}",
    )

    # 3. Version check: website/build.py DOCUMENTS (major.minor) and landing page.
    major_minor = ".".join(version.split(".")[:2])
    build_py = site_dir / "website/build.py"
    if build_py.is_file():
        doc_match = None
        for idx, line in enumerate(build_py.read_text().splitlines(), 1):
            m = SITE_DOCUMENTS.match(line.strip())
            if m:
                doc_match = (idx, m.group(1))
                break
        require(doc_match is not None, f"website/build.py:1: missing DOCUMENTS = \"X.Y\"")
        require(
            doc_match[1] == major_minor,
            f"website/build.py:{doc_match[0]}: DOCUMENTS is {doc_match[1]!r}, "
            f"expected {major_minor!r} for candidate {version}",
        )
    for landing in (site_dir / "public/index.html", site_dir / "website/pages/index.html"):
        if not landing.is_file():
            continue
        rel = landing.relative_to(site_dir).as_posix()
        for idx, line in enumerate(landing.read_text().splitlines(), 1):
            for pat in (SITE_HERO_VER, SITE_RELEASE_VER):
                m = pat.search(line)
                if not m:
                    continue
                found = m.group(1)
                expected = major_minor if found.count(".") == 1 else version
                if found != expected:
                    raise ReleaseError(
                        f"{rel}:{idx}: landing page names version {found!r}, "
                        f"expected {expected!r} for candidate {version!r}"
                    )

    # 4. Run `grip check` on every website TOML example block.
    blocks = _site_toml_blocks(site_dir)
    for where, text, fails_code in blocks:
        with tempfile.TemporaryDirectory(prefix="gripsack-site-check-") as scratch:
            home = Path(scratch)
            dots = home / "dots"
            dots.mkdir()
            (dots / "gripsack.toml").write_text(text)
            env = {
                "HOME": str(home),
                "GRIPSACK_HOME": str(home / ".local/share/gripsack"),
                "XDG_CONFIG_HOME": str(home / ".config"),
                "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            }
            init = subprocess.run([str(grip_binary), "init", "--home"], cwd=dots, env=env,
                                  capture_output=True, text=True, check=False)
            require(init.returncode == 0, f"{where}: `grip init --home` failed: {init.stderr}")
            if fails_code is None:
                try:
                    parsed = tomllib.loads(text)
                except tomllib.TOMLDecodeError as exc:
                    raise ReleaseError(f"{where}: invalid TOML: {exc}") from exc
                files, dirs, hooks = _site_toml_sources(parsed)
                for rel_file in files:
                    target = dots / rel_file
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_text("")
                for rel_dir in dirs:
                    (dots / rel_dir).mkdir(parents=True, exist_ok=True)
                for rel_hook in hooks:
                    target = dots / rel_hook
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_text("#!/bin/sh\n")
                    target.chmod(0o755)
            checked = subprocess.run([str(grip_binary), "check"], cwd=dots, env=env,
                                     capture_output=True, text=True, check=False)
            if fails_code is None:
                require(checked.returncode == 0,
                        f"{where}: `grip check` failed (exit {checked.returncode}):\n{checked.stderr}")
            else:
                require(checked.returncode == 2 and f"[{fails_code}]" in checked.stderr,
                        f"{where}: expected `grip check` failure [{fails_code}], "
                        f"got exit {checked.returncode}:\n{checked.stderr}")

    print(f"verified site {site_dir} against {version}: "
          f"{len(site_cmds)} commands, exit statuses {sorted(spec_exits)}, {len(blocks)} TOML examples")
    return len(blocks)


def verify(args):
    version = workspace_version()
    dist = (args.dist or ROOT / "dist").resolve()
    grip_bytes = verify_assets(dist, version, (ROOT / "install.sh").read_bytes())
    if args.site:
        with tempfile.TemporaryDirectory(prefix="gripsack-verify-site-") as scratch:
            binary = Path(scratch) / "grip"
            binary.write_bytes(grip_bytes)
            binary.chmod(0o755)
            verify_site(args.site.resolve(), version, binary)


# --- status / publish (host only; uses the operator's gh credentials) ---------

def host_only():
    require(not Path("/.dockerenv").exists() and "CI_CANDIDATE_ID" not in os.environ,
            "status/publish use the operator's GitHub credentials; run them on the host")


def load_candidate(state: Path, candidate_id: str):
    require(len(candidate_id) == 64 and all(c in "0123456789abcdef" for c in candidate_id),
            "candidate id must be the 64-hex id printed by ci_infra qualify")
    qualification = state / "archive" / candidate_id / "qualification.json"
    require(qualification.is_file(), f"{candidate_id} is not qualified (no {qualification})")
    candidate = json.loads((state / "inbox" / candidate_id / "candidate.json").read_text())
    record = json.loads(qualification.read_text())
    artifacts = qualification_artifacts(record, candidate, candidate_id)
    return candidate["inputs"], record, artifacts


def status(args):
    host_only()
    inputs, record, _ = load_candidate(args.state, args.candidate)
    description = f"Buildbot candidate {args.candidate[:16]}: {len(record['gates'])} gates passed"
    run(["gh", "api", "-X", "POST", f"repos/{REPOSITORY}/statuses/{inputs['commit']}",
         "-f", "state=success", "-f", f"context={CONTEXT}", "-f", f"description={description}"],
        stdout=subprocess.DEVNULL)
    print(f"{CONTEXT}=success on {inputs['commit']}")


def publish(args):
    host_only()
    inputs, _, artifacts = load_candidate(args.state, args.candidate)
    version, commit = inputs["profile"]["version"], inputs["commit"]
    tag = tag_for(version)
    require(args.notes.is_file(), f"release notes {args.notes} not found")
    require(not capture(["git", "ls-remote", "--tags", "origin", f"refs/tags/{tag}"]),
            f"{tag} already exists; tags are never moved")
    branch, flags = publication(version)
    run(["git", "fetch", "-q", "origin", branch])
    require(subprocess.run(["git", "merge-base", "--is-ancestor", commit, "FETCH_HEAD"], cwd=ROOT).returncode == 0,
            f"{commit} is not on origin/{branch}")
    statuses = json.loads(capture(["gh", "api", f"repos/{REPOSITORY}/commits/{commit}/status"]))["statuses"]
    require(any(item["context"] == CONTEXT and item["state"] == "success" for item in statuses),
            f"{commit} has no successful {CONTEXT} status (run `release.py status` first)")

    dist = ROOT / "dist" / f"release-{version}"
    if dist.exists():
        shutil.rmtree(dist)
    dist.mkdir(parents=True)
    evidence = args.state / "archive" / args.candidate / "evidence"
    for item in artifacts:
        source = evidence / item["gate"] / item["attempt"] / "artifacts" / item["source_path"]
        target = dist / Path(item["source_path"]).name
        shutil.copyfile(source, target)
        require(sha256(target) == item["sha256"] and target.stat().st_size == item["size_bytes"],
                f"{target.name}: archived bytes differ from the qualification record")
    installer = subprocess.run(["git", "show", f"{commit}:install.sh"], cwd=ROOT, check=True,
                               stdout=subprocess.PIPE).stdout
    verify_assets(dist, version, installer)

    files = [dist / name for name in asset_names(version)]
    command = ["gh", "release", "create", tag, "--repo", REPOSITORY, "--target", commit,
               "--title", f"Gripsack {version}", "--notes-file", args.notes, *flags, *files]
    if not args.yes:
        print("dry run; re-run with --yes to publish:\n  " + shlex.join(map(str, command)))
        return
    run(command)
    with tempfile.TemporaryDirectory() as readback:
        run(["gh", "release", "download", tag, "--repo", REPOSITORY, "--dir", readback])
        downloaded = sorted(path.name for path in Path(readback).iterdir())
        require(downloaded == sorted(asset_names(version)), f"published asset set differs: {downloaded}")
        for path in files:
            require(sha256(Path(readback) / path.name) == sha256(path), f"{path.name}: published bytes differ")
    print(f"published {tag} ({len(files)} assets, byte-identical readback)")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    p = commands.add_parser("prepare", help="build every release asset into ./dist")
    p.add_argument("--helper-from", type=Path, help="reuse measured helper bytes from this directory")
    p.set_defaults(func=prepare)
    v = commands.add_parser("verify", help="check the release assets")
    v.add_argument("--dist", type=Path)
    v.add_argument("--site", type=Path, help="check a website checkout against the candidate")
    v.set_defaults(func=verify)
    for name, func, text in (("status", status, "post the qualification status for a candidate"),
                             ("publish", publish, "publish a qualified candidate (dry run without --yes)")):
        c = commands.add_parser(name, help=text)
        c.add_argument("candidate")
        c.add_argument("--state", type=Path, default=CI_STATE, help="ci-infra state root")
        c.set_defaults(func=func)
        if name == "publish":
            c.add_argument("--notes", type=Path, required=True)
            c.add_argument("--yes", action="store_true", help="actually create the GitHub release")
    args = parser.parse_args(argv)
    try:
        args.func(args)
    except (ReleaseError, subprocess.CalledProcessError, OSError, KeyError, ValueError) as error:
        print(f"release: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
