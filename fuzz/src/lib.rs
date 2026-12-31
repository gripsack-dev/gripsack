//! Spec: docs/spec/store.md

pub mod archive;
pub mod elf;
pub mod lock;
pub mod manifest;
pub mod relocate;
mod sandbox;

pub const MAX_INPUT: usize = 65_536;
pub const TARGETS: &[&str] = &["archive", "elf", "lock", "manifest", "relocate"];

/// What the harness takes of the process, before a case.
pub struct Authority {
    files: gripsack_host::authority::Files,
    isolated: bool,
    saved: sandbox::Saved,
}

impl Authority {
    pub fn acquire() -> Self {
        Self {
            files: gripsack_host::authority::Files::acquire().unwrap(),
            isolated: std::env::var("GRIPSACK_FUZZ_ISOLATED").as_deref() == Ok("1"),
            saved: sandbox::VARIABLES.map(|key| (key, std::env::var_os(key))),
        }
    }
}

/// Replay and libFuzzer enter the identical implementation.
pub fn dispatch(authority: &Authority, target: &str, input: &[u8]) {
    assert!(TARGETS.contains(&target), "unknown target: {target}");
    if input.len() > MAX_INPUT {
        return;
    }
    // Runner establishes an OS boundary; temp paths alone cannot contain bugs.
    assert!(
        authority.isolated,
        "use fuzz/run.py; direct execution has no OS containment"
    );
    let _guard = sandbox::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    match target {
        "archive" => archive::exercise(
            &authority.files,
            &sandbox::Sandbox::new(&authority.saved),
            input,
        ),
        // Byte/text readers take no port: there is nothing to contain.
        "elf" => elf::exercise(input),
        "lock" => lock::exercise(input),
        "manifest" => manifest::exercise(input),
        "relocate" => relocate::exercise(input),
        _ => unreachable!(),
    }
}
