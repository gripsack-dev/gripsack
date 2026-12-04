# Fetch and store

## Purpose

Bring bytes named by the lock into `$GRIPSACK_HOME/store` and prove on the way in that they are the bytes the lock names. After that an object never changes, so everything else can refer to it by digest alone.

## Code

`gripsack-engine`: `store/object.rs` (digests, publish), `store/tree.rs` (tree digest), `fetch/download.rs`, `fetch/unpack.rs` (tar, zip, bare), `fetch/elf.rs`, `fetch/conda.rs`, `fetch/git.rs`. Adapters: `gripsack-host::{fs, net}`.

## Interface

```rust
pub enum Object { Blob, Tree, Package, Prefix }                 // what a digest names
pub struct Staged<K> { /* a private directory or file under staging/, not yet visible */ }
pub struct Sealed<K> { /* a Staged whose digest has been computed; only `seal` builds one */ }

pub fn fetch_tool(tool: &LockedTool, caps: &FetchCaps) -> Result<TreeDigest, Report>;   // no-op when present
pub fn put_blob(bytes: &[u8], fs: &impl Fs) -> Result<Sha256, Report>;                  // file contents, displaced files
pub fn seal<K>(staged: Staged<K>, fs: &impl Fs) -> Result<Sealed<K>, Report>;           // hashes, clears write bits, syncs
pub fn publish<K>(sealed: Sealed<K>, fs: &impl Fs) -> Result<Sha256, Report>;
pub fn open(digest: &Sha256, fs: &impl FsRead) -> Result<ObjectRef, Report>;            // read-only handle
pub fn verify(digest: &Sha256, fs: &impl FsRead) -> Result<Verdict, Report>;            // doctor --store
```

## Layout

`store/HEX64` is one object. Its kind is known from what refers to it, never guessed from its shape.

| Kind | Is | Named by | Verified by |
|---|---|---|---|
| Blob | A regular file | SHA-256 of its bytes | Re-hash |
| Tree | A directory: an unpacked tool | The tree digest below (`tree` in the lock) | Re-hash |
| Package | A directory: one extracted Conda archive | SHA-256 of the archive (`sha256` in the lock's `packages`) | The archive digest at extraction; its tree digest is recorded beside it |
| Prefix | A directory: one tool's Conda environment | SHA-256 over the sorted package digests of the solve, with a domain tag | Rebuilding it from its packages |

**Tree digest.** SHA-256 over the entries in byte order of their paths; each entry is a kind byte (`f`, `x`, `l`), the path length and path, and then the SHA-256 of the contents (`f` plain, `x` executable) or the link target's length and bytes (`l`). Directories are implied by paths; empty directories, other mode bits, owners and times are not part of it. The stream starts with the domain tag `gripsack-tree-v1\0`, so a tree digest cannot equal a blob digest by construction of the input.

## Protocol

```text
download ─► hash while streaming ─► compare with lock ─► unpack into staging ─► tree digest ─► compare with lock ─► sync ─► rename_noreplace into store
```

| Step | Rule |
|---|---|
| Download | HTTPS only, through `Net`, bounded in bytes and time by `GRIPSACK_*` limits. The body goes to `staging/` |
| Verify | The SHA-256 must equal the lock's `sha256` (`E0301`). When locking there is no expected value yet: the digest is recorded, and compared with the release API's when it has one |
| Unpack | Into a fresh directory capability under `staging/`. Entries are created by name relative to that capability: an absolute path, a `..`, or a link that leaves the tree is `E0303` and aborts. Devices, FIFOs, setuid and setgid bits are dropped. Entry count and total size are bounded (`E0304`) |
| Strip | `strip` from the lock (or from `tree::strip` when locking) is applied while unpacking |
| Seal | Compute the tree digest; when the lock has one they must be equal (`E0302`). Clear write bits. `sync_file` each file, `sync_dir` each directory |
| Publish | `rename_noreplace(staging/X, store/DIGEST)`. `AlreadyExists` means someone else published the same object: discard the staged copy |

A crash leaves only `staging/` entries, which the next `gc` removes. Nothing under `store/` is ever opened for writing.

## Conda

The helper solves and downloads; Gripsack owns the store.

1. Each archive of the solve is verified against the lock and extracted once into a **Package** object.
2. A tool's **Prefix** is built in `staging/` from its packages: files are reflinked, else hard-linked, else copied. A file that embeds the build prefix is always copied and rewritten to the prefix's final path, `store/DIGEST`, which is known beforehand because the digest is over the inputs.
3. The prefix is published like any object. Two tools that share packages share their bytes; a second tool costs only what it does not share (#495).
4. Shared files are safe because objects are read-only and tools are run with bytecode caches pointed elsewhere.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `STORE-1` | An object is visible under `store/D` only after its bytes were hashed to `D` in this process, or for a prefix, built from packages that were | type | `publish` takes a `Sealed<K>`, which only `seal` builds |
| `STORE-2` | No API opens a store object for writing or removes one, except `gc::sweep` | type | `ObjectRef` exposes `FsRead` only |
| `STORE-3` | Unpacking cannot create or change anything outside its staging directory, for any archive | type | Every write goes through one directory capability; names are single components (`port::Name`) |
| `STORE-4` | Unpacking any byte sequence returns, within the entry and size bounds, without panicking | test | `fuzz/fuzz_targets/archive.rs`, `crates/gripsack-engine/tests/unpack.rs::hostile_archives` |
| `STORE-5` | Killed or powered off at any step, the store holds only complete objects whose digest matches | test | `crates/gripsack-engine/tests/store_crash.rs::every_cut` |
| `STORE-6` | Two concurrent fetches of one digest leave one correct object and no error | test | `crates/gripsack-engine/tests/store_race.rs::same_digest` |
| `STORE-7` | The tree digest ignores entry order, times, owners and non-executable mode bits, and changes with any path, content, executable bit or link target | test | `crates/gripsack-engine/tests/tree_digest.rs::properties` |
| `STORE-8` | A download whose digest differs from the lock is never unpacked | test | `crates/gripsack-engine/tests/fetch.rs::mismatch_stops` |
| `STORE-9` | Two Conda tools with a common package store that package's files once | test | `e2e/test_conda_dedup.py::shared_package` |

Relies on A1 (publish), A2 (seal), A4 (names), A5 (nobody else writes the store).

## Errors

`E0301` download digest mismatch · `E0302` tree digest mismatch · `E0303` archive entry escapes its root · `E0304` archive exceeds a limit · `E0305` download failed (status, timeout, size) · `E0306` unsupported archive format · `E0307` the Conda helper failed · `E0601` a store object does not match its digest (`doctor --store`).

## Design

- **Content addressing with publish-by-rename** (Git, Nix): immutability makes concurrency and crash safety trivial, and removes the need for a store lock on the write side.
- **Typestate for staging**: `Staged`, `Sealed` and a published digest are three types, so an unverified directory cannot be published.
- **Capability-scoped unpacking**: path traversal is prevented by what the unpacker can name, not by checking strings.
- **Input-addressed prefixes**: the one object whose content depends on its own path is named by its inputs. See D-0007.
