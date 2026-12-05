"""A Conda channel on the loopback HTTPS host of `envs.py`, offline.

The packages are real `.tar.bz2` archives with `info/index.json` and
`info/paths.json`, and the channel's `repodata.json` names them, as the local
channel of the helper's own test does (tools/conda-helper/tests/channel.rs).
The real helper solves and downloads from it; `grip` hashes, extracts, links
and rewrites what it gets.
"""
from __future__ import annotations

import bz2
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
from dataclasses import dataclass, field
from pathlib import Path

from envs import ReleaseHost

# The helper `grip` is given in docker (the e2e image builds it beside grip).
HELPER = os.environ.get("GRIPSACK_E2E_CONDA_HELPER", "/usr/local/libexec/gripsack-conda")
# A build prefix as conda-build writes one: longer than any prefix of the store.
PLACEHOLDER = "/home/conda/feedstock_root/build_artifacts/e2e_1700000000000/_h_env_" + "placehold_" * 12


@dataclass
class Package:
    """One archive of the channel: `files` maps a path to (bytes, mode)."""

    name: str
    version: str
    files: dict[str, tuple[bytes, int]]
    depends: list[str] = field(default_factory=list)
    subdir: str = "linux-64"
    # Paths whose text holds PLACEHOLDER.
    rewritten: list[str] = field(default_factory=list)
    symlinks: dict[str, str] = field(default_factory=dict)

    @property
    def build(self) -> str:
        return "h0_0"

    @property
    def file_name(self) -> str:
        return f"{self.name}-{self.version}-{self.build}.tar.bz2"

    def archive(self) -> bytes:
        index = {"name": self.name, "version": self.version, "build": self.build, "build_number": 0,
                 "depends": self.depends, "subdir": self.subdir}
        paths = {"paths_version": 1, "paths": [
            {"_path": path, "path_type": "hardlink",
             **({"prefix_placeholder": PLACEHOLDER, "file_mode": "text"} if path in self.rewritten else {})}
            for path in sorted(self.files)
        ]}
        paths["paths"].extend({"_path": path, "path_type": "softlink"} for path in sorted(self.symlinks))
        entries = dict(self.files)
        entries["info/index.json"] = (json.dumps(index).encode(), 0o644)
        entries["info/paths.json"] = (json.dumps(paths).encode(), 0o644)
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w", format=tarfile.GNU_FORMAT) as tar:
            for path, (content, mode) in sorted(entries.items()):
                info = tarfile.TarInfo(path)
                info.size, info.mode, info.mtime = len(content), mode, 0
                tar.addfile(info, io.BytesIO(content))
            for path, target in sorted(self.symlinks.items()):
                info = tarfile.TarInfo(path)
                info.type, info.linkname, info.mode = tarfile.SYMTYPE, target, 0o777
                tar.addfile(info)
        return bz2.compress(raw.getvalue())


class Channel:
    """`BASE/chan` of `host`, with `packages` in its two subdirectories: the
    loopback host of `envs.py`, or a host of the fake GitHub (`github.Site`)."""

    def __init__(self, host: ReleaseHost, packages: list[Package]):
        self.host = host
        self.archives = {package.name: package.archive() for package in packages}
        for subdir in ("linux-64", "noarch"):
            records = {}
            for package in packages:
                if package.subdir != subdir:
                    continue
                body = self.archives[package.name]
                records[package.file_name] = {
                    "name": package.name, "version": package.version, "build": package.build,
                    "build_number": 0, "depends": package.depends, "subdir": subdir,
                    "sha256": hashlib.sha256(body).hexdigest(), "size": len(body),
                }
                host.served[f"/chan/{subdir}/{package.file_name}"] = body
            host.served[f"/chan/{subdir}/repodata.json"] = json.dumps(
                {"info": {"subdir": subdir}, "packages": records, "packages.conda": {}}
            ).encode()

    @property
    def url(self) -> str:
        return f"{self.host.base}/chan"

    def sha256(self, name: str) -> str:
        return hashlib.sha256(self.archives[name]).hexdigest()


def prefix_digest(archives: list[str]) -> str:
    """The name of a prefix (docs/spec/store.md, D-0007): the sorted archive digests under a tag."""
    hasher = hashlib.sha256(b"gripsack-conda-prefix-v1\0")
    for digest in sorted(set(archives)):
        hasher.update(bytes.fromhex(digest))
    return hasher.hexdigest()


PROBE_C = r"""
#include <libgen.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
int main(void) {
    char self[4096], path[4200], line[256];
    ssize_t n = readlink("/proc/self/exe", self, sizeof self - 1);
    if (n < 0) return 93;
    self[n] = 0;
    snprintf(path, sizeof path, "%s/../share/greet/msg.txt", dirname(self));
    FILE *file = fopen(path, "r");
    if (!file) return 94;
    while (fgets(line, sizeof line, file)) fputs(line, stdout);
    return 0;
}
"""


def probe(directory: Path) -> bytes | None:
    """A program that finds its data through `/proc/self/exe` (#437), when a C compiler is here."""
    compiler = shutil.which("cc")
    if compiler is None:
        return None
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "probe.c").write_text(PROBE_C)
    subprocess.run([compiler, "-O1", "-o", "probe", "probe.c"], cwd=directory, check=True)
    return (directory / "probe").read_bytes()
