//! Spec: docs/spec/env.md
//!
//! The `#!` line of a script: its interpreter and the optional single
//! argument, read as the kernel's `binfmt_script` reads them.
use std::{ffi::OsString, io, os::unix::ffi::OsStringExt};

/// The longest interpreter line read.
pub(crate) const LINE_BYTES: usize = 4096;

/// The interpreter and argument of `header`, the first bytes of a file that
/// starts with `#!`.
pub(crate) fn interpreter(header: &[u8]) -> io::Result<(OsString, Option<OsString>)> {
    let malformed = |detail| io::Error::new(io::ErrorKind::InvalidData, detail);
    let line = match header
        .iter()
        .position(|byte| matches!(*byte, b'\n' | b'\0'))
    {
        Some(end) => &header[..end],
        None if header.len() < LINE_BYTES => header,
        None => return Err(malformed("unterminated interpreter line")),
    };
    // binfmt_script trims only spaces and tabs. In particular CR is part of
    // a name/argument, and the optional argument is one unsplit string.
    let text = line
        .strip_prefix(b"#!")
        .ok_or_else(|| malformed("no #! line"))?;
    let start = text
        .iter()
        .position(|byte| !matches!(*byte, b' ' | b'\t'))
        .unwrap_or(text.len());
    let text = &text[start..];
    let end = text
        .iter()
        .rposition(|byte| !matches!(*byte, b' ' | b'\t'))
        .map_or(0, |index| index + 1);
    let text = &text[..end];
    let split = text
        .iter()
        .position(|byte| matches!(*byte, b' ' | b'\t'))
        .unwrap_or(text.len());
    let program = OsString::from_vec(text[..split].to_vec());
    let argument = text[split..]
        .iter()
        .position(|byte| !matches!(*byte, b' ' | b'\t'))
        .map(|start| OsString::from_vec(text[split + start..].to_vec()));
    if program.is_empty() {
        return Err(malformed("empty interpreter"));
    }
    Ok((program, argument))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shebang_reports_program_and_argument() {
        assert_eq!(
            interpreter(b"#!/bin/sh -e\necho hi\n").unwrap(),
            ("/bin/sh".into(), Some("-e".into()))
        );
    }

    #[test]
    fn shebang_spacing_matches_kernel_interpreter_and_single_argument_rules() {
        assert_eq!(
            interpreter(b"#! \t/bin/sh \t-e  argument with spaces \t\n").unwrap(),
            ("/bin/sh".into(), Some("-e  argument with spaces".into()))
        );
        // CR is part of the interpreter name on Linux, not whitespace to erase.
        assert_eq!(
            interpreter(b"#!/bin/sh\r\n").unwrap(),
            ("/bin/sh\r".into(), None)
        );
    }

    #[test]
    fn empty_and_unterminated_lines_fail_closed() {
        assert!(interpreter(b"#!").is_err());
        assert!(interpreter(b"#! \t\n").is_err());
        let mut long = b"#!/".to_vec();
        long.resize(LINE_BYTES, b'a');
        assert!(interpreter(&long).is_err());
    }
}
