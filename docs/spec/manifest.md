# The manifest: reading `gripsack.toml`

## Purpose

Turn the bytes of a `gripsack.toml` into a `Manifest` value in which every name, path and reference is already valid, with a source span on every node. Later stages take a `Manifest` and never re-check it. Reading runs nothing and touches nothing.

## Code

`gripsack-manifest`: `lib.rs`, `syntax.rs` (TOML to a spanned tree), `lower/` (tree to model, one file or directory per table; `lower/value.rs` reads every value), `model.rs` (the types), `value.rs` (the values and their fold), `names/mod.rs`, `names/declared.rs`, `names/path.rs`, `names/url.rs`, `names/conda.rs`, `names/version.rs`, `names/digest.rs` (the newtypes), `spec.rs` (the spec digest), `resolve/`, `home/candidates.rs`, `home/destinations.rs`, `home/files.rs`, `home/hooks.rs`, `home/interpreter.rs`, `home/listing.rs`, `home/mod.rs`, `home/pattern.rs`, `home/plan.rs`, `home/stack.rs`, `home/tools.rs`, `home/tree.rs`.

## Interface

```rust
pub fn read(file: FileId, text: &str) -> Result<Manifest, Report>;          // all checks, or every diagnostic found

pub struct Manifest {
    pub name: Option<Spanned<ProjectName>>,         // project only: label for GRIPSACK_SHELL (#690)
    pub defaults: Defaults,                         // [defaults] libc, glibc
    pub tools: Map<ToolName, Spanned<Tool>>,        // the default environment
    pub env: Map<VarName, Spanned<EnvValue>>,
    pub environments: Map<EnvName, Environment>,    // extends, glibc (1.1), tools, env, and for home: files, hooks, mirrors, bin (1.1), activate_in (#326)
    pub files: Map<Destination, Spanned<FileRule>>,
    pub mirrors: Map<UrlPrefix, Spanned<UrlPrefix>>,   // home only: where to fetch from (store.md)
    pub hooks: Map<HookName, Spanned<Hook>>,
    pub home: HomeSettings,                         // keep_generations (5), exclude, bin (1.1)
}
pub struct Tool { pub source: Source, pub version: Option<VersionReq>, pub asset: Option<Glob>,
                  pub bin: Option<Vec<Bin>>, pub with: Vec<MatchSpec>, pub channels: Vec<Channel>, pub glibc: Option<Version> }
pub enum Bin { Name(CommandName), Alias { name: CommandName, path: RelPath }, Launcher { name: CommandName, run: LaunchSpec } }   // Launcher: #611
pub struct LaunchSpec { pub program: LaunchProgram, pub args: Vec<LaunchArg> }
pub struct LaunchProgram { pub tool: Option<ToolName>, pub path: RelPath }
pub enum LaunchArg { Literal(String), Path { tool: Option<ToolName>, path: RelPath, prefix: String }, Home { path: RelPath, prefix: String } }
pub enum Source { Github { host: Option<GithubHost>, owner: Owner, repo: Repo }, Conda { package: PackageName }, Git { url: GitUrl }, Url(HttpsUrl), UrlParts(Map<RelPath, HttpsUrl>), Path(RelPath), Editable(RelPath) }
pub enum FileRule { Link(Origin), WholeLink { path: RelPath, exclude: Vec<Glob> }, Copy(Origin), Block(Origin), Tool { tool: ToolName, path: Option<Glob> }, Symlink(ExternalTarget) }
pub enum Origin { Mirror, Workspace { path: RelPath, exclude: Vec<Glob> } }   // "link" is Link(Mirror)
pub struct Hook { pub run: RelPath, pub env: Map<VarName, Spanned<HookValue>>, pub inputs: Vec<Spanned<InputSelector>> }   // inputs: 1.3, #795
pub enum HookValue { Literal(String), UnderHome(RelPath), Tool { tool: ToolName, path: Option<Glob> }, Destination(Spanned<Destination>) }
pub enum InputSelector { Workspace(Glob), Destination(Glob), Variable(VarName), Tool { tool: ToolName, path: Option<Glob> }, Hook(HookName) }

pub fn resolve(m: &Manifest, lock: &Lock, env: Option<&EnvName>, host: &HostFacts) -> Result<ResolvedEnv, Report>;
pub fn declared(m: &Manifest, lock: &Lock, env: Option<&EnvName>) -> Result<ResolvedEnv, Report>;   // resolve without the host check
pub fn wanted(m: &Manifest) -> Wanted;                                       // the trees, scripts and hook workspace globs (`hook_globs`) the engine lists
pub fn home_plan(m: &Manifest, lock: &Lock, env: Option<&EnvName>, tree: &WorkspaceListing) -> Result<HomePlan, Report>;

pub struct HomePlan { pub env: Option<EnvName>, pub destinations: Vec<DestinationPlan>, pub hooks: Vec<HookPlan>,   // hooks in scheduled topological order
                      pub tools: Vec<ResolvedTool>, pub commands: Map<CommandName, StorePath>, pub vars: Map<VarName, EnvValue>,
                      pub mirrors: Vec<(UrlPrefix, UrlPrefix)>, pub warnings: Vec<Diagnostic> }
pub struct DestinationPlan { pub destination: Destination, pub mode: Mode, pub content: Content, pub command: bool,
                             pub layer: Option<EnvName>, pub span: Option<Span> }
pub enum Content { File { path: RelPath, leaf: Leaf }, WholeTree { path: RelPath, exclude: Vec<Glob> }, Tool { tool: ToolName, path: ToolPath }, External { target: ExternalTarget }, Launcher { owner: ToolName, command: CommandName, run: ResolvedLaunch } }   // a file or whole directory (#612) of the workspace, a tool's tree or an entry of it, an external link's target, or a command launcher (#611)
pub enum ToolPath { Root, Path(RelPath), Glob(Glob) }                        // the engine finds a glob's one match in the tree (E0126)
pub struct HookPlan { pub name: HookName, pub script: RelPath, pub interpreter: Interpreter, pub env: Vec<(VarName, HookVar)>,
                      pub inputs: Vec<ResolvedHookInput>, pub predecessors: Vec<HookName>, pub layer: Option<EnvName> }
pub enum Interpreter { Environment { tool: ToolName, path: RelPath }, Machine { program: String, argument: Option<String> } }
```

`Map` is an ordered map keyed by a newtype. `Spanned<T>` is a value with its byte range. `resolve` and `home_plan` are pure joins: the engine supplies the listing of `home/` and the host facts as data. The plan is everything a generation is made from: the destinations (a command of a tool, a file of the merged home tree, an entry of the merged `[files]` table), the hooks with their interpreters, the tools all of these name, the session's variables and the download mirrors. `home_plan` takes no host facts, so it plans any environment on any machine; whether this machine can run a tool is `resolve`'s question, asked by `apply`.

## Stages

```text
bytes ──syntax──► Doc (spanned TOML tree) ──lower──► Manifest ──resolve(+Lock)──► ResolvedEnv / DestinationPlan
```

| Stage | Does | Fails with |
|---|---|---|
| `syntax` | The `toml` crate's spanned document parser (`toml::de::DeTable::parse`), without `serde`: spans on every key and value, duplicate keys refused | `E0101` |
| `lower` | One hand-written function per table. Each takes the keys it knows out of the table; what is left is an unknown key. Strings become newtypes through their only constructor | `E0102` to `E0111` |
| cross-checks, inside `read` | A layer declares a tool name once, and two layers may declare one name for two tools ([lock.md](lock.md)); every `tool = "NAME"` and hook reference exists; every name in `extends` is another environment, listed once, and none reaches itself; every `{ remove = true }` outside `files` removes something ([machines.md](machines.md)); `PATH` not replaced; `schema`, if present, is `1` | `E0121` to `E0129`, `E0135` |

There is no separate `validate`. A `Manifest` exists only as the result of `read`, so holding one is the proof that it was checked. A file that replaces `PATH` is refused, because a command would not find the system's programs ([env.md](env.md)):

<!-- example: fails E0123 -->
```toml
[env]
PATH = "~/bin"
```

**Values** (#942). A variable of `[env]`, of `[environments.NAME.env]` and of a hook's `env` is read by one function, `lower/value.rs`, into one type, `EnvExpr`:

| Written | Means |
|---|---|
| `"TEXT"` | The text. A leading `~/` is the home directory |
| `{ home = "REL" }` | The same as `"~/REL"` |
| `{ tool = "NAME" [, path = "GLOB"] }` | A tool's tree, or the one entry of it that `path` names |
| `{ dest = "~/PATH" }` | In a hook only: a destination the environment deploys |
| `{ caller = true }` | The value the variable has where the command is started |
| `[VALUE, …]` | The values, joined by `:`. Not empty, and with the caller's value at most once |
| `{ set = VALUE }`, `{ set = [VALUE, …] }` | The same as the value or the list |
| `{ prepend = [VALUE, …], append = [VALUE, …] }` | What the variable is without this line, between the two lists. One of them is enough |
| `{ unset = true }` | No variable |

```toml
[env]
MANPATH = { prepend = ["~/.local/share/man"] }
PATH = { append = ["~/bin"] }
LESS = { unset = true }

[environments.work.env]
MANPATH = { prepend = ["/opt/corp/man"] }     # before what the default put there
```

How layers of one variable compose is in [machines.md](machines.md); what becomes of the caller's value is in [env.md](env.md). `[files]` and `inputs` read `{ tool, path }` with the same function. An argument of a launcher is the same `ValueAtom` with a `prefix`; its strings stay as written, `~/` included, and its paths are exact.

**Short and table forms.** `"github:OWNER/REPO@VERSION"` and `{ github = "OWNER/REPO", version = "VERSION" }` lower to the same `Tool`. The grammar of the string is `KIND ":" LOCATION ["@" VERSION]` with `KIND` one of `github conda git url path`; any other value is `E0104`. `asset`, `bin`, `with`, `channels`, `glibc` and `host` have no place in the string: a tool that needs one is written as a table.

**Another GitHub.** `{ github = "OWNER/REPO", host = "ghe.corp.example" }` names a repository on a GitHub Enterprise Server. The host is part of the source, so it is in the spec digest and in the lock. It is a name and nothing else: a scheme, a port, a path or a user is `E0111`, and so is `github.com`, which is what no `host` means. A token is never written here ([store.md](store.md), Credentials). `host` on any other source is `E0109`.

**A tool made of parts** (1.1, #633, [RFC](../rfcs/2026-12-06-url-tool-parts.md)). `url` takes a string or a table. A string is the single-file tool, unchanged in every byte of the manifest, spec and lock. A table maps a path in the tool's tree to an `https` URL, `{ "MartianMono-Regular.ttf" = "https://…/MartianMono-Regular.ttf", "cetz/0.3.4" = "https://…/cetz-0.3.4.tar.gz" }`, and lowers to `Source::UrlParts`; it has no short form. Each path is a `RelPath` (`E0106` otherwise). Two paths where one is the other or a directory above it, ASCII case ignored, cannot share one tree and are `E0129`, at the second, as for destinations: the file is written on one filesystem and unpacked on another (`gripsack_kernel::parts::clash`, the decision the store uses). An empty table is `E0103`. `asset` is `E0109`, as on any `url:` tool; `bin` and `glibc` keep their meaning. No command is inferred for such a tool: it exposes only what `bin` names.

**Removal** (2.0, #941). In a table `tools`, `env`, `files`, `hooks` or `mirrors` of an environment, `KEY = { remove = true }` takes KEY from the layers before it ([machines.md](machines.md), Fold). `remove` is `true` and stands alone: another value is `E0103`, another key beside it `E0102`. The entry is no declaration, so it does not make a tool name used twice.

**Command launchers** (#611, [RFC](../rfcs/2026-12-05-command-launchers.md)). A tool's `bin` array also accepts a launcher entry `{ COMMAND = { run = [PROGRAM, ARG, …] } }`, where `COMMAND` is a `CommandName` and `run` is a non-empty array (`E0103` when empty or wrong type). `PROGRAM` is a table `{ path = REL [, tool = NAME] }` (`RelPath` and optional `ToolName`): never a string, command alias, launcher, shell snippet, or `PATH` search. `path` is relative to the tool declaring the command unless `tool` names another concrete tool of the resolved environment; an explicit `bin = []` on that tool does not hide its tree. Unbound or out-of-scope `tool` references are refused (`E0121`) in every environment that exposes the launcher. Each `ARG` is one of: a literal TOML string (no NUL byte, `E0106`), `{ path = REL [, tool = NAME] [, prefix = STRING] }`, or `{ home = REL [, prefix = STRING] }`. Unknown keys (`E0102`), mixing `home` with `path`/`tool` (`E0103`), NUL bytes in any string or prefix (`E0106`), and absolute paths or `.`/`..` components in `REL` (`E0106`) are refused. Duplicate command names across direct exports and launchers together are `E0215`. A tool with launchers keeps `tree::commands` unchanged for direct exports; launchers are never inferred.

```toml
[tools]
runtime = { path = "tools/runtime", bin = [] }
server  = { path = "tools/server", bin = [{ tsserver = { run = [{ tool = "runtime", path = "bin/node" }, { path = "lib/tsserver.js" }] } }] }
python  = { conda = "python", bin = [{ py = { run = [{ path = "bin/python3" }, "-I", "-X", { home = ".cache/grip-py", prefix = "pycache_prefix=" }] } }] }
```

**`[defaults]`.** `libc = "musl" | "gnu"` is the preference of [select.md](select.md). `glibc = "2.28"` is the glibc the lock is made for, on whatever machine it is made ([lock.md](lock.md)): the default of a tool's own `glibc`, which a `conda:` tool solves for and a `github:` or `url:` tool may not exceed. A tool's `glibc` on a `git:`, `path:` or `editable:` source is `E0109`.

**`[environments.NAME] glibc`** (1.1, #632) is the glibc of the machines that apply that environment, in the same grammar. The glibc of an environment is the latest of its layers that states one, the default layer's being `[defaults] glibc`. The glibc a tool is **held to** (`layers::stated_glibc`) is its own `glibc`; else the least glibc of the environments that contain it (an environment contains a declaration when, of the layers that give the name, the declaring one is its latest), `default` first and then by name, the first of equal values winning; else none, the locking machine's. A 1.0.x reader refuses the key (`E0102`) and changes nothing (`e2e/test_old_reader.py`, case `environment-glibc`). With no environment `glibc`, that is `[defaults] glibc`, as in 1.0 ([RFC](../rfcs/2026-12-06-environment-glibc.md)).

**Seeds, absence and private copies** (2.0, #947).

```toml
[files]
"~/.config/app/state.json" = "seed"                                       # home/.config/app/state.json, once
"~/.config/tool/config.toml" = { seed = "tool/config.toml", private = true }
"~/.config/tool/token" = { copy = "secrets/token", private = true }       # 0600
"~/.config/old-tool.conf" = { absent = true }
```

`seed` takes the forms of `copy`: the string, for the file under `home/`, or a workspace path, a file or a tree, with `exclude`. `private` is a boolean of `{ copy }` and `{ seed }` only (`E0102` elsewhere, `E0103` for another value). `absent` is `true` and stands alone: another value is `E0103`, another key beside it `E0102`. It has no source; a file under `home/` at that destination is refused as hidden, like under any entry with a source of its own. What each does is in [deploy.md](deploy.md). An entry of an environment replaces the default's for the same destination; `{ remove = true }` takes an entry away and says nothing about the path, where `{ absent = true }` says that nothing is there.

**Some keys of a file** (2.0, #948).

```toml
[files]
"~/.config/app/settings.json" = { patch = { theme = "dark", editor = { size = 14 }, "files.exclude" = ["target"] } }
"~/.config/tool/config" = { patch = { user = { name = "A B" } }, format = "ini" }
"~/.config/other.toml" = { patch = "patches/other.toml" }
```

A table is taken apart: each value below it is a key to own, named by its path. Any other value, an array too, is owned whole. A quoted key is one name whatever dots it has, as in TOML: `editor.size` is `size` in `editor`, `"editor.size"` is one key. `patch` as a string is a workspace file in the destination's format whose keys and values are the patch. The format is that of the destination's extension (`.json`, `.jsonc`, `.toml`, `.ini`) or `format = "json"`, `"toml"` or `"ini"`; a name that says none is `E0103`. So are a patch or a table without keys, a value the format cannot write (a date in JSON, an array in INI) and an INI key below a section and a name. The table takes no other key (`E0102`). What it does is in [patch.md](patch.md).

**An external link** (1.1, #613, [RFC](../rfcs/2026-12-05-external-symlink.md)). `{ symlink = "/PATH" }` or `{ symlink = "~/PATH" }` (#942) deploys a link to a path Gripsack does not manage, such as a vendor's program or a script of another checkout:

```toml
[files]
"~/.local/bin/clangd" = { symlink = "/opt/corp/bin/clangd" }
"~/.local/bin/helper" = { symlink = "~/workspace/tools/helper" }
```

The value is an `ExternalTarget`: a normalized path from `/` or `~/`, kept as written and never read, which may not exist yet; `~/` becomes the home directory of the machine when the plan is staged. A relative path, any other `~`, `$`, a glob character (`*`, `?`, `[`), an empty, `.` or `..` component, a trailing `/`, a NUL, and `/` or `~/` alone are `E0106`. The table takes no other key (`exclude` is `E0102`; another mode beside it is `E0103`). The destination follows every rule of other `[files]` keys, the hidden-file and clash checks included. The target is not in `wanted`: the engine lists nothing for it. That it is the destination itself, or under the state directory, is found when the plan is staged (`E0516`, [deploy.md](deploy.md)); nothing resolves it.

**A whole-directory link** (#612, [RFC](../rfcs/2026-12-05-whole-directory-links.md)). `{ link = "REL/", whole = true }` deploys a workspace directory as one read-only symlink to a shared store tree (`whole = false` is ordinary per-leaf expansion). A single trailing `/` on `link` is accepted in this form and canonicalizes away to `RelPath`; multiple trailing slashes, an absolute path, or empty, `.` or `..` components are `E0106`. `whole` on `copy`, `block`, `{ tool }` or `{ symlink }` is `E0102`, and a non-boolean `whole` is `E0103`; implicit/mirror string rules cannot opt in. The source must be a workspace-relative **real directory** (not a file, missing path, symlink, or behind a symlink ancestor: `E0126`); `exclude` filters entries relative to that directory root before hashing without merging implicit `home.NAME/` descendants, and an empty directory is allowed. Equal destination keys fold by the existing layer rules. Once effective entries are known, any whole-directory link that overlaps a differently keyed ancestor or descendant (including implicit `home/` files, commands, another whole link, or a case alias) is refused before stage with `E0129`, identifying both declarations.

```toml
[files]
"~/.config/app/plugin" = { link = "plugins/sample/", whole = true, exclude = ["*.tmp"] }
```

**The command directory** (1.1, #610, [RFC](../rfcs/2026-12-05-environment-bin-directory.md)). `[home] bin = "DIR"` and `[environments.NAME] bin = "DIR"` name the one directory a home environment's commands are linked into, instead of `~/.local/bin`:

```toml
[environments.remote]
bin = "/usr/local/bin"
```

The value is a `Destination` that names a directory: `~/P` or `/P` with normal components, so `/`, `~`, a trailing `/`, an empty, `.` or `..` component and a NUL are `E0106`, and a value that is not a string is `E0103`. This `bin` is a directory, not a tool's `bin` table or `PATH`. Which layer's value holds is [machines.md](machines.md)'s fold: the last layer that states one. `~/.local/bin` stated explicitly is the default, and gives what 1.0 gives. In a project the key is not deployed and `check` says so (`W0130`), like `[files]`.

**Directory activation (`activate_in`, #326).** `[environments.NAME] activate_in = ["~/workspace/cpp"]` in the home workspace binds a home environment to directories that are not projects: when `grip hook` or `grip env` runs in a matching directory (or any subdirectory beneath it) with no enclosing project `gripsack.toml`, the environment with the longest matching `activate_in` prefix is selected. Each entry is a directory `Destination` (`~/PATH` or `/PATH`; `E0106` otherwise, `E0103` when not an array of strings). Two environments claiming the same directory (ASCII case ignored) are refused with `E0129`. In a project workspace, `activate_in` is ignored and `grip check` warns `W0130`. A 1.0.x reader refuses `activate_in` with `E0102` and changes nothing (`e2e/test_old_reader.py`, case `activate-in`).

**Project prompt name** (#690). Optional top-level `name = "lc-cpp"` sets the project label in `GRIPSACK_SHELL` (`NAME` for the default environment, `NAME:ENV` for a named environment; [env.md](env.md)) instead of the project directory's name, and affects nothing else. It is a `ProjectName` (`[A-Za-z0-9][A-Za-z0-9._+-]*`, at most 64 bytes; `E0105` otherwise, `E0103` when not a string). The home workspace refuses `name` with `E0134`. A 1.0.x reader refuses `name` with `E0102` and changes nothing (`e2e/test_old_reader.py`, case `project-name`).

**No tombstones.** A key of an earlier candidate schema (`schema_version`, `[packages]`, `[profiles]`, `layout`, …) is an unknown key like any other (`E0102`). Nothing was released with those keys, so no code knows about them.

**Collecting.** `lower` keeps going after an error in one entry and reports all of them, sorted by position. It never guesses a value to continue.

## Newtypes

| Type | Invariant, enforced by its only constructor |
|---|---|
| `ToolName`, `EnvName`, `HookName` | `[a-z0-9][a-z0-9._+-]*`, at most 64 bytes. An `EnvName` is not `default`, which names the top-level tables |
| `ProjectName` | `[A-Za-z0-9][A-Za-z0-9._+-]*`, at most 64 bytes (top-level `name` for `GRIPSACK_SHELL`, #690) |
| `CommandName` | One path component, not `.` or `..`, no `/` or NUL |
| `VarName` | `[A-Za-z_][A-Za-z0-9_]*`, not `PATH` |
| `RelPath` | Relative, `/`-separated, no empty, `.` or `..` component, no NUL |
| `Destination` | `~/` followed by a `RelPath`, or an absolute normalized path. Never inside `$GRIPSACK_HOME`. Two destinations that differ only in case are one, on every machine (`E0129`): the file is written on one filesystem and applied on another. A name under `home/` that is not UTF-8 is `E0106`; a name is never converted |
| `Glob` | Bytes with `*` and `?`; for paths `*` stops at `/` and `**` does not |
| `Owner`, `Repo`, `PackageName`, `Channel` | The host's own grammar for each |
| `GithubHost` | A DNS name in lower case with at least two labels of `[a-z0-9-]`; not `github.com` (`E0111`) |
| `HttpsUrl`, `GitUrl` | Parsed; no credentials; `https` (Git also `ssh`) |
| `UrlPrefix` | An `HttpsUrl` with no query or fragment whose path ends in `/` (`E0110`) |
| `Sha256`, `SpecDigest` | 32 bytes; 8 bytes |

Fields are private. Nothing outside `names/` can build one from a string, so a function that takes `RelPath` cannot receive `../x`.

## The spec digest

`spec` in the lock is the first 8 bytes of SHA-256 over a framed encoding of what the user declared for one tool: the source, then `version`, `asset`, `bin`, `with`, `channels`, `glibc`, each as a tag byte, a length and the bytes, absent fields as a zero tag; for a `github:` tool without `asset`, the effective `[defaults] libc` as well; for a `conda:` tool without `glibc`, the glibc it is held to (`[defaults] glibc` unless an environment that contains it states one). When `bin` declares one or more command launchers (#611), an additional framed launcher section is appended after the existing fields (absent whenever no launcher is declared, so unmodified tools retain byte-identical `spec` digests), encoding each normalized launcher in command-name order with explicit `tool` on every tool-relative word, preserved word order, and empty `prefix` canonicalized away. The source of a `github:` tool includes its `host`. The source of a tool made of parts is its (path, URL) pairs in ascending order of path, so reordering the table changes nothing and changing any path or URL changes the digest; a string `url` digests as before. Whitespace, key order, comments and the choice of short or table form do not enter it.

## Claims

| ID | Statement | Kind | Evidence |
|---|---|---|---|
| `MAN-1` | Reading takes no port: it cannot read another file, the environment or the network | type | `read(FileId, &str)`; the crate has no port in scope (TAU-A001) |
| `MAN-2` | A `Manifest` is only produced by `read`; its newtypes only by their constructors | type | Private fields; no `Default`, no `Deserialize` |
| `MAN-3` | Every key not in the RFC's tables is refused with its span; no table is open | test | `crates/gripsack-manifest/tests/unknown_keys.rs::every_table_is_closed` |
| `MAN-4` | The short and table forms of one tool give equal `Tool` values and equal spec digests | test | `crates/gripsack-manifest/tests/forms.rs::short_equals_table` |
| `MAN-5` | The spec digest changes when any declared field changes, and only then | test | `crates/gripsack-manifest/tests/spec.rs::digest_tracks_declaration` |
| `MAN-6` | The RFC's three example files read, and every diagnostic code of this component has a fixture with its exact rendering | test | `crates/gripsack-manifest/tests/fixtures.rs::rfc_examples` |
| `MAN-7` | `read` returns on every input without panicking | test | `fuzz/fuzz_targets/manifest.rs` and `crates/gripsack-manifest/tests/total.rs::arbitrary_bytes` |
| `MAN-8` | `resolve` takes every fact about a tool from the lock; a tool missing from the lock is an error, never a default | test | `crates/gripsack-manifest/tests/resolve.rs::no_guessing` |
| `MAN-9` | An environment's `glibc` changes the spec digest of a `conda:` tool exactly when it changes the glibc the tool is held to; without one, every digest is 1.0's, and a download's digest never carries it | test | `crates/gripsack-manifest/tests/spec.rs::an_environment_glibc_changes_only_the_conda_digests_it_holds` |
| `MAN-10` | The spec digest of a tool made of parts does not depend on the order of its table and changes when any of its paths or URLs changes; a string `url` keeps 1.0's digest | test | `crates/gripsack-manifest/tests/spec.rs::parts_digest` |
| `MAN-11` | `{ symlink = "/PATH" }` and `{ symlink = "~/PATH" }` lower to an external link of that exact text, which `wanted` does not list; every other spelling of the target is `E0106`, and another key beside it is refused | test | `crates/gripsack-manifest/tests/home.rs::an_external_link_names_one_path` |
| `MAN-12` | A `url` table with two paths where one is the other or lies inside it, ASCII case ignored, is `E0129`; an empty one is `E0103`; `asset` beside one is `E0109` | test | `crates/gripsack-manifest/tests/diagnostics.rs::url_parts` |
| `MAN-13` | `[home] bin` and `[environments.NAME] bin` lower to a `Destination` naming a directory; `/`, `~`, a trailing `/`, `.`, `..`, an empty component and a value that is not a string are refused with the value's span; the commands of the environment are planned in that directory, still as commands, and `~/.local/bin` stated is the default | test | `crates/gripsack-manifest/tests/diagnostics.rs::bin_directory_is_a_destination`, `crates/gripsack-manifest/tests/home.rs::bin_directory_moves_the_commands` |
| `MAN-14` | `Hook.inputs` accepts workspace globs, destination globs, `{ env }`, `{ tool [, path] }` and `{ hook }`; `Hook.env` accepts `{ dest }` checked against resolved `kernel::overlay` destinations; legacy `watch` is refused as `E0102`; unbound `{ env }`, `{ hook }` or `{ dest }` is `E0132`; hook dependency cycles are `E0133`; `Wanted::hook_globs` collects workspace globs and `HomePlan.hooks` is emitted in scheduled topological order | test | `crates/gripsack-manifest/tests/home.rs::hook_inputs_and_schedule` |
| `MAN-15` | `bin` accepts `{ COMMAND = { run = [PROGRAM, ARG, …] } }` with typed `{ path [, tool] [, prefix] }`, `{ home [, prefix] }` and literal words, refusing unknown keys, mixed forms, empty `run`, NUL bytes, escaping paths, unbound tools and duplicate command names (`E0215`); the framed launcher spec digest section is absent when no launcher is declared so 1.0 corpus digests are byte-identical | test | `crates/gripsack-manifest/tests/forms.rs::launcher_forms_and_refusals`, `crates/gripsack-manifest/tests/spec.rs::digest_unchanged_without_launchers` |
| `MAN-16` | `{ link = "REL/", whole = true }` lowers to a whole-directory link with a single trailing `/` canonicalized away (`whole = false` expands leaves as before), refuses `whole` on `copy`/`block`/`{ tool }`/`{ symlink }` (`E0102`) and non-booleans (`E0103`), refuses missing/file/symlink sources (`E0126`), and refuses any intra-generation overlap with a differently keyed ancestor, descendant, implicit home file, command, or case alias (`E0129`) | test | `crates/gripsack-manifest/tests/home.rs::whole_directory_link_forms_and_overlaps` |
| `MAN-17` | Top-level `[files] exclude = [GLOB…]` filters every workspace-directory `[files]` tree (`link`, `copy`, and `whole = true`, across `[files]` and `[environments.NAME.files]`) via the union with each entry's own `exclude` without altering `home/`, single-file entries, blocks, or `{ tool }` entries; `[environments.NAME.files] exclude` is refused (`E0102`); a manifest without `[files] exclude` yields the exact 1.0 plan | test | `crates/gripsack-manifest/tests/home.rs::shared_exclude` |
| `MAN-18` | A `{ tool = "NAME" }` entry accepts `as = "link"` (default) or `as = "copy"`, refuses other values including `as = "block"` (`E0103`), and accepts `exclude = [GLOB…]` only with `as = "copy"` (`E0102` otherwise) | test | `crates/gripsack-manifest/tests/forms.rs::tool_copy` |
| `MAN-19` | `[env]` and `[environments.NAME.env]` accept `{ tool = "NAME" [, path = "GLOB"] }` and non-empty colon-joined lists of strings and tool references, refusing unknown or environment-unreachable tools (`E0121`), empty lists (`E0103`), unknown table keys (`E0102`), and any form of `PATH` without the caller's (`E0123`) | test | `crates/gripsack-manifest/tests/forms.rs::env_tool_values` |
| `MAN-20` | Every form of a value reads the same in `[env]` and in a hook's `env`; two forms in one table, an empty list, a second caller's value and `{ dest }` outside a hook are refused | test | `crates/gripsack-manifest/tests/forms.rs::one_grammar_of_values` |
| `MAN-21` | `"seed"`, `{ seed = PATH }` and `{ copy = PATH }` with `private` and `{ absent = true }` lower to their modes and are planned with them, a tree file by file; `private` on another form, a value that is not a boolean, `absent = false` and a key beside `absent` are refused | test | `crates/gripsack-manifest/tests/home.rs::seeds_absence_and_private_copies` |
| `MAN-22` | `{ patch = { … } }` and `{ patch = PATH }` lower to the keys they name, in the format of the extension or of `format`; a name without a format, no key, a value or a key the format cannot write and any other key are refused | test | `crates/gripsack-manifest/tests/home.rs::a_patch_owns_the_keys_it_names` |

## Errors

`E01xx`. One code per cause; the table is in [cli.md](cli.md). Each diagnostic has the span of the offending key or value and, where there is one right answer, a help line with the text to write.

## Design

- **Parse, don't validate**, with **hand-written lowering instead of `serde` derives**. Derived untagged enums (string or table) lose the span and report "data did not match any variant"; a lowering function knows which key it was reading. See D-0004.
- **Newtypes with one constructor** make illegal values unrepresentable past the reader.
- **Spans throughout**: later stages (inference, resolve, the home plan) attach their diagnostics to the line that caused them.
- **A hook's `inputs` and `env`** (1.3, #795, [RFC](../rfcs/2026-12-27-generalized-hook-inputs.md)): `inputs` replaces 1.1's `watch` (`watch` is refused as `E0102`, no tombstones). Each element is a destination glob (`~/…` or `/…`), a workspace glob (`rel/…`, literal prefix never `.git`), `{ env = "NAME" }`, `{ tool = "NAME" [, path = "GLOB"] }`, or `{ hook = "NAME" }`; malformed globs are `E0107`, invalid names or `PATH` are `E0105`, unknown keys/wrong types are `E0102`/`E0103`, unknown tools are `E0121`, unbound `{ env }` (never set anywhere in the file), unbound `{ hook }` (absent from the active environment), or `{ dest = "~/…" | "/…" }` in `hook.env` absent from the environment's resolved `kernel::overlay` are `E0132`, and `{ hook }` cycles detected by `kernel::inputs::schedule_hooks` are `E0133`. A layer that replaces a hook replaces its `inputs`; lists are not merged. `wanted` exposes `hook_globs` so the engine walks workspace inputs once; `home_plan` emits `hooks` in scheduled topological order and includes `{ tool }` hook inputs in `HomePlan.tools`.
- **Sans-IO**: `home_plan` takes a listing of `home/` and of each `home.NAME/`, and the first line of each hook's script (`E0125`; [deploy.md](deploy.md), Hooks), as data, so the plan is a pure function and `grip plan` can be tested without a filesystem. How the layers of an environment are combined is in [machines.md](machines.md).
- `check` can run the workspace-file part of `home_plan` on its own. Source diagnostics use the same tree expansion, layer winners and entry spans, with or without a usable lock (D-0091).
