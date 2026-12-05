---
name: gripsack-e2e
description: Write gripsack flow tests — the real binary, sandboxed HOME, offline fixtures
---

# Writing e2e flow tests

E2E defends the observable contract of `grip`: the commands, their output and
exit statuses, and the files they leave behind. It runs the **real binary**
(`GRIPSACK_BIN`) with no mocks. The 0.63 flow tests are not carried (#497); a
1.0 test is written with the command it covers, and every example in the
README, the RFC and the website must run as written (`CLI-6`).

## Harness conventions

- Everything under a `tmp_path`: the `sandbox` fixture redirects `HOME` and
  `GRIPSACK_HOME` there, so a test can never touch the developer's real
  profile. Assert against the filesystem, not stdout snapshots, except for
  messages that are the contract (the one-line errors in `test_cli.py`).
- **Offline only.** Sources are local files or the fake release host in
  `fake_release.py` (`FakeRelease`), which serves GitHub-shaped releases for
  `self-update` and `install.sh`. Network in e2e is a bug.
- The binary path comes from `GRIPSACK_BIN` (default `target/debug/grip`);
  inside docker the `test` stage has already compiled it — never rebuild from
  e2e.
- Exit statuses: 0 success, 1 a `--check` found a difference, 2 anything else.

## Assertions that matter

- Rollback restores byte-identical content, not just paths.
- A refused command changes nothing.
- A killed command leaves a state the next command completes.

## Scope

Do not add skipped placeholders for unimplemented features: `test_cli.py` pins
what an unbuilt command says, and that is all. Fuzz engines and saved-corpus
replay require a separate owner instruction.
