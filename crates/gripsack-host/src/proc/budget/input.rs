//! Spec: docs/spec/env.md
//!
//! The admitted size of a process's standard input.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputByteLimit {
    bytes: usize,
}

impl InputByteLimit {
    pub fn new(bytes: usize) -> Self {
        Self { bytes }
    }
    pub fn bytes(self) -> usize {
        self.bytes
    }
}
