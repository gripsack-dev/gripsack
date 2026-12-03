# Static frontend candidate examples

These are **proposal fixtures**, tracked by [#456](https://github.com/gripsack-dev/gripsack/issues/456)
and the [draft RFC](../../../docs/rfcs/2026-12-03-static-frontend-candidates.md).
The released TypeScript/IR10 frontend does not read these manifests. Nothing in
this directory installs tools, changes home files or introduces a production
parser. `schema_version = 0` identifies this illustrative model, not IR0 or a
reserved future product version.

The candidates are [TOML authoring #459](https://github.com/gripsack-dev/gripsack/issues/459),
[strict JSON reference #460](https://github.com/gripsack-dev/gripsack/issues/460),
and [offline CUE compilation #461](https://github.com/gripsack-dev/gripsack/issues/461).
They must feed one semantic admission boundary. Their comparison is not a plan
to maintain three independent product frontends.

## Start with the project

Read [project.toml](project.toml). It declares one frozen Pixi source, exposes its
`rg` command, and reuses the source in two process environments. `dev` contributes
`EDITOR=vi`; `ci` contributes `CI=1`. There is no home deployment section. Selecting
either environment would prepare its tools and run a process without installing
home files or creating a personal deployment.

The corresponding [project.json](project.json) has exactly the same parsed
values. JSON is the reference data shape and a possible interchange format for
external generators. Formatting, comments, table order and source locations are
not semantic differences. This does **not** make raw JSON serialization the
production artifact identity algorithm.

| Field | Meaning in this candidate |
|---|---|
| `schema_version` | Exact illustrative schema version; unknown versions fail. |
| `sources.search.kind = "pixi_lock"` | Import and retain a frozen native source using Gripsack's existing admission/materialization boundary. |
| `manifest`, `lock` | Explicit captured files, relative to the directory containing the selected manifest. They are not arbitrary host reads. |
| `environment = "default"` on the source | Select the environment already described by the external Pixi lock. No new solve is requested by this manifest. |
| `commands = { rg = "bin/rg" }` | Name the command exposed from the admitted source payload. The path is payload relative; no shell is evaluated. |
| `environments.*.sources` | Explicit source references. Unknown references and conflicting exported command names must fail semantic admission. |
| `variables` | Literal process environment contributions, subject to the core's environment-variable admission policy. Omission means an empty map. No shell or `${...}` interpolation occurs. |

The explicit `rg = "bin/rg"` map is a teaching/control choice for this comparison,
not a decision that all users must repeat provider layout details. The final
API may let authors select known commands and have update record their admitted
paths, with explicit overrides. That ergonomic decision and #320's locked
target/layout inference remain part of the candidate evaluation. Exposure is
still explicit; discovering an executable file does not authorize exposing it.

The Pixi inputs are copied byte for byte from the existing
[Pixi import example](../../workspaces/08-pixi-import/). They are finite fixture
inputs, not a newly resolved environment or evidence that the packages were
downloaded. The existing lock's upstream archive metadata must still be admitted
by the native materializer. Keeping a coherent Pixi environment as one source
does not mean individual dependencies can be resolved independently.

## Add optional personal deployment

[personal.toml](personal.toml) and [personal.json](personal.json) contain the same
project graph plus an explicit `home` section:

```toml
[home]
environment = "dev"
commands = ["rg"]
bin_directory = { base = "home", path = ".local/bin" }

[[home.files]]
source = "dotfiles/gitconfig"
destination = { base = "home", path = ".gitconfig" }
ownership = "tracked_copy"
```

The intended personal apply exposes only `rg` in the specified directory and
manages one file using the existing tracked-copy ownership/drift contract. It
must refuse foreign destinations unless separately adopted, and preserve
detected user drift. Declaring `home` does not authorize writes during parsing,
preview, or a project-only launch. This candidate does not redesign adoption,
recovery, rollback or retained state.

The file source is manifest relative. A destination is a typed home-relative
path, resolved using the core's selected user identity. `~` and `$HOME` are not
expanded. Absolute paths, empty components, `.`/`..`, backslashes and control
characters are outside this example path grammar. Lexical validation alone
does not stop a host symlink or a concurrent filesystem change; capability
relative capture and mutation must still enforce the host boundary.

The illustrative schema covers these two paired cases, not every existing
workspace. It currently requires a source and environment. Files-only personal
configuration must remain a supported use case in the eventual model; it must
not need an artificial tool source. That case belongs in the candidate
migration corpus before a format is selected.

## Host facts and inferred fields

[host-input.example.json](host-input.example.json) is a separate example of
core-supplied facts: Linux and x86_64. It is **not** a user-authoritative manifest,
a host detector or a supported override flag. WSL uses the Linux path; no other
platform is added. Missing or unknown required facts must fail admission.
Provider-specific ABI/runtime checks remain in the native admission path;
these two fields alone do not establish executable compatibility.

The author does not repeat `target`, `layout`, `archiveRoot`, helper identities,
archive checksums or installed-prefix identities. Existing frozen source pins
and future update-time inference establish the applicable values and record
them in the lock/receipts. This example does not implement that inference.
Home-directory location is used for deployment, not to re-key an unrelated
retained package. No hostname, wall-clock time, arbitrary environment lookup or
filesystem-existence probe is consumed by this example.

## Retained source versus delegated Pixi

The `pixi_lock` source above asks Gripsack to own an admitted retained realization.
A different integration could ask an installed Pixi to activate its own prefix.
For example, the current upstream CLI documents:

```sh
pixi shell-hook --manifest-path ./inputs/pixi.toml --environment default --locked --json
```

This command is shown for comparison and was **not run**. Pixi's
[shell-hook documentation](https://pixi.prefix.dev/latest/reference/cli/pixi/shell-hook/)
describes JSON environment output and the locked installation check. Invoking
it can install/update the external prefix and evaluate activation; it is not a
read-only static parse. A future adapter would need an explicit effect boundary
and an admitted executable identity. The external prefix, activation logic and
continued availability belong to Pixi. Merely recording the returned variables
does not give Gripsack an immutable retained source, a portable closure or an
offline reproduction guarantee. This directory deliberately has no
`kind = "external"` variant that conflates these contracts.

## CUE sketch

[project.cue](project.cue) illustrates reusing a value and explicitly exporting
the project manifest:

```sh
cue export project.cue -e manifest --out json
```

CUE was not installed in the authoring environment, so this sketch has **not**
been executed or checked for output equality. It contains no imports, file
embedding, workflow commands or host-variable injection. The challenger must
eventually pin its compiler and input closure, run this export explicitly, and
pass the resulting JSON through the same Rust admission as TOML. It must not
teach ordinary `apply` to run a hidden generator. CUE constraints are useful
author feedback, not a replacement for core admission.

## Parse and compare the two static forms

Python 3.11 or later can parse the TOML 1.0-compatible fixtures and compare them
with strict JSON without invoking Gripsack. From this directory:

```sh
python3 - <<'PY'
from pathlib import Path
import json
import tomllib

def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result

def reject_constant(value):
    raise ValueError(f"non-JSON constant: {value}")

for name in ("project", "personal"):
    toml = tomllib.loads(Path(f"{name}.toml").read_text())
    reference = json.loads(
        Path(f"{name}.json").read_text(),
        object_pairs_hook=unique_object,
        parse_constant=reject_constant,
    )
    assert toml == reference, name
    print(f"{name}: parsed values agree")
PY
```

[manifest.schema.json](manifest.schema.json) additionally describes the closed
structural shape using JSON Schema 2020-12. It does not implement reference
resolution, destination collision detection, fact admission, capture, hashes,
permissions, source maps or execution. A parser must reject duplicate keys
before converting input into maps; a schema cannot recover duplicates already
discarded by a permissive parser. Exact integer token/type policy also belongs
at admission: JSON Schema treats a mathematically integral number as an integer,
whereas this candidate proposes accepting only integer tokens for its version.

### Shared negative and migration corpus

The three candidate issues must use these same cases. Some are structural
checks; others need the future pure production admission and real-binary flow.
The table is a test contract, not a claim that all cases are implemented here.

| Change or scenario | Required outcome |
|---|---|
| Repeat `schema_version` or a command key in raw input | Parser rejects, naming the duplicate location; no last-wins behaviour. |
| Add an unknown field, unsupported version, float/datetime or oversized integer | Closed admission rejects; no silent omission/coercion. |
| Use `../pixi.lock`, `/tmp/pixi.lock`, an empty component or escaping symlink | Lexical/host capture boundary refuses at the responsible stage. |
| Reference an absent source or expose a command absent from the selected environment | Semantic admission refuses with reference and declaration locations. |
| Two selected sources export `rg`, or two files target the same destination | Refuse ambiguity; no order-dependent precedence. |
| Missing/unsupported host fact | Refuse explicitly; never guess a target or fabricate a fact. |
| Reorder maps or add comments | Same normalized semantic intent; new source locations may be recorded. |
| Omit `variables` versus provide an empty map | Same environment intent. |
| Edit only `dotfiles/gitconfig` | File identity changes; unrelated source identity is unchanged. This needs production identity coverage. |
| Change a referenced Pixi lock | Invalidate the affected source and its environment dependents; never re-solve silently. |
| Existing TS uses probes, host templates, tasks or generated outputs | Inventory the dependency/effect; stay on the compatibility path until an explicit equivalent or intentional removal is accepted. |

### Checks performed for this draft

The TOML/JSON pairs were parsed, compared, and structurally validated with Python
3.12.16 and `jsonschema` 4.26.0. Focused malformed-input checks exercised duplicate
keys, unknown fields, unsupported versions and lexical path rejection. The Pixi
input copies were compared with their repository originals. No `grip`, CUE,
provider materialization, host deployment, Rust compilation, Aeneas extraction
or Lean proof was run for these documentation fixtures. These checks are not a
qualification of the proposed product behaviour or a performance measurement.
