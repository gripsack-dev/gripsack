//! Spec: docs/spec/lock.md
//!
//! Locking a `conda:` tool is one solve by the helper (docs/spec/store.md,
//! "The helper protocol"). The call site is here; until a machine can find
//! the helper (#495) a `conda:` tool is refused with `E0307` and every other
//! tool of the file locks.

use gripsack_manifest::diag::{Code, Diagnostic, Span};
use gripsack_manifest::names::ToolName;

/// Lock the Conda tool `name`. Not yet: nothing locates the helper binary
/// on a machine, so no solve can be asked for.
pub fn solve(name: &ToolName, declared: Span) -> Diagnostic {
    Diagnostic::new(
        Code::CondaHelper,
        format!("`{name}` is a `conda:` tool, and this build of grip cannot lock one yet"),
    )
    .at(declared)
    .note("locking a Conda tool is one solve by the Conda helper, which this build does not start (gripsack-dev/gripsack#495)")
    .help("use a `github:` or `url:` tool for now, or keep the tool in a file this build does not lock")
}
