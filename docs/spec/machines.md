# Machines: one home workspace on several machines

## Purpose

One dotfiles repository serves every machine its owner has: mostly the same, slightly different. A machine is an environment that is applied. An environment is built from layers in a fixed order; a later layer adds or replaces, and nothing is removed. Which environment a home has is said once, by name. Gripsack never looks at the machine to decide.

## Code

`gripsack-kernel`: `layer.rs`, `overlay.rs`. `gripsack-manifest`: `layers.rs` (the order, the folds, the choice of environment). The reader, `resolve` and `home_plan` belong to [manifest.md](manifest.md) and [env.md](env.md) and call these. What a download mirror does is in [store.md](store.md).

## Interface

```rust
// gripsack-kernel::layer — keys are interned by the caller; a layer is its position in the order
pub struct Claim { pub key: KeyId, pub layer: u32 }
pub fn winners(claims: &[Claim]) -> Vec<Claim>;       // one per key, ascending by key: the claim of the greatest layer
pub fn grouped(claims: &[Claim]) -> Vec<Claim>;       // equivalent for input sorted by key (layer order within each key is arbitrary)

// gripsack-manifest::layers — pure
pub fn order(m: &Manifest, env: Option<&EnvName>) -> Vec<Option<EnvName>>;    // None is the default; it comes first
pub enum Selector { Remembered, Default, Named(EnvName) }                     // no argument, `default`, NAME
pub fn choose(selector: &Selector, current: Option<&EnvName>) -> Option<EnvName>;   // for plan and apply
```

`Environment` gains `extends: Vec<Spanned<EnvName>>`. `resolve` and `home_plan` keep their signatures. The `WorkspaceListing` the engine supplies lists `home/` and every `home.NAME/`.

## What is written

| Written | Means |
|---|---|
| `[environments.NAME]` with `tools`, `env`, `files`, `hooks` | As in the RFC: what NAME has on top of the default |
| `extends = ["A", "B"]` in `[environments.NAME]` | NAME also has everything environments A and B have |
| A directory `home.NAME/` beside `home/` | The home tree of environment NAME: the rule of `home/`, deployed only when NAME is a layer |
| `[mirrors]`, `[environments.NAME.mirrors]` | Home only. `"https://upstream/" = "https://mirror/"`: where a machine downloads from, never what ([store.md](store.md)) |
| `default` | Reserved. It names the top-level tables: `grip apply default`, `-e default`. `[environments.default]` is `E0105` |

## Layers

**Order.** The layers of environment `E` are the default (the top-level tables and `home/`), then each environment in `E`'s `extends` in the order written, then `E`. An environment named in `extends` must exist, must not be `E`, must not be listed twice and must not have an `extends` of its own. The order is therefore the list as written, and no cycle can be written.

**Fold.** Everything a layer contributes has a key, and `layer::winners` gives each key to the latest layer that has it. For the home tree and file table, sort claims by destination and fold adjacent equal keys with `layer::grouped`. Finish the held winner exactly at a key boundary or end of input. Within a group keep the greater layer, or the first claim on an equal layer. For any key-sorted permutation this must produce exactly the list `winners` returns on the original input (MACH-1 through MACH-3), even with duplicate claims. When selecting the original entry, ties retain input order.

| Contribution | Key | Two layers have the key |
|---|---|---|
| Tools | Tool name | Cannot happen: tool names are unique in the file, so tools only add. Two tools exposing one command is `E0215` |
| Variables | Variable name | The later layer wins |
| Hooks | Hook name | The later layer wins |
| Home files: `home/`, and `home.NAME/` for each layer, minus `[home] exclude` | Path under `~` | The later layer wins. The result is one merged home tree |
| `[files]` and `[environments.NAME.files]` entries, a tree expanded to its files | Destination | The later layer wins, as a whole entry. The result is one merged table |
| Download mirrors | The upstream prefix | The later layer wins |

The merged table is then applied to the merged home tree by the single-layer rule of [manifest.md](manifest.md), unchanged: an entry decides its destination; `"link"`, `"copy"` and `"block"` take the merged tree's file; every other home file is a link. So `"~/.bashrc" = "block"` is written once, and `home.space/.bashrc` replaces only the content on that machine.

**Nothing is removed.** No layer can take a tool, a variable, a hook or a file out of an earlier one. The default is what every machine has. What one machine must not have moves into a layer that the other machines extend.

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
| `MACH-1` | `winners` returns exactly one claim for every key some layer claims, and no other key: nothing is removed and no key is given twice | lean | `Gripsack.Kernel.Layer.winners_once` |
| `MACH-2` | The claim returned for a key is the one of the latest layer that claims it | lean | `Gripsack.Kernel.Layer.winners_latest` |
| `MACH-3` | The result does not depend on the order in which the claims are listed | lean | `Gripsack.Kernel.Layer.winners_order_free`, `Gripsack.Kernel.Layer.grouped_eq_winners` |
| `MACH-4` | The order is the default, `extends` as written, then the environment; with no environment the plan equals the plan of manifest.md | test | `crates/gripsack-manifest/tests/layers.rs::order_and_identity` |
| `MACH-5` | A home file of a later layer replaces the content at its destination and keeps the mode an earlier `[files]` entry gave it | test | `crates/gripsack-manifest/tests/layers.rs::mode_is_written_once` |
| `MACH-6` | The plan is a function of the manifest, the lock, the name and the listing: no fact about the machine can select a layer | type | `home_plan` and `resolve` take no port; `HostFacts` has no host, user or machine field |
| `MACH-7` | The lock is the same whichever environment a command names, and moving a tool between layers leaves it byte-identical | test | `crates/gripsack-engine/tests/lock.rs::layers_do_not_enter_the_lock` |
| `MACH-8` | `choose` equals the table above | test | `crates/gripsack-manifest/tests/layers.rs::choose_table` |
| `MACH-9` | Switching the applied environment and switching back leaves `$HOME` as it was, with one block per file | test | `e2e/test_machines.py::switch_and_back` |
| `MACH-10` | `grip check` reports an error of any environment, whichever is applied; missing link and copy sources need no lock | test | `e2e/test_machines.py::check_covers_every_environment`, `e2e/test_check.py::sources_without_a_lock` |
| `MACH-11` | From an empty state directory and a home with foreign files, `grip apply NAME --locked --yes --take-over` asks nothing, requests only URLs of the lock, and a second run does nothing | test | `e2e/test_machines.py::new_machine` |
| `MACH-12` | The glibc a tool is held to is its own; else the least glibc of the environments that contain it, including one that only extends its layer, ignoring those that state none; else none | test | `crates/gripsack-manifest/tests/layers.rs::stated_glibc_is_the_least_of_the_environments_that_contain_the_tool` |
| `MACH-13` | The command directory of an environment is the `bin` of the last of its layers that states one, `[home] bin` being the default layer's; none is `~/.local/bin` | test | `crates/gripsack-manifest/tests/layers.rs::bin_directory_last_wins` |
| `OVR-1` | `overlay::resolve_overlay` is total over every claim slice | lean | `Gripsack.Kernel.Overlay.overlay_total` |
| `OVR-2` | `overlay::resolve_overlay` is invariant under any permutation of its input claims and returns a canonical sorted overlay on `Ok` | lean | `Gripsack.Kernel.Overlay.overlay_order_independent` |
| `OVR-3` | On `Ok`, `overlay::resolve_overlay` returns every claimed `case_key` once with its maximum `layer` | lean | `Gripsack.Kernel.Overlay.overlay_latest_wins` |
| `OVR-4` | On `Ok`, all winning entries of `overlay::resolve_overlay` have pairwise distinct, prefix-free `case_key`s | lean | `Gripsack.Kernel.Overlay.overlay_prefix_free` |
| `OVR-5` | `overlay::resolve_overlay` refuses every same-layer clash, case-folding clash, unique-kind (`Command`/`Part`) collision, hidden `TreeLeaf`, and strict prefix containment | lean | `Gripsack.Kernel.Overlay.overlay_complete_refusal` |

## Errors

`E0105` `default` used as an environment's name · `E0110` invalid download mirror · `E0122` `extends` names an environment that is not in the file · `E0127` `extends` names its own environment, a name twice, or an environment that has `extends` · `E0128` a home file is hidden by a `[files]` entry of the same or an earlier layer · `E0129` one destination lies inside another (a file in one layer, a directory in another), or one layer gives a destination twice · `W0131` a `home.NAME/` directory matches no environment and is not deployed · `E0402` unknown environment.

## Design

- **One concept.** An environment is the unit of `shell`, `run` and `apply`; a machine is the one a home is applied with. See D-0015.
- **Monotone layers.** Add or replace, never remove, in an order that is the list as written. See D-0016.
- **Convention before configuration.** A directory says which files a machine has; the mode of a destination is written once. See D-0017.
- **Explicit selection, no new state.** A name on the command line, remembered in the generation. See D-0018.
- **One marker, one lock.** See D-0019 and D-0020.
- **A mirror is a route.** It belongs to the machine and cannot change a byte. See D-0021.

Left for later, each additive because of something fixed now:

| Later | Arrives as | Fixed now |
|---|---|---|
| Another architecture or system | A sibling platform table in the lock; optional `[defaults] platforms`; `asset` per platform. A tool for one platform goes in a layer | The lock names no machine; no platform key means `linux-x86_64` |
| Layers of layers; a variant of a machine (a Nix specialisation) | `extends` of an environment that extends, in depth-first order | The flat order is the depth-one case |
| `user@host` names; layers from another repository | New spellings in `extends` and on the command line | `@`, `:` and `/` cannot occur in an `EnvName` |
| Removal; selection without an argument | An optional key; an input variable | Nothing depends on absence; a plain `apply` has one meaning |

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
# gripsack.toml, after [tools], [env] and [files], which every machine has:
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
