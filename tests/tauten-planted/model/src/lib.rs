//! The model of the planted workspace, with a planted component boundary violation.

/// Planted TAU-M002: `planted_model` calls `planted_engine`, outside `allowed_deps`.
#[must_use]
pub fn ambient() -> usize {
    planted_engine::ambient()
}
