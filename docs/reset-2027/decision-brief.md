# Step 1: Decision Brief (2027 Reset)

> **Status:** Draft awaiting owner sign-off. No verbs, commands, crates, or objectives are named below.

## 1. Problem

A workstation's declared tools, runtime environments, and `$HOME` configuration must be reproducible from a Git repository across frequent, short-lived machine replacements, without ever silently losing a byte the user wrote or leaving `$HOME` half-switched after a process kill, power loss, or concurrent edit.

## 2. Ephemeral-Host State Boundary

When a rotating workstation disappears, every byte falls into one of three distinct planes:

| Plane | Survives machine replacement? | What lives here |
|---|---|---|
| **Git-backed declaration & pins** | Yes (committed in Git) | Workspace configuration (`gripsack.toml`, `home/`) and pinned artifact resolution (`gripsack.lock`) |
| **Rebuildable machine cache** | No — reconstructed deterministically from Git + upstream | Content-addressed artifact trees (`store/`) and materialized runtime activations (`envs/`) |
| **Machine-local durable memory** | **No — lost permanently unless backed up or committed** | Deployed home generation history (`generations/`), pre-management baselines (`origins`), displaced user files (`roots/displaced/`, `private/`), live process/project roots, and hook execution receipts (`hooks/`) |

Any operation that moves unmanaged user files into machine-local durable memory must surface the permanence boundary explicitly so the user knows those bytes are not backed by Git.

## 3. Workstation Ownership Boundary

1. **Sole owner of managed `$HOME` generations:** Managed destinations under `$HOME` (`~/.config/`, `~/.local/bin/`, and declared home files) belong exclusively to this tool's generation switch. Sibling workstation tools must not overwrite managed symlinks in place.
2. **Machine-readable diagnostic and plan locations:** Editors and terminal tools consume structured line-oriented records (`collet.loc.v1`) rather than scraping prose.

## 4. Out of Scope

- Replacing the tool's own installed executable (disjoint trust plane; managed by the installer or dotfiles pin instead).
- Printing static shell initialization snippets that touch no durable state.
- Maintaining retention files written by hand with no lifecycle owner.

## 5. Open Questions for Owner Sign-Off

1. **Git-backed workspace authoring vs. machine-local home deployment:** Keep one CLI binary while enforcing two separate boundary manifests (home generation plane vs. workspace lock plane), or split into two binaries?
   - **Proposed:** Keep one CLI binary for ergonomics; enforce two separate boundary manifests and crate planes internally.
   - **Evidence against:** A single binary still links both planes into one release artifact, even though their crash transactions and authority boundaries never intersect.
2. **Ephemeral-host warning on displacement:** Emit a warning whenever unmanaged bytes are moved into machine-local displaced storage?
   - **Proposed:** Yes — emit a structured warning naming the unbacked local path and the Git-backed alternative.
   - **Evidence against:** Adds one extra diagnostic line during first-time workstation take-over.

## Owner Acceptance Record

- **Decision:** _pending_
- **Signed by:** _pending_
- **Date / link:** _pending_
