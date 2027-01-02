//! Design sketch — Step 4 world before Step 5 crate wiring.
//!
//! Standalone executable verification world for the 2027 Gripsack reset:
//! - [`crash_fs`]: dual-layer (`durable` + `volatile`) POSIX crash & two-filesystem power-loss model.
//! - [`engine`]: de-bloated home-generation and runtime verbs with standing `W5` negative-control mutants.
//! - [`oracle`]: independent `W9` reference oracle inspecting raw filesystem state directly (never calling
//!   engine planners or evaluators).
//! - [`traced_fs`]: real Linux filesystem interceptor (`W8`) deriving `froe --facts` strictly from
//!   executed filesystem operations.

pub mod crash_fs;
pub mod engine;
pub mod oracle;
pub mod traced_fs;
