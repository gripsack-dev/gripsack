//! Workspace realization, profile deployment, tasks, and retained-generation lifecycle.

pub mod activate;
pub mod apply;
pub mod ctx;
pub mod deploy;
mod deployment_entry;
pub use deployment_entry::DeploymentEntry;
mod embedded_frontend;
pub mod env;
pub mod facts;
pub mod frontend;
pub mod gc;
mod http_client;
pub mod managed_blocks;
pub mod ops;
pub mod progress;
pub mod report;
mod repository;
pub use repository::{EvaluationInputs, Repository};
pub mod rollback;
pub mod saved_plan;
pub mod semantic;
pub mod services;
mod source;
pub mod source_bundle;
mod source_rebinding;
pub use source_rebinding::rebind_captured_ir;
pub mod template;
pub mod trust;
pub mod update;
pub mod util;
pub mod verify_store;
mod workspace;

pub use apply::apply;
pub use ctx::{Ctx, ExecError, Outcome};
pub use env::{profile_path, retains_profile};
pub use frontend::{ensure_deno, ensure_ts_frontend, ts_frontend_dir_name};
pub use gc::{GcReport, PathOwner, gc, why_owns};
pub use progress::{
    Phase, Progress, ProgressCallback, Reporter, Verification, VerificationKind, VerificationLabel,
    VerificationLabels,
};
pub use report::{
    ApplyResult, StepReport, Tone, UpdateCheckOutcome, UpdateReport, UpdateStatus, UpdateSummary,
    UpdateSurvey,
};
pub use rollback::rollback_generation;
pub use source::preflight::{
    DeferredLayoutCheck, LayoutEvidence, inspect_known as inspect_known_layouts,
};
pub use update::{UpdateMode, refresh, update};
pub use util::LifecycleSession;
pub use workspace::{
    AttemptId, BusyPolicy, InvocationId, TaskExecutionBinding, TaskNodeReport, TaskOutputMode,
    TaskPlan, TaskReport, TaskRevision, TaskRunPolicy, TaskStatus, TaskStdin, plan_task,
    read_task_log, read_task_report, run_task,
};
pub use workspace::{
    BuildOptions, BuildResult, BuiltOutput, build_workspace, check_command_inputs,
    conda_toolchain_warnings,
};
pub use workspace::{ConsumerOutcome, ConsumerRequest, consume, run_package_command};
pub use workspace::{ResolvedPayloadPath, preview_payload_paths};
pub use workspace::{schedules, sharing};

use gripsack_ir::Ir;

#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("{0}")]
    WorkspaceUnavailable(gripsack_ir::Diagnostic),
}

/// Stable workspace output order for plan rendering.
pub fn build_order(ir: &Ir) -> Result<Vec<String>, PlanError> {
    if let Some(diagnostic) =
        ir.workspace_execution_error(gripsack_ir::workspace::WorkspaceOperation::Plan)
    {
        return Err(PlanError::WorkspaceUnavailable(diagnostic));
    }
    let mut names: Vec<String> = ir
        .workspace
        .outputs
        .iter()
        .map(|output| output.name().to_owned())
        .collect();
    names.sort();
    Ok(names)
}

/// Workspace plan rendering groups the admitted catalog into one display wave.
pub fn waves(ir: &Ir) -> Result<Vec<Vec<String>>, PlanError> {
    Ok(vec![build_order(ir)?])
}
