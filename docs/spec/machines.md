# Machines: one home workspace on several machines

## Purpose

One dotfiles repository serves every machine its owner has: mostly the same, slightly different. A machine is an environment that is applied. An environment is built from layers in a fixed order; a later layer adds, replaces or removes. Which environment a home has is said once, by name. Gripsack never looks at the machine to decide.

## Code

`gripsack-kernel`: `layer_dag.rs` (the order), `overlay.rs` (who supplies a key, and what a removal clears). `gripsack-manifest`: `layers.rs` (the folds, the choice of environment), `home/removed.rs` (removed destinations), `lower/removals.rs` (the reader of a removal). The reader, `resolve` and `home_plan` belong to [manifest.md](manifest.md) and [env.md](env.md) and call these. What a download mirror does is in [store.md](store.md).

## Interface

```rust
// gripsack-kernel::overlay — unified layer/path/command/part overlay calculus (#840, #863)
pub fn resolve_overlay(claims: &[OverlayClaim]) -> Result<Vec<ResolvedEntry>, OverlayError>;
pub fn resolve_overlay_sorted(claims: &[OverlayClaim]) -> Result<Vec<ResolvedEntry>, OverlayError>;
pub struct Mask { pub case_key: Vec<u32>, pub layer: u32 }                    // `{ remove = true }` in one layer (#941)
pub fn unmask(claims: &[OverlayClaim], masks: &[Mask]) -> Vec<OverlayClaim>;  // the claims no later mask covers
pub fn resolve_layers(claims: &[OverlayClaim], masks: &[Mask]) -> Result<Vec<ResolvedEntry>, OverlayError>;

// gripsack-kernel::layer_dag — an edge is (environment, layer it extends)
pub fn linearize(count: usize, edges: &[(u32, u32)], target: u32) -> Result<Vec<u32>, DagError>;
pub enum DagError { Unknown, Cycle { path: Vec<u32>, back_to: u32 } }

// gripsack-manifest::layers — pure
pub fn order(m: &Manifest, env: Option<&EnvName>) -> Vec<Option<EnvName>>;    // None is the default; it comes first
pub enum Selector { Remembered, Default, Named(EnvName) }                     // no argument, `default`, NAME
pub fn choose(selector: &Selector, current: Option<&EnvName>) -> Option<EnvName>;   // for plan and apply
```

`Environment` has `extends: Vec<Spanned<EnvName>>` and `removed: Removals`. `resolve` and `home_plan` keep their signatures. The `WorkspaceListing` the engine supplies lists `home/` and every `home.NAME/`.

## What is written

| Written | Means |
|---|---|
| `[environments.NAME]` with `tools`, `env`, `files`, `hooks` | As in the RFC: what NAME has on top of the default |
| `extends = ["A", "B"]` in `[environments.NAME]` | NAME also has everything environments A and B have, with what those extend |
| `KEY = { remove = true }` in `tools`, `env`, `files`, `hooks` or `mirrors` of `[environments.NAME]` | NAME does not have the KEY an earlier layer gives |
| A directory `home.NAME/` beside `home/` | The home tree of environment NAME: the rule of `home/`, deployed only when NAME is a layer |
| `[mirrors]`, `[environments.NAME.mirrors]` | Home only. `"https://upstream/" = "https://mirror/"`: where a machine downloads from, never what ([store.md](store.md)) |
| `default` | Reserved. It names the top-level tables: `grip apply default`, `-e default`. `[environments.default]` is `E0105` |

## Layers

**Order.** The layers of environment `E` are the default (the top-level tables and `home/`), then what `E` extends, then `E`. An environment in `extends` may extend others, to any depth: each layer comes after all it extends, and where two paths lead to one layer the first counts, in the order the lists are written. With one level that is the list as written (`MACH-14`, `MACH-18`). An environment named in `extends` must exist (`E0122`), must not be the environment itself and must not be listed twice, and no environment may reach itself; the last is refused with the path of the cycle (`E0127`).

**Fold.** Everything a layer contributes has a key, and `overlay::resolve_layers` gives each key to the latest layer that has it, after a removal cleared the earlier ones (`MACH-1` through `MACH-3`, `OVR-1` through `OVR-5`), refusing same-layer duplicates, case-folding clashes, hidden home files, and prefix containment.

| Contribution | Key | Two layers have the key |
|---|---|---|
| Tools | Tool name | The later layer wins, as a whole declaration (`MACH-21`). Two tools exposing one command is `E0215` |
| Variables | Variable name | The later layer wins |
| Hooks | Hook name | The later layer wins |
| Home files: `home/`, and `home.NAME/` for each layer, minus `[home] exclude` | Path under `~` | The later layer wins. The result is one merged home tree |
| `[files]` and `[environments.NAME.files]` entries, a tree expanded to its files | Destination | The later layer wins, as a whole entry. The result is one merged table |
| Download mirrors | The upstream prefix | The later layer wins |

The merged table is then applied to the merged home tree by the single-layer rule of [manifest.md](manifest.md), unchanged: an entry decides its destination; `"link"`, `"copy"` and `"block"` take the merged tree's file; every other home file is a link. So `"~/.bashrc" = "block"` is written once, and `home.space/.bashrc` replaces only the content on that machine.

**A removal clears what came before it.** `KEY = { remove = true }` takes KEY from every layer before its own (`MACH-15`, `MACH-19`). A later layer that gives KEY again brings it back, with what that layer says and nothing of the removed entry. In `files` the KEY is a destination, and all below it goes too, from the home trees and from the tables; what the same layer gives below it stands, so a layer can replace a directory whole. Case does not separate two destinations. A removal cannot reach inside a whole-directory link or a tool's tree, which are one entry, and it does not name a command: remove the tool. A reference to a removed tool is `E0121`, in the environments that lack it.

**Layers of one variable compose** (#942). In `env` a later layer need not replace: `{ prepend = […] }` and `{ append = […] }` add outside what the layers before it made, whether that is a value or the caller's. A string, a list and `{ unset = true }` start again. `{ remove = true }` leaves the caller's value, and `{ unset = true }` leaves none. A string that a later layer extends is the list its colons make of it. The kernel folds the layers (`env_expr::compose_env`, [env.md](env.md)); a hook's own `env` is one more layer over the environment's.

**A removal removes something.** One that finds nothing before it, in every environment of the file, is `E0135`: a mistyped name would otherwise leave the thing in place without a word (`MACH-16`). A layer made to be extended may remove what it does not inherit itself. The top-level tables are the first layer, so a removal there is `E0135` too. For `files` it is `grip check` that says so, since it needs the home trees.

**A hidden file is refused.** An entry with its own source (`{ copy = "path" }`, `{ tool = "NAME" }`) hides the home file at its destination. From a later layer that is an override. From the same or an earlier layer the home file would be dead: `E0128`. For a file of a later layer the help is the one line that makes it win, `"~/PATH" = "link"` in that layer's table.

**Blocks.** A file holds at most one Gripsack block, with the marker `gripsack` whatever the environment ([deploy.md](deploy.md)). Several layers add to a shell profile through a drop-in directory that the block sources, since a directory is never owned and files from all layers meet in it.

## State and transitions

The environment's name and its download mirrors are part of the generation manifest, and `deploy::same` compares them. Nothing else is stored: the remembered choice is the name in the generation `current` points to, and every fetch on the machine uses that generation's mirrors.

| Current generation | `plan`, `apply` | `plan NAME`, `apply NAME` | `plan default`, `apply default` |
|---|---|---|---|
| None | The default | NAME | The default |
| Of environment E | E | NAME | The default |

- `plan` never changes the choice. `rollback` to a generation of another environment changes it, as it changes everything else.
- A switch is one generation. Destinations only the old environment had are removed by the decision table, and what they displaced comes back.
- If E is no longer in the file, a plain `apply` is `E0402`, with the names that exist.
- `run`, `shell` and `sync` without `-e` use the default, never the remembered choice. The applied environment's commands are already on `PATH` through `~/.local/bin`.
- Nothing selects an environment but its name on the command line. `HostFacts` has no host name, user name or machine identifier. `GRIP_ENV` is written by `run` and `shell` ([env.md](env.md)) and never read.

## The lock

One `gripsack.lock` per workspace, for all machines. `lock::plan` takes as `declared` every tool of the file, in every environment. The lock names no environment and the spec digest does not include one, so moving a tool between layers changes no byte of the lock, unless an environment states its own `glibc`: then moving a `conda:` tool between layers with different values changes the glibc it is held to, and so its spec digest and solve. That is intended: the tool now runs on other machines (#632). `sync` and `apply` fetch only the tools of the environment in use. `grip check` resolves and plans every environment, so an error only the VM would hit is reported on the laptop. Its plans read the workspace and no state directory; with a lock that does not answer the file, `grip lock` comes first.

Workspace file sources are an exception: `check` reports each missing entry once across environments without waiting for a lock. A shorthand `link` or `copy` gets its source from that environment's merged home tree (D-0091).

## A new machine

`grip apply NAME --locked --yes --take-over`, run in a fresh clone, is the whole first apply.

| Need | Answer |
|---|---|
| The clone becomes the home workspace | `--yes` accepts the offer of [cli.md](cli.md) |
| Files the image left in `$HOME` | A bare `--take-over` consents for every drifted destination of this plan. Each displaced file is kept and returns on rollback. A block needs no consent |
| Identical bytes, no resolution | `--locked`: the lock must be settled. No API is asked; only URLs in the lock are fetched, and each is verified |
| Time | Only the tools of the applied layers are fetched, in parallel. A lean machine extends fewer layers. With `GRIPSACK_HOME` on a disk that outlives the rebuild, nothing is fetched: an apply of an equal manifest still converges, and because the home had to be repaired every hook runs again ([deploy.md](deploy.md), Hooks) |
| The network only reaches internal mirrors | `[environments.work.mirrors]`. The lock is made where upstream is reachable; here `--locked` fetches the same digests from the mirror |
| Which machine this is | The script passes the name. The script may look at the machine; Gripsack does not |

## Machine values and secrets

| Kind | Where it lives |
|---|---|
| A value that differs and may be committed (an address, a proxy) | A layer: `[environments.work.env]`, or a file under `home.work/` that the application includes |
| The package index of `uv`, `pip`, `npm` or `cargo` | That tool's own configuration, an ordinary file of the layer: `home.work/.config/uv/uv.toml`. `[mirrors]` is only for what Gripsack downloads |
| Whether Gripsack's commands come before or after the machine's own | The shell's `PATH`, in a profile drop-in of the layer: `export PATH="$PATH:$HOME/.local/bin"`. The link directory is not a setting ([env.md](env.md)) |
| A value that must not be public | The same file, with `home.work/` as a private Git submodule. A directory that is absent contributes nothing |
| A value of one machine only | A file made by hand in a drop-in directory. Gripsack does not own it |
| A token for release lists or for an internal GitHub | The environment of the command, never a file: `GH_TOKEN`, `GH_ENTERPRISE_TOKEN` with `GH_HOST` ([store.md](store.md)) |
| A secret (a token, a key) | Outside. A hook of the layer calls `age`, `sops`, `pass` or the company's vault and writes the file itself. No secret enters the workspace, the store or a generation |

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `MACH-1` | `overlay::resolve_overlay` returns exactly one winning entry for every key some layer claims, and no other key: only a removal takes a key away and no key is given twice | lean | `Gripsack.Kernel.Overlay.overlay_total`, `Gripsack.Kernel.Overlay.overlay_prefix_free` |
| `MACH-2` | The claim returned for a key is the one of the latest layer that claims it | lean | `Gripsack.Kernel.Overlay.overlay_latest_wins` |
| `MACH-3` | The result does not depend on the order in which the claims are listed | lean | `Gripsack.Kernel.Overlay.overlay_order_independent` |
| `MACH-4` | With one level of `extends` the order is the default, the list as written, then the environment; with no environment the plan equals the plan of manifest.md | test | `crates/gripsack-manifest/tests/layers.rs::order_and_identity` |
| `MACH-5` | A home file of a later layer replaces the content at its destination and keeps the mode an earlier `[files]` entry gave it | test | `crates/gripsack-manifest/tests/layers.rs::mode_is_written_once` |
| `MACH-6` | The plan is a function of the manifest, the lock, the name and the listing: no fact about the machine can select a layer | type | `home_plan` and `resolve` take no port; `HostFacts` has no host, user or machine field |
| `MACH-7` | The lock is the same whichever environment a command names, and moving a tool between layers leaves it byte-identical | test | `crates/gripsack-engine/tests/lock.rs::layers_do_not_enter_the_lock` |
| `MACH-8` | `choose` equals the table above | test | `crates/gripsack-manifest/tests/layers.rs::choose_table` |
| `MACH-9` | Switching the applied environment and switching back leaves `$HOME` as it was, with one block per file | test | `e2e/test_machines.py::switch_and_back` |
| `MACH-10` | `grip check` reports an error of any environment, whichever is applied; missing link and copy sources need no lock | test | `e2e/test_machines.py::check_covers_every_environment`, `e2e/test_check.py::sources_without_a_lock` |
| `MACH-11` | From an empty state directory and a home with foreign files, `grip apply NAME --locked --yes --take-over` asks nothing, requests only URLs of the lock, and a second run does nothing | test | `e2e/test_machines.py::new_machine` |
| `MACH-12` | The glibc a tool is held to is its own; else the least glibc of the environments that contain it, including one that only extends its layer, ignoring those that state none; else none | test | `crates/gripsack-manifest/tests/layers.rs::stated_glibc_is_the_least_of_the_environments_that_contain_the_tool` |
| `MACH-13` | The command directory of an environment is the `bin` of the last of its layers that states one, `[home] bin` being the default layer's; none is `~/.local/bin` | test | `crates/gripsack-manifest/tests/layers.rs::bin_directory_last_wins` |
| `MACH-14` | The layers of an environment are what it reaches along `extends`, each once and after all it extends; one level gives the list as written; the order depends only on each environment's own list | lean | `Gripsack.Kernel.LayerDag.layer_dag_topological`, `Gripsack.Kernel.LayerDag.layer_dag_unique`, `Gripsack.Kernel.LayerDag.layer_dag_depth1_compat`, `Gripsack.Kernel.LayerDag.layer_dag_deterministic` |
| `MACH-15` | A key a layer removes is supplied by that layer or a later one, or by none; a claim that no later layer removes stands | lean | `Gripsack.Kernel.Overlay.overlay_mask_clears_prior`, `Gripsack.Kernel.Overlay.overlay_reput_after_mask` |
| `MACH-16` | A removal with nothing before it in any environment is `E0135` | test | `crates/gripsack-manifest/tests/layers.rs::a_removal_removes_something` |
| `MACH-17` | An `extends` graph is refused exactly when the environment reaches a cycle | lean | `Gripsack.Kernel.LayerDag.layer_dag_rejects_cycles` |
| `MACH-18` | `layers::order` follows `extends` to any depth, and a layer two others share comes once, before both | test | `crates/gripsack-manifest/tests/layers.rs::extends_nests_to_any_depth`, `e2e/test_machines.py::nested_layers_and_removal` |
| `MACH-19` | Removal and return work in every table; a removed destination goes with all below it, whatever its case | test | `crates/gripsack-manifest/tests/layers.rs::a_layer_removes_what_earlier_layers_gave_and_a_later_one_gives_it_back`, `crates/gripsack-manifest/tests/layers.rs::a_removed_destination_goes_with_all_below_it`, `e2e/test_machines.py::nested_layers_and_removal` |
| `MACH-21` | A tool two layers declare is the later one's, and an environment without the later layer keeps the earlier one's | test | `crates/gripsack-manifest/tests/layers.rs::a_replaced_declaration_is_held_to_the_environments_that_use_it` |
| `MACH-20` | A variable is what its layers make of it together: extensions nest outwards, and a value, an unset or a removal leaves nothing of what came before | test | `crates/gripsack-manifest/tests/layers.rs::layers_of_a_variable_compose` |
| `OVR-1` | `overlay::resolve_overlay` is total over every claim slice | lean | `Gripsack.Kernel.Overlay.overlay_total` |
| `OVR-2` | `overlay::resolve_overlay` is invariant under any permutation of its input claims and returns a canonical sorted overlay on `Ok` | lean | `Gripsack.Kernel.Overlay.overlay_order_independent` |
| `OVR-3` | On `Ok`, `overlay::resolve_overlay` returns every claimed `case_key` once with its maximum `layer` | lean | `Gripsack.Kernel.Overlay.overlay_latest_wins` |
| `OVR-4` | On `Ok`, all winning entries of `overlay::resolve_overlay` have pairwise distinct, prefix-free `case_key`s | lean | `Gripsack.Kernel.Overlay.overlay_prefix_free` |
| `OVR-5` | `overlay::resolve_overlay` refuses every same-layer clash, case-folding clash, unique-kind (`Command`/`Part`) collision, hidden `TreeLeaf`, and strict prefix containment | lean | `Gripsack.Kernel.Overlay.overlay_complete_refusal` |
| `OVR-6` | `overlay::resolve_overlay_sorted` is total and agrees with `overlay::resolve_overlay` on `Ok`/`Err` and the canonical sorted entry list for every claim slice | lean | `Gripsack.Kernel.Overlay.resolve_overlay_sorted_equiv` |
| `OVR-7` | Folding some layers first changes nothing: `unmask` over all layers at once equals either grouping of them | lean | `Gripsack.Kernel.Overlay.overlay_monoid_assoc` |
| `OVR-8` | A layer that claims and removes nothing is the identity, on either side | lean | `Gripsack.Kernel.Overlay.overlay_monoid_id` |

## Errors

`E0105` `default` used as an environment's name · `E0110` invalid download mirror · `E0122` `extends` names an environment that is not in the file · `E0127` `extends` names its own environment, a name twice, or makes a cycle · `E0128` a home file is hidden by a `[files]` entry of the same or an earlier layer · `E0129` one destination lies inside another (a file in one layer, a directory in another), or one layer gives a destination twice · `W0131` a `home.NAME/` directory matches no environment and is not deployed · `E0135` a removal removes nothing · `E0402` unknown environment.

## Design

- **One concept.** An environment is the unit of `shell`, `run` and `apply`; a machine is the one a home is applied with. See D-0015.
- **Layers are a monoid.** A layer adds, replaces or removes by key, and folding some layers first changes nothing. See D-0016 and D-0128.
- **Convention before configuration.** A directory says which files a machine has; the mode of a destination is written once. See D-0017.
- **Explicit selection, no new state.** A name on the command line, remembered in the generation. See D-0018.
- **One marker, one lock.** See D-0019 and D-0020.
- **A mirror is a route.** It belongs to the machine and cannot change a byte. See D-0021.

Left for later, each additive because of something fixed now:

| Later | Arrives as | Fixed now |
|---|---|---|
| Another architecture or system | A sibling platform table in the lock; optional `[defaults] platforms`; `asset` per platform. A tool for one platform goes in a layer | The lock names no machine; no platform key means `linux-x86_64` |
| `user@host` names; layers from another repository | New spellings in `extends` and on the command line | `@`, `:` and `/` cannot occur in an `EnvName` |
| Selection without an argument | An input variable | A plain `apply` has one meaning |

Not designed for: templates and conditions (a generator, outside), system configuration and anything needing root, deploying to a remote machine (`ssh` and the script below), several homes for one user.

## Example: a laptop, a weekly VM and a desktop

Illustrative. It is nobody's real repository; names, hosts and addresses are invented.

```text
dotfiles/
├── install.sh  gripsack.toml  gripsack.lock
├── hooks/  windows/
├── home/                                  every machine
│   ├── .bashrc  .profile                  blocks; .bashrc ends with: for f in ~/.config/shell/rc.d/*.sh; do . "$f"; done
│   └── .config/git/config  nvim/  fish/  tmux/  …      git/config has: [include] path = identity
├── home.work/.config/                     laptop and space
│   ├── git/identity                       [user] email = the work address
│   ├── uv/uv.toml                         the internal Python index: uv's own file
│   └── shell/rc.d/50-work.sh
├── home.space/.config/
│   ├── shell/rc.d/90-space.sh             one-line differences of the VM
│   └── tmux/tmux.conf                     a whole file that differs: replaces home/'s
└── home.desktop/.config/git/identity      [user] email = the personal address
```

```toml
# gripsack.toml. Every machine has the top-level tables, of which two lines are shown:
[tools]
docker-cli = "conda:docker-cli"

[files]
"~/.config/nvim/lazy-lock.json" = "copy"   # the editor writes it; the rest of nvim/ is linked

[environments.work.env]                    # a layer: what both work machines add
HTTPS_PROXY = "http://proxy.corp.example:3128"

[environments.work.mirrors]                # the same bytes, from inside the network
"https://github.com/"         = "https://mirror.corp.example/github/"
"https://conda.anaconda.org/" = "https://mirror.corp.example/conda/"

[environments.work.hooks]
secrets = "hooks/work-secrets.sh"          # asks the vault and writes ~/.netrc itself

[environments.wsl.files]                   # a layer: machines with a Windows side
"/mnt/c/Users/me/.poshthemes/amber.omp.json" = { copy = "windows/amber.omp.json" }

[environments.laptop]
extends = ["work", "wsl"]

[environments.space]                       # rebuilt every week
extends = ["work"]

[environments.space-minimal]               # the VM on a small disk: `space`, less two things
extends = ["space"]

[environments.space-minimal.tools]
docker-cli = { remove = true }

[environments.space-minimal.files]
"~/.config/nvim" = { remove = true }       # the directory with all in it

[environments.desktop]                     # home
extends = ["wsl"]
```

```sh
#!/bin/sh
# install.sh. On a new machine: curl -fsSL https://raw.githubusercontent.com/OWNER/dotfiles/main/install.sh | sh -s -- space
set -eu
curl -fsSL https://gripsack.dev/install.sh | sh
[ -d "$HOME/dotfiles" ] || git clone --depth 1 https://github.com/OWNER/dotfiles "$HOME/dotfiles"
cd "$HOME/dotfiles" && exec "$HOME/.local/bin/grip" apply "$@" --locked --yes --take-over
```

On the laptop, once: `grip apply laptop`. After that `grip apply` there means `laptop`, and `grip plan space` shows what the VM would get.
