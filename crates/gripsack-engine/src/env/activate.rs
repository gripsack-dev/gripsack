//! Spec: docs/spec/env.md
//!
//! Shell activation (`#326`, `#796`, `#797`, `#688`): pure rendering of
//! `grip env` and `grip hook`, `activate_in` directory matching, and read-only
//! observation (`FsRead` + `Host` only, `ENV-7`). Nothing here writes,
//! fetches, runs a child process, or creates a root.

use super::launch::{GRIP_ENV, GRIPSACK_ENV_ID, GRIPSACK_ROOT, GRIPSACK_SHELL, Place, shell_label};
use super::prepare::{BIN, working_trees};
use super::vars::resolve_env_vars;
use crate::port::{FsRead, Host, Name, ObjectKind};
use crate::session::{ENV_SH, ResolvedVar, fish_quoted, format_resolved, sh_quoted};
use crate::workspace::reach;
use gripsack_manifest::model::Manifest;
use gripsack_manifest::names::{Destination, EnvName};
use gripsack_manifest::resolve::{EnvDigest, ResolvedEnv};
use std::path::{Path, PathBuf};

/// The shell syntax `grip env --shell` emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// POSIX `sh` / `bash` / `zsh` (`export VAR=VAL`).
    Sh,
    /// Fish (`set -gx VAR VAL`).
    Fish,
}

/// The shell `grip hook SHELL` initializes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookShell {
    Bash,
    Zsh,
    Fish,
}

/// One command of an environment, for `grip env --json` (`#796`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivationCommand {
    /// The command name exposed on `PATH`.
    pub name: String,
    /// The tool supplying it.
    pub tool: String,
    /// The program's path inside the tool's tree (`""` for a launcher).
    pub path: String,
}

/// Everything needed to emit shell activation or `grip env --json` as pure data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Activation {
    /// The environment name (`default` when unnamed).
    pub environment: String,
    /// The versioned opaque identity (`GRIPSACK_ENV_ID`, D-0117).
    pub id: String,
    /// Full digest naming `envs/DIGEST`.
    pub digest: EnvDigest,
    /// Whether `envs/DIGEST` is already prepared on disk.
    pub prepared: bool,
    /// `envs/DIGEST/bin` path.
    pub bin: PathBuf,
    /// Workspace root directory (`GRIPSACK_ROOT`).
    pub root: PathBuf,
    /// Prompt label (`GRIPSACK_SHELL`).
    pub shell_label: String,
    /// Manifest `[env]` variables, ascending by name, resolved for shell emission.
    pub vars: Vec<(String, ResolvedVar)>,
    /// Declared commands (direct exports, aliases, launchers), sorted by name.
    pub commands: Vec<ActivationCommand>,
}

impl Activation {
    /// Stable key identifying `(workspace, environment, digest)` for the shell
    /// hook's no-op fast path.
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.root.display(),
            self.environment,
            self.digest
        )
    }
}

/// Compute the `EnvDigest` naming `envs/DIGEST` for `env` in `workspace`
/// (including `path:` working-tree directories, D-0070).
pub fn env_digest(env: &ResolvedEnv, workspace: &Path) -> EnvDigest {
    let trees = working_trees(env, workspace);
    env.digest.with_trees(
        trees
            .iter()
            .map(|(tool, directory)| (*tool, directory.as_os_str().as_encoded_bytes())),
    )
}

/// Observe through `FsRead` alone whether `envs/DIGEST` already exists and
/// holds `bin/` and `env.sh` (`ENV-7`: zero writes, zero mkdirs).
pub fn is_prepared<F: FsRead>(fs: &F, state: &Path, digest: EnvDigest) -> bool {
    let envs_dir = state.join("envs").join(digest.to_string());
    let Ok(mut reached) = reach(fs, &envs_dir) else {
        return false;
    };
    let Some(dir) = reached.dirs.pop() else {
        return false;
    };
    let Ok(bin_name) = Name::new(BIN) else {
        return false;
    };
    let Ok(sh_name) = Name::new(ENV_SH) else {
        return false;
    };
    let has_bin = fs
        .metadata(&dir, &bin_name)
        .is_ok_and(|meta| meta.kind == ObjectKind::Dir);
    let has_sh = fs
        .metadata(&dir, &sh_name)
        .is_ok_and(|meta| meta.kind == ObjectKind::File);
    has_bin && has_sh
}

/// Pure constructor for an [`Activation`] value from resolved data and
/// whether `envs/DIGEST` was observed prepared (`ENV-7`).
#[tauten::pure]
pub fn activation(
    env: &ResolvedEnv,
    place: &Place<'_>,
    state: &Path,
    prepared: bool,
    vars: Vec<(String, ResolvedVar)>,
) -> Activation {
    let digest = env_digest(env, place.workspace);
    let id = digest.id();
    let bin = state.join("envs").join(digest.to_string()).join(BIN);
    let mut commands: Vec<ActivationCommand> = env
        .commands
        .iter()
        .map(|(name, at)| ActivationCommand {
            name: name.as_str().to_owned(),
            tool: at.tool.as_str().to_owned(),
            path: at.path.as_str().to_owned(),
        })
        .chain(
            env.launchers
                .iter()
                .map(|(name, launcher)| ActivationCommand {
                    name: name.as_str().to_owned(),
                    tool: launcher.owner.as_str().to_owned(),
                    path: String::new(),
                }),
        )
        .collect();
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    let environment = env.label().to_owned();
    let label = shell_label(&environment, place)
        .to_string_lossy()
        .into_owned();
    Activation {
        environment,
        id,
        digest,
        prepared,
        bin,
        root: place.workspace.to_path_buf(),
        shell_label: label,
        vars,
        commands,
    }
}

/// Resolve a manifest [`Destination`] against `home` (`~/rel` -> `home/rel`,
/// `/abs` -> `/abs`). Returns `None` when `~/...` has no absolute `HOME`.
fn resolve_destination(dest: &Destination, home: Option<&Path>) -> Option<PathBuf> {
    let raw = dest.as_str();
    if let Some(rest) = raw.strip_prefix("~/") {
        Some(home?.join(rest))
    } else {
        Some(PathBuf::from(raw))
    }
}

/// Pure matcher for `[environments.NAME] activate_in` (`#326`): finds the
/// home environment whose `activate_in` directory is the longest path prefix
/// of `target_dir` (exact match or ancestor).
#[tauten::pure]
pub fn match_activate_in(
    manifest: &Manifest,
    home: Option<&Path>,
    target_dir: &Path,
) -> Option<EnvName> {
    let mut best: Option<(usize, EnvName)> = None;
    for (env_name, env) in manifest.environments().iter() {
        for dir in &env.activate_in {
            let Some(resolved) = resolve_destination(&dir.value, home) else {
                continue;
            };
            if target_dir.starts_with(&resolved) {
                let depth = resolved.components().count();
                if best
                    .as_ref()
                    .is_none_or(|(best_depth, _)| depth > *best_depth)
                {
                    best = Some((depth, env_name.clone()));
                }
            }
        }
    }
    best.map(|(_, name)| name)
}

/// Resolve `[env]` variables for a prepared environment through `FsRead` alone (`ENV-7`).
pub fn resolve_vars<F: FsRead>(
    fs: &F,
    env: &ResolvedEnv,
    state: &Path,
    workspace: &Path,
) -> Result<Vec<(String, ResolvedVar)>, super::EnvError> {
    resolve_env_vars(fs, &env.tools, &env.vars, state, workspace)
}

fn format_value(value: &ResolvedVar, quoted: fn(&str) -> String) -> String {
    format_resolved(value, quoted)
}

/// Pure renderer for `grip env [--shell sh|fish]` (`ENV-7`): exports all
/// manifest `[env]` variables, prepends `envs/DIGEST/bin` to `PATH`, and sets
/// `GRIP_ENV`, `GRIPSACK_SHELL`, `GRIPSACK_ROOT`, and `GRIPSACK_ENV_ID`.
#[tauten::pure]
pub fn render_env(act: &Activation, shell: Shell) -> String {
    let mut out = String::new();
    let bin = act.bin.to_string_lossy();
    let root = act.root.to_string_lossy();
    match shell {
        Shell::Sh => {
            for (name, value) in &act.vars {
                out.push_str(&format!(
                    "export {name}={}\n",
                    format_value(value, sh_quoted)
                ));
            }
            out.push_str(&format!(
                "export PATH={}${{PATH:+:$PATH}}\n",
                sh_quoted(&bin)
            ));
            out.push_str(&format!(
                "export {GRIP_ENV}={}\n",
                sh_quoted(&act.environment)
            ));
            out.push_str(&format!(
                "export {GRIPSACK_SHELL}={}\n",
                sh_quoted(&act.shell_label)
            ));
            out.push_str(&format!("export {GRIPSACK_ROOT}={}\n", sh_quoted(&root)));
            out.push_str(&format!(
                "export {GRIPSACK_ENV_ID}={}\n",
                sh_quoted(&act.id)
            ));
        }
        Shell::Fish => {
            for (name, value) in &act.vars {
                out.push_str(&format!(
                    "set -gx -- {name} {}\n",
                    format_value(value, fish_quoted)
                ));
            }
            out.push_str(&format!("set -gx -- PATH {} $PATH\n", fish_quoted(&bin)));
            out.push_str(&format!(
                "set -gx -- {GRIP_ENV} {}\n",
                fish_quoted(&act.environment)
            ));
            out.push_str(&format!(
                "set -gx -- {GRIPSACK_SHELL} {}\n",
                fish_quoted(&act.shell_label)
            ));
            out.push_str(&format!(
                "set -gx -- {GRIPSACK_ROOT} {}\n",
                fish_quoted(&root)
            ));
            out.push_str(&format!(
                "set -gx -- {GRIPSACK_ENV_ID} {}\n",
                fish_quoted(&act.id)
            ));
        }
    }
    out
}

/// Pure renderer for `GRIPSACK_HOOK=1 grip env`: emits reversible state
/// transitions (`_gripsack_restore`, `_gripsack_set`, `_gripsack_prepend_path`,
/// `_GRIPSACK_ACTIVE_KEY`) so leaving a directory restores `PATH` and every
/// variable to its exact prior value or unset state.
#[tauten::pure]
pub fn render_hook_switch(
    act: Option<&Activation>,
    active_key: Option<&str>,
    shell: Shell,
) -> String {
    let restore = || match shell {
        Shell::Sh | Shell::Fish => "_gripsack_restore\n".to_owned(),
    };
    let Some(act) = act else {
        return if active_key.is_some() {
            restore()
        } else {
            String::new()
        };
    };
    let key = act.key();
    if !act.prepared {
        return if active_key.is_some() {
            restore()
        } else {
            String::new()
        };
    }
    if active_key == Some(key.as_str()) {
        return String::new();
    }
    let mut out = String::new();
    if active_key.is_some() {
        out.push_str(&restore());
    }
    let bin = act.bin.to_string_lossy();
    let root = act.root.to_string_lossy();
    match shell {
        Shell::Sh => {
            for (name, value) in &act.vars {
                out.push_str(&format!(
                    "_gripsack_set {name} {}\n",
                    format_value(value, sh_quoted)
                ));
            }
            out.push_str(&format!(
                "_gripsack_set {GRIP_ENV} {}\n",
                sh_quoted(&act.environment)
            ));
            out.push_str(&format!(
                "_gripsack_set {GRIPSACK_SHELL} {}\n",
                sh_quoted(&act.shell_label)
            ));
            out.push_str(&format!(
                "_gripsack_set {GRIPSACK_ROOT} {}\n",
                sh_quoted(&root)
            ));
            out.push_str(&format!(
                "_gripsack_set {GRIPSACK_ENV_ID} {}\n",
                sh_quoted(&act.id)
            ));
            out.push_str(&format!("_gripsack_prepend_path {}\n", sh_quoted(&bin)));
            out.push_str(&format!("_GRIPSACK_ACTIVE_KEY={}\n", sh_quoted(&key)));
        }
        Shell::Fish => {
            for (name, value) in &act.vars {
                out.push_str(&format!(
                    "_gripsack_set {name} {}\n",
                    format_value(value, fish_quoted)
                ));
            }
            out.push_str(&format!(
                "_gripsack_set {GRIP_ENV} {}\n",
                fish_quoted(&act.environment)
            ));
            out.push_str(&format!(
                "_gripsack_set {GRIPSACK_SHELL} {}\n",
                fish_quoted(&act.shell_label)
            ));
            out.push_str(&format!(
                "_gripsack_set {GRIPSACK_ROOT} {}\n",
                fish_quoted(&root)
            ));
            out.push_str(&format!(
                "_gripsack_set {GRIPSACK_ENV_ID} {}\n",
                fish_quoted(&act.id)
            ));
            out.push_str(&format!("_gripsack_prepend_path {}\n", fish_quoted(&bin)));
            out.push_str(&format!(
                "set -g _GRIPSACK_ACTIVE_KEY {}\n",
                fish_quoted(&key)
            ));
        }
    }
    out
}

/// Pure renderer for `grip hook bash|zsh|fish` (`ENV-9`, `#326`).
///
/// 1. Sources the home `[env]` from `$GRIPSACK_HOME/current/session/env.{sh,fish}`
///    when present.
/// 2. Appends `~/.local/bin` to `PATH` only if no entry of `PATH` is that
///    directory (never moves, removes, or prepends an entry, `ENV-9`).
/// 3. Installs a directory-change hook that activates prepared project or
///    `activate_in` environments and restores previous `PATH` and variables
///    exactly on leaving.
#[tauten::pure]
pub fn render_hook_init(shell: HookShell, host: &Host) -> String {
    let _ = host;
    match shell {
        HookShell::Bash => BASH_HOOK.to_owned(),
        HookShell::Zsh => ZSH_HOOK.to_owned(),
        HookShell::Fish => FISH_HOOK.to_owned(),
    }
}

const BASH_HOOK: &str = r#"_gripsack_state="${GRIPSACK_HOME:-$HOME/.local/share/gripsack}"
if [ -f "$_gripsack_state/current/session/env.sh" ]; then
  . "$_gripsack_state/current/session/env.sh"
fi
unset _gripsack_state
case ":$PATH:" in
  *:"$HOME/.local/bin":*) ;;
  *) PATH="${PATH:+$PATH:}$HOME/.local/bin"; export PATH ;;
esac
_GRIPSACK_ACTIVE_VARS=()
_GRIPSACK_ACTIVE_KEY=""
_GRIPSACK_LAST_PWD=""
_gripsack_save() {
  local _g_v="$1"
  eval "if [ \"\${${_g_v}+set}\" = set ]; then _GRIPSACK_HAD_${_g_v}=1; _GRIPSACK_PREV_${_g_v}=\"\${${_g_v}}\"; else _GRIPSACK_HAD_${_g_v}=0; fi"
  _GRIPSACK_ACTIVE_VARS+=("$_g_v")
}
_gripsack_set() {
  _gripsack_save "$1"
  export "$1=$2"
}
_gripsack_prepend_path() {
  _gripsack_save PATH
  PATH="$1${PATH:+:$PATH}"
  export PATH
}
_gripsack_restore() {
  local _g_v
  for _g_v in ${_GRIPSACK_ACTIVE_VARS[@]+"${_GRIPSACK_ACTIVE_VARS[@]}"}; do
    eval "if [ \"\${_GRIPSACK_HAD_${_g_v}-0}\" = 1 ]; then export ${_g_v}=\"\${_GRIPSACK_PREV_${_g_v}}\"; else unset ${_g_v}; fi; unset _GRIPSACK_HAD_${_g_v} _GRIPSACK_PREV_${_g_v}"
  done
  _GRIPSACK_ACTIVE_VARS=()
  _GRIPSACK_ACTIVE_KEY=""
}
_gripsack_hook() {
  if [ "${_GRIPSACK_LAST_PWD-}" = "$PWD" ]; then
    return 0
  fi
  _GRIPSACK_LAST_PWD="$PWD"
  local _g_out
  _g_out="$(GRIPSACK_HOOK=1 GRIPSACK_ACTIVE_KEY="${_GRIPSACK_ACTIVE_KEY-}" command grip env --shell sh)" || return 0
  if [ -n "$_g_out" ]; then
    eval "$_g_out"
  fi
}
cd() { builtin cd "$@" && { _GRIPSACK_LAST_PWD=""; _gripsack_hook; }; }
pushd() { builtin pushd "$@" && { _GRIPSACK_LAST_PWD=""; _gripsack_hook; }; }
popd() { builtin popd "$@" && { _GRIPSACK_LAST_PWD=""; _gripsack_hook; }; }
case ";${PROMPT_COMMAND-};" in
  *"_gripsack_hook"*) ;;
  *) PROMPT_COMMAND="_gripsack_hook${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;;
esac
_gripsack_hook
"#;

const ZSH_HOOK: &str = r#"_gripsack_state="${GRIPSACK_HOME:-$HOME/.local/share/gripsack}"
if [ -f "$_gripsack_state/current/session/env.sh" ]; then
  . "$_gripsack_state/current/session/env.sh"
fi
unset _gripsack_state
case ":$PATH:" in
  *:"$HOME/.local/bin":*) ;;
  *) PATH="${PATH:+$PATH:}$HOME/.local/bin"; export PATH ;;
esac
typeset -ga _GRIPSACK_ACTIVE_VARS=()
typeset -g _GRIPSACK_ACTIVE_KEY=""
_gripsack_save() {
  local _g_v="$1"
  eval "if [ \"\${${_g_v}+set}\" = set ]; then _GRIPSACK_HAD_${_g_v}=1; _GRIPSACK_PREV_${_g_v}=\"\${${_g_v}}\"; else _GRIPSACK_HAD_${_g_v}=0; fi"
  _GRIPSACK_ACTIVE_VARS+=("$_g_v")
}
_gripsack_set() {
  _gripsack_save "$1"
  export "$1=$2"
}
_gripsack_prepend_path() {
  _gripsack_save PATH
  PATH="$1${PATH:+:$PATH}"
  export PATH
}
_gripsack_restore() {
  local _g_v
  for _g_v in "${_GRIPSACK_ACTIVE_VARS[@]}"; do
    eval "if [ \"\${_GRIPSACK_HAD_${_g_v}-0}\" = 1 ]; then export ${_g_v}=\"\${_GRIPSACK_PREV_${_g_v}}\"; else unset ${_g_v}; fi; unset _GRIPSACK_HAD_${_g_v} _GRIPSACK_PREV_${_g_v}"
  done
  _GRIPSACK_ACTIVE_VARS=()
  _GRIPSACK_ACTIVE_KEY=""
}
_gripsack_hook() {
  local _g_out
  _g_out="$(GRIPSACK_HOOK=1 GRIPSACK_ACTIVE_KEY="${_GRIPSACK_ACTIVE_KEY-}" command grip env --shell sh)" || return 0
  if [ -n "$_g_out" ]; then
    eval "$_g_out"
  fi
}
autoload -Uz add-zsh-hook
add-zsh-hook chpwd _gripsack_hook
_gripsack_hook
"#;

const FISH_HOOK: &str = r#"set -l _gripsack_state "$GRIPSACK_HOME"
if test -z "$_gripsack_state"
    set _gripsack_state "$HOME/.local/share/gripsack"
end
if test -f "$_gripsack_state/current/session/env.fish"
    source "$_gripsack_state/current/session/env.fish"
end
if not contains -- "$HOME/.local/bin" $PATH
    set -gx PATH $PATH "$HOME/.local/bin"
end
set -g _GRIPSACK_ACTIVE_VARS
set -g _GRIPSACK_ACTIVE_KEY ""
function _gripsack_save --argument-names name
    if set -q $name
        set -g -- "_GRIPSACK_HAD_$name" 1
        set -g -- "_GRIPSACK_PREV_$name" $$name
    else
        set -g -- "_GRIPSACK_HAD_$name" 0
    end
    set -ga _GRIPSACK_ACTIVE_VARS $name
end
function _gripsack_set --argument-names name value
    _gripsack_save $name
    set -gx -- $name $value
end
function _gripsack_prepend_path --argument-names dir
    _gripsack_save PATH
    set -gx -- PATH $dir $PATH
end
function _gripsack_restore
    for name in $_GRIPSACK_ACTIVE_VARS
        set -l had_var "_GRIPSACK_HAD_$name"
        set -l prev_var "_GRIPSACK_PREV_$name"
        if test "$$had_var" = 1
            set -gx -- $name $$prev_var
        else
            set -e $name
        end
        set -e $had_var
        set -e $prev_var
    end
    set -g _GRIPSACK_ACTIVE_VARS
    set -g _GRIPSACK_ACTIVE_KEY ""
end
function _gripsack_hook --on-variable PWD
    GRIPSACK_HOOK=1 GRIPSACK_ACTIVE_KEY="$_GRIPSACK_ACTIVE_KEY" command grip env --shell fish | source
end
_gripsack_hook
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use gripsack_manifest::diag::Sources;

    #[test]
    fn hook_templates_enforce_path_append_and_restore() {
        assert!(BASH_HOOK.contains("_gripsack_restore"));
        assert!(ZSH_HOOK.contains("_gripsack_restore"));
        assert!(FISH_HOOK.contains("contains -- \"$HOME/.local/bin\" $PATH"));
    }

    #[test]
    fn activate_in_picks_longest_matching_prefix() {
        let text = r#"
[environments.cpp]
activate_in = ["~/workspace/cpp"]

[environments.leetcode]
activate_in = ["~/workspace/cpp/leetcode"]
"#;
        let mut sources = Sources::new();
        let file = sources.add("gripsack.toml", text);
        let manifest = gripsack_manifest::read(file, text).unwrap();
        let home = Path::new("/home/u");
        assert_eq!(
            match_activate_in(
                &manifest,
                Some(home),
                Path::new("/home/u/workspace/cpp/other")
            )
            .map(|e| e.as_str().to_owned()),
            Some("cpp".to_owned())
        );
        assert_eq!(
            match_activate_in(
                &manifest,
                Some(home),
                Path::new("/home/u/workspace/cpp/leetcode/two-sum")
            )
            .map(|e| e.as_str().to_owned()),
            Some("leetcode".to_owned())
        );
        assert_eq!(
            match_activate_in(&manifest, Some(home), Path::new("/home/u/workspace/cpp2")),
            None
        );
    }
}
