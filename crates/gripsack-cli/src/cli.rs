//! Spec: docs/spec/cli.md
//!
//! The command line as clap types, and nothing else. The commands and
//! their options are the table of docs/spec/cli.md; `tests/help.rs` of the
//! binary holds the help this prints to its snapshots (`CLI-1`).

use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// `grip`: the options every command takes, and the command.
#[derive(Parser)]
#[command(
    name = "grip",
    version,
    about = "Your tools, environments and dotfiles in one TOML file",
    arg_required_else_help = true
)]
pub struct Cli {
    /// Act as if started in DIR
    #[arg(short = 'C', global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,
    /// Use the home workspace, skipping the search for a gripsack.toml
    #[arg(long, global = true)]
    pub home: bool,
    /// Fail instead of completing the lock
    #[arg(long, global = true)]
    pub locked: bool,
    /// Answer yes to confirmations
    #[arg(long, global = true)]
    pub yes: bool,
    /// Show progress in pipes and phase timings for lock and apply
    #[arg(long, global = true)]
    pub verbose: bool,
    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

/// What `grip shell --help` says about the prompt (docs/spec/env.md, "A prompt").
const SHELL_PROMPT: &str = "\
Inside the shell, GRIPSACK_SHELL names it (`api`, or `api:cpp` with `-e cpp`;
`default` or the environment's name in the home workspace) and GRIPSACK_ROOT
is the workspace's directory. Your prompt is not changed. To show the name
with Starship, add to ~/.config/starship.toml:

  [env_var.GRIPSACK_SHELL]
  format = \"[🎒 $env_value]($style) \"
  style  = \"bold green\"

In plain bash or zsh: PS1=\"${GRIPSACK_SHELL:+($GRIPSACK_SHELL) }$PS1\"";

/// The commands of 1.0.0, in the order `grip --help` lists them, and the
/// names reserved for later releases.
#[derive(Subcommand)]
pub enum Command {
    /// Write a starter file; with --home, make this directory the home workspace
    Init {
        /// The directory to initialise, instead of the current one
        // Its own id: `dir` is the global `-C DIR`.
        #[arg(value_name = "DIR")]
        directory: Option<PathBuf>,
        /// Make the directory the home workspace: keep its file, create home/ and link it
        #[arg(long)]
        home: bool,
    },
    /// Validate the file and the lock, offline
    Check {
        /// Write the diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Complete the lock
    Lock {
        /// Exit 1 if the lock would change
        #[arg(long)]
        check: bool,
        /// Write the lock result and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Move pins: all of them, or the named tools
    Update {
        /// The tools whose pins move, instead of all
        #[arg(value_name = "NAME")]
        names: Vec<String>,
        /// Report and exit 1 if something would move
        #[arg(long)]
        check: bool,
        /// Write the update survey and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Fetch and unpack what the environment needs
    Sync {
        /// The environment to prepare.
        #[command(flatten)]
        env: EnvArg,
        /// Write the sync result and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Run one command in the environment
    Run {
        /// The environment to run it in.
        #[command(flatten)]
        env: EnvArg,
        /// Refuse any command not declared by the environment (never fall back to caller PATH)
        #[arg(long)]
        declared: bool,
        /// The command and its arguments
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },
    /// Start $SHELL in the environment
    #[command(after_long_help = SHELL_PROMPT)]
    Shell(EnvArg),
    /// List the change in $HOME
    Plan {
        /// The environment to deploy: `default`, or one of the file; the current generation's when absent
        #[arg(value_name = "ENV")]
        env: Option<String>,
        /// Exit 1 if apply would change anything
        #[arg(long)]
        check: bool,
        /// Write the plan and the diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
        /// Preview rolling back to generation N (or the previous generation), without reading the workspace
        #[arg(
            long,
            num_args = 0..=1,
            value_name = "N",
            conflicts_with_all = ["check", "env", "locked"]
        )]
        rollback: Option<Option<u64>>,
    },
    /// Make the change in $HOME
    Apply {
        /// The environment to deploy: `default`, or one of the file; the current generation's when absent
        #[arg(value_name = "ENV")]
        env: Option<String>,
        /// Replace drifted destinations, keeping your version: the named ones, or all when no PATH follows; write it after ENV
        #[arg(long, num_args = 0.., value_name = "PATH")]
        take_over: Option<Vec<PathBuf>>,
        /// Write the apply result and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Return to an earlier generation
    Rollback {
        /// The generation to return to, instead of the one before the current
        #[arg(value_name = "N")]
        generation: Option<u64>,
        /// Write the rollback result and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Stop managing a path and leave what it shows as a plain file
    #[command(visible_alias = "detach")]
    Release {
        /// Managed files, or directories with managed files, to let go
        #[arg(required = true, value_name = "PATH")]
        paths: Vec<PathBuf>,
    },
    /// List the generations
    Generations {
        /// Write the generations and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// The home generation and the lock at a glance; with a path, who owns it
    Status {
        /// A path in $HOME: say whether a generation manages it
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
        /// Write the status and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Delete what nothing kept needs
    Gc {
        /// List what would be deleted, and delete nothing
        #[arg(long)]
        dry_run: bool,
        /// Keep the newest N generations, instead of `keep_generations`
        #[arg(long, value_name = "N")]
        keep: Option<u64>,
        /// Write the collection result and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Check the installation; re-hash the store; drop what is corrupt
    Doctor {
        /// Re-hash every object of the store
        #[arg(long)]
        store: bool,
        /// Delete the objects that are corrupt
        #[arg(long)]
        repair: bool,
        /// Write the checkup and diagnostics as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Replace grip with the latest release
    SelfUpdate(SelfUpdateArgs),
    /// Add tools to `[tools]` and complete the lock
    Add {
        /// The environment whose tools table to edit
        #[command(flatten)]
        env: EnvArg,
        /// Tool name in `gripsack.toml` (one SPEC only; required for `url:`)
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Tool specifications: `KIND:LOCATION[@VERSION]` or `OWNER/REPO[@VERSION]`
        #[arg(required = true, value_name = "SPEC")]
        specs: Vec<String>,
    },
    /// Remove tools from `[tools]` and the lock
    Remove {
        /// Tool names to remove
        #[arg(required = true, value_name = "NAME")]
        names: Vec<String>,
    },
    /// Copy a home file or directory into `home/` without modifying `$HOME`
    Adopt {
        /// The environment layer (`home.ENV/` and `[environments.ENV.files]`)
        #[command(flatten)]
        env: EnvArg,
        /// Manage the adopted file as a copy (`"~/P" = "copy"` in `[files]`), required for private files
        #[arg(long, group = "mode")]
        copy: bool,
        /// Write the file once where there is none (`"~/P" = "seed"`)
        #[arg(long, group = "mode")]
        seed: bool,
        /// Manage only the lines between the markers in the file (`"~/P" = "block"`)
        #[arg(long, group = "mode")]
        block: bool,
        /// Manage only these keys of a settings file; repeat it or separate them by commas
        #[arg(long, group = "mode", value_name = "KEYS", value_delimiter = ',')]
        patch: Vec<String>,
        /// A file or directory inside `~` to adopt
        #[arg(value_name = "PATH")]
        path: PathBuf,
    },
    /// Print the environment for eval, or inspect it as JSON
    Env {
        /// The environment to print.
        #[command(flatten)]
        env: EnvArg,
        /// Shell syntax to emit: sh (POSIX) or fish
        // The default as text: `default_value_t` makes the derive unwrap the
        // value's name at run time.
        #[arg(long, value_enum, default_value = "sh", value_name = "SHELL")]
        shell: EnvShell,
        /// Write the environment and its commands as one JSON object to stdout
        #[arg(long)]
        json: bool,
    },
    /// Print the shell hook that activates environments on cd
    Hook {
        /// The shell to initialize: bash, zsh or fish
        #[arg(value_enum, value_name = "SHELL")]
        shell: HookShellArg,
    },
}

/// `--shell` of `grip env`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EnvShell {
    /// POSIX sh, bash and zsh
    Sh,
    /// Fish shell
    Fish,
}

/// `SHELL` of `grip hook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookShellArg {
    Bash,
    Zsh,
    Fish,
}

/// `-e ENV` of `sync`, `run` and `shell`.
#[derive(Args)]
pub struct EnvArg {
    /// The environment to use: `default`, or one of the file
    #[arg(short = 'e', long = "env", value_name = "ENV")]
    pub env: Option<String>,
}

/// `grip self-update`. The version is validated where it is used, because
/// the rules for a release version belong to the installer.
#[derive(Debug, Args)]
pub struct SelfUpdateArgs {
    /// Exit 1 if a newer release exists, and replace nothing
    #[arg(long, conflicts_with = "reinstall")]
    pub check: bool,
    /// Verify and replace the installed release with itself
    #[arg(long, conflicts_with = "check")]
    pub reinstall: bool,
    /// The exact release to install, instead of the latest; never an older one
    #[arg(long, value_name = "VERSION")]
    pub version: Option<String>,
}
