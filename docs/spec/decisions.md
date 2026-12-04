# Decision log

One record per design choice inside a component. Append only: a record is never edited to say something else; a later record supersedes it and says so. Product decisions are RFCs, not records here.

Format: **Context**, **Decision**, **Rejected** (and why), in at most ten lines.

### D-0001 Specs beside RFCs (2026-12-04)
**Context.** RFCs are dated decisions; 62 of them describe states the code has left. Nothing said what a component must do today. **Decision.** `docs/spec/`: one living contract per component with a claims table, this log, and `check_spec.py` to fail on drift. RFCs stay for product decisions. **Rejected.** Component specs as RFCs (a contract that is never current); ADR-per-file (sprawl; one log is enough); doc comments only (no place for transition tables or cross-component claims).

### D-0002 The asset choice is the least element of a strict partial order (2026-12-04)
**Context.** #320 needs determinism, soundness, unique-or-refuse, override precedence, libc preference and contraction, proved. **Decision.** Filter to candidates, then pick the candidate that beats every other under a strict partial order (`select.md`); otherwise refuse. Uniqueness follows from asymmetry alone. **Rejected.** A staged filter pipeline: the same results on all 244 corpus releases, but each stage needs its own invariant and order independence must be proved through every stage. A total lexicographic order: always has a winner, so it cannot refuse. An automaton or regular expressions over names: more machinery to model in Lean, for a language that is a handful of tokens. Scoring: ties and thresholds are arbitrary. A registry (aqua): the owner declined a second data source (#492).

### D-0003 Asset names are classified by tokens (2026-12-04)
**Context.** The research prototype matched substrings with regular expressions (`debug`, `src\b`, `linux` anywhere). **Decision.** Split names into alphanumeric tokens and classify by token equality against small closed tables. Source archives and checksum lists need no vocabulary because they carry no platform tokens. **Rejected.** Substring matching: `src_linux_amd64` and `json-tui` show how a substring rule drops real tools; it is also harder to state as a theorem.

### D-0004 Hand-written lowering from a spanned TOML tree (2026-12-04)
**Context.** The RFC sketched `serde` types with `deny_unknown_fields` and `toml::Spanned`. **Decision.** Parse to the `toml` crate's spanned tree and lower with one function per table that removes the keys it knows; leftovers are unknown keys. Behaviour is what the RFC specifies. **Rejected.** `serde` derives: untagged string-or-table enums lose spans and produce "did not match any variant"; removed keys cannot be answered with their replacement. A hand-written TOML parser: no reason to own one.

### D-0005 Lock commands are one plan and a mode (2026-12-04)
**Context.** `lock`, `lock --check`, `update`, `update NAME`, `update --check`, `--locked` and implicit completion overlap. **Decision.** One kernel function `lock::plan(declared, locked, request)` and three modes (`Write`, `Check`, `Locked`). **Rejected.** A code path per command: seven places to keep "no other pin moves" true.

### D-0006 The greatest version, not the latest release (2026-12-04)
**Context.** The RFC says `update` moves to "the newest release that is not a pre-release". **Decision.** Newest means greatest version number; position in the release list only breaks ties. **Rejected.** GitHub's "latest" flag or publication date: a patch release for an old series would move a pin backwards, and the answer would depend on when it was asked.

### D-0007 Conda: content-addressed packages, input-addressed prefixes (2026-12-04)
**Context.** #495: per-tool prefixes copied every shared package. A prefix embeds its own path, so it cannot be named by its content. **Decision.** Each extracted archive is one store object named by the archive's digest. A prefix is named by the digest of its package list, built by reflink, hard link or copy, and published like any object. **Rejected.** One shared prefix (the RFC rejects it: one tool's line would change another). Rattler's package cache as the store (a second mutable store outside gc).

### D-0008 Deployment phase is data on disk; typestate only inside a process (2026-12-04)
**Context.** Typestate or an explicit state machine for stage, commit, converge. **Decision.** Both, at different layers. The kernel has an explicit machine with exhaustive matches, because Lean reasons about a transition function and a crash erases types. The engine's API uses `Settled`, `Staged`, `Converging` and `Lifecycle` tokens so that in-process misuse does not compile. **Rejected.** Typestate alone: the state after a crash is read from disk. An event log (journal): the 0.7 RFC removed it; a snapshot plus idempotent reconcile needs no replay.

### D-0009 The converge sequence is kernel code and the driver interprets it (2026-12-04)
**Context.** The RFC put four pure functions under proof and tested the driver against the model by trace replay. **Decision.** The per-destination sequencing (`converge::step`) is in the kernel as a small sans-IO machine that emits commands; the engine is one `match` with one port call per command. T1 to T3 are then stated over the shipped machine and a world, with `Tauten.Machine`. **Rejected.** A hand-written Lean model of the driver: it proves a copy. The 0.63 apply and rollback machines: they ordered an undo protocol that no longer exists; this one has no journal and no cleanup order.

### D-0010 A process root is live while its lock is held (2026-12-04)
**Context.** #436: roots of dead supervisors were never reclaimed; `run` used to wait for its child to clean up. **Decision.** The launched process inherits a locked descriptor on its root file. `gc` takes the lock to test for death. `grip run` execs and does not stay. **Rejected.** PID files (reuse, no notification). A supervisor process (a second process per command, and it can die first).

### D-0011 Ports in the engine, adapters outside it (2026-12-04)
**Context.** 0.63 had the host crate below the executor, so the executor could call anything in it. **Decision.** The engine defines the traits it needs and the fakes; `gripsack-host` implements them and depends on the engine. Five crates. **Rejected.** Host below engine: a `core` crate may not depend on an `edge` crate (TAU-T002), and should not be able to. Separate `fetch` and `deploy` crates: the capability each driver receives already separates them.

### D-0012 Tauten is the checker; Gripsack keeps its own proof gate (2026-12-04)
**Context.** #383 and #419 kept Tauten advisory: the 0.63 tree had hundreds of findings and needed a baseline. A rewrite starts with none. Tauten's benchmark shows no defect reduction. **Decision.** `cargo tauten check` is a required step with tiers and layers declared and no baseline outside the kept kernel modules. It is adopted for mechanically checked boundaries, not as a defect reducer. `Tauten.Machine` stays the Lean library for machines. No dependency on Tauten's runtime crates; `proofs/gate.sh` stays the gate of record. **Rejected.** Custom grep lints (weaker, unowned). Moving the gate under `cargo tauten proofs` now (one adopter, and the gate is being cut down at the same time; revisit with #490).

### D-0013 Rewrite in place, carrying what earns its place (2026-12-04)
**Context.** About 129k lines exist; the 0.7 design needs roughly a fifth, and D8 means no old format is read. **Decision.** On `release/0.7.0`, one reset commit removes the old workspace members and establishes the five crates; kept modules arrive by `git mv` with their tests and proofs. `main` (0.63) stays the working product and the parity oracle until the release gate. **Rejected.** Evolving the tree: months of deletions that keep 100k lines compiling in order to remove them, and adapters to an executor that is being replaced. A new repository: loses issues, history, CI and the release machinery for no gain.

### D-0014 TLC for interleavings, Lean for functions (2026-12-04)
**Context.** Locks, concurrent launches and crash interleavings are properties of schedules, not of one function. **Decision.** Two small TLA+ models in `models/`, run by the `model` gate: `Launch.tla` (permanent) and `Lifecycle.tla` (until T1 to T3 are Lean theorems). The old `specs/` models are not carried. **Rejected.** Lean for the lock protocol now (no shipped function to translate; the protocol is system calls). Tests alone (schedules are not enumerated).
