---
rfc: "2026-12-03-static-frontend-candidates"
title: "Evaluate a static frontend with TOML, JSON and CUE candidates"
status: draft
implementation: not-started
authors:
  - ChatGPT
created: 2026-12-03
updated: 2026-12-03
issue: "https://github.com/gripsack-dev/gripsack/issues/456"
milestone: null
supersedes: []
superseded_by: []
blocked_on:
  - "Owner selection after the bounded candidate comparison"
  - "Reconcile the selected frontend with accepted #320 and #328"
---

# RFC: Evaluate a static frontend with TOML, JSON and CUE candidates

## Summary and motivation

Evaluate **TOML as the primary data-only authoring candidate**, strict JSON as
the reference/interchange representation, and CUE as an explicit offline
compiler challenger. They share one semantic model and one Rust admission
boundary. This proposal does not authorize three permanent frontends, a new
expression language, TypeScript retirement, or implementation of a runtime
parser before the owner selects and accepts the design.

The product direction is tracked by [#455](https://github.com/gripsack-dev/gripsack/issues/455).
The concrete question here is whether common personal and project environments
need an executable configuration program at all. A small static declaration
can expose tool sources, named process environments and optional personal file
deployment without exposing the engine's complete intermediate representation.
Writing the parser in Rust is separate from asking users to write Rust.

At baseline `c005e52ef26642fae8b5289609fffca5291b7ea7`, the
[Python/ripgrep example](../../typescript/README.md#packages-and-environments)
requires target, source, provider, package, environment and workspace
constructors. [Workspace construction](../../typescript/src/workspace/outputs.ts)
collects several globally named output kinds; the author must connect many of
them by strings. [#320](https://github.com/gripsack-dev/gripsack/issues/320)
already accepts a smaller TypeScript API and lock-bound inference. That is the
strongest baseline, not the current ceremony frozen forever.

The current CLI also [captures source roots](../../crates/gripsack-exec/src/source_bundle/mod.rs)
and [evaluates the frontend](../../crates/gripsack/src/commands/eval.rs) on normal
operations. Static data could remove that evaluator from the common path. It
would not remove archive verification, prefix preparation, source acquisition,
ownership checks or external effects. [#454](https://github.com/gripsack-dev/gripsack/issues/454)
and the [incremental preparation RFC](2026-12-03-incremental-preparation-and-reuse.md)
own those independent costs. No speedup is measured or promised by this draft.

## Observable behaviour

The [worked examples](../../examples/proposals/static-frontend/README.md) are
parseable proposal data, not syntax supported by the released `grip` binary.
The small project form is:

```toml
schema_version = 0

[sources.search]
kind = "pixi_lock"
manifest = "inputs/pixi.toml"
lock = "inputs/pixi.lock"
environment = "default"
commands = { rg = "bin/rg" }

[environments.dev]
sources = ["search"]
variables = { EDITOR = "vi" }
```

The complete fixture adds a `ci` environment sharing `search`, and a separate
personal fixture adds optional command/file deployment. Every TOML value has an
equivalent strict JSON representation. The illustrative schema has its own
version zero; it is not an assignment of IR11 or a future public schema number.

The intended experience is explicit selection of an environment, preparation
of the necessary frozen sources, then process launch. Home deployment is a
separate explicit operation. A project manifest without `home` cannot acquire
personal deployment authority. A manifest containing `home` still causes no
home writes during parsing, preview or project launch.

Unknown fields, invalid references, unsupported versions and ambiguous command
or destination ownership produce diagnostics at the actual authoring location.
There is no last-definition-wins rule, implicit shell interpolation, dynamic
include, secret lookup or automatic program generation. A manifest may be
machine generated, but ordinary operation consumes the selected data file;
it does not discover and execute a nearby generator.

### Real dotfiles migration evidence

The owner subsequently requested a conversion of the actual
[`tknawara/dotfiles` workspace at 8319bd8](https://github.com/tknawara/dotfiles/tree/8319bd8576aeecf94bb0a87216f3c055d2625261).
[Dotfiles PR #2](https://github.com/tknawara/dotfiles/pull/2) contains a complete
TOML candidate and exact extracted hook bodies. It covers 31 packages, 45
package-command mappings, two hooks, the `cpp` environment and a personal
profile with 50 file declarations. Fixed TypeScript helper/map expansion becomes
named data and finite declaration expansion; no imperative authoring fallback
was needed for this corpus.

The original TypeScript and an independent temporary TOML bridge were evaluated
through the actual SDK constructors/emitter at c005e52 under Node 24.22.3.
Both outputs passed IR10 JSON Schema and matched exactly after excluding only
`span` and `line_map` diagnostic provenance; array order and hook body bytes
were preserved. Workspace/capture/history settings also matched. The dotfiles
proposal README records the method, result and limits.

This strengthens the recommendation to implement TOML first. The corpus does
not require CUE or a Rust generator, so neither is a prerequisite for that work.
It does require more than the minimal example: native release/Git/Conda sources,
explicit host-runtime policy, managed blocks, trees, internal commands, an
absolute WSL destination and retained package references in runtime hooks.
The compatibility-oriented corpus and reduced illustrative schema are separate
prototypes; a production design must settle one schema explicitly rather than
guess between two version-zero shapes.

The comparison is one-fixture declaration evidence, not a proof of a new Rust
frontend, Rust semantic admission, Deno sandbox parity, lock migration, installed
payload validity or live apply. Existing locks and frontend/definition identity
checks still need a deliberate transition. Diagnostic source mapping must be
implemented for the new files. [#463](https://github.com/gripsack-dev/gripsack/issues/463)
tracks the static implementation and complete Deno-retirement inventory after
those proof and migration obligations are discharged.

## Proof obligations

**This documentation change adds no production decision or proof.** The entry
points below are proposed names for the future shipped Rust implementation,
not symbols that exist at the baseline. The selected design must bind each
obligation to the actual production function and its Aeneas translation before
effectful integration. A separately implemented Python normalizer or a
handwritten Lean model would not establish these properties.

Use small bounded data types in a proposed
`gripsack_kernel::static_manifest` decision boundary. Ring 3 parsers provide a
parsed value and a separate source map; ring 0 admits/normalizes semantic data
or returns structured errors. Parsing libraries and CUE compilation are not
part of the claimed proved kernel. The decoded input must preserve unknown
fields and declaration occurrences until they are rejected or admitted; a
last-wins map is not an adequate input to a uniqueness proof.

| Proposed production decision and input/output | Required Lean property over its Aeneas translation | Focused mutant |
|---|---|---|
| `admit(parsed, limits) -> Result<Manifest, Errors>` | Success implies the exact supported version, closed field set, bounded values, unique declarations and well-formed references; no ignored semantic field. | Drop a field/version check, coerce a float, or accept a repeated declaration. |
| `normalize(manifest) -> Intent` | Equal admitted semantic inputs produce equal intent; comment/span/irrelevant map-order changes do not alter intent; absent and explicit empty defaults agree where specified. | Include a source span in semantic encoding, drop a meaningful field, or give omission a different default. |
| `select(intent, request, facts) -> Result<SelectedIntent, Errors>` | Only explicitly selected roots and their declared references are selected; required facts are known and supported; project launch cannot create a home-write request. | Select `home` on every launch, guess an absent fact, or silently omit an unresolved reference. |
| `admit_exposures(selected) -> Result<Projection, Errors>` | Each exposed command has one selected source; conflicting command names and destination claims refuse independent of declaration order. | Use first/last match or forget an overlapping destination. |
| `lower(selected) -> AdmittedGraph` | Every dependency and authorized destination in the output is justified by admitted input and request; declared input/lock changes reach their dependent node descriptors; unrelated file declarations cannot alter an unrelated source descriptor. | Omit the lock dependency, inject an undeclared input, or mix whole-manifest bytes into every source descriptor. |
| Typed relative-path admission used by the above | Accepted components cannot lexically escape their declared root; home/project/payload roots cannot be confused by lowering. | Accept `..`, reinterpret a payload path as a host path, or replace a typed root with a string expansion. |

The [incremental preparation RFC](2026-12-03-incremental-preparation-and-reuse.md)
owns dependency closure, cache identity and reuse theorems; this RFC owns
preservation of declared dependencies and authority across frontend lowering.
Reuse the existing ownership/activation/retention decisions unchanged when
possible. A static frontend does not create a new proof of those protocols.

Register new claims in the existing required-claim and axiom audit, with focused
mutants. Required sequence: contract/obligations, minimal production Rust,
Aeneas translation and Lean proof, then host wiring and migration. No `sorry`,
assumed conclusion, separate model or successful example substitutes for the
proof of the shipped function.

### Explicit assumptions and tested boundaries

The host must supply truthful captured bytes and core-detected facts, preserve
the declared project/home roots, and enforce capability-relative filesystem
access despite symlinks and races. Cryptographic digest properties, parser
correctness, Unicode/number decoding, source-map fidelity and compiler output
fidelity remain named assumptions or tested adapter properties. Proving path
component arithmetic does not prove filesystem confinement.

Duplicate keys must be rejected before a parser discards them into a map. A
semantic kernel cannot reconstruct discarded tokens. The parser must retain
locations for both duplicate declarations and decoding errors. Differential
and malformed-input tests exercise this boundary. If two parsers deliver equal
admitted values, the same normalizer yields equal intent; that is not a proof
that the parsers accept precisely the same language.

## Design and boundaries

### One model, with three useful concepts

1. **Sources** describe acquisition or frozen import and explicit command
   exposure. A coherent Conda/Pixi environment remains one source; the frontend
   must not split its solver transaction into unrelated package resolutions.
2. **Environments** select source references and literal variable contributions.
   They are process scoped. Conflicts fail rather than changing meaning when
   a declaration moves.
3. **Optional home deployment** selects an environment, explicitly exposes its
   commands and maps captured files to typed destinations under an ownership
   policy. Existing adoption/drift/recovery decisions remain authoritative.

These concepts map to useful distinctions in today's
[catalog](../../crates/gripsack-ir/src/workspace_model/catalog.rs), without
requiring every user to construct `provider -> pkg -> environment -> profile`.
The fixture intentionally implements only the shape of a frozen Pixi source
and tracked-copy file. It does not imply that native release sources, other
existing ownership modes or all templates should be removed. Its explicit
`commands = { rg = "bin/rg" }` is a teaching/control choice: it makes exposure
and the payload-relative path visible in both candidate encodings. It does not
settle the final ergonomic syntax or undo #320's locked target/layout inference.
The comparison should test whether authors can select known command names and
let update-time inference record their admitted paths, retaining an explicit
map for overrides. Do not infer new host execution authority from an executable
bit or expose every archive entry automatically.

The illustrative schema also requires a source and environment because those
are the paired cases it compares. Files-only personal configurations already
exist and must be included in migration/acceptance; the eventual shared model
must not require an artificial tool source just to manage a dotfile.

The dated [#323 scope amendment](https://github.com/gripsack-dev/gripsack/issues/323)
preserves narrow Pixi interoperability. That dated decision governs this
comparison; the older front-door RFC's historical wholesale cut list must not
be mistaken for current authorization to remove it.

### Format recommendation and tradeoffs

| Candidate | What it buys | Cost or limitation | Proposed role |
|---|---|---|---|
| TOML | Comments, named sections, explicit scalar types; readable small environment/files declarations. | Repetitive deep structures; no native computation or include/merge semantics. Schema and source-map tooling still need work. | First authoring prototype, [#459](https://github.com/gripsack-dev/gripsack/issues/459). |
| Strict JSON | Small interoperable data model, an unambiguous reference shape and convenient generator output. | No comments; repetitive hand editing. Duplicate keys and number bounds require stricter admission than a permissive parser. | Reference/control and optional interchange, [#460](https://github.com/gripsack-dev/gripsack/issues/460), sharing all semantic admission. |
| CUE | Reusable values, constraints and composition; explicit export can produce concrete JSON. | Another compiler, module/input closure and diagnostics/source-map story. More language to learn; export freshness and distribution must be owned. | Bounded offline compiler challenger, [#461](https://github.com/gripsack-dev/gripsack/issues/461). |
| Restricted YAML | Comments and convenient lists/nested data. | Requires a deliberate subset for tags, aliases, duplicate keys, scalar resolution and document streams. That subset becomes another maintenance contract. | Compare on paper; do not add a fourth parser prototype without evidence. |
| Simpler TypeScript | Existing ecosystem, arbitrary reusable functions, good editor support; accepted #320 already removes much ceremony. | Still a program with runtime/source closure and dynamic observation semantics. Sandboxing alone does not make arbitrary evaluation cacheable per expression. | Mandatory migration and usability baseline. |
| Rust authoring SDK | Familiar types for Rust users and native compiled output. | Adds a compile/toolchain cycle for configuration and keeps executable-program semantics. Does not remove the conceptual catalog by itself. | Do not prototype for this decision. Rust may implement the parser/core. |

The [TOML 1.1 specification](https://toml.io/en/v1.1.0) is current at drafting.
The fixtures deliberately use the TOML 1.0-compatible subset, avoiding a parser
upgrade as the example's prerequisite. Whichever parser/version is selected
must be pinned and qualified; the draft selects neither a new Rust dependency
nor an upgrade to the repository's existing TOML libraries.

[RFC 8259](https://www.rfc-editor.org/rfc/rfc8259.html#section-4) recommends unique
object names and describes differing duplicate handling. Gripsack's proposed
JSON boundary must reject duplicates, unsupported versions, unknown fields,
non-finite values and out-of-range integers. Use only the shared subset of
strings, booleans, bounded integers, arrays and string-keyed objects. TOML
datetimes/floats and JSON `null` are outside the initial model. No integer may
silently pass through a lossy floating-point representation.

[YAML 1.2.2](https://yaml.org/spec/1.2.2/) has aliases, tags and multiple schema
resolution rules in addition to readable collections. This is not a claim that
YAML necessarily executes code. It means a small deterministic data contract
would still have to specify and enforce which YAML features it accepts.

The candid recommendation is **TOML first, with strict JSON as its shared
boundary**, provided a real configuration inventory demonstrates sufficient
expressiveness. Keep simplified TypeScript if the static version repeatedly
needs custom merge/condition/templating machinery to match everyday uses. CUE
should win only if it demonstrably expresses that real reuse more clearly
while keeping compilation explicit and the core boundary small. Do not choose
it solely because an illustrative example is shorter.

### Necessary expressiveness, without a new language

| Actual need | Smallest initial expression | Boundary that needs review |
|---|---|---|
| Share the same tools between work and CI | Two named environments reference one source. | Reject ambiguous exposures; preserve provider coherence. |
| Different work/personal values | Explicit named selections with literal values. | User selection is an input, not hostname-dependent surprise. |
| Reuse larger configurations | Start with explicit named references; inventory whether local include files are needed. | If admitted, finite local paths only, no dynamic filenames/network, cycle and duplicate refusal, no override precedence language. |
| Platform compatibility | Core-supplied supported facts and lock-bound inference. | Required facts must exist; unsupported platform remains an error. |
| Host-conditional file content | Inventory concrete examples under #328 before choosing a grammar. | Closed fact/tag predicates and explicit template variables may suffice; arbitrary probes stay on the compatibility path until replaced. |
| Dotfile bodies and scripts | Captured files, with existing ownership modes. | Preserve mode/content/drift semantics; do not turn long shell programs into config strings. |
| Tasks/services/scheduling | Use the environment through the separately designed execution/integration boundary. | Static parsing grants no effect authority. This RFC does not silently retire ordinary tasks or change #323. |

The first fixture has no conditions, include mechanism, evaluator or template
engine. Do not grow TOML with loops, arbitrary expressions, implicit deep merge
or shell substitution in response to every migration gap. Document the gap;
compare a narrow explicit feature, a user-selected environment, or an external
generator. Repeated need for an embedded language is evidence against this
candidate, not permission to build that language incrementally.

### Paths, facts, provenance and identity

Inputs in the example are relative to the selected manifest's directory. Home
destinations use `{ base = "home", path = ".gitconfig" }`; command payload paths
are relative to the admitted source. No environment expansion or process CWD
search changes those meanings. Bound the byte count, nesting, declarations,
path lengths and captured files before expensive work. Exact production limits
must be named by the selected design rather than accidentally inherited from
a third-party parser.

The core supplies host facts once for an operation. Only facts relevant to a
selected declaration enter its dependency/identity domain. `os` and `arch` in
the example are necessary platform facts, not sufficient runtime admission.
An unknown libc fact must not be guessed. No clock/randomness/hostname probe is
needed to select the fixture. A home directory is a typed deployment root;
it must not invalidate an unrelated tool source simply because the user moved.

Keep source maps separate from semantic identities. Diagnostics must point to
the actual TOML/JSON declaration and field. A CUE generator may provide a
source-map sidecar, but it remains untrusted diagnostic data: it cannot select
additional inputs, bypass admission or authorize writes. Without a validated
map, report the generated JSON location honestly rather than inventing a CUE
line. The accepted provenance requirement remains mandatory through lowering.

### CUE is an explicit compiler, not runtime authority

[CUE export](https://cuelang.org/docs/concept/using-the-cue-export-command/)
produces concrete data; the
[language](https://cuelang.org/docs/reference/spec/) supports reusable values,
constraints and comprehensions. The bounded challenger uses explicit source
files and a pinned compiler to emit JSON, then feeds that JSON through exactly
the same admission as TOML. It does not duplicate environment, identity or
ownership policy in a second language implementation.

Do not automatically execute `cue`, inject system variables, read undeclared
embedded files, fetch modules or invoke `_tool.cue` workflows during ordinary
Gripsack operation. CUE's
[workflow commands](https://cuelang.org/docs/reference/command/cue-help-commands/)
can perform external effects; those are outside the compiler profile. A future
compiler adapter must capture/pin its complete declared closure and bound
resources, or the user can run their own external generator and review/check
in its concrete output. These are distinct trust and freshness contracts.

For the latter route, runtime authority is the selected generated JSON bytes.
Editing a `.cue` file without regenerating JSON does not silently change the
environment. The candidate must show how stale generated output is diagnosed
by an explicit regeneration comparison. Source maps and compiler versions
cannot be omitted from the comparison just because the resulting JSON parses.

### Optional Rust generation, without an implicit executable frontend

The owner also suggested Rust recipes resembling Cargo's `build.rs`. A Rust
program can be a useful **explicit external generator** of the same admitted
JSON/TOML. The generator runs when the author requests it; ordinary Gripsack
operations consume its output as finite untrusted data through the shared
admission boundary. The real dotfiles above do not currently need this escape
hatch.

[Cargo build scripts](https://doc.rust-lang.org/cargo/reference/build-scripts.html)
are compiled and executed automatically during package builds. Adopting that
automatic behavior for `grip apply` would reintroduce an executable authoring
runtime: toolchain/dependency identity, filesystem/environment observations,
resource limits, compilation effects and invalidation would all need a contract.
Rust's implementation language does not establish purity or determinism, and
Cargo rebuild hints are not a proof that every semantic input was captured.

Do not automatically discover `build.rs`, invoke Cargo, fetch crates, execute
dependency build scripts/procedural macros or run a generator from static
check/plan/apply. Keep external generation outside the normal path. If managed
generation is later justified, specify its complete compilation and execution
inputs, enforced capabilities, output admission and cache-soundness obligations
in a separate design. Native arbitrary Rust code is not automatically covered
by the Aeneas/Lean proofs of the small core decisions.

Existing runtime hooks are a separate capability. The dotfiles' two post-link
Bash hooks use explicit package interpreters and artifact bindings. TOML can
describe those effects without executing them during parsing; removing Deno
does not imply removing all runtime shell programs or turning their writes into
owned deployment records.

### Retained native import versus external delegation

The fixture's `pixi_lock` asks Gripsack to capture the explicit manifest and lock
and retain a native admitted realization. The current
[Pixi import example](../../examples/workspaces/08-pixi-import/) establishes the
underlying frozen-source use case. It is not a request to execute `pixi run`.

An external adapter using Pixi's
[shell-hook JSON output](https://pixi.prefix.dev/latest/reference/cli/pixi/shell-hook/)
instead delegates prefix preparation and activation to Pixi. It can have
effects and depend on external state. Gripsack cannot call its returned
variables an immutable retained closure without importing and validating the
actual inputs/artifacts under a separate contract. Keep these alternatives
distinct in documentation, types, cacheability claims and user-visible status.
The [preparation/external-tools proposal](https://github.com/gripsack-dev/gripsack/issues/458)
owns that adapter boundary.

## Compatibility and reversibility

This draft changes no CLI, IR, lockfile, store or retained-data reader. Existing
TypeScript continues unchanged. Accepted [#320](https://github.com/gripsack-dev/gripsack/issues/320)
and [#328](https://github.com/gripsack-dev/gripsack/issues/328) remain authoritative
until the owner explicitly amends them. Selecting a static replacement must
account for #320's handles/inference/provenance/read compatibility and #328's
host-fact/template inventory; it cannot quietly erase those requirements.

A staged migration first compares normalized intent from real existing
configurations. Report unsupported probes, generated declarations, hooks and
templates. Do not silently execute them in a supposedly static path or drop
them from migration. Keep the compatibility path until the owner accepts a
replacement or an intentional removal. One selected frontend may have a dated
compatibility transition; that is different from permanently supporting every
candidate with separate semantics.

If accepted lowering changes IR/schema, update the schema, Rust admission and
TypeScript compatibility emitter together under the IR evolution contract.
Preserve old source identities and retained readers unless a separately
accepted migration deliberately changes them. Frontend syntax changes do not
justify refetching all existing sources or invalidating their artifact keys.

The JSON reference is a representation of the shared model, not a second
product with independent features. A rejected candidate is deleted after the
decision; only useful behavior fixtures, the RFC and any real counterexample
remain under the survival rule. Abandoning the experiment before product
integration has no user-state migration cost.

## Alternatives

The strongest alternative is to finish #320's simpler TypeScript API while
fixing #454 independently. That preserves arbitrary composition and editor
types with less migration risk. It loses the static path's ability to avoid
executing a configuration program, but actual timing may show that this is a
small fraction of the reported wait. Measure it rather than assume.

An immutable cached TypeScript evaluation is another possible optimization;
its key must cover source closure, declared/observed inputs and evaluator
semantics. The current sandbox is not itself a proof of referential
transparency. This is a separate research/implementation cost, not a free
benefit of changing the SDK's syntax.

Adopting CUE as the only authoring language might serve a heavily composed
configuration corpus better. It must beat both TOML and simplified TypeScript
on real examples, diagnostics, input closure and distribution cost. JSON-only
authoring is smaller but loses comments and readable sections; retaining JSON
as the control representation lets the comparison measure that tradeoff.

## Evidence and rollout

1. **Corpus and obligations.** Compare the checked-in project/personal fixtures
   and the shared negative/migration cases in their README. Inventory the
   owner's real configuration, with consent/redaction for workplace details.
   Record expressiveness gaps before choosing new grammar features.
2. **Bounded candidate prototypes.** [#459](https://github.com/gripsack-dev/gripsack/issues/459),
   [#460](https://github.com/gripsack-dev/gripsack/issues/460) and
   [#461](https://github.com/gripsack-dev/gripsack/issues/461) have the same corpus
   and comparison criteria. Measure source/diagnostic fidelity, cold/warm parse
   or compile time, closure size and distribution needs. Do not compare a
   schema-only prototype against a fully admitted production operation.
3. **Owner decision.** Select one primary authoring direction, resolve #320/
   #328 compatibility, fix the shared admitted schema and parser assumptions,
   and reject unused prototypes. Merging this draft is not that decision.
4. **Pure production implementation and proofs.** Implement the chosen minimal
   admission/normalization decisions, translate and prove them, register claims
   and mutants. Reuse the incremental preparation and ownership kernels where
   applicable.
5. **Host integration and focused qualification.** Wire parsers/capture/source
   maps into the shared boundary, compare real-binary results with migrated
   TypeScript fixtures, and exercise missing/changed inputs and adversarial
   parser/path cases. Run the applicable repository gates on the exact source.

This draft's performed checks include TOML/JSON parsing, structural schema
validation, value equality, malformed-input cases and byte-equal Pixi fixture
copies. The separate real-dotfiles corpus also passed the SDK-level comparison
described above. Tool versions and limits are recorded in the respective
proposal READMEs. CUE was not run. No production Rust decision, proof or host
deployment is implemented by either corpus, and no installed-consumer
qualification is claimed.

The observable finish line for this issue is a defensible selection with an
executable comparison corpus and an explicit implementation/migration contract,
not a new default file extension shipped without migration evidence.

## Unresolved questions

- Does the owner's actual configuration fit named environments plus explicit
  files, or do host templates and reusable generation make simplified TS/CUE
  more appropriate? Which gaps are essential rather than accidental complexity?
- What exact bounded host-fact/tag grammar, if any, satisfies #328? Do not remove
  probes before that inventory and owner decision.
- Is local file composition necessary in the first version? If yes, which
  duplicate/cycle/refusal rules avoid an implicit override language?
- Which parser versions preserve duplicate locations, integer tokens and spans
  while staying within the project's release/dependency policy?
- Should externally generated JSON be checked in, or should a separately
  authorized pinned compiler step own freshness? How is provenance retained?
- What section-level amendments to #320/#328 and the front-door RFC does the
  selected approach need? No supersession is asserted in this draft.

## Decision log

- **2026-12-03:** Draft and illustrative corpus prepared following the owner's
  request for detailed RFCs, candidate comparisons and proof-first sequencing.
  TOML is the recommended first prototype; no candidate is accepted, no
  implementation is started, and existing frontend decisions remain in force.
- **2026-12-03:** The owner made Deno retirement conditional on a faithful real
  dotfiles conversion and suggested a Rust fallback. Dotfiles PR #2 passes the
  SDK-level semantic comparison for that snapshot without needing an imperative
  authoring fallback. #463 now records the production proof, compatibility and
  Deno-removal work. The RFC remains draft; the comparison does not implement
  that work or settle every migration/schema decision.
