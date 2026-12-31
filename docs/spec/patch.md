# Some keys of a file

## Purpose

`patch` owns the keys a manifest names in a JSON, TOML or INI file, and nothing else in it. The other keys are a program's: it may add, change and reorder them, and no such change is drift. Undo gives each owned key back what it had.

How a destination is observed, written and recorded is in [deploy.md](deploy.md): a patch is spliced into a user's file like a block, by the same command and the same read, change and exchange. This spec is what is spliced.

## Code

`gripsack-kernel`: `patch.rs` (each key decided). `gripsack-manifest`: `document/mod.rs` (a file as tables and leaves), `document/json.rs`, `document/toml.rs`, `document/ini.rs` (reading and changing the bytes of each format), `lower/patch.rs` (the entry of `[files]`). `gripsack-engine`: `deploy/keys.rs` (what a switch finds in a document and makes of it), `deploy/origins/patches.rs` (the ledger's keys), `deploy/stage/patch.rs` (stage, preview and rollback of one), `deploy/interpret/patch.rs` (what converge splices, and what gets a record).

## Interface

```rust
// gripsack-kernel::patch — values are digests; the engine has the texts
pub struct Cell { pub live: Option<Digest>, pub from: Option<Digest>, pub to: Option<Digest>, pub origin: Option<Digest> }
pub enum Reading { Met, Ours, Theirs }
pub fn wanted(cell: &Cell) -> Option<Digest>;
pub fn theirs(cell: &Cell) -> bool;
pub fn forsaken(cell: &Cell) -> Option<Digest>;
pub fn patched(cells: &[Cell]) -> Vec<Option<Digest>>;
pub fn reading(cells: &[Cell]) -> Reading;

// gripsack-manifest::document
pub enum Format { Json, Toml, Ini }
pub type KeyPath = Vec<String>;
pub fn read(format: Format, text: &str) -> Result<Tree, Fault>;
pub fn edited(format: Format, text: &str, changes: &[Change]) -> Result<String, Fault>;
pub fn keys(format: Format, text: &str) -> Result<Vec<(KeyPath, String)>, String>;   // a patch read from a file

// gripsack-engine::deploy::keys
pub struct View<'s> { pub from: Option<&'s Slot>, pub to: Option<&'s Slot> }
pub fn reading(bytes: Option<&[u8]>, view: View<'_>) -> Result<Reading, Fault>;
```

## The document

A document is tables of keys, and leaves. An array is a leaf: it is owned whole. A key is the list of names from the root, and a name with a dot in it is one name.

| Format | By extension | Read | A leaf |
|---|---|---|---|
| `json` | `.json`, `.jsonc` | JSON, with comments and a comma after a last member | any value but an object with members |
| `toml` | `.toml` | TOML 1.0 | any value but a table |
| `ini` | `.ini` | `key = value` lines under `[section]` lines, as in a Git config file; at most a section and a name | the text of the value |

`edited` changes the bytes of the keys it is given and no other. Comments, order, spacing and line ends stay, and a key that is added follows the style of its neighbours. Each format proposes texts; the result is read back, and only one that has exactly the change and nothing else is returned. Where none does, the answer is `NoPlace`. A key that is added and removed again leaves the bytes that were there.

## State and transitions

A key's cell has what the document holds (`live`), what the generation being left wrote (`from`), what the one being entered wants (`to`) and what was there before Gripsack (`origin`).

| `to` | `from` | `live` | After the switch |
|---|---|---|---|
| wanted | any | nothing, `to` or `from` | `to` |
| wanted | any | anything else (*theirs*) | `to`, with consent only |
| — | written | nothing or `from` | `origin` |
| — | written | anything else | `live`; `origin` gets a record (`unrestored`) when it is another value |
| — | — | any | `live` |

One more cell, which no generation owns, holds the digest of the document without the owned keys, so the theorems below speak of the whole document. The engine computes the next text, reads it and compares every cell with the kernel's answer before anything is written.

The keys that go are undone first, and the keys that come are written into the result. So a key may take the place of one above or below it.

**What converge sees.** A document where nothing is to do is a span that is met; one where only Gripsack's values give way is absent; one with a key that is *theirs* is a foreign object, whose digest is that of exactly those keys and values. Consent is for that digest: a value written after it was given is drift again.

**The ledger.** `origins` has, for each patched file, the keys Gripsack wrote with their values and what each had before (`patches.keys`), and those a switch now under way adds (`patches.coming`). When a switch is over, and every write durable, each file converge did not leave gets the keys of its entry; a file it left keeps those it had. A switch cut before that is converged again from the old ones. What `coming` says of a switch that never began is ignored. The generation being left is always read with the ledger's keys.

**Consent.** `--take-over` replaces the values that are *theirs*. The first one a key had is its origin. One that someone put there later is stored as a document of its own under `private/`, with a record (`taken-over`). A rollback replaces without asking only the values the generation replaced when it was made (`DEP-20`).

**Undo** leaves the file, also one Gripsack made and that is empty now: whether it is the program's by then cannot be told.

**In and out of `patch`.** A path does not go from another mode to `patch`, from `patch` to another mode, or from one format to another in one switch: `E0519`. Under a link, a copy or a block the file is Gripsack's or has its marks, so the owner of the other keys would change without anyone saying so. Two applies say it.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `PAT-1` | A change to a document changes the keys it names and no other key, and no other byte that is not of such a key; a key that comes and goes leaves the bytes that were there | test | `crates/gripsack-manifest/tests/document.rs::a_json_key_changes_and_the_comments_stay`, `crates/gripsack-manifest/tests/document.rs::a_toml_key_changes_and_the_comments_stay`, `crates/gripsack-manifest/tests/document.rs::an_ini_key_changes_and_the_rest_stays`, `crates/gripsack-manifest/tests/document.rs::a_key_that_comes_and_goes_leaves_the_bytes_as_they_were`, `crates/gripsack-manifest/tests/document.rs::any_run_of_changes_does_what_it_says_and_nothing_else` |
| `PAT-2` | A document that is malformed, names a key twice, or has no place for a key is refused, never rewritten | test | `crates/gripsack-manifest/tests/document.rs::a_document_that_cannot_be_read_or_changed_is_refused` |
| `DEP-69` | What no generation owns is not changed; what is owned is what the manifest says; a settled document is left as it is; two switches leave what the second alone would have; undo gives every key back what it had | lean | `Gripsack.Kernel.Patch.patch_preserves_complement`, `Gripsack.Kernel.Patch.patch_put_get`, `Gripsack.Kernel.Patch.patch_get_put`, `Gripsack.Kernel.Patch.patch_put_put`, `Gripsack.Kernel.Patch.patch_undo_exact` |
| `DEP-70` | Without consent only what Gripsack wrote gives way. What a key had before is forsaken exactly when the key goes and someone else's value stays in it | lean | `Gripsack.Kernel.Patch.theirs_spec`, `Gripsack.Kernel.Patch.forsaken_spec`, `Gripsack.Kernel.Patch.only_ours_gives_way`, `Gripsack.Kernel.Patch.reading_spec` |
| `DEP-71` | A program's keys are never lost or drift, whenever it writes them, and an owned key gets its origin back: through later values, a rollback, a taken-over edit and a switch cut anywhere | test | `crates/gripsack-engine/tests/patch.rs::a_patch_keeps_every_key_that_is_not_its_own`, `crates/gripsack-engine/tests/patch.rs::a_key_gives_back_what_it_had`, `crates/gripsack-engine/tests/patch.rs::a_key_someone_changed_is_drift_and_is_never_undone_over`, `crates/gripsack-engine/tests/patch.rs::a_key_that_is_gone_is_written_again`, `crates/gripsack-engine/tests/patch.rs::a_key_takes_the_place_of_one_above_or_below_it`, `crates/gripsack-engine/tests/patch.rs::a_key_that_went_is_forgotten`, `crates/gripsack-engine/tests/patch.rs::a_rollback_replaces_only_what_it_replaced_before`, `crates/gripsack-engine/tests/patch.rs::toml_and_ini_are_patched_the_same_way`, `crates/gripsack-engine/tests/patch.rs::a_program_that_writes_meanwhile_loses_nothing`, `crates/gripsack-engine/tests/patch.rs::a_new_value_survives_every_kill`, `crates/gripsack-engine/tests/patch.rs::a_new_value_survives_every_power_loss`, `crates/gripsack-engine/tests/patch.rs::a_key_that_goes_survives_every_kill`, `crates/gripsack-engine/tests/patch.rs::a_key_that_goes_survives_every_power_loss`, `e2e/test_file_patch.py::test_some_keys_of_a_settings_file` |
| `DEP-72` | A file that is no document of its format, a key with no place in it, a link or a directory in its place, and a path from or to another mode are refused before any write | test | `crates/gripsack-engine/tests/patch.rs::what_cannot_be_patched_is_refused_and_left`, `crates/gripsack-engine/tests/patch.rs::a_path_comes_to_a_patch_from_nothing_else`, `crates/gripsack-engine/tests/patch.rs::a_program_caught_half_way_is_left`, `e2e/test_file_patch.py::test_a_malformed_file_is_refused` |

## Errors

`E0519` the file cannot be patched: malformed, no place for a key, not a regular file, or a change of mode or format · `E0501` an owned key holds a value Gripsack did not write (names the keys) · `E0126` the patch file of the workspace holds no keys in its format · `E0102`, `E0103`, `E0106` the entry ([manifest.md](manifest.md)).

## Design

- **A lens with a proved complement.** The decisions are the five laws of `DEP-69`; the codecs only have to give and take bytes, and are held against the kernel's answer on every write. See D-0135.
- **One splice.** Blocks and keys share the read, change and exchange of `interpret/splice.rs`, and with it the proof that a concurrent edit is never lost (`T3`, `DEP-21`).
