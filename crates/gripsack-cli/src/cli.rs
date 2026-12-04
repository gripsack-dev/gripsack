//! Spec: docs/spec/cli.md
//!
//! The command line as clap types, and nothing else. The 1.0.0 command set is
//! the RFC's command table; a command that is not built yet fails with one
//! clear error (see `commands::not_yet_implemented`).

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "grip",
    version,
    about = "Your tools, environments and dotfiles in one TOML file",
    arg_required_else_help = true
)]
pub struct Cli {
    /// Act as if started in DIR
    #[arg(short = 'C', long, global = true, value_name = "DIR")]
    pub dir: Option<PathBuf>,
    /// Use the home workspace, skipping the search for a gripsack.toml
    #[arg(long, global = true)]
    pub home: bool,
    /// Fail instead of completing the lock
    #[arg(long, global = true)]
    pub locked: bool,
    /// Answer yes to confirmations
    #[arg(short = 'y', long, global = true)]
    pub yes: bool,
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
        #[arg(long)]
        json: bool,
    },
    /// Complete the lock
    Lock {
        /// Exit 1 if the lock would change
        #[arg(long)]
        check: bool,
    },
    /// Move pins: all of them, or the named tools
    Update {
        names: Vec<String>,
        /// Report and exit 1 if something would move
        #[arg(long)]
        check: bool,
    },
    /// Fetch and unpack what the environment needs
    Sync(EnvArg),
    /// Run one command in the environment
    Run {
        #[command(flatten)]
        env: EnvArg,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Start $SHELL in the environment
    #[command(after_long_help = SHELL_PROMPT)]
    Shell(EnvArg),
    /// List the change in $HOME
    Plan {
        env: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Make the change in $HOME
    Apply {
        env: Option<String>,
        /// Replace drifted destinations, keeping your version
        #[arg(long, num_args = 0.., value_name = "PATH")]
        take_over: Option<Vec<PathBuf>>,
    },
    /// Return to an earlier generation
    Rollback { generation: Option<u64> },
    /// List the generations
    Generations,
    /// The home generation and the lock at a glance; with a path, who owns it
    Status { path: Option<PathBuf> },
    /// Delete what nothing kept needs
    Gc {
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_name = "N")]
        keep: Option<u64>,
    },
    /// Check the installation; re-hash the store; drop what is corrupt
    Doctor {
        #[arg(long)]
        store: bool,
        #[arg(long)]
        repair: bool,
    },
    /// Replace grip with the latest release
    SelfUpdate(SelfUpdateArgs),

    // Reserved in 1.0.0 (docs/spec/cli.md, E0701): named so that the error says
    // which release brings them. They are not listed in `--help`.
    #[command(hide = true)]
    Add { specs: Vec<String> },
    #[command(hide = true)]
    Remove { names: Vec<String> },
    #[command(hide = true)]
    Adopt { path: PathBuf },
    #[command(hide = true)]
    Env,
    #[command(hide = true)]
    Hook { shell: String },
}

#[derive(Args)]
pub struct EnvArg {
    /// The environment to use
    #[arg(short = 'e', long = "env", value_name = "ENV")]
    pub env: Option<String>,
}

/// `grip self-update`. The version is validated where it is used, because
/// the rules for a release version belong to the installer.
#[derive(Debug, Args)]
pub struct SelfUpdateArgs {
    /// Verify release availability without replacing the installed executable.
    #[arg(long, conflicts_with = "reinstall")]
    pub check: bool,
    /// Reverify and atomically replace the same release version.
    #[arg(long, conflicts_with = "check")]
    pub reinstall: bool,
    /// Select an exact stable release; older state readers are never installed.
    #[arg(long)]
    pub version: Option<String>,
}
