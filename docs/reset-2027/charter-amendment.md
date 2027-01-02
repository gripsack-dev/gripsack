# Step 2: World Charter Amendment (2027 Reset)

> **Status:** Proposed amendment to [`docs/spec/world-charter.md`](../spec/world-charter.md) (accepted 1 January 2027 at `bdd7cb3f`). No change takes force until signed by the owner.

## Why This Amendment Is Proposed

Mechanical boundary analysis (`froe`) against shipped `v1.7.4` (`bdd7cb3f`) and an independent review of the relational model (`#1001`, open pull request `#990`) surfaced four structural defects:

1. **Three authority boundaries in one tool (`FROE-C002`):** `self-update` (`~/.local/bin/grip`) sits on a disjoint trust plane and mutates an unobserved durable store (`FROE-B002`).
2. **Seven disconnected crash components (`FROE-C001`) & dead/derivable surface (`FROE-B001`, `FROE-B003`, `FROE-C003`):** `shell` duplicates `run -- $SHELL`, `hook` touches zero durable state, `roots/environments` (`env_pins`) is write-dead (`model.md:70`, `#929`), and rebuildable caches (`store/`, `envs/`) were conflated with crash-transactional durable state.
3. **Cross-tool durable store overlap (`FROE-S008`):** Sibling terminal tooling writes directly over `$HOME` configuration paths managed by Gripsack.
4. **Ephemeral rotating host gap:** Choice 10(a) omitted machine-local state (`generations/`, `origins`, `private/`, `roots/displaced/`, `hooks/`) that vanishes when an ephemeral host is replaced.

---

## 1. Entities: Row-by-Row Amendment vs. `docs/spec/world-charter.md` §1

| Entity (2027-01-01 Charter) | Status | Detail |
|---|---|---|
| Workspace, Manifest, Tool declaration, Environment/layer | `kept` | Classified as **Git-backed external inputs** to the home-generation plane (`froe.target.toml`); survive ephemeral machine replacement. |
| Lock, and its pins (`gripsack.lock`) | `kept` | Single durable atom of the **Git-backed workspace lock plane** (`froe.workspace.target.toml`); external read-only input to the home-generation plane. |
| Store object (`store/` vs. `private/`) | `changed` | Split explicitly: `store/` is a **rebuildable cache** (`kind = "ephemeral"`); `private/` remains **machine-local durable memory** inside the generation store plane. |
| Conda prefix, Prepared environment (`envs/`) | `changed` | Reclassified as **rebuildable caches** (`kind = "ephemeral"`), matching `model.md:62`. |
| Roots of `gc` | `changed` | **Drop** write-dead `roots/environments` (`env_pins`, `FROE-B003`, `#929`; emit a warning if legacy hand-written files exist rather than silently deleting). Retain `ProcessRoot` and `RetainedProject`. |
| Generation, Slot/entry, Destination/live file, Command link, `current`/`pending`, Consent, Origin & ledger, Displaced record & capture receipt, Hook & record, Plan/preview, State directory & locks, Machine inputs, Diagnostic | `kept` | Form the single connected durable crash component (`generation_store` + `home_targets`) and its explicit host/state inputs. |
| Released binary (`~/.local/bin/grip`) | `dropped` | **Ejected.** Disjoint trust plane (`FROE-C002`) and unobserved store (`FROE-B002`). Binary installation/upgrades live in `install.sh` or dotfiles pins. |
| Plan digest (`#924`) | `kept` | Kept as concrete closure contract for `apply --expect <digest>`. |
| Patch (`#951`) | `changed` | Scoped to `plan --patch` (and generation diff); no duplicate `grip diff` top-level verb unless required by a failing check. |
| Record and location streams (`#952`) | `changed` | Adopt **`collet.loc.v1`** JSONL as the named machine-readable location seam (consumed by editors and `seam --lens=loc`). |
| Lease, or pin (`#955`) | `changed` | Narrow initial scope to explicit `restore` and `drop` for displaced (`roots/displaced/`) and quarantined (`#953`) records; defer generic multi-kind lease framework until generation pinning (`#930`) is designed. |
| Unit, trigger (`#956`) | `dropped` | Deferred to `Later`; no failing objective or user brief task currently requires reversible external units. |

---

## 2. Outside Actors & Cross-Tool Seam Contract vs. §2

| Actor / Assumption | Status | Detail |
|---|---|---|
| Existing actors (user, application, second `grip`, kill/power loss, network/upstream, root/same-user store write, limited filesystem, hook/launched program) | `kept` | All retained; power-loss testing explicitly covers multi-command crash sequences (`#994`–`#999`) and two-filesystem `HOME` vs. `GRIPSACK_HOME` (`#995`). |
| Sibling workstation tools (`FROE-S008` seam contract) | `changed` | Added explicit ownership boundary: Gripsack is the sole owner of managed `$HOME` generations (`~/.config/`, `~/.local/bin/`); sibling tools must emit payloads or refuse symlinks rather than renaming over Gripsack-managed links. |

---

## 3. Verbs: Row-by-Row Amendment vs. `docs/spec/world-charter.md` §3

| Shipped Verb (v1.7.4) | Status | Plane | Detail |
|---|---|---|---|
| `self-update` | `dropped` | — | **Ejected.** Removes disjoint `installed-grip-binary` trust plane (`FROE-C002`, `FROE-B002`) and closes `#934`. |
| `shell` | `dropped` | — | **Dropped.** Derivable alias of `run -- $SHELL` (`FROE-B001`). |
| `hook` | `dropped` | — | **Moved to static shell glue.** Detachable zero-crash-edge satellite (`FROE-C003`); publish static shell snippet in docs/dotfiles instead of a stateful CLI verb. |
| `update` | `changed` | Workspace | **Proposed:** fold into `lock --update` to eliminate the `FROE-B006` structural signature collision with `lock` (alternative: retain as distinct verb backed by finite `[[transitions]]` evidence). Clarify `#973`: `--check` means "writes nothing"; `lock --check` never fetches. |
| `lock`, `check` | `changed` | Workspace | Owned by `froe.workspace.target.toml` (`authority_boundary = "workspace-lock"`). `check` emits `collet.loc.v1` JSONL diagnostic locations (`#952`). |
| `init`, `add`, `remove`, `adopt` | `kept` | Workspace helpers | Thin authoring helpers over Git-tracked `gripsack.toml` (Git is their undo journal; zero crash-transaction coupling with `$HOME` generations). |
| `apply` | `changed` | Home | Surfaces explicit warning when `--take-over` writes unbacked machine-local `private/`/`roots/displaced/` state; adds `--expect <plan_digest>` (`#924`); fixes `#969` failing-splice loop, `#975` `--json` stderr prose, and `#994`–`#999` sync ordering. |
| `rollback`, `release` | `changed` | Home | Fix multi-crash durability (`#994`–`#999`) and surface unrun hooks on recovery (`#974`); emit `--facts` from crash explorer (`W10`). |
| `plan` | `changed` | Home | Emits `gripsack.plan.v1` (with `plan_digest`) and `collet.loc.v1` JSONL (`#952`); candidate home for `--patch` (`#951`). |
| `status` | `changed` | Home | Emits `gripsack.status.v1` (separating machine-runnable remedy argv arrays from prose, `#978`) and `collet.loc.v1` JSONL (`#952`). |
| `generations`, `env` | `kept` | Home | `generations` gains `--jsonl`; `env` keeps `sh`/`fish` (prose fixed per `#976`). |
| `gc` | `changed` | Home | Drops write-dead `roots/environments/` (`#929`, reporting any legacy hand-written root); fixes `#997`/`#998` sync ordering and `#974` recovery hook reporting. |
| `doctor` | `changed` | Home | Quarantines unreadable generations/roots while protecting `private/` from `gc` (`#953`), eliminating manual `$GRIPSACK_HOME` edits from help text; emits `collet.loc.v1`. |
| `sync`, `run` | `kept` | Home | Populate rebuildable `content_store`/`prepared_envs` caches and maintain live `RetainedProject` / `ProcessRoot` roots in `generation_store`. |

---

## 4. Objectives & Choices: Row-by-Row Amendment vs. §§4–6

| Objective / Choice | Status | Detail |
|---|---|---|
| `4.1 Safety` (Choices 2–3) | `kept` | Verified by `models/reset-2027/GripsackReset.als` (`180 LOC`, `assay inspect` 0 findings; `ApplyPreservesUnconsentedAndSavesDisplaced`, `RollbackHonorsConsent`, `GcPreservesReachableAndQuarantinedPrivate`, `LockCompleteMovesNoPin`, `LockUpdateMovesOnlyTarget`, `ReapplyPreservesSettledHome` all `UNSAT` at scope `4`) + `models/reset-2027/rust-world` (`exhaustive_bfs_multi_cut_crash_and_recovery`: `23` states / `427` transitions / `exhausted=true`, `10,000`-case `proptest`, `real_sigkill_child_process_replay_recovers_cleanly`, and `7` standing mutants). |
| `4.2 Controllability` (Choices 4–6, `#977`) | `changed` | Choice 4 revised to **(b)** (`grip` verbs + workspace manifest edits count as remedies; manual edits under `$GRIPSACK_HOME` remain forbidden except D-0126). Choice 5 requires both settled home and re-runnable refused command (capturing `#953`). Checked in `proptest_10k_schedules_safety_idempotence_faithfulness_controllability` and `Mutant::BlockOverSymlinkLeavesPending` (`#969`). |
| `4.3 Faithfulness` (Choices 7–8) | `kept` | Checked by `proptest_10k_schedules_safety_idempotence_faithfulness_controllability` (`#981`); content level via `plan --patch` (`#951`). |
| `4.4 Closure` (Choice 9, `#982`) | `changed` | Choice 9(b) clarified to cover every JSON/JSONL output carrying a `format` field plus `collet.loc.v1` (`froe seam --fixtures`), backed by `traced_fs_emits_froe_facts_and_discharges_all_warnings` (`models/reset-2027/froe-facts.jsonl`, `froe check --strict-hubs --facts` exit `0`, `0` errors, `0` warnings). |
| `4.5 Idempotence & Determinism` (Choices 10–11, `#983`) | `changed` | Choice 10 revised to explicitly include state directory (current environment, origins, hook receipts), host facts (`ENV-1`), and ephemeral-host separation (`W0520` local-only warning on `--take-over`, checked by `Mutant::OmitTakeOverLocalWarning`). Choice 11 keeps "whether a hook starts" inside and hook side effects outside. |
| `6. Preview agrees with action` & `Exact undo` (`#984`) | `changed` | **Proposed to admit both** as property checks in `models/reset-2027/rust-world` (`check_preview_matches_apply`, `check_rollback_preserves_drift` in `src/oracle.rs`). |

---

## 5. Failures That Stop Counting If Accepted

Per Step 6 amendment rules, accepting this amendment retires the following open gaps from counting as charter failures:

1. `self-update` diagnostic codes, `--json`, and mirror routing (`#934`) — verb ejected.
2. `roots/environments` write-dead gap (`#929`) — once `gc` stops relying on hand-written `env_pins` and reports any legacy file cleanly.
3. `shell` subcommand parity — derivable alias removed in favor of `run -- $SHELL`.
4. `hook` subcommand CLI parity — static shell glue moved out of the binary.

---

## Owner Acceptance Record

> **Required before deleting user-visible verbs (`self-update`, `shell`, `hook`) or folding `update` into `lock --update`.**

- **Removal of `self-update` (`grip_binary`):** _pending_
- **Removal of `shell` (alias of `run -- $SHELL`):** _pending_
- **Extraction of `hook` to static shell glue:** _pending_
- **Removal of write-dead `roots/environments` (`env_pins`):** _pending_
- **Fold `update` into `lock --update` (or keep with `[[transitions]]`):** _pending_
- **Revised Choices 4, 5, 9, 10 and admission of `#984` objectives:** _pending_
- **Signed by / date:** _pending_
