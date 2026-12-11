# Fetch and store

## Purpose

Bring bytes named by the lock into `$GRIPSACK_HOME/store` and prove on the way in that they are the bytes the lock names. After that an object never changes, so everything else can refer to it by digest alone.

## Code

`gripsack-kernel`: `admission.rs`, `cooldown.rs`, `mirror.rs`, `prefix.rs`, `repair.rs`, `script_notice.rs`. `gripsack-engine`: `store/mod.rs`, `store/object.rs` (digests, seal, publish), `store/object/prefix.rs` (observe the final staged tree and interpret the prefix barrier plan for admitted links), `store/tree.rs` (tree digest), `store/verify.rs` (`grip doctor`: the checks, through `FsRead`, and `--repair`), `fetch/mod.rs`, `fetch/bearer.rs` (hands the adapter's prefixes to `mirror::bearer` and `mirror::sent`), `fetch/mirrors.rs` (the machine's rules, read from the current generation, and which rule routed a request, for the diagnostic), `fetch/download.rs`, `fetch/workers.rs` (four scoped workers shared by lock pinning and environment preparation), `fetch/limits.rs` (`FetchLimits`; `Limited`, the reader that caps decoder output), `fetch/unpack.rs` and `fetch/unpack/` (tar, zip, bare, the two forms of a Conda archive), `fetch/platform.rs` (carried: the loader's directories; its host checks go with #516), `fetch/elf.rs` and `fetch/elf/`, `fetch/git.rs` (the pure part of a `git:` source), `fetch/parts.rs` (a tool made of parts: each part verified and unpacked, then assembled and sealed), `fetch/conda.rs` and `fetch/conda/` (the frames, the helper through `Spawn`, where the helper is, the lock's `packages` from a solve, what a solve is asked with, verified archives into Package objects, the scripts that are not run, the helper's digest, the files that embed the build prefix, a prefix from its packages, and one tool from its declaration to its prefix). `gripsack-host`: `fs/` (`RealFs`), `net/mod.rs`, `net/http.rs` and `net/http/` (bounded HTTPS with the proxy, the trust roots and the tokens; `net/http/port.rs` is `RealNet`, the adapter behind `Net`), `net/spool.rs` (the temporary file behind `Spool`), `proc/conda.rs` and `proc/conda/` (`HelperSpawn`, the `Spawn` that starts the pinned helper; `PinnedHelper`, the one the binary is given). `gripsack-cli`: `commands/doctor.rs`, `commands/doctor/source.rs` (find the matching locked tool or workspace payload for repair). Fuzzing: `fuzz/`.

Where a line runs between the two crates:

- **Limits.** The unpacker enforces the entry, size and decoder bounds, so `FetchLimits` and `Limited` are the engine's; the host counts a transfer against the byte limit of its `get` and refuses with the engine's `LimitExceeded`. `FetchLimits` has no time bound: the time one download may take, retries included, is `FetchCaps::time`, which goes to `Net::get`.
- **Reading.** `FsRead` has no streaming read yet: a file is read whole, so the tree digest and a copy into the store hold one file in memory at a time.
- **Git.** `fetch/git.rs` says which revisions are safe arguments, reads an object ID and names what is removed before sealing (`.git`). Running `git` is an effect: `lock/git.rs` does it through `Spawn`, for the head of a remote, for a checkout, and to remove `.git` from one.
- **Conda.** The frames, their types and the exchange are the engine's (`fetch/conda/`): `fetch/conda/helper.rs` is a driver over `Spawn`, like `lock/git.rs`. The process is the host's, because only the host spawns: `proc/conda.rs` is the `Spawn` the driver is given. It starts one program, the helper whose bytes it copied into a sealed image and hashed to the release's pin, with the variables of the launch that the process boundary admits and nothing inherited. `tools/conda-helper` compiles `fetch/conda/protocol.rs` as a module and depends on no Gripsack crate.

## Interface

```rust
pub enum Object { Blob, Tree, Package, Prefix }                 // what a digest names
pub struct Staged<K> { /* a private directory or file under staging/, not yet visible */ }
pub struct Sealed<K> { /* a Staged whose digest has been computed; only `seal` builds one */ }

pub fn fetch_tool(tool: &LockedTool, mirrors: &Mirrors, caps: &FetchCaps) -> Result<TreeDigest, Report>;   // no-op when present
pub fn put_blob(bytes: &[u8], fs: &impl Fs) -> Result<Sha256, Report>;                  // file contents, displaced files
pub fn seal<K>(staged: Staged<K>, fs: &impl Fs) -> Result<Sealed<K>, Report>;           // hashes, clears write bits, syncs
pub fn publish<K>(sealed: Sealed<K>, fs: &impl Fs) -> Result<Sha256, Report>;
pub fn present(digest: &Sha256, fs: &impl Fs) -> Result<bool, Report>;                  // whether the store holds it; seals a root a crash left writable
pub fn open(digest: &Sha256, fs: &impl FsRead) -> Result<ObjectRef, Report>;            // read-only handle
pub fn verify(digest: &Sha256, fs: &impl FsRead) -> Result<Verdict, Report>;            // one object again
// store::verify — `grip doctor` (docs/spec/cli.md)
pub fn verify::verify(fs: &impl FsRead, state: &Path, home: &Path, store: bool, locks: &impl Locks) -> Result<Option<Checkup>, DeployError>;
pub fn verify::repair(fs: &impl Fs, state: &State, home: &Path, locks: &impl Locks, candidate: impl FnMut(&Generation, Sha256, Area) -> Option<Sealed<Tree>>) -> Result<Repaired, DeployError>;   // doctor --repair

// gripsack-kernel::mirror — URLs are bytes; `from` is unique among the rules
pub struct Rule { pub from: Vec<u8>, pub to: Vec<u8> }
pub struct Fetch { pub url: Vec<u8>, pub sha256: Digest }            // what to ask for, and what the answer must hash to
pub fn choose(rules: &[Rule], url: &[u8]) -> Option<usize>;          // the rule with the longest `from` that starts `url`
pub fn rewrite(rules: &[Rule], url: &[u8]) -> Vec<u8>;               // its `to`, then the rest of `url`; `url` when none matches
pub fn route(rules: &[Rule], url: &[u8], sha256: Digest) -> Fetch;   // rewrites the URL; the digest is the argument
pub fn bearer(holders: &[Vec<u8>], url: &[u8]) -> Option<usize>;     // the token whose prefix starts `url`, else none
pub fn sent(holders: &[Vec<u8>], url: &[u8], token: Option<usize>) -> Option<usize>;   // `token` while `bearer` gives it for `url`, else none
```

## Layout

`store/HEX64` is one object. Its kind is known from what refers to it, never guessed from its shape.

| Kind | Is | Named by | Verified by |
|---|---|---|---|
| Blob | A regular file: the content of a managed block | SHA-256 of its bytes | Re-hash |
| Tree | A directory: an unpacked tool, or one file or link under its name | The tree digest below (`tree` in the lock) | Re-hash |
| Package | A directory: one extracted Conda archive | SHA-256 of the archive (`sha256` in the lock's `packages`) | The archive digest at extraction; its tree digest is recorded beside it |
| Prefix | A directory: one tool's Conda environment | SHA-256 over the sorted package digests of the solve, with a domain tag | Rebuilding it from its packages |

**Identity.** A tree digest covers everything that makes two trees deploy differently and nothing else, as a Nix archive does: every name; whether an entry is a file, an executable file (any of its three execute bits is set), a link or an empty directory; the bytes of a file; the target of a link. It is SHA-256 over the domain tag `gripsack-tree-v1\0` and then the entries in byte order of their paths. An entry is a kind byte (`f`, `x`, `l`, `d`), the path's length and bytes, and then the SHA-256 of the contents (`f`, `x`), the target's length and bytes (`l`), or nothing (`d`: a directory with nothing below it; other directories are implied). A length is the number of bytes as eight bytes, little-endian, as a Nix archive writes its lengths (D-0050). Paths and targets are bytes and are never converted. The tag keeps a tree digest from ever equalling a blob digest.

**Modes.** Under `store/` a file is `0444` or `0555` by its kind and a directory is `0555`, whatever the archive, the workspace file or the umask said. Owners, times and the other permission bits are not in the digest because the store does not keep them. Of a file in `$HOME` two bits are identity: the executable bit, which is the object's kind, and the private bit (no bit for group or others), which the generation manifest holds beside the object. A displaced file's twelve permission bits are in the manifest too, so that it returns exactly as it stood ([deploy.md](deploy.md), D-0037).

**One file is a tree of one entry.** A file the home deploys from the workspace, and a file or link Gripsack displaced, is the tree whose one entry is named by the final component of its destination: `store/DIGEST/NAME`, or `private/DIGEST/NAME` for what only its owner reads ([Shared and private](#shared-and-private)). So a link resolves to a path with the destination's own name and extension; a plain file and an executable file with equal bytes are two objects; and one function names what is in the store and what is observed in `$HOME`. A bare download is the tree of one file named by the last segment of its URL. A file that must find its siblings through its resolved path belongs to a tree that is linked whole: a `path:` tool and a `{ tool = "NAME" }` entry.

## Shared and private

Objects are kept under two roots with one layout, one protocol and one `staging/`. Which root holds an object is known from what refers to it, like its kind; "the store" in every spec means both. An object's `0444` or `0555` protects it against writes, and the directory it is in against reads. A deployed link then behaves like the file it replaces: an account, a service or a container that could read `~/.config/X` as a file can read it as a link. A copy is a real file with the bits and the directory its owner gave it, and its bytes are nowhere else that another user can read; so a file that must stay private is a `copy`, and a link is as readable as the state directory. Which root an entry's object goes to is `deploy::area`, and `put_blob`, `publish`, `open` and `verify` take that `Area` beside the digest (#537). `store/` is filled only from the lock and the workspace: whatever was read from a destination, by `Keep` or by a take-over at stage, is private, and so are the records that name it ([deploy.md](deploy.md)).

| Root | Holds | Who reaches it |
|---|---|---|
| `store/` | What a link in `$HOME` resolves to: tools (trees, packages, prefixes) and the object of a `link` entry | Whoever can reach `$GRIPSACK_HOME`, since every deployed link and command resolves through it |
| `private/` | Every other object: the source of a `copy`, the content of a `block`, a hook's script, the session files, and whatever was displaced | The owner |

| Path | Mode, under any umask |
|---|---|
| `$GRIPSACK_HOME` | Created `0711`. An existing one is never changed: its mode is its owner's, so `chmod 700` closes all of it and `chmod 711` opens it again. The directories above it are the user's, and decide whether anyone gets this far |
| `store/`, `generations/`, `generations/N/`, and `home/`, `root/` and `bin/` under it with their directories | `0711`: passed through by name, never listed |
| Every other directory outside an object: `private/`, `staging/`, `generations/N/session/`, `hooks/`, `roots/` and the directories under it (`displaced/`, `processes/`, `projects/`, `environments/`), `locks/`, `envs/` | `0700`. Inside an object, under either root, `STORE-10` holds |
| Every file outside an object: `format`, a manifest, `pending`, `hooks/NAME`, a root, a lock | `0600` |
| A state directory that has lost this shape | `E0509`, before anything is read from it: `$GRIPSACK_HOME`, `store/` or `generations/` that group or others can write, because whoever writes there replaces `current` and with it every command; or a `0700` directory that gives them any bit. `locks/` is one because a lock another user can open can be held against `apply` and `gc` for ever. See D-0060 |

## Running as root

`grip apply` prints `W0515` once when its effective user ID is zero. A link into `store/` is not a copy. A program running as root can write through that link despite `0444` files and `0555` directories. For example, a font-cache update can leave a `.uuid` in a font tree. Run `grip doctor --store` after cache writers such as fontconfig, pip or npm. Prefer a copy for a file its consumer writes, or configure the consumer to write its cache elsewhere. `apply` and `status` do not verify deployed trees.

## Repairing a deployed tree

For a deployed tree that failed its digest, keep the lifecycle and store locks exclusive across verification, re-admission and replacement. The published name stays in place. Obtain fresh bytes from the matching locked tool or the workspace source, not from the damaged tree. A missing source or a different digest leaves the old name alone. Displaced originals without an independent source are not candidates. Live `path:` references are not immutable store objects; name the missing workspace path rather than inventing a replacement.

For an eligible corrupt tree, `repair::decide(expected, candidate)` orders exchange only if the candidate exists and its sealed tree digest equals `expected`. Stage beside the object in its own store root; seal and sync the replacement and sync its parent before exchanging the two directory names. Sync the parent again before disposing of the old tree. Recovery sweeps the unused sibling under the same lock as GC. A cut leaves the generation linked to the original tree or the complete verified replacement, never an absent name. The guarantee concerns published names, not descriptors already open on the old inode.

## Protocol

```text
download ─► hash ─► compare with lock ─► unpack into staging ─► tree digest ─► compare with lock ─► modes below the root ─► sync ─► rename_noreplace into store ─► mode of the root
```

| Step | Rule |
|---|---|
| Download | HTTPS only, through `Net`, bounded in bytes and time by `GRIPSACK_*` limits. The body is the adapter's: `get` returns it whole, and it is never a file under `staging/`. What is unpacked from it goes to `staging/`, a directory of `$GRIPSACK_HOME`: what is published is renamed within one filesystem, and a copy is never the fallback |
| Verify | The engine hashes the whole body before it reads it as an archive. The SHA-256 must equal the lock's `sha256` (`E0301`). When locking there is no expected value yet: the digest is recorded, and compared with the release API's when it has one |
| Unpack | Into a fresh directory capability under `staging/`. Entries are created by name relative to that capability: an absolute path, a `..`, or a link that leaves the tree is `E0303` and aborts. Devices, FIFOs, setuid and setgid bits are dropped. A hard-link entry becomes a second file with its target's bytes and mode; a target that is not a regular file of the same archive is `E0303` (D-0024). Entry count and total size are bounded (`E0304`) |
| Strip | `strip` from the lock (or from `tree::strip` when locking) is applied after unpacking and before the digest: the one top-level directory is renamed out of the unpacked tree within `staging/` and is the tree. `strip` is 0 or 1; an archive that is not one top-level directory cannot be stripped and is refused |
| Seal | Compute the tree digest; when the lock has one they must be equal (`E0302`). Set every file to `0444` or `0555` by its kind and every directory below the root to `0555`. Then `sync_file` each file (for a Prefix only, see [conditional reuse](#conditional-reuse-of-a-package-file-barrier)) and `sync_dir` each directory: every mode below the root is on disk before the object has its name. The root stays `0700` until it is published, because a directory moves to another parent only while its owner may write it (D-0049) |
| Publish | `rename_noreplace(staging/X, store/DIGEST)`, `sync_dir` of `store/`, then the root to `0555` and `sync_dir` of the root. `AlreadyExists` means someone else published the same object: discard the staged copy and call `present`, which sets the `0555` of a root that is still writable. An object that was already there need not be durable yet, so a caller whose next step names the object durably syncs `store/` itself: stage before it writes a generation, `Keep` before it writes a record ([deploy.md](deploy.md), "Durability") |

**A home object the store holds is not staged again** (#650, [RFC](../rfcs/2026-12-11-apply-barriers.md) step 1). Before a home file or link is staged, its one-entry tree digest, computed from the bytes the planner read, is looked up under the root of its area: `admission::decide` reuses an object held there under that digest (`STORE-20`), and `present` seals its root if a crash left it open; a missing name is staged and published as before, and a name that is not a directory is an error. A held object is trusted by its name, as a publish that finds `AlreadyExists` trusts it; `doctor --store` is the check of its bytes.

**A tool made of parts** (#633; [select.md](select.md)). Each part is one download through this protocol: routed through the mirrors on its own, bounded as any download, hashed and compared with its own `sha256` before it is unpacked (`E0301`), and unpacked into its own directory under `staging/`, stripped by its own `strip`. Then `parts::assemble` decides the placements, and each part's tree is renamed into one staged directory at its path (a bare file is renamed to the path itself), within `staging/`. Only that assembled tree is digested, compared with the lock's `tree` (`E0302`), sealed and published: a part that is refused, or a crash at any step, leaves only `staging/` entries, which recovery removes, and no object under the tree's name.

Tar materialization streams the entire files pass, including member padding. A seek beyond EOF is not proof those bytes exist. Only after that pass succeeds for every admitted stream may the hard-link and symlink passes seek over earlier payloads in the same private, immutable spool. They still parse each header, and hard links still copy the verified target with its mode and expanded-byte charge.

A crash leaves `staging/` entries, which the next recovery or `gc` removes (`store::object::sweep`, under the store lock held alone): each is an unpacked tree or a copy, never the only copy of a file that came out of `$HOME`. What keeps an object is a root ([gc.md](gc.md)): a retained generation, a record of a displaced file, a running process, an environment, or an environment a project's `gripsack.toml` still declares, so a project's tools survive `gc` and its next `run` needs no network. A rename between two directories is two updates, so a power loss can keep both names of one; a name under `staging/` whose inode is still an object's under `store/` or `private/`, a generation's under `generations/` or a prepared environment's under `envs/` (made by a rename out of `staging/`, and moved back by `gc`, #568), is that object, generation or environment and the sweep leaves it. So is a `.staged-N` name beside the objects whose inode is an object's under its digest: a home file's object is staged beside `private/` and may be published to `store/` (#769, `STORE-19`). A crash between the rename and the root's `0555` leaves a complete object under its name whose root its owner may still write. Its digest holds, since the root has no mode in the tree digest, and `present` seals it: a fetch that finds an object and a publish that finds one both go through `present`, so an object is named by a lock, a generation or a record only after its root is `0555`. Nothing under `store/` is ever opened for writing; the mode of its root is the one thing that changes on a published object, to `0555` here and back by `gc` alone before it moves the object out ([gc.md](gc.md)).

## Conda

The helper solves and downloads; Gripsack owns the store.

A bare Conda version in `version` or `with` is a prefix: `version = "3.13"` accepts `3.13.1`; `==3.13` requests exactly that version. Explicit operators and wildcards keep their Conda meanings.

### The helper protocol

`tools/conda-helper` runs once per request: one JSON frame on standard input and one on standard output, both bounded, each with `protocol = 5` and the request's `attempt`. It never sees the store (D-0025).

| Request | Carries | Answer |
|---|---|---|
| `solve` | The channel URLs in priority order, already routed through the mirrors; the match specifications (the package with its `version`, and `with`); the platform (`linux-64`); the virtual packages, of which `__glibc` is the only one that depends on a machine: it is the glibc the tool is locked for ([lock.md](lock.md)). The others are `__unix`, `__linux` at 4.18 (the kernel of the glibc 2.28 generation, D-0059) and `__archspec` at the `x86_64` baseline, so a package that needs a newer kernel or processor is not chosen | `solved`: for every package of the solve its `name`, `version`, `build`, `subdir`, file name, `sha256` and `size`, and which of the channels it came from, as an index into the request's list |
| `download` | For each archive the URL and SHA-256 of a `Fetch` built by `mirror::route`; an empty directory under `staging/`; the most bytes one archive may have (the lock holds no size) | `downloaded`: one file per archive in that directory, named by its SHA-256, and for each the digest and size the helper saw |
| either | | `error` with a message: `E0307` |

- The locked Conda tool is the `packages` list of the lock and nothing more: `name`, `version`, `build`, `url`, `sha256` per package. `url` is composed from the declared channel, the `subdir` and the file name, never copied from an answer.
- The helper's answer is advisory. A solve's records are checked field by field before one reaches the lock (`fetch/conda/records.rs`): a name, version, build or file name with a byte that means something in a URL or a path, a `subdir` other than `linux-64` and `noarch`, a channel that was not asked or a solve without the tool's own package is `E0307`. The engine hashes every downloaded file before it extracts it (`STORE-8`) and extracts it with `fetch/unpack`: a `.tar.bz2` is a tar, a `.conda` is a zip of two zstd tars unpacked into one directory.
- The helper's environment is closed: the proxy and certificate variables of the table below, and no other. It gets no token, no `HOME` and no `PATH`, and it keeps its repodata cache in a temporary directory for the length of one request.
- **A package's scripts are not run.** Its `etc/conda/activate.d` and `deactivate.d` scripts and its post-link script stay in the prefix as files. Nothing sources or evaluates them and a launch does not read them, so a linked command is not activated ([env.md](env.md)). On a solve, `W0308` names the packages and script paths for which the warning is due. A package explicitly requested by `conda` or by the package-name part of a `with` constraint is reported on every solve. A dependency is reported when new to that tool's lock or when its scripts change; carrying the same archive SHA cannot change them. A changed archive SHA alone proves only that the package was rebuilt, not that its scripts changed. Compare against the prior solve of the same tool, not the host's warning history. On an archive change only, compare script paths, regular-file modes and bytes; the bytes are opaque data. Never follow a script symlink. If the old Package is absent or the comparison cannot establish sameness, warn, without downloading the prior archive. The rule is `script_notice::decide`. A settled lock has no solve and does not ask the store. Running them is #405.
- Not in the protocol: building a prefix (below), wheels (#467), Pixi lock import (#472).

### Where the helper is

The helper is not installed with `grip` (`fetch/conda/locate.rs`). The first solve or download that needs it fetches the release's asset `gripsack-conda-VERSION-x86_64-unknown-linux-musl` from `https://github.com/gripsack-dev/gripsack/releases/download/core-vVERSION/`, through the mirrors like any download, verified against the SHA-256 `grip` pins, and keeps it in the store as the tree of that one executable file. The tree's digest follows from the pin, so a machine that has it never asks the network again, and a machine without access to the release can be given it by a mirror. `GRIPSACK_CONDA_HELPER`, an absolute path, names a helper of the user's instead. A release build runs only the pinned bytes wherever the helper is; a debug build runs the one the variable names unchecked, so the tests and the e2e image use the helper built from the same checkout. A helper that cannot be found, fetched or run is `E0307`, with a help line that names the variable. With every prefix of the lock in the store, no helper is looked for.

### Packages and prefixes

1. Each archive of the solve is verified against the lock and extracted once into a **Package** object (`fetch/conda/package.rs`, `object::publish_package`). A package the store holds is not downloaded again: `grip lock` downloads what the store lacks in one `download` request, and preparing an environment on another machine does the same. The call returns the tree digest of each package it made.
   A Conda package may supply a symbolic link to a file supplied by a different package of the solve. At extraction its target must be relative, stay within the root and not cross a known non-directory. Only missing names are deferred. After all packages, noarch relocations, generated commands and the prefix record are in place, every surviving link must resolve to an existing entry within the staged prefix (or the prefix root). A dangling, cyclic or escaping link refuses publication with `E0303`; the diagnostic identifies the offending link and the packages of the solve. For `github:` and `url:` tools, targets must still exist in the archive itself. Hard links always require a regular file in the same archive.
2. A tool's **Prefix** is built in `staging/` from its packages (`fetch/conda/prefix.rs`), in the order of the lock, a later package's file replacing an earlier one's. Every file of a package but its `info/` is hard-linked from the Package object (`Fs::hard_link`), else copied when the filesystem refuses the link; links stay links and empty directories are made. A file that embeds the build prefix (`info/paths.json`, else `info/has_prefix`) is copied and rewritten to the prefix's final path, `$GRIPSACK_HOME/store/DIGEST`, which is known beforehand because the digest is over the inputs (`fetch/conda/relocate.rs`): in a text file every occurrence; in a binary file each C string that holds the placeholder, padded with NUL so no offset moves, and a prefix longer than the placeholder is `E0307`. A `noarch: python` package (`info/link.json`) puts `site-packages/` under `lib/pythonX.Y/site-packages/` for the solve's `python`, `python-scripts/` under `bin/`, and gets a script in `bin/` for each entry point.
3. The prefix records its packages in `conda-meta/gripsack-packages`, one line `ARCHIVE TREE` per package: the archive digest and, for a package this build made, its tree digest, else `-`. This is what refers to a Package object, and where `gc` reads which packages a prefix holds (#507).
4. The prefix is sealed and published like any object (`object::publish_prefix`). Two tools that share packages share their bytes: a shared file is one inode in each prefix and in the package (`STORE-9`), and a second tool costs only what it does not share.
5. Shared files are safe because objects are read-only. A tool that writes beside its own files, as Python does with its bytecode cache, is refused by the filesystem and goes on without. Root is not refused: a home that runs as root sets `PYTHONPYCACHEPREFIX` in `[env]`. `doctor --store` finds a package of the prefix that was written to; a file the prefix itself holds (a relocated script, `conda-meta/`) has no recorded tree to compare with in 1.0.

### Conditional reuse of a Package file barrier

[D-0099](decisions.md) applies to **regular files of a newly staged Conda Prefix only**. Production admission is **off everywhere**, including local ext4: today's adapter performs full sealing. This contract adds no flag, variable, persisted provenance, format change or new marker. A future enablement is a separate change after mount-rule review, not a result of running a benchmark.

The pure decision skips a regular file's own sync **iff** (a) the adapter admits this particular build on the held mount and (b) the final regular file is an unchanged, same-inode hard link from a durably sealed published Package, already in its exact final mode. The source barrier must follow the last content and mode writes. Record source object identity only after successful `hard_link`; compare `(filesystem, inode)` against the **opened final file** in this build under the store guard. The source's lasting name prevents inode reuse. Don't infer provenance from the destination path, matching bytes/mode, link count, timestamps or a failed link. If a later package or generator replaces a name it gets no credit from the old occupant. Never chmod an exempt alias. Needing a different mode/content requires a private inode before changing it. Post-seal metadata edits invalidate the witness; the link's own link-count/ctime bookkeeping is covered by the admitted directory transaction, not a promise to preserve timestamps.

New/rewritten bytes, copies including link failure, generated entry points and `conda-meta/gripsack-packages`, and unproved or metadata-changed files all require final mode **then** `sync_file`. Seal the **final** tree after validation and hashing, walk all directories in postorder, and include empty directories. Every child must have its final `0555` and successful `sync_dir` before its parent's last sync. The root, even if empty, gets a final pre-rename sync at `0700`. Only a successful complete plan can construct `Sealed`. The rename, `sync_dir(store/)`, root `0555`, root `sync_dir`, race/`present` recovery and barriers before durable generation references remain as above. A failed prerequisite stops before publication; `pending` and `current` are never prefix markers. The full-seal path remains the reference, including on mount uncertainty. An actual sync error is a failure, not elision.

## Download mirrors

A mirror is another place to get the same bytes. In the home workspace, `[mirrors]` and `[environments.NAME.mirrors]` hold rewrites of URL prefixes, `"https://github.com/" = "https://mirror.corp.example/github/"`, folded by layer ([machines.md](machines.md)). They say where a machine fetches from, never what it fetches.

| | Rule |
|---|---|
| What is rewritten | Every `https` URL requested to lock or to fetch a tool: release lists and assets, redirect targets (the adapter routes each by the rules the first URL went through, then decides its token, [#566](https://github.com/gripsack-dev/gripsack/issues/566)), Conda channels and packages (the helper receives them already rewritten), `git:` and `url:` sources. `self-update` is not |
| Which rule | The one with the longest `from` that starts the URL. `from` and `to` are `https` prefixes that end in `/`, so a match ends at a path boundary. A URL is rewritten once and the result is not matched again. No match: the URL as it is |
| Which rules | Those of the home's current generation, for every workspace on the machine. `plan` and `apply` use those of the environment they apply. A project's file holds none (`W0130`): the machine's owner chooses the route, not a clone |
| What is checked | What the lock names. The download's SHA-256 and the tree digest are compared with the lock exactly as without a mirror (`E0301`, `E0302`), and the diagnostic names the rule, as `E0305` does for a request that failed. There is no fallback to the upstream URL |
| What is recorded | Nothing. The lock holds the upstream URL, composed from the declaration and never taken from a response, so a lock made behind a mirror equals one made without |
| Locking behind a mirror | Works when the mirror also serves what locking reads: the release list, the channel index. Otherwise `E0305` names the rule and says to lock where upstream is reachable and to use `--locked` here. A digest first recorded behind a mirror is the mirror's word; the first machine that fetches from upstream checks it |
| Not a mirror | A server with other bytes, such as packages rebuilt in-house. That is another tool: its own `url:` line, or a `conda:` line with its own `channels`, in that layer, with its own pin |

A mirror's certificate is verified like any other. Credentials are not written in the file (`E0110`), and a mirror never receives a token.

## Credentials and the network's settings

Gripsack reads these from its own environment when a command starts, and from nowhere else: not from `gripsack.toml`, `[env]`, the lock or the state directory.

| Variable | Reaches |
|---|---|
| `GH_TOKEN`, else `GITHUB_TOKEN` | A request whose URL starts with `https://api.github.com/` |
| `GH_ENTERPRISE_TOKEN`, else `GITHUB_ENTERPRISE_TOKEN`, with `GH_HOST` | A request whose URL starts with `https://HOST/api/v3/`, HOST being the value of `GH_HOST`. A tool whose `host` is another name gets no token: the file names a host, and only the machine's owner says which host a token is for |
| `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and their lower-case spellings | Every request of `Net`; `git`; the Conda helper; [home hooks](deploy.md#hooks) |
| `SSL_CERT_FILE`, `SSL_CERT_DIR` | The same four. They stand in for Gripsack's system trust store, which is used without them. `Net` also trusts the bundled Mozilla roots; `git` gets them again as `GIT_SSL_CAINFO` and `GIT_SSL_CAPATH`, the names it reads. Hooks receive the original names |

- **Where a token goes** is `mirror::bearer` over the URL about to be requested, after the mirror rewrite and again for every redirect: the token whose prefix starts the URL, else none. A redirect is asked with the index the first request had, so it can lose the token and never gain one. A token therefore travels over `https`, to its own API and nowhere else: not to an asset host, a redirect target, a mirror, a Conda channel, a `url:` or `git:` source, `git`, the helper or a hook.
- **What uses it.** Release lists, and the asset of a tool with `host`, which is requested from that host's API ([lock.md](lock.md)). An asset on github.com is fetched from its `url` without a token, so a private repository on github.com is not a source in 1.0.0.
- **Where a token is not.** The engine never holds one. `Host` does not admit the variables; `Net` says which prefixes it has a token for and takes the index `bearer` returned; the adapter adds the header. A failed request names the variable that supplied a token, never its value. One for a tool with `host` that carried no token (a private host then answers 401 or 404) is `E0305` with a help line that says so and what to set: `no token was sent: GH_HOST is unset; set GH_HOST=ghe.corp.example and GH_ENTERPRISE_TOKEN`. It gives the value of `GH_HOST` when that names another host, and names `GH_ENTERPRISE_TOKEN` alone when only the token is missing; `Net` reports which host `GH_HOST` names and whether a token is set for it (`NET-6`). A `GH_HOST` that is not a bare host name is said to be none and is not repeated, since it may be a URL with a password. The line is given when the server answered with an error status: a request that got no answer says nothing about a token.
- **When GitHub answers 401 or 403**, including during `grip apply`, the diagnostic reports the request that received that response, after redirects and mirror routing. It says `the token from VAR was refused` or `no token was sent`, with the variables for that API host. A token for the public API is never suggested as an Enterprise credential. A hop outside the API carries no GitHub token.
- **A proxy** is an `http://` URL, with a user and a password when it asks for them. It is only ever asked to `CONNECT`: every request goes through a tunnel to its origin and is written inside it as to the origin, with the origin form of its target. The proxy sees host names and no header of a request. A value that is not such a URL is refused, never skipped.
- **A proxy that re-signs TLS** works when its authority is in the system's trust store or in `SSL_CERT_FILE`: the release list, the download, the Conda solve and the `git` checkout verify against the same roots. Variables of other tools, such as `NODE_EXTRA_CA_CERTS`, are not read.

When responses overlap, a cooldown for the response host can only grow. A reset with no usable deadline takes precedence over a finite reset. Between two finite resets the later deadline takes precedence. A response that exhausts the quota (including a successful response with a remaining count of zero) records a cooldown as soon as its headers arrive. Existing request deadlines bound access to the shared state. In-flight requests may finish. Only the responding host is cooled.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `STORE-16` | At every kill and power-loss cut of re-admission, the deployed name denotes either the whole original tree or the whole verified replacement. A completed exchange is durable, recovery sweeping cannot damage its tree, and GC cannot acquire the store lock during the swap | test | `crates/gripsack-engine/tests/repair_crash.rs::every_repair_cut_keeps_the_deployed_name` |
| `STORE-17` | A part whose bytes do not match its `sha256` is refused before it is unpacked, and no object of the tool is published | test | `crates/gripsack-engine/tests/fetch.rs::part_with_wrong_bytes_is_refused` |
| `STORE-18` | A crash at any step of assembling parts leaves no object under the tree's name, and the next fetch publishes the whole tree | test | `crates/gripsack-engine/tests/store_crash.rs::parts_assembly_crash` |
| `STORE-19` | Under every power loss of a tree staged beside `private/` and published to `store/`, the sweep recovery runs leaves every object of the store whole: a `.staged-N` name that is still an object's inode is left, not removed through | test | `crates/gripsack-engine/tests/store_crash.rs::a_tree_staged_beside_another_area_survives_the_sweep` |
| `STORE-20` | A home object is reused without being staged exactly when an object of the wanted area is held under the wanted tree digest; an object of the other area, or under another digest, is staged | lean | `Gripsack.Kernel.Admission.decide_spec` |
| `STORE-15` | For a corrupt deployed tree the swap decision is Exchange exactly when the staged candidate exists and its tree digest equals the expected digest. A missing candidate or a digest mismatch cannot authorize exchange | lean | `Gripsack.Kernel.Repair.decide_spec` |
| `STORE-1` | An object is visible under `store/D` only after its bytes were hashed to `D` in this process, or for a prefix, built from packages that were | type | `publish` takes a `Sealed<K>`, which only `seal` builds |
| `STORE-2` | No API opens a store object for writing or removes one, except `gc::sweep` | type | `ObjectRef` exposes `FsRead` only |
| `STORE-3` | Unpacking cannot create or change anything outside its staging directory, for any archive | type | Every write goes through one directory capability; names are single components (`port::Name`) |
| `STORE-4` | Unpacking any byte sequence returns, within the entry and size bounds, without panicking | test | `fuzz/fuzz_targets/archive.rs`, `crates/gripsack-engine/src/fetch/unpack/tests.rs::garbage_returns_an_error_or_a_payload` |
| `STORE-5` | Killed or powered off at any step, the store holds only complete objects whose digest matches, and the next fetch of the digest leaves the object with its root `0555` | test | `crates/gripsack-engine/tests/store_crash.rs::every_cut` |
| `STORE-6` | Two concurrent fetches of one digest leave one correct object and no error | test | `crates/gripsack-engine/tests/store_race.rs::same_digest` |
| `STORE-7` | The tree digest changes with any name, any kind (file, executable file, link, empty directory), any content and any link target, and with nothing else: not with entry order, times, owners or other permission bits | test | `crates/gripsack-engine/tests/tree_digest.rs::properties` |
| `STORE-8` | A download whose digest differs from the lock is never unpacked | test | `crates/gripsack-engine/tests/fetch.rs::mismatch_stops`; with the helper as the downloader, `crates/gripsack-engine/tests/conda.rs::a_download_with_other_bytes_is_never_extracted` |
| `STORE-9` | Two Conda tools with a common package store that package's files once | test | `e2e/test_conda_dedup.py::shared_package`; over the fakes, `crates/gripsack-engine/tests/conda_tool.rs::two_tools_that_share_a_package_store_its_files_once` |
| `STORE-10` | Every file of a published object is `0444` or `0555` by its kind and every directory `0555`, the root from when `publish` or `present` returns, under any umask and whatever the archive or the workspace file had; its kind is executable exactly when the source had any execute bit, so sources at `0644`, `0664` and `0600` with equal bytes are one object; a file deployed from the workspace is `store/DIGEST/NAME` with the final component of its destination | test | `crates/gripsack-host/tests/conformance.rs::store_modes_and_names` |
| `STORE-11` | Under any umask, `$GRIPSACK_HOME`, `store/`, `generations/`, each `generations/N/` and its `home/`, `root/` and `bin/` trees are created `0711`, every other directory of the state directory `0700` and every file outside an object `0600`. The mode of an existing `$GRIPSACK_HOME` is never changed. `$GRIPSACK_HOME`, `store/` or `generations/` writable by group or others, or a `0700` directory that gives them any bit, is refused (`E0509`) and nothing is read | test | `crates/gripsack-host/tests/conformance.rs::state_modes` |
| `PRIV-1` | Through a `$GRIPSACK_HOME` of mode `0711` another user reads every deployed link and runs every linked command, and can open nothing else: no source of a copy, content of a block, displaced file, hook script, session file, manifest, root or lock. Through one of mode `0700` they open nothing | test | `e2e/test_modes.py::another_user_reads_links_only` |
| `PRIV-2` | `area` is `Shared` exactly for `Link`. `store/` is filled only from the lock and from the workspace: the driver publishes an entry's object under the root `area` gives, and whatever it read from a destination (`Keep`, a take-over at stage) under `private/`. After applies, take-overs and rollbacks in every mode, `store/` holds only tools and the objects of link entries | lean | `Gripsack.Kernel.Deploy.area_shared_iff_link`; the driver in `crates/gripsack-engine/tests/deploy.rs::private_objects_stay_private` |
| `MIR-1` | `choose` returns a rule whose `from` starts the URL, no other such rule has a longer `from`, and the choice does not depend on the order of the rules | lean | `Gripsack.Kernel.Mirror.choose_longest`, `Gripsack.Kernel.Mirror.choose_order_free` |
| `MIR-2` | `rewrite` returns the URL unchanged when no rule matches, and otherwise the chosen `to` followed by the rest of the URL, byte for byte | lean | `Gripsack.Kernel.Mirror.rewrite_identity`, `Gripsack.Kernel.Mirror.rewrite_keeps_rest` |
| `MIR-3` | The digest a download is checked against is the one the lock gives for the upstream URL, whatever the rules are | lean | `Gripsack.Kernel.Mirror.route_keeps_digest` |
| `MIR-4` | A locked object is downloaded only through a `Fetch` that `route` built from its `LockedTool`; a rule has no field that could carry a digest | type | `download(&Fetch, …)`; `Mirrors` holds prefixes only |
| `MIR-5` | With a mirror that serves the same bytes, the store and the lock equal those of a run without it and no request goes to a host a rule covers; with one that serves other bytes, nothing is unpacked or published | test | `e2e/test_mirrors.py::same_bytes_or_refused`, `e2e/test_mirrors.py::a_redirect_goes_through_the_mirror` |
| `NET-1` | `bearer` returns a token's index only when that token's prefix starts the URL, and none when no prefix does | lean | `Gripsack.Kernel.Mirror.bearer_only_under_prefix`, `Gripsack.Kernel.Mirror.sent_never_gains` |
| `NET-2` | With both tokens set, the only requests that carry an `Authorization` header are those to `https://api.github.com/` and to `https://HOST/api/v3/` of `GH_HOST`: no asset host, redirect target, mirror, channel, `url:` or `git:` source receives one, and neither do `git` and the helper | test | `e2e/test_credentials.py::token_reaches_only_its_api`; the adapter alone in `crates/gripsack-host/tests/net.rs::a_token_reaches_only_its_own_api_also_across_redirects` |
| `NET-3` | The engine, the manifest crate and the CLI cannot hold a token | type | `Host` admits neither token names as machine settings nor as [hook inputs](deploy.md#hooks); `NetSettings` admits the proxy and certificate variables only; `Net` takes the index of a token, never a header |
| `NET-4` | A token's value is in no file Gripsack writes and in no output, also when the request fails | test | `e2e/test_credentials.py::canary_is_never_written`; the adapter's output in `crates/gripsack-host/tests/net.rs::a_failed_request_and_the_adapter_itself_print_no_token` |
| `NET-5` | Behind a proxy that re-signs TLS with an authority found only in the system's trust store or in `SSL_CERT_FILE`, the release list, the download, the Conda solve and download and the `git` checkout succeed; without the authority each fails and names the certificate | test | `e2e/test_proxy.py::intercepting_proxy`; `Net` alone in `crates/gripsack-host/tests/net.rs`, against a loopback proxy and an authority of its own |
| `NET-6` | A refused GitHub API request names the variable whose token that hop actually carried, never the token; an anonymous 401/403 says what to set for that API. For an Enterprise tool it explains an unset, unusable or different `GH_HOST`. Lock, sync and apply report `E0305` and retain the help | test | `e2e/test_credentials.py::no_token_is_said`, `e2e/test_credentials.py::apply_reports_the_refused_request` |
| `STORE-12` | A solved package with scripts is silent only for a transitive dependency known unchanged; a changed pin with unexamined scripts requires comparison for a dependency, never for a named package | lean | `Gripsack.Kernel.ScriptNotice.decide_spec` |
| `STORE-13` | A regular file skips its own sync exactly for an admitted sealed alias | lean | `Gripsack.Kernel.Prefix.skip_iff` |
| `STORE-14` | The prefix plan on the final tree emits all required file barriers, then closes every directory in postorder (including empty children), then syncs the root and publishes last | lean | `Gripsack.Kernel.Prefix.files_spec`, `Gripsack.Kernel.Prefix.directories_spec`, `Gripsack.Kernel.Prefix.plan_spec` |
| `NET-7` | Overlapping rate-limit observations never shorten the host's cooldown. An unknown deadline prevents requests for the rest of the command | lean | `Gripsack.Kernel.Cooldown.replace_spec` |

Relies on A1 (publish), A2 (seal), A4 (names), A5 (nobody else writes the store).

## Errors

`E0301` download digest mismatch · `E0302` tree digest mismatch · `E0303` archive entry escapes its root · `E0304` archive exceeds a limit · `E0305` download failed (status, timeout, size) · `E0306` unsupported archive format · `E0307` the Conda helper failed · `W0308` a Conda package carries an activation or post-link script, which is not run · `E0601` a store object does not match its digest (`doctor --store`).

## Design

- **Content addressing with publish-by-rename** (Git, Nix): immutability makes concurrency and crash safety trivial, and removes the need for a store lock on the write side.
- **Typestate for staging**: `Staged`, `Sealed` and a published digest are three types, so an unverified directory cannot be published.
- **The root is sealed after it has its name**: an ordinary user cannot move a directory it may not write, so the root's `0555` is the last step of publishing and `present` repeats it after a crash. See D-0049.
- **Capability-scoped unpacking**: path traversal is prevented by what the unpacker can name, not by checking strings.
- **A mirror changes the route, never the content**: the rewrite is a kernel function and the expected digest never passes through it. See D-0021.
- **Input-addressed prefixes**: the one object whose content depends on its own path is named by its inputs. See D-0007.
- **No hard link in the port**: an archive's hard link is unpacked as a copy, so `STORE-3` argues about one way to create a file. See D-0024.
- **One identity for a file, in the form of a Nix archive**: name, kind, executable bit, target and content, computed by one function for the store and for `$HOME`. See D-0030, and D-0037 for the private bit beside it.
- **A token is bound to an API prefix by the machine, not by the file**, and the choice is a kernel function. See D-0028.
- **A helper that cannot write the store**: it solves and downloads, and every byte it hands back is hashed again. See D-0025.
