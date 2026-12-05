//! Spec: docs/spec/lock.md

//! The lock reader over arbitrary bytes (D-0041). It returns on every input:
//! a report that is not empty, or a lock that the writer gives back as a
//! file which reads as the same lock and is written the same again.

use gripsack_manifest::diag::Sources;
use gripsack_manifest::lock::{self, Lock};

fn read(text: &str) -> Result<Lock, gripsack_manifest::diag::Report> {
    let mut sources = Sources::new();
    lock::read(sources.add("gripsack.lock", text), text)
}

pub fn exercise(input: &[u8]) {
    let Ok(text) = std::str::from_utf8(input) else {
        return;
    };
    match read(text) {
        Err(report) => assert!(!report.diagnostics().is_empty()),
        Ok(lock) => {
            let written = lock::write(&lock);
            let Ok(back) = read(&written) else {
                panic!("a lock that read is written as one that does not:\n{written}");
            };
            assert_eq!(lock::write(&back), written, "the writer is not canonical");
            assert_eq!(back.tools.len(), lock.tools.len());
        }
    }
}
