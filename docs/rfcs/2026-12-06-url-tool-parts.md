---
rfc: "2026-12-06-url-tool-parts"
title: "One url: tool made of several downloads"
status: accepted
implementation: complete
authors: [Claude Opus 5.5]
created: 2026-12-06
updated: 2026-12-09
issue: https://github.com/gripsack-dev/gripsack/issues/633
milestone: "1.1: authoring comfort"
supersedes: []
superseded_by: []
blocked_on: []
---

# RFC: One url: tool made of several downloads

## Problem

A `url:` tool names one file ([select.md](../spec/select.md)). A family of assets therefore costs one tool and one `[files]` line per member. In the 1.0.0 port, 8 font weights became 8 `url:` tools and 8 `[files]` lines, and 7 Typst packages became 7 + 7 (porting feedback, item 15). `[files] DIR = { tool = "NAME", path = GLOB }` does not help, because a glob must match exactly one entry (`E0126`). What helps is one tool whose tree holds every member, deployed by one `{ tool = "NAME" }` line.

## Proof obligations first

| Boundary | Required evidence |
|---|---|
| `parts::assemble` (new, kernel, pure) | Input: the part paths and each part's unpacked entries. Output: one tree whose entries are exactly the disjoint union of each part's entries under its path. Lean, over the Aeneas translation: (1) the result's entry set is that union; (2) it does not depend on the order the parts are given in; (3) it is refused when one part path equals another, is a prefix of another at a component boundary, or equals another when case is ignored. A mutant that lets a later part overwrite an earlier entry must fail (1). |
| Manifest reader | Part paths are `RelPath`s: no `..`, no absolute path, no empty component. Two paths that differ only in case are refused, as for `Destination` (`E0129`, same reason: written on one filesystem, unpacked on another). `MAN-4`/`MAN-5`: the spec digest covers the sorted (path, URL) pairs, so reordering the table changes nothing and changing any URL changes the digest. |
| Store (host boundary, tested) | Every part is fetched through `mirror::route` with its own `sha256`, bounded as any download is, verified before unpacking, and unpacked under `staging/` by the existing confinement rules. `tree` is the digest of the assembled tree, checked before publication as today. Tested: a part whose bytes do not match its pin is refused, and nothing is published. |
| Lock writer (`LOCK-6`, `LOCK-7`) | Parts are written sorted by path, so `write(read(write(l))) = write(l)`, whatever order they were fetched in. That makes the bytes independent of the concurrency of #635. |

`select::select` is unchanged: each part goes through the existing tree rule (strip inference for an archive, a bare file kept as one file). Commands are not inferred for a tool with parts (see Contract).

## Contract

```toml
[tools.martian-mono]
url = { "MartianMono-Regular.ttf" = "https://github.com/evilmartians/mono/releases/download/v2.1.0/MartianMono-Regular.ttf",
        "MartianMono-Bold.ttf"    = "https://github.com/evilmartians/mono/releases/download/v2.1.0/MartianMono-Bold.ttf" }

[tools.typst-packages.url]
"cetz/0.3.4"     = "https://packages.typst.org/preview/cetz-0.3.4.tar.gz"
"tablex/0.0.9"   = "https://packages.typst.org/preview/tablex-0.0.9.tar.gz"

[files]
"~/.local/share/fonts/martian-mono"          = { tool = "martian-mono" }
"~/.local/share/typst/packages/preview"      = { tool = "typst-packages" }
```

- **`url` takes a string or a table.** A string is the 1.0.0 single-file tool, unchanged in every byte of the manifest, spec and lock. A table maps a relative path in the tool's tree to an `https` URL; the table form exists only as a table (there is no short string). An empty table is refused.
- **Each part is placed at its path.** A bare file is stored at exactly that path: the key names the file, not the URL's last segment. An archive is unpacked, stripped by the tree rule of [select.md](../spec/select.md), and placed under that path as a directory.
- **No inferred commands.** A tool with parts exposes only the commands its `bin` names, as for `git:` and `path:`. That keeps `select` unchanged and avoids guessing which of several programs is "the" command. The cases that motivate this are fonts and data. `asset` on a tool with parts is refused (`E0109`); `glibc` and `bin` keep their meaning.
- **Lock.** The block has `source = "url:"`, no `url` or `sha256` in its platform table, and one `[[tool.linux-x86_64.part]]` per part, sorted by `path`, with `path`, `url`, `sha256` and `strip`. `tree` and `bin` stay in the platform table, the digest and commands of the assembled tree. Each `url` is upstream's, and mirrors are never written, as today.
- **`grip update NAME`** downloads every part again and re-pins the ones whose bytes moved. It prints one `path: sha256 old → new` line per changed part.

## Compatibility

A file that uses a table `url` is refused by a 1.0.0 manifest reader before the lock is read, as every additive key is. The lock still keeps to the 1.0 contract: a 1.0.0 lock reader that met such a block would find a `url:` tool without `url` and refuse it as `E0202` (incomplete tool block). It cannot fetch one part and mistake it for the tool. The lock's `version` stays `1`, and the new array table is a field old readers may ignore under the [compatibility contract](2026-12-04-gripsack-0-7.md#compatibility-and-reversibility); the refusal comes from the missing required key, not from the new one. Tools with a string `url` are unchanged.

## Alternatives

- **Do nothing.** One tool and one `[files]` line per member: 30 lines in the port, all plain data. Where upstream ships a bundle (a release zip of every weight), a single `github:` or `url:` tool with `{ tool = "NAME" }` already works, and the reference should show it. This is the right answer if the owner prefers no new source shape.
- **A list of URLs, each file named by its last URL segment.** This is shorter for fonts, but archives need a directory name, and two URLs ending in the same segment collide silently. The path keys make the tree explicit, and the reader checks them.
- **A `[files]` glob that maps many matches into a directory.** This adds a second shape to `[files]`, and only covers members that are already in one tree. It does not reduce the number of tools.

## Acceptance witness

After approval, use a fixture server with two bare files and one `.tar.gz`. `grip lock` writes three parts sorted by path, and the lock is byte-identical across runs and across fetch orders. `grip apply` deploys the tree with one `{ tool = "NAME" }` entry. Serve different bytes for one part: `lock --locked` and `apply` refuse, and nothing is published. Then `update NAME` re-pins only that part. Declare two overlapping paths, and two that differ only in case: `check` refuses both with the line. Single-file `url:` tools keep a byte-identical lock and spec on the porting fixture.

## Decision log

2026-12-06: Proposed for owner review in 1.1, from the 1.0.0 porting feedback (item 15). No decision or implementation.

2026-12-06: **Accepted by the owner** for 1.1, as written. Users of the 1.0.0 port asked for it repeatedly; the design keeps the lock version, the kernel decision tables and the store unchanged. Implementation tracked in #633.

2026-12-09: **Implemented** (#729, #730, #731, #732). As built:

- The kernel's `parts::assemble` takes each part's path and the number of its entries, and returns placements `(part, entry)` in part order, or the first clashing pair. The engine joins each placement's part path with that entry's own path. Lean: the placements are exactly every entry of every part, once (`placements_mem`, `placements_nodup`); the placed paths are pairwise disjoint (`placed_disjoint`); a clash is reported exactly when two paths are equal or nested with ASCII case folded (`assemble_clash_iff`); and whether the parts clash, and the multiset of placed paths, do not depend on the order of the parts (`assemble_perm`). Four mutants are killed: dropping the last part, accepting a prefix, a later part overwriting, case-sensitive comparison.
- Case is folded for ASCII only, as `Destination` does for `E0129`. The reader and the lock reader both call the kernel's `clash`, so the lock refuses clashing parts that a hand-edited file might hold (`E0202`, the block cannot be used).
- A part inherits the tree rule: `strip` is inferred per part and written per part. A bare part is renamed to its path's last component; the URL's last segment plays no part.
- `inferred = ["strip"]` (plus `abi` when found) is written for a tool with parts, `version` is empty, and `update` prints `PATH: OLD → NEW` with the first 12 hex digits of each `sha256`, `-` for a part added or removed.
- Parts are fetched one after another in `sync`/`apply` and `lock`. Parallel fetching of parts is left to #635.
- `LOCK-22` (a 1.0 reader refuses a block with parts as `E0202`) is pending on the old-reader harness of #726.
