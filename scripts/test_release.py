"""Pure-logic tests for release.py (no docker, network or GitHub)."""
import argparse
import contextlib
import io
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest import mock
import zlib

import release

ROOT = Path(__file__).resolve().parent.parent


def elf(*, segments=(1,), dynamic_needed=0, sections=None):
    """A minimal x86_64 ELF64 image with the given program headers and sections."""
    sections = sections or {}
    names = b"\0" + b"".join(name.encode() + b"\0" for name in [*sections, ".shstrtab"])
    header_size, phentsize, shentsize = 64, 56, 64
    segments = list(segments) + ([2] if dynamic_needed else [])
    dynamic = b"".join(struct.pack("<qQ", 1, 0) for _ in range(dynamic_needed)) + struct.pack("<qQ", 0, 0)
    blobs = list(sections.values()) + [names]
    phoff = header_size
    data_offset = phoff + phentsize * len(segments)
    payload, offsets = bytearray(), []
    dynamic_offset = data_offset
    payload += dynamic
    for blob in blobs:
        offsets.append(data_offset + len(payload))
        payload += blob
    shoff = data_offset + len(payload)
    header = bytearray(b"\x7fELF\x02\x01\x01" + bytes(9))
    header += struct.pack("<HHIQQQIHHHHHH", 2, 0x3E, 1, 0, phoff, shoff, 0,
                          header_size, phentsize, len(segments), shentsize, len(blobs) + 1, len(blobs))
    programs = b"".join(
        struct.pack("<IIQQQQQQ", kind, 0, dynamic_offset if kind == 2 else 0, 0, 0,
                    len(dynamic) if kind == 2 else 0, 0, 0) for kind in segments)
    table = bytes(shentsize)  # SHN_UNDEF
    position = 1
    for blob, offset, name in zip(blobs, offsets, [*sections, ".shstrtab"]):
        table += struct.pack("<IIQQQQIIQQ", position, 1, 0, 0, offset, len(blob), 0, 0, 1, 0)
        position += len(name) + 1
    return bytes(header) + programs + bytes(payload) + table


SBOM = zlib.compress(json.dumps({"packages": [
    {"name": "gripsack", "version": "0.51.0", "root": True},
    {"name": "serde", "version": "1.0.0"}]}).encode())


class PureLogic(unittest.TestCase):
    def test_versions_must_be_coordinated(self):
        self.assertEqual(release.coordinated_version("1.2.3", "1.2.3"), "1.2.3")
        self.assertEqual(release.coordinated_version("1.0.0-dev", "1.0.0-dev"), "1.0.0-dev")
        with self.assertRaises(release.ReleaseError):
            release.coordinated_version("1.2.3", "1.2.4")

    def test_asset_set_matches_last_release_minus_evidence(self):
        self.assertEqual(release.asset_names("0.51.0"), [
            "gripsack-0.51.0-x86_64-unknown-linux-musl.tar.gz",
            "gripsack-0.51.0-x86_64-unknown-linux-musl.tar.gz.sha256",
            "gripsack-conda-0.51.0-x86_64-unknown-linux-musl",
            "gripsack-conda-0.51.0-x86_64-unknown-linux-musl.sha256",
            "gripsack-conda-0.51.0-x86_64-unknown-linux-musl.manifest.json",
            "gripsack-conda-0.51.0-x86_64-unknown-linux-musl.LICENSE-rattler",
            "install.sh"])
        self.assertEqual(release.tag_for("0.51.0"), "core-v0.51.0")

    def test_profile_declares_the_release_assets(self):
        profile = json.loads((ROOT / ".ci/pilot.json").read_text())
        expected = ["dist/" + name for name in release.asset_names(profile["version"])]
        gates = {gate["id"]: gate for gate in profile["gates"]}
        self.assertEqual(profile["artifacts"], expected)
        self.assertEqual(gates["package"]["outputs"], expected)
        self.assertEqual(gates["smoke"]["inputs"], expected)
        self.assertEqual(profile["version"], release.workspace_version())

    def test_releases_come_from_main_and_become_latest(self):
        self.assertEqual(release.publication("1.0.0"), ("main", []))
        self.assertEqual(release.publication("0.63.0"), ("main", []))

    def test_pre_releases_come_from_their_release_branch_and_are_never_latest(self):
        flags = ["--prerelease", "--latest=false"]
        self.assertEqual(release.publication("1.0.0-rc.1"), ("release/1.0.0", flags))
        self.assertEqual(release.publication("1.0.0-dev"), ("release/1.0.0", flags))
        self.assertEqual(release.publication("1.2.3-rc.2"), ("release/1.2.3", flags))

    def test_publication_rejects_non_versions(self):
        for bad in ("1.0", "1.0.0-", "1.0.0-rc 1", "v1.0.0", "1.0.0.1", "1.0.0-rc/1"):
            with self.assertRaises(release.ReleaseError, msg=bad):
                release.publication(bad)

    def test_sidecar(self):
        self.assertTrue(release.sidecar_ok("ab  x.tar.gz\n", "x.tar.gz", "ab"))
        self.assertFalse(release.sidecar_ok("ab x.tar.gz\n", "x.tar.gz", "ab"))
        self.assertFalse(release.sidecar_ok("ab  y.tar.gz\n", "x.tar.gz", "ab"))

    def test_static_binary_with_sbom(self):
        facts = release.check_static(elf(sections={".dep-v0": SBOM}), "grip")
        self.assertEqual(len(release.embedded_sbom(facts)["packages"]), 2)

    def test_static_pie_without_needed_libraries_is_static(self):
        release.check_static(elf(segments=(1,), dynamic_needed=0), "grip")

    def test_dynamic_binaries_are_rejected(self):
        with self.assertRaises(release.ReleaseError):
            release.check_static(elf(segments=(1, 3)), "grip")
        with self.assertRaises(release.ReleaseError):
            release.check_static(elf(dynamic_needed=2), "grip")
        with self.assertRaises(release.ReleaseError):
            release.check_static(b"MZ" + bytes(100), "grip")

    def test_missing_or_foreign_sbom_is_rejected(self):
        with self.assertRaises(release.ReleaseError):
            release.embedded_sbom(release.elf_facts(elf()))
        foreign = zlib.compress(json.dumps({"packages": [{"name": "other", "root": True}]}).encode())
        with self.assertRaises(release.ReleaseError):
            release.embedded_sbom(release.elf_facts(elf(sections={".dep-v0": foreign})))

    def qualified(self, version="0.51.0"):
        candidate_id = "c" * 64
        gates = [{"id": name} for name in ("test", "package", "smoke")]
        candidate = {"candidate_id": candidate_id, "inputs": {"commit": "a" * 40, "profile": {
            "project": "gripsack", "version": version, "gates": gates}}}
        record = {"kind": "trusted-local-pilot-qualification", "candidate_id": candidate_id,
                  "gates": [{"gate": gate["id"]} for gate in gates],
                  "artifacts": [{"source_path": "dist/" + name, "gate": "package", "attempt": "0" * 32,
                                 "sha256": "0" * 64, "size_bytes": 1}
                                for name in release.asset_names(version)]}
        return record, candidate, candidate_id

    def test_qualification_must_cover_gates_and_assets(self):
        record, candidate, candidate_id = self.qualified()
        self.assertEqual(len(release.qualification_artifacts(record, candidate, candidate_id)), 7)
        with self.assertRaises(release.ReleaseError):
            release.qualification_artifacts(record, candidate, "d" * 64)
        record["gates"] = record["gates"][:-1]
        with self.assertRaises(release.ReleaseError):
            release.qualification_artifacts(record, candidate, candidate_id)
        record, candidate, candidate_id = self.qualified()
        record["artifacts"] = record["artifacts"][1:]
        with self.assertRaises(release.ReleaseError):
            release.qualification_artifacts(record, candidate, candidate_id)


class PublishWiring(unittest.TestCase):
    """`publish` fetches the version's branch and passes its flags (GitHub mocked)."""

    def dry_run(self, version):
        candidate_id = "c" * 64
        commands = []

        def fake_run(argv, **kwargs):
            commands.append([str(arg) for arg in argv])
            return subprocess.CompletedProcess(argv, 0)

        def fake_capture(argv, **kwargs):
            if argv[:2] == ["gh", "api"]:
                return json.dumps({"statuses": [{"context": release.CONTEXT, "state": "success"}]})
            return ""

        def fake_subprocess_run(argv, **kwargs):
            commands.append([str(arg) for arg in argv])
            return subprocess.CompletedProcess(argv, 0, stdout=b"installer")

        inputs = {"commit": "a" * 40, "profile": {"version": version}}
        with tempfile.TemporaryDirectory() as root, tempfile.NamedTemporaryFile() as notes, \
                mock.patch.object(release, "ROOT", Path(root)), \
                mock.patch.object(release, "host_only"), \
                mock.patch.object(release, "load_candidate", return_value=(inputs, {}, [])), \
                mock.patch.object(release, "verify_assets"), \
                mock.patch.object(release, "run", side_effect=fake_run), \
                mock.patch.object(release, "capture", side_effect=fake_capture), \
                mock.patch.object(release.subprocess, "run", side_effect=fake_subprocess_run), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            release.publish(argparse.Namespace(state=Path(root), candidate=candidate_id,
                                               notes=Path(notes.name), yes=False))
        return commands, out.getvalue()

    def test_release_is_published_from_main_as_latest(self):
        commands, out = self.dry_run("1.0.0")
        self.assertIn(["git", "fetch", "-q", "origin", "main"], commands)
        self.assertIn("gh release create core-v1.0.0 ", out)
        self.assertNotIn("--prerelease", out)
        self.assertNotIn("--latest", out)

    def test_candidate_is_published_from_release_branch_as_pre_release(self):
        commands, out = self.dry_run("1.0.0-rc.1")
        self.assertIn(["git", "fetch", "-q", "origin", "release/1.0.0"], commands)
        self.assertNotIn(["git", "fetch", "-q", "origin", "main"], commands)
        self.assertIn("gh release create core-v1.0.0-rc.1 ", out)
        self.assertIn("--prerelease --latest=false", out)


class VerifySite(unittest.TestCase):
    def make_site(self, root: Path, *, commands=None, exit_line=None, documents="1.4",
                  landing_version="1.4.0", example_toml='[tools]\n'):
        commands = commands if commands is not None else [
            ("init", "1.0.0"), ("check", "1.0.0"), ("add", "Reserved (`E0701`)"),
        ]
        exit_line = exit_line or "Exit status: 0 success, 1 difference, 2 error, 3 hooks failed."
        (root / "website/pages").mkdir(parents=True)
        (root / "website/examples/demo").mkdir(parents=True)
        (root / "public").mkdir(parents=True)
        rows = "\n".join(f"| `grip {c}` | desc | {st} |" for c, st in commands)
        (root / "website/pages/reference.md").write_text(
            f"# Reference\n\n## Commands\n\n| Command | Does | Since |\n|---|---|---|\n{rows}\n\n{exit_line}\n"
        )
        (root / "website/build.py").write_text(f'DOCUMENTS = "{documents}"\n')
        (root / "public/index.html").write_text(
            f'<p class="eyebrow">Gripsack {landing_version} · Alpha</p>\n'
            f'<a href="/releases/tag/core-v{landing_version}">Release {landing_version}</a>\n'
        )
        (root / "website/examples/demo/gripsack.toml").write_text(example_toml)
        snaps = root / "snaps"
        snaps.mkdir()
        (snaps / "grip.txt").write_text("root help\n")
        for c, st in commands:
            if not st.startswith("Reserved"):
                (snaps / f"{c}.txt").write_text(f"{c} help\n")
        cli_spec = root / "cli.md"
        cli_spec.write_text(
            "**Exit status:** 0 success; 1 difference; 2 error; 3 hooks failed.\n"
        )
        fake_grip = root / "fake-grip"
        fake_grip.write_text(
            "#!/bin/sh\n"
            "if [ \"$1\" = \"init\" ]; then exit 0; fi\n"
            "if grep -q 'BROKEN' gripsack.toml; then echo 'error[E0102]: broken' >&2; exit 2; fi\n"
            "exit 0\n"
        )
        fake_grip.chmod(0o755)
        return snaps, cli_spec, fake_grip

    # claim: CLI-6
    def test_verify_site(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            snaps, cli_spec, fake_grip = self.make_site(root)
            with contextlib.redirect_stdout(io.StringIO()):
                count = release.verify_site(root, "1.4.0", fake_grip, snaps, cli_spec)
            self.assertEqual(count, 1)

            # Extra released command on site -> fails naming reference.md:line.
            (root / "website/pages/reference.md").write_text(
                "# Reference\n\n## Commands\n\n| Command | Does | Since |\n|---|---|---|\n"
                "| `grip init` | d | 1.0.0 |\n| `grip check` | d | 1.0.0 |\n| `grip ghost` | d | 1.0.0 |\n\n"
                "Exit status: 0 success, 1 difference, 2 error, 3 hooks failed.\n"
            )
            with self.assertRaisesRegex(release.ReleaseError, r"website/pages/reference\.md:9:.*ghost"):
                release.verify_site(root, "1.4.0", fake_grip, snaps, cli_spec)

            # Missing candidate command from site -> fails naming reference.md:line.
            (root / "website/pages/reference.md").write_text(
                "# Reference\n\n## Commands\n\n| Command | Does | Since |\n|---|---|---|\n"
                "| `grip init` | d | 1.0.0 |\n\n"
                "Exit status: 0 success, 1 difference, 2 error, 3 hooks failed.\n"
            )
            with self.assertRaisesRegex(release.ReleaseError, r"website/pages/reference\.md:5:.*check"):
                release.verify_site(root, "1.4.0", fake_grip, snaps, cli_spec)

            # Missing exit status 3 -> fails naming reference.md:line.
            (root / "website/pages/reference.md").write_text(
                "# Reference\n\n## Commands\n\n| Command | Does | Since |\n|---|---|---|\n"
                "| `grip init` | d | 1.0.0 |\n| `grip check` | d | 1.0.0 |\n\n"
                "Exit status: 0 success, 1 difference, 2 error.\n"
            )
            with self.assertRaisesRegex(release.ReleaseError, r"website/pages/reference\.md:10:.*exit statuses"):
                release.verify_site(root, "1.4.0", fake_grip, snaps, cli_spec)

            # Restore reference.md; wrong landing version -> fails naming public/index.html:line.
            (root / "website/pages/reference.md").write_text(
                "# Reference\n\n## Commands\n\n| Command | Does | Since |\n|---|---|---|\n"
                "| `grip init` | d | 1.0.0 |\n| `grip check` | d | 1.0.0 |\n\n"
                "Exit status: 0 success, 1 difference, 2 error, 3 hooks failed.\n"
            )
            (root / "public/index.html").write_text('<p>Gripsack 1.3.0 · Alpha</p>\n')
            with self.assertRaisesRegex(release.ReleaseError, r"public/index\.html:1:.*1\.3\.0"):
                release.verify_site(root, "1.4.0", fake_grip, snaps, cli_spec)

            # Restore landing page; broken TOML example -> fails naming example file and line.
            (root / "public/index.html").write_text('<p>Gripsack 1.4.0 · Alpha</p>\n')
            (root / "website/examples/demo/gripsack.toml").write_text('BROKEN = 1\n')
            with self.assertRaisesRegex(release.ReleaseError, r"website/examples/demo/gripsack\.toml:1:"):
                release.verify_site(root, "1.4.0", fake_grip, snaps, cli_spec)


if __name__ == "__main__":
    unittest.main()
