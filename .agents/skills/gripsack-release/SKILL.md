---
name: gripsack-release
description: Qualify exact-source Gripsack artifacts locally and publish an immutable core-vX.Y.Z GitHub release with scripts/release.py
---

# Releasing

A release is the local Buildbot qualification green on the exact source,
then one script that uploads those same bytes ([RFC 0056](../../../docs/rfcs/2026-11-08-verified-foundation.md) §2 rule 6). Core
and the Conda helper share one version. A pre-release such as `1.0.0-rc.1` (a
candidate, D-0063) is qualified and published from `release/X.Y.Z` instead of
`main`, as a GitHub pre-release that is never marked latest, so the installer
and `self-update` (both resolve `/releases/latest`) never offer it. Publication is manual, unsigned and GitHub-asset-only;
no npm/crates.io publication.

## Sequence

1. Bump the coordinated version: `Cargo.toml` workspace, `Cargo.lock`,
   `tools/conda-helper/Cargo.toml` (+ lock), the helper pin
   (`crates/gripsack-engine/src/fetch/conda/pins.rs`, measured with
   `tools/conda-helper/dist.sh`), and the version in `.ci/pilot.json`
   (its `version`, `artifacts` and the `package`/`smoke` file lists —
   `scripts/test_release.py` fails if they drift). Open a release PR. Its head
   must be the commit you qualify.
2. Qualify a clean checkout of the release commit on a local branch:
   ```sh
   cd /home/tarek/workspace/ci-infra
   python3 -m ci_infra storage-check && python3 -m ci_infra up
   python3 -m ci_infra qualify /home/tarek/workspace/ci-checkouts/gripsack
   python3 -m ci_infra watch <candidate_id>
   ```
   [`.ci/pilot.json`](../../../.ci/pilot.json) defines the required gates and
   their order. `python3 scripts/local_ci.py test` runs both the Rust + Tauten 2.0
   container checks and the Python script tests. `proofs` runs `cargo-tauten proofs`
   inside `ghcr.io/tauten-dev/tauten-lean:v2.0.3` (extraction drift check, Lean 4
   build, axiom audit, and single-session in-Lean `Tauten.Calibrate`); `smoke` runs
   `scripts/release.py verify` on the packaged
   artifacts (static binary, SBOM, versions, checksums, installer). A failed required gate blocks publication.
3. Update the website repository (`~/workspace/gripsack-dev.github.io`) for the
   candidate version and build it from the candidate commit, then verify the
   site checkout against the candidate binary before publishing either (#807):
   ```sh
   python3 scripts/release.py verify --site /home/tarek/workspace/gripsack-dev.github.io
   ```
   This fails if `website/pages/reference.md`'s command table or exit statuses,
   the landing-page version, or any website `gripsack.toml` example contradicts
   the candidate.
4. On the host, post the candidate's status, merge the PR normally (preserving
   the qualified commit on `origin/main`), then publish the release with your `gh` login and publish the verified site:
   ```sh
   python3 scripts/release.py status <candidate_id>     # local-practical-qualification=success
   python3 scripts/release.py publish <candidate_id> --notes NOTES.md          # dry run
   python3 scripts/release.py publish <candidate_id> --notes NOTES.md --yes    # publish
   ```
   `publish` refuses an existing tag, a commit not on origin/main (origin/release/X.Y.Z
   for a pre-release) or a missing
   status; copies the archived qualified bytes (digest-checked), re-verifies
   them, creates `core-vX.Y.Z` at the qualified commit and reads every asset back.
5. Check a public install by hand: download the tarball + `.sha256`, install,
   run `grip --version` and `grip self-update --check`.

Without Buildbot, `python3 scripts/release.py prepare && python3 scripts/release.py verify`
reproduces the package and smoke gates in any checkout (a dry run; nothing is published).

## Notes

- Release notes lead with product changes. Installer and self-update verify the published SHA-256 sidecar; nothing is signed.
- Existing tags and assets are immutable. Manual fuzz and the two-build
  reproducibility check are optional, not required gates; `model` (TLC)
  becomes required with #502.
  Never start fuzz or replay its corpus without an owner request.
- The website lives in `gripsack-dev/gripsack-dev.github.io`; build it locally
  from the release commit and publish with its `website/publish.py`.
