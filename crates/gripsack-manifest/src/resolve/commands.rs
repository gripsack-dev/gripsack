//! Spec: docs/spec/env.md
//!
//! The commands of an environment, direct and launcher, and the clash of two
//! tools over one.

use super::{ResolvedLauncher, StorePath};
use crate::diag::{Code, DeclarationCode, Diagnostic, LockCode, Spanned};
use crate::lock::{LockedLaunch, LockedLaunchArg, LockedTool};
use crate::model::{Map, Tool};
use crate::names::{CommandName, RelPath, Sha256, ToolName};
use gripsack_kernel::overlay::{
    EntryKind, OverlayClaim, OverlayError, ResolvedEntry, resolve_overlay_sorted,
};
use std::collections::BTreeMap;

/// `E0215`: the command `command` of `second` is already `first`'s.
fn clash(
    command: &CommandName,
    path: Option<&RelPath>,
    first: &Spanned<Tool>,
    first_name: &ToolName,
    second: &Spanned<Tool>,
    second_name: &ToolName,
) -> Diagnostic {
    let help = match path {
        Some(path) => format!(
            "give one of them another name: `bin = [{{ NAME = \"{path}\" }}]` in `{second_name}`, or `bin = []` to expose none"
        ),
        None => format!(
            "give the launcher another name in `{second_name}`, or rename the command in `{first_name}`"
        ),
    };
    Diagnostic::new(
        Code::Lock(LockCode::CommandClash),
        format!("`{first_name}` and `{second_name}` both expose the command `{command}`"),
    )
    .at(second.span)
    .label(
        first.span,
        format!("`{command}` is also a command of this tool"),
    )
    .help(help)
}

/// The programs of the two kinds of command.
#[derive(Clone, Copy)]
enum CandidateKind<'a> {
    Direct(&'a RelPath),
    Launcher(&'a LockedLaunch),
}

struct CommandCandidate<'a> {
    command: &'a CommandName,
    kind: CandidateKind<'a>,
    tool_name: &'a ToolName,
    tool: &'a Spanned<Tool>,
    tree: Option<Sha256>,
}

/// Every command (direct and launcher) exposed by tools of an environment,
/// resolved through `gripsack_kernel::overlay::resolve_overlay_sorted` (`ENV-2`, `#511`, `#611`).
#[derive(Default)]
pub(super) struct CommandClaims<'a> {
    ids: BTreeMap<&'a str, u32>,
    candidates: Vec<CommandCandidate<'a>>,
    claims: Vec<OverlayClaim>,
}

impl<'a> CommandClaims<'a> {
    /// Claim every command the lock records for one tool.
    pub(super) fn expose(
        &mut self,
        tool_name: &'a ToolName,
        tool: &'a Spanned<Tool>,
        locked: &'a LockedTool,
        tree: Option<Sha256>,
    ) {
        let direct = locked
            .platform
            .bin
            .iter()
            .map(|(command, path)| (command, CandidateKind::Direct(path)));
        let launch = locked
            .platform
            .launch
            .iter()
            .map(|(command, launch)| (command, CandidateKind::Launcher(launch)));
        for (command, kind) in direct.chain(launch) {
            self.claim(CommandCandidate {
                command,
                kind,
                tool_name,
                tool,
                tree,
            });
        }
    }

    fn claim(&mut self, candidate: CommandCandidate<'a>) {
        let next_id = u32::try_from(self.ids.len()).unwrap_or(u32::MAX);
        let id = *self
            .ids
            .entry(candidate.command.as_str())
            .or_insert(next_id);
        let payload = u32::try_from(self.candidates.len()).unwrap_or(u32::MAX);
        self.candidates.push(candidate);
        self.claims.push(OverlayClaim {
            path: vec![id],
            case_key: vec![id],
            layer: 0,
            kind: EntryKind::Command,
            payload,
        });
    }

    /// The commands and the launchers that stand, with `E0215` for each
    /// claim that does not.
    pub(super) fn settle(
        mut self,
        tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> (
        Map<CommandName, StorePath>,
        Map<CommandName, ResolvedLauncher>,
    ) {
        let won = self.won(diagnostics);
        let mut commands: Map<CommandName, StorePath> = Map::new();
        let mut launchers: Map<CommandName, ResolvedLauncher> = Map::new();
        for entry in won {
            let Some(cand) = self.candidate(entry.payload) else {
                continue;
            };
            match cand.kind {
                CandidateKind::Direct(path) => {
                    commands.insert(
                        cand.command.clone(),
                        StorePath {
                            tool: cand.tool_name.clone(),
                            tree: cand.tree,
                            path: path.clone(),
                        },
                    );
                }
                CandidateKind::Launcher(launch) => {
                    if let Some(trees) = launcher_trees(cand, launch, tool_trees, diagnostics) {
                        launchers.insert(
                            cand.command.clone(),
                            ResolvedLauncher {
                                owner: cand.tool_name.clone(),
                                launch: launch.clone(),
                                trees,
                            },
                        );
                    }
                }
            }
        }
        (commands, launchers)
    }

    fn candidate(&self, payload: u32) -> Option<&CommandCandidate<'a>> {
        usize::try_from(payload)
            .ok()
            .and_then(|i| self.candidates.get(i))
    }

    /// The claims the kernel lets stand, dropping the second of each clash.
    fn won(&mut self, diagnostics: &mut Vec<Diagnostic>) -> Vec<ResolvedEntry> {
        self.claims.sort_by(|a, b| {
            a.case_key
                .cmp(&b.case_key)
                .then_with(|| a.payload.cmp(&b.payload))
        });
        loop {
            match resolve_overlay_sorted(&self.claims) {
                Ok(entries) => break entries,
                Err(OverlayError::PathClash { first, second }) => {
                    if let (Some(first_cand), Some(second_cand)) =
                        (self.candidate(first), self.candidate(second))
                    {
                        let second_path = match second_cand.kind {
                            CandidateKind::Direct(path) => Some(path),
                            CandidateKind::Launcher(_) => None,
                        };
                        diagnostics.push(clash(
                            second_cand.command,
                            second_path,
                            first_cand.tool,
                            first_cand.tool_name,
                            second_cand.tool,
                            second_cand.tool_name,
                        ));
                    }
                    let before = self.claims.len();
                    self.claims.retain(|claim| claim.payload != second);
                    if self.claims.len() == before {
                        break Vec::new();
                    }
                }
                Err(OverlayError::HiddenLeaf { .. }) => break Vec::new(),
            }
        }
    }
}

/// The object of every tool a launcher refers to, or `E0121` for each that
/// the environment does not have.
fn launcher_trees(
    cand: &CommandCandidate<'_>,
    launch: &LockedLaunch,
    tool_trees: &BTreeMap<&ToolName, Option<Sha256>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<BTreeMap<ToolName, Option<Sha256>>> {
    let mut trees = BTreeMap::new();
    let mut missing_tool = false;
    let refs =
        std::iter::once(&launch.program.tool).chain(launch.args.iter().filter_map(
            |arg| match arg {
                LockedLaunchArg::Path { tool, .. } => Some(tool),
                LockedLaunchArg::Literal(_) | LockedLaunchArg::Home { .. } => None,
            },
        ));
    for ref_tool in refs {
        match tool_trees.get(ref_tool) {
            Some(ref_tree) => {
                trees.insert(ref_tool.clone(), *ref_tree);
            }
            None => {
                missing_tool = true;
                diagnostics.push(
                    Diagnostic::new(
                        Code::Declaration(DeclarationCode::UnknownTool),
                        format!(
                            "launcher `{}` in `{}` references tool `{ref_tool}`, which is not in this environment",
                            cand.command, cand.tool_name
                        ),
                    )
                    .at(cand.tool.span)
                    .help("declare the referenced tool in this environment and re-lock"),
                );
            }
        }
    }
    (!missing_tool).then_some(trees)
}
