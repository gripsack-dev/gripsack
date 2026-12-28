//! Spec: docs/spec/store.md

pub mod archive;
pub mod elf;
pub mod lock;
pub mod manifest;
pub mod relocate;
mod sandbox;

pub const MAX_INPUT: usize = 65_536;
pub const TARGETS: &[&str] = &["archive", "elf", "lock", "manifest", "relocate"];

/// Replay and libFuzzer enter the identical implementation.
pub fn dispatch(target: &str, input: &[u8]) {
    assert!(TARGETS.contains(&target), "unknown target: {target}");
    if input.len() > MAX_INPUT {
        return;
    }
    // Runner establishes an OS boundary; temp paths alone cannot contain bugs.
    assert_eq!(
        std::env::var("GRIPSACK_FUZZ_ISOLATED").as_deref(),
        Ok("1"),
        "use fuzz/run.py; direct execution has no OS containment"
    );
    let _guard = sandbox::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    match target {
        "archive" => archive::exercise(&sandbox::Sandbox::new(), input),
        // Byte/text readers take no port: there is nothing to contain.
        "elf" => elf::exercise(input),
        "lock" => lock::exercise(input),
        "manifest" => manifest::exercise(input),
        "relocate" => relocate::exercise(input),
        _ => unreachable!(),
    }
}
