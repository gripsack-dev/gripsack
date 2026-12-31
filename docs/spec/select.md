# Inference: asset, archive root, commands

## Purpose

When a download is locked, choose how many directories to strip and which files are commands, and for a `github:` tool choose one release asset first. A `url:` tool names its one file, so only the tree rule applies to it; a `git:`, `path:` or `editable:` tool is a working tree and is not inferred at all ([lock.md](lock.md)). The answer is recorded in the lock and never computed again. The rule is small enough to prove, and it refuses instead of guessing: a case it cannot decide gets an `asset` or `bin` line.

## Code

`gripsack-kernel`: `select.rs`, `glob.rs`, `tree.rs`. Driver: `gripsack-engine::lock::infer` (lists the release, reads the archive and ELF headers, calls the kernel). Part-path clash resolution is unified into `gripsack-kernel::overlay` ([machines.md](machines.md)).

## Interface

```rust
// select.rs
pub enum Libc { Musl, Gnu }                          // [defaults] libc; Musl when absent
pub enum Request { Infer(Libc), Named(Glob) }        // a tool's `asset` gives Named and nothing else is consulted
pub enum Pick { One(usize), None, Many(Vec<usize>) } // indexes into `names`; Many is sorted
pub fn select(names: &[Vec<u8>], request: &Request) -> Pick;

// glob.rs
pub fn matches(pattern: &[u8], name: &[u8]) -> bool;
pub fn path(pattern: &[Vec<u8>], candidate: &[Vec<u8>]) -> bool;          // component-wise, `**` zero-or-more, iterative O(|P|*|C|)
pub fn can_enter_below(pattern: &[Vec<u8>], dir: &[Vec<u8>]) -> bool;     // sound directory-pruning predicate
pub fn requires_literal_dir(pattern: &[Vec<u8>], dir: &[Vec<u8>]) -> bool;// literal prefix continuing below `dir`

// tree.rs
pub enum Kind { Dir, Program, Script, Library, Other }   // classified by the engine: mode, `#!`, ELF header
pub struct Entry { pub path: Vec<Vec<u8>>, pub kind: Kind }
pub fn strip(entries: &[Entry]) -> usize;                // 0 or 1
pub fn commands(entries: &[Entry], strip: usize) -> Vec<usize>;
```

## The asset rule

**1. Tokens.** Lowercase the name (ASCII). A token is a maximal run of letters and digits; every other byte separates. `ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz` is `ripgrep 14 1 1 x86 64 unknown linux musl tar gz`.

**2. Facts.** One total function `classify(name) -> Facts`; everything after it looks only at `Facts`.

| Fact | Definition |
|---|---|
| `format` | From the last tokens: `tar gz` or `tgz` = 0, `tar xz` or `txz` = 1, `tar zst` = 2, `tar bz2`, `tbz` or `tbz2` = 3, `zip` = 4; otherwise `Bare`. An archive is any format but `Bare` |
| `body` | The tokens before the format suffix |
| `linux` | `body` has `linux` and has no `android` |
| `x64` | `body` has `amd64` or `x64`; or `x86` directly followed by `64` (`x86_64`); or `64` directly followed by `bit` (`64-bit`). The joined `64bit` is not a name for it: `ory/hydra` was recorded as `NONE` with only `64bit` builds, and adding it would change that pick (`SEL-9`) |
| `junk` | `Bare` and the last token is a checksum, signature, provenance, text or package extension (`sha256 sha256sum sha512 sha512sum sha1 md5`, `sig asc pem crt cert minisig`, `sbom spdx cdx intoto jsonl json`, `txt`, `deb rpm apk appimage zsync msi exe dmg pkg`); or `body` has one of `sbom debug debuginfo dbg dsym`; or an archive whose `body` ends in `pkg` (`.pkg.tar.zst`) |
| `libc` | `Musl` if `body` has `musl` or `static`; else `Gnu` if it has `gnu` or `glibc`; else `Unknown` |
| `words` | The set of `body` tokens that are not platform words (`linux unknown x86 64 amd64 x64 bit musl gnu glibc static pc`) and not version-like (first byte a digit, or `v` then a digit) |

Source archives and checksum lists need no vocabulary: they have no `linux` and `x64` tokens.

**3. Candidates.** An asset is a candidate when `linux`, `x64` and not `junk`.

**4. Preference.** `a` *beats* `b` under preference `p` when one of these holds:

| # | Condition |
|---|---|
| P1 | `rank(a) < rank(b)`, compared left to right, where `rank(x) = (0 if x.libc = p else 1, 0 if x is an archive else 1)` |
| P2 | Ranks are equal, the bodies are equal token for token, and `a.format < b.format` |
| P3 | Ranks are equal and `a.words` is a strict subset of `b.words` |

P1 is the RFC's "prefer musl or static, then an archive over a bare binary". P2 settles one build published in several formats (eza). P3 lets the base name win over names that add words to it (`atuin` over `atuin-server`).

**5. Decision.**

| Request | Result |
|---|---|
| `Named(g)` | The names that match `g`, among **all** assets, with no filtering: exactly one gives `One`; none gives `None`; several give `Many` |
| `Infer(p)` | Among the candidates: the one that beats every other gives `One` (a single candidate qualifies); no candidate gives `None`; otherwise `Many` with the candidates no other candidate beats |

The preference is a strict partial order, not a total one. It has to be partial: two assets the rule cannot rank must produce a refusal, and a total order would always produce a winner.

**Examples**, from the corpus:

| Release | Candidates | Result |
|---|---|---|
| ripgrep | `…-linux-gnu.tar.gz`, `…-linux-musl.tar.gz` | musl (P1) |
| nvim | `nvim-linux-x86_64.tar.gz`, `nvim-linux-x86_64.appimage` (junk) | the archive |
| eza | `eza_x86_64-unknown-linux-musl.tar.gz` and `.zip`, gnu variants | musl `.tar.gz` (P1, P2) |
| atuin | `atuin-…-musl.tar.gz`, `atuin-server-…-musl.tar.gz` | `atuin` (P3: `{atuin}` ⊂ `{atuin, server}`) |
| gh-dash | `gh-dash_v4.27.0_linux-amd64` | the bare binary |
| vale | `vale_3.30.0_Linux_64-bit.tar.gz`, `…_Linux_arm64.tar.gz` (not x64) | the `64-bit` archive |
| merman | `merman-cli-…`, `merman-lsp-…` | `Many`: neither word set contains the other |
| flyline | gnu, `gnu_pre_bash_4_4`, musl, android | musl. Wrong for a library bash loads, so the manifest names the asset |

## The tree rule

- **`strip`** is 1 when every entry lies under one top-level directory, and 0 otherwise (including a single top-level file).
- **`commands`**, on paths after stripping: the `Program` and `Script` entries directly in `bin/`; if there are none, those directly at the root; if none, those directly in `usr/bin/`; else none. One tier only. The command's name is the file's name.
- **Kinds** (engine, from the bytes): a regular file with an executable bit is `Script` if it starts with `#!`, `Program` if it is an ELF `ET_EXEC` or an `ET_DYN` with `PT_INTERP` or `DF_1_PIE`, `Library` if it is any other `ET_DYN`; everything else is `Other`.
- **A bare download** (not an archive) has no mode, so its bytes decide: it is a `Program` or a `Script` by the tests above without the executable bit, and `Other` otherwise. A `Program` or `Script` is stored executable and is one command named after the tool. Anything else, a font or a data file, is stored as a plain file and is no command, so it needs no `bin = []`. In the tree the file keeps the last segment of its URL as its name ([store.md](store.md)).
- A stated `bin` replaces `commands` entirely.

## A tool made of parts

A `url:` tool with a table of parts (1.1, #633) has one tree. Each part is downloaded and unpacked by the rule above: an archive is stripped and becomes a directory at the part's path; a bare file is stored at exactly that path, its name the key's and not the URL's, executable when its bytes say so. `parts::assemble` decides, over the part paths and how many entries each part unpacked to:

- **Clash.** Two paths clash when one is the other or a directory above it, ASCII case ignored (`clash`). The first clashing pair, in the order given, refuses the tree. The reader refuses the same pairs first (`E0129`).
- **Placements.** Otherwise the tree is every `(part, entry)`, part by part and entry by entry; the engine places entry `k` of part `i` at part `i`'s path followed by the entry's path.
- **No commands are inferred**: only `bin` exposes any.

## Claims

`names`, `p`, `g` range over all inputs. `cand` is the candidate set of step 3.

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `SEL-1` | `beats` is irreflexive and asymmetric, so at most one candidate beats all others | lean | `Gripsack.Kernel.Select.beats_asymm`, `Gripsack.Kernel.Select.winner_unique` |
| `SEL-2` | Unique or refuse: `Infer` returns `One i` exactly when `i` is a candidate that beats every other candidate | lean | `Gripsack.Kernel.Select.select_one_iff` |
| `SEL-3` | Soundness: an inferred `One i` is `linux`, `x64` and not `junk` | lean | `Gripsack.Kernel.Select.select_sound` |
| `SEL-4` | Determinism: the picked name does not depend on the order of `names` | lean | `Gripsack.Kernel.Select.select_perm` |
| `SEL-5` | Override precedence: `Named(g)` returns `One i` exactly when `names[i]` is the only name matching `g`; `Libc` and `classify` are not consulted | lean | `Gripsack.Kernel.Select.select_named_iff` |
| `SEL-6` | libc preference: if a candidate has `libc = p`, an inferred pick has `libc = p` | lean | `Gripsack.Kernel.Select.select_prefers_libc` |
| `SEL-7` | Contraction: adding a name that is not a candidate does not change an inferred result | lean | `Gripsack.Kernel.Select.select_ignores_noncandidate` |
| `SEL-8` | Conformance: on the 27-tool corpus the rule picks the pinned asset for 26 and the musl build of flyline; on the 217-package corpus it gives the recorded result for each | test | `crates/gripsack-kernel/tests/corpus.rs::assets` |
| `SEL-9` | Compatibility: a recorded pick in the corpus never changes; the expected file is append-only | test | `scripts/check_spec.py::corpus_append_only` |
| `SEL-10` | `glob::matches` agrees with its specification (`*` any run, `?` one byte, all else literal) | lean | `Gripsack.Kernel.Glob.matches_iff`; `crates/gripsack-kernel/tests/glob.rs::differential` |
| `SEL-11` | `classify` and `glob::matches` return on every name and every pattern | lean | `Gripsack.Kernel.Select.classify_total`, `Gripsack.Kernel.Glob.matches_total` |
| `HOOK-4` | `glob::path`, `can_enter_below` and `requires_literal_dir` are total; `glob::path` agrees with component-wise path globbing (`**` zero-or-more, `*`/`?` within a component), literal patterns match iff equal, `can_enter_below` never prunes a matching descendant, and `requires_literal_dir` holds iff `pattern` matches `dir` literally and continues below it | lean | `Gripsack.Kernel.Glob.path_iff`, `Gripsack.Kernel.Glob.path_literal_iff_eq`, `Gripsack.Kernel.Glob.path_doublestar_zero`, `Gripsack.Kernel.Glob.can_enter_below_sound`, `Gripsack.Kernel.Glob.requires_literal_dir_spec`; `crates/gripsack-kernel/tests/glob.rs::path_differential` |
| `SEL-12` | `beats` is transitive, so with `SEL-1` it is a strict partial order | lean | `Gripsack.Kernel.Select.beats_trans` |
| `SEL-13` | `Infer` returns `None` exactly when no name is a candidate; `Many` is never empty, under `Infer` or `Named` | lean | `Gripsack.Kernel.Select.select_none_iff_no_candidate`, `Gripsack.Kernel.Select.select_many_nonempty` |
| `TREE-1` | `strip` is 1 exactly when all entries share one first component and one of them lies below it | lean | `Gripsack.Kernel.Tree.strip_iff` |
| `TREE-2` | Every command is a `Program` or `Script`; a `Library` is never a command | lean | `Gripsack.Kernel.Tree.commands_executable` |
| `TREE-3` | All commands come from the first non-empty tier of `bin/`, root, `usr/bin/`, and the result does not depend on entry order | lean | `Gripsack.Kernel.Tree.commands_one_tier`, `Gripsack.Kernel.Tree.commands_perm` |
| `TREE-4` | Conformance: on the 27 archive listings the rule gives the pinned strip and commands for 25, adds `flashfetch` for fastfetch and gives none for flyline | test | `crates/gripsack-kernel/tests/corpus.rs::trees` |
| `TREE-5` | A bare download is stored executable and exposed as one command exactly when its bytes are an ELF executable or start with `#!`; any other file is stored plain and exposes none | test | `crates/gripsack-engine/tests/infer.rs::bare_download_kind` |
| `TREE-6` | When `overlay::resolve_overlay` admits a set of `Part` claims, every part path appears once in canonical sorted order | lean | `Gripsack.Kernel.Overlay.overlay_total`, `Gripsack.Kernel.Overlay.overlay_prefix_free` |
| `TREE-7` | For the same parts in another order, `overlay::resolve_overlay` refuses exactly when it refused, and returns the identical canonical set of non-overlapping part placements, case ignored | lean | `Gripsack.Kernel.Overlay.overlay_order_independent`, `Gripsack.Kernel.Overlay.overlay_prefix_free` |
| `TREE-8` | `overlay::resolve_overlay` refuses whenever two part paths clash: one is the other or a directory above it, ASCII case ignored | lean | `Gripsack.Kernel.Overlay.overlay_complete_refusal` |

The corpora are `tests/corpus/assets/` and `tests/corpus/trees/`, taken from `research/492-package-sources`. A prototype of exactly this rule gives the same result as the research script on all 244 releases it was built against; releases appended since are recorded by the rule itself.

## Errors

| Code | When | Shows |
|---|---|---|
| `E0211` | `Infer` returned `Many` | The candidates, and the `asset` line to write |
| `E0212` | `Infer` returned `None` | The release's asset names, and that Linux x86_64 was not found |
| `E0213` | `Named` matched none or several | The glob and what it matched |
| `E0214` | `bin` names a path that is not in the tree | The tree's commands |
| `E0215` | Two tools of one environment expose one command | Both tools, and the `bin` line to write |

## Design

- **Classify once, then decide over facts** (parse, don't validate). The matcher never looks at a name twice, and the theorems are about `Facts`. See D-0003.
- **A strict partial order with a unique least element**, not a filter pipeline and not an automaton. See D-0002.
- **Small on purpose.** No per-project patterns, no registry, no scoring. The whole vocabulary is the table above. A later release may only add vocabulary that leaves every recorded corpus pick unchanged (`SEL-9`).
- **Indexes, not strings, cross the kernel boundary** (Aeneas: no nested borrows); the engine maps them back to names.
