---
rfc: "2026-12-05-external-symlink"
title: "Deploy a link to an unmanaged absolute path"
status: accepted
implementation: complete
authors: [OpenAI Codex]
created: 2026-12-05
updated: 2026-12-06
issue: https://github.com/gripsack-dev/gripsack/issues/613
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: Deploy a link to an unmanaged absolute path

## Proof obligations first

| Boundary | Required evidence |
|---|---|
| `deploy::decide(from,to,live)`, `known`, `carry` | Preserve the Lean DEP-1/2/4/7 claims over their Aeneas translations. Only the exact stable link at the destination counts as `Stable`; the link someone created straight to the same external path is foreign. A mutant comparing resolved paths instead of `readlink` text must fail even when target bytes match. |
| `converge::step`, `capture::step` | Installation/withdrawal/restore concern the destination only, never the referent. Preserve T1–T3 and DEP-27 at their existing proof/test boundaries. Kill around flip/exchange, retarget the destination concurrently and confirm the original or its displaced copy remains. No recapture on rollback/restart. |
| `retention::plan` and host inventory | The retained generation keeps its link description and any displacement; the external path creates **zero** object roots, even if it contains a `store/HEX` component. Mutate inventory gathering to interpret target strings as store paths and fail a GC witness. Aeneas proves decisions on an inventory, not that a host collected it correctly. |
| Host observer | Read the literal declaration, never the target bytes, during `check`, `plan`, apply, GC, rollback and recovery. Use port traces with a dangling target and a no-read sentinel. `doctor` may perform a metadata-only lookup for its warning; it must never open file content, execute a target, list a target directory or repair one. |

## Contract

```toml
[files]
"~/.local/bin/clangd" = { symlink = "/opt/corp/bin/clangd" }
```

`symlink` is a new **source** form. Its value is the exact normalized absolute path that the *generation's* link will name. It may name a file or directory that does not yet exist. The destination follows the same rules as every other `[files]` key; never turn the table around. A link to another checkout uses its explicit absolute path; relative paths, `~`, variable interpolation, glob expansion, `.`/`..`, empty components, trailing slash, NUL and a bare `/` are not accepted. Do not mix `symlink` with `link`, `copy`, `block`, `tool`, `path`, `whole` or `exclude`. Apply ordinary layer, hidden-file, protected-parent and destination collision checks. Reject obvious self references (target equal to the destination after expanding its home spelling), and a literal path under this `$GRIPSACK_HOME` at plan/stage; this feature is not a store pin. Do not resolve the target to prove it stays somewhere or to reject every possible loop: it is unmanaged and can change tomorrow.

**Two links, one owned entry.** On Linux a public `readlink ~/.local/bin/clangd` returns `$GRIPSACK_HOME/current/home/.local/bin/clangd` as with other file entries. `readlink` on that generation entry returns `/opt/corp/bin/clangd`. Thus replacing the target **text** changes what the public link points through at commit, without replacing the public inode (T4). Editing, renaming, deleting or installing the external program changes neither manifest identity nor hook receipts: a satisfied public link is satisfied even if dangling. No generation or command makes a claim about the contents, integrity, availability or lifetime of that program. Rollback restores the old *spelling* even if its referent is absent. To roll back bytes, use a managed tool instead.

**Retained encoding.** Keep the 1.0 slot `mode: link`, non-command, non-private, non-executable; attach optional `external_target` with the literal string. No external path is put in legacy `source`: a 1.0 verifier treats `source` as something that must exist. Instead `source` names a real, sealed descriptor object under `store/`; identify it by the existing tree digest of two regular non-executable entries, `kind` with bytes `external-link-v1` and `target` with the UTF-8 target text, no trailing newlines. `slot.object` is this digest. The two-entry representation is disjoint from the one-entry live node identity (modulo the store's hash assumption). It never contains an actual escaping store symlink or bytes read from the referent. Pin the descriptor and check that its text agrees with the retained field before serving it. The generation builder creates the link from that verified text **only** in the generation's served tree, not in the store. Existing state readers see a real normal link slot with a real source for rollback availability and GC. Recovery/converge installs the stable public link to the already built generation. Do not generalize this exception to tool archives or permit absolute links during extraction. A generation without the field keeps its old interpretation. Unknown, corrupt or mismatched descriptors must fail before switching, rather than interpreting a digest as a path.

**Authority and reporting.** `plan --json` format 1 shows `mode: "link", kind: "external-link", source: null, tool: null, target: "/opt/corp/bin/clangd"` for the proposed entry. No workspace/tool source exists. `target` is omitted on legacy entries and removal; existing `action` values retain their meanings. Treat manual replacement of the public link as drift, including replacement by a direct link to the declared target. With explicit takeover, archive the original symlink as a symlink (literal target, without dereference), or capture a directory only via the [one-shot protocol](../spec/deploy.md#what-converge-keeps). Restore displaced files/links with their old identity and metadata; never change the external referent's permissions, move it aside or remove it. A newer generation restoring what previously stood there need not check whether that link resolves now.

`doctor` checks **current** external links separately from store integrity: warn with destination and target when metadata lookup reports a missing component (`ENOENT`/`ENOTDIR`) or a loop (`ELOOP`); distinguish inaccessible/unverifiable from absent. This is an advisory warning, not `E0508`, not store corruption, and by itself no failure exit or change under `--repair`. Actual missing managed objects and displaced data still fail as before. Do not warn for every inactive old generation. `status` can report ownership from the manifest; `plan --check` stays clean when only the target disappears.

## Compatibility, alternatives and acceptance

No lock change, no weakening of archive confinement or change to the 1.0 decision table. The new key is rejected by old manifest readers. The generation uses additive metadata: before shipping, exercise 1.0 inventory, rollback availability and recovery on a retained 1.1 generation in a scratch state with missing target. They must not traverse the external name, delete its descriptor or undo displacement. Clean downgrade by deploying/removing the new declaration with 1.1. An imperative `ln` hook is not covered by generations and its previous occupant is not protected; importing the external bytes would silently freeze what is supposed to follow a machine's installation.

Acceptance witness after approval: sandbox state and an absolute path **inside the fixture**. Start dangling; preview, apply and repeat with no target. Create then edit/remove the target; verify only `doctor`'s advisory changes. Retarget and roll back with both names missing; compare the two `readlink` hops and public inode, not just the result of opening the program. Exercise foreign direct-link drift, explicit takeover, crash/recovery, restoration of a dangling original, GC and `doctor --repair` with target bytes/mode guarded against mutation. Preserve the legacy plan snapshot with no new field when the feature is absent.

## Decision log

2026-12-05: Proposed for owner review in 1.1 ([format notice](https://github.com/gripsack-dev/gripsack/issues/613#issuecomment-7445437969)). No decision or implementation.

2026-12-06: **Accepted by the owner** for 1.1, as written. Requested repeatedly by the rc.1 and 1.0.0 porters; #608 is their top workaround. Implementation tracked in #613.

2026-12-09: **Implemented** for 1.1 (#613, #733, #734, #735), as written. As built: `FileRule::Symlink(ExternalTarget)` and `Content::External`; the slot's `external_target`, its descriptor published as a two-file tree under `store/`, and `stage::described`, which `write_generation` calls before it makes the generation's link from the slot's text. No kernel change: `decide` sees a `link` entry whose object no live node equals, so DEP-1/2/4/7, T1 to T3 and DEP-27 hold over the unchanged translation. Codes: `E0516` (a target that is the destination or under the state directory), `W0517` (`doctor`'s advisory). Claims: `MAN-11`, `DEP-33` to `DEP-35`, `GC-12`, `CLI-10`. Readings of points the RFC leaves open, the conservative one each time: `~`, `$` and every glob character (`*`, `?`, `[`) are refused in a target rather than taken literally; the self and state-directory checks compare the written text, resolving nothing; `doctor` warns for a lookup that fails for another reason too (`could not be checked`), separate from a missing target or a loop; the take-over wording waits for #660 (1.0.5). Not yet exercised: the 1.0.4 reader on a retained 1.1 generation, which waits for the old-reader harness (#726); deploy.md states what it is expected to do.
