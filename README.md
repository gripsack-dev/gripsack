<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="doc/logo-dark.svg">
  <img src="doc/logo-light.svg" width="96" height="96" alt="Gripsack logo: the brackets of a TOML table as a bag with a grip">
</picture>

# Gripsack

**Your tools, environments and dotfiles in one TOML file.**

[gripsack.dev](https://gripsack.dev) · [Get started](https://gripsack.dev/start.html) · [Reference](https://gripsack.dev/reference.html) · [Outside Gripsack](https://gripsack.dev/outside.html) · [Wiki](https://github.com/gripsack-dev/gripsack/wiki)

</div>

Gripsack pins tools from GitHub releases, Git and Conda, runs commands in named environments, and owns the files it places in your home directory. `grip plan` shows every change before it happens. `grip apply` makes a generation you can roll back to.

One static Rust binary. No daemon, no root. **Linux x86_64 and WSL2.**

> [!NOTE]
> Gripsack 1.x uses `gripsack.toml` and does not read pre-1.0 (`gripsack.ts`) configuration or state. [Coming from 0.6x](https://github.com/gripsack-dev/gripsack/wiki/Migrating-to-1.0)

## One file

`gripsack.toml` is data: no includes, conditions, loops or variables. This is a whole project file.

```toml
[tools]
python = { conda = "python", version = "3.13", with = ["pytest", "numpy"], bin = ["python", "pytest"] }
ruff   = "github:astral-sh/ruff"
just   = "github:casey/just"

[env]
PYTHONDONTWRITEBYTECODE = "1"
```

```sh
grip shell               # lock the tools, then a shell that has them
grip run -- just test    # one command, from any subdirectory
git add gripsack.toml gripsack.lock
```

`grip` finds the file by walking up from the current directory, as Cargo does. A colleague who clones the repository and runs `grip shell` gets the same bytes, because the lock names them.

A home workspace is the same file in `~/.config/gripsack`, usually a symlink to your dotfiles repository:

```toml
[tools]
ripgrep = "github:BurntSushi/ripgrep"
nvim    = "github:neovim/neovim"
python  = "conda:python@3.13"

[env]
EDITOR = "nvim"

[files]                              # home/ is linked into ~ file by file; these are the exceptions
"~/.config/git/config" = "copy"      # a real file; your edits are kept
"~/.bashrc"            = "block"     # only the lines between two markers
```

```sh
grip plan                # what would change in $HOME
grip apply               # make the change: generation 1
grip rollback            # back to the previous generation
grip release ~/.bashrc   # stop managing a file and keep it as it is
```

The owner's own configuration, 31 tools and 50 files, is about 60 lines. [Get started](https://gripsack.dev/start.html) builds a file one table at a time, and the [reference](https://gripsack.dev/reference.html) lists every table and every command.

## What it manages

Three things, and nothing else.

### A shell for a project

`[tools]` and `[env]` describe the tools and variables of one project. `grip shell` starts a shell that has them, and `grip run -- CMD` runs one command. Nothing is deployed, no generation is made, and your login shell stays as it was. Named environments (`[environments.cpp.tools]`) are entered with `grip shell -e cpp`.

Inside, `GRIPSACK_SHELL` names the shell (`api`, or `api:cpp` for `-e cpp`) and `GRIPSACK_ROOT` is the project's directory, as `VIRTUAL_ENV` is for a Python environment. Gripsack does not touch your prompt; the prompt reads the variable. With [Starship](https://starship.rs):

```toml
# ~/.config/starship.toml
[env_var.GRIPSACK_SHELL]
format = "[🎒 $env_value]($style) "
style  = "bold green"
```

Without a prompt framework, one line in `~/.bashrc` or `~/.zshrc` does it: `PS1="${GRIPSACK_SHELL:+($GRIPSACK_SHELL) }$PS1"`.

### Your home directory

Everything under `home/` in the home workspace is linked into `~` file by file. `[files]` holds the exceptions, and every destination has an owner:

| In `[files]` | The destination is | Use it for |
|---|---|---|
| (a file under `home/`) | A link to read-only content in the store | Configuration the application only reads |
| `"copy"` | A real file. Later edits are detected and kept | Files the application rewrites |
| `{ patch = { KEY = VALUE } }` | Those keys of a JSON, TOML or INI file; the others stay its program's | Settings an application writes too |
| `"seed"` | A real file, written once and yours from then on | State an application starts from |
| `{ absent = true }` | Nothing. What was there comes back when you go back | Files that should not exist |
| `"block"` | One section of a file, between markers | Shared files such as `~/.bashrc` |

Every command of every tool becomes a link in `~/.local/bin` (or the directory an environment names with `bin`) that resolves to the pinned executable. `{ copy = "PATH", private = true }` keeps a copy readable by you alone. Gripsack writes a destination only when it is absent or still holds what Gripsack last put there; a file it did not write is refused unless you pass `--take-over`.

### The lock

A GitHub release, a Git revision or a whole Conda solve is a tool. `grip update` resolves it and records the exact version and hash in `gripsack.lock`, the only place versions live. Nothing installs into a global prefix, and nothing moves until you update again. Commit the lock, and another machine gets the same versions.

```sh
grip update              # resolve everything
grip update ripgrep      # move one tool
grip update --check      # report what would move
```

## Plan, apply, go back

1. **Read the plan.** `grip plan` lists every file that would be written, linked or left alone, before anything is touched. Planning downloads no package.
2. **Apply it as one step.** Each destination is checked again for your own edits, and one atomic rename makes the new generation current.
3. **Return to an earlier state.** Each apply keeps a generation. `grip rollback` restores its files from retained bytes. Nothing is downloaded or rebuilt.

The rules that decide what may be written, deleted or recovered after a crash live in a small Rust kernel, [`crates/gripsack-kernel`](crates/gripsack-kernel), and they are proved in Lean in [`proofs/`](proofs/). [What is proved and what is assumed](https://github.com/gripsack-dev/gripsack/wiki/Guarantees)

Generations protect managed files and command links. They do not undo what a hook or one of your own programs did. Keep independent backups of anything irreplaceable.

## Outside Gripsack

Earlier releases also ran containers, scheduled jobs, executed task graphs and evaluated TypeScript. Gripsack 1.0 removes all of that. Each need already has a tool that does it properly, and Gripsack manages that tool's files like any others.

| Need | Now |
|---|---|
| Services | A `compose.yaml` is an ordinary managed file. Docker Compose runs it |
| Scheduled jobs | A systemd `.service` and `.timer`, deployed from your home workspace |
| Tasks | A `justfile` or `Makefile`, run as `grip run -- just test` |
| Scripted configuration | Any program that writes `gripsack.toml`. Gripsack reads data and runs no generator |

[Outside Gripsack](https://gripsack.dev/outside.html) has a worked recipe for each.

## Install

```sh
curl -fsSL https://gripsack.dev/install.sh | sh
grip --version
```

The script downloads the latest release, checks it against the published SHA-256 and puts `grip` in `~/.local/bin`. Releases are not signed: the checksum detects a corrupt download, not a replaced one. Later, `grip self-update` replaces the binary in place.

## Documentation

- [Get started](https://gripsack.dev/start.html): from an empty directory to a deployed home you can roll back
- [Reference](https://gripsack.dev/reference.html): every table of `gripsack.toml` and every `grip` command
- [Outside Gripsack](https://gripsack.dev/outside.html): services, scheduled jobs, tasks and generated configuration
- On the wiki: [Changelog](https://github.com/gripsack-dev/gripsack/wiki/Changelog) · [FAQ](https://github.com/gripsack-dev/gripsack/wiki/FAQ) · [Coming from 0.6x](https://github.com/gripsack-dev/gripsack/wiki/Migrating-to-1.0) · [Operations](https://github.com/gripsack-dev/gripsack/wiki/Operations) · [Guarantees](https://github.com/gripsack-dev/gripsack/wiki/Guarantees) · [Design history](https://github.com/gripsack-dev/gripsack/wiki/Design-history)

## Development

```sh
python3 scripts/local_ci.py test          # fmt + clippy + cargo test, and the script tests
docker compose run --build --rm e2e       # flow tests against the real binary
docker compose run --build --rm audit     # cargo audit of both lockfiles
docker compose run --build --rm proofs    # Lean proofs over the kernel translation
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for issue intake and design review, and [AGENTS.md](AGENTS.md) for engineering agreements. Report security problems as described in [SECURITY.md](SECURITY.md).

MIT licensed.
