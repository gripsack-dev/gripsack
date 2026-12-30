//! Spec: docs/spec/store.md
//!
//! ELF metadata and policy classification over arbitrary bytes (#825).
//! Never panics, overflows, or slices out of bounds on any input.

use gripsack_engine::fetch::elf;
use std::ffi::OsString;
use std::io::Cursor;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;

pub fn exercise(input: &[u8]) {
    let _ = elf::kind(&mut Cursor::new(input));
    if let Ok(metadata) = elf::classify(&mut Cursor::new(input)) {
        let _ = elf::glibc_need(&metadata);
        let _ = elf::facts(&metadata);
        let origin = Path::new("/origin");
        check_origin_confined(&metadata.search_paths.rpaths, origin);
        check_origin_confined(&metadata.search_paths.runpaths, origin);
        let _ = elf::origin_paths(&metadata.search_paths.rpaths, origin, true);
        let _ = elf::origin_paths(&metadata.search_paths.runpaths, origin, true);
    }

    // Exercise `origin_paths` directly on raw NUL-delimited byte chunks as well.
    let entries: Vec<OsString> = input
        .split(|&b| b == 0)
        .take(16)
        .map(|chunk| OsString::from_vec(chunk.to_vec()))
        .collect();
    let origin = Path::new("/origin");
    check_origin_confined(&entries, origin);
    let _ = elf::origin_paths(&entries, origin, true);
}

fn check_origin_confined(entries: &[OsString], origin: &Path) {
    if elf::origin_paths(entries, origin, false).is_ok() {
        for entry in entries {
            let text = entry.to_str().expect("confined search path must be UTF-8");
            for segment in text.split(':') {
                let suffix = if segment == "$ORIGIN" || segment == "${ORIGIN}" {
                    Some("")
                } else {
                    segment
                        .strip_prefix("$ORIGIN/")
                        .or_else(|| segment.strip_prefix("${ORIGIN}/"))
                };
                let suffix = suffix.expect("confined segment must start with $ORIGIN or ${ORIGIN}");
                assert!(!segment.contains(';'));
                assert!(!suffix.contains('$'));
            }
        }
    }
}
