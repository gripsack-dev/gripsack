//! Spec: docs/spec/env.md
//!
//! Host admission for environment resolution (`#511`, `E0401`): whether a
//! machine's glibc and available shared libraries satisfy what a locked tool
//! requires.
//!
//! Proved (proofs/Kernel/EnvAdmit.lean): `admits` is total and admits iff
//! the host's glibc satisfies `version::admits` whenever the tool requires
//! glibc, and every required library is present in `host.libraries`.

use alloc::vec::Vec;

use crate::version;

/// What a locked tool requires from the machine running it.
pub struct HostNeeds {
    /// Required glibc version parts (`[major, minor]`), if any.
    pub glibc: Option<Vec<u64>>,
    /// Interned IDs of required host shared libraries.
    pub libraries: Vec<u32>,
}

/// What the machine provides, as data.
pub struct HostCaps {
    /// Host glibc version parts (`[major, minor]`), if determined.
    pub glibc: Option<Vec<u64>>,
    /// Interned IDs of shared libraries present on the host.
    pub libraries: Vec<u32>,
}

/// Why a host cannot run a tool (`E0401`).
pub enum Missing {
    /// The tool requires glibc and the host's glibc could not be determined.
    GlibcUnknown,
    /// The host's glibc is older than what the tool requires.
    GlibcTooOld,
    /// Required host shared libraries absent from the host, in requested order.
    Libraries(Vec<u32>),
}

/// Whether `id` appears in `haystack`.
pub fn contains(haystack: &[u32], id: u32) -> bool {
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i] == id {
            return true;
        }
        i += 1;
    }
    false
}

/// The libraries in `required` that are absent from `available`, in order.
pub fn missing_libraries(required: &[u32], available: &[u32]) -> Vec<u32> {
    let mut missing = Vec::new();
    let mut i = 0;
    while i < required.len() {
        let id = required[i];
        if !contains(available, id) {
            missing.push(id);
        }
        i += 1;
    }
    missing
}

/// Whether `host` can run a tool with `needs`.
pub fn admits(needs: &HostNeeds, host: &HostCaps) -> Result<(), Missing> {
    match &needs.glibc {
        Some(req) => match &host.glibc {
            Some(has) => {
                if !version::admits(has, req) {
                    return Err(Missing::GlibcTooOld);
                }
            }
            None => return Err(Missing::GlibcUnknown),
        },
        None => {}
    }
    let missing = missing_libraries(&needs.libraries, &host.libraries);
    if !missing.is_empty() {
        return Err(Missing::Libraries(missing));
    }
    Ok(())
}
