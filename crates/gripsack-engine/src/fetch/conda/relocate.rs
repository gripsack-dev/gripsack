//! Spec: docs/spec/store.md
//!
//! The files of a Conda package that embed the prefix it was built in, and
//! how one is rewritten for the prefix it is linked into. A package says
//! which files they are, and with which placeholder, in `info/paths.json`
//! (`prefix_placeholder`, `file_mode`), or in the older `info/has_prefix`.
//! A text file gets the new prefix wherever the placeholder was; in a binary
//! file each C string that holds the placeholder is rewritten in place and
//! padded with NUL bytes, so no offset moves and the new prefix may not be
//! longer than the placeholder. Everything here is a function of bytes.

use serde::Deserialize;
use std::collections::BTreeMap;

/// Where `info/paths.json` is in a package.
pub const PATHS_JSON: &str = "info/paths.json";
/// Where the older list of files with a placeholder is in a package.
pub const HAS_PREFIX: &str = "info/has_prefix";
/// The placeholder of `info/has_prefix` lines that name only a path.
pub const DEFAULT_PLACEHOLDER: &str = "/opt/anaconda1anaconda2anaconda3";

/// How a file with a placeholder is rewritten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every occurrence is replaced; the file may change length.
    Text,
    /// Each C string with the placeholder keeps its length.
    Binary,
}

/// One file of a package that embeds the build prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placeholder {
    pub placeholder: Vec<u8>,
    pub mode: Mode,
}

/// The files of a package that need a rewrite, by their path in the
/// package, with `/` between the parts.
pub type Rewrites = BTreeMap<String, Placeholder>;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RelocateError {
    #[error("`{PATHS_JSON}` cannot be read: {0}")]
    Paths(String),
    #[error("`{path}`: the file mode {mode:?} is neither `text` nor `binary`")]
    FileMode { path: String, mode: String },
    #[error(
        "the prefix `{prefix}` is {} bytes, longer than the {} bytes of the placeholder a binary file holds",
        prefix.len(),
        placeholder
    )]
    TooLong { prefix: String, placeholder: usize },
}

#[derive(Deserialize)]
struct PathsJson {
    paths: Vec<PathEntry>,
}

#[derive(Deserialize)]
struct PathEntry {
    #[serde(rename = "_path")]
    path: String,
    #[serde(default)]
    prefix_placeholder: Option<String>,
    #[serde(default)]
    file_mode: Option<String>,
}

/// The rewrites `info/paths.json` names.
#[tauten::pure]
pub fn from_paths_json(bytes: &[u8]) -> Result<Rewrites, RelocateError> {
    let paths: PathsJson =
        serde_json::from_slice(bytes).map_err(|error| RelocateError::Paths(error.to_string()))?;
    let mut rewrites = Rewrites::new();
    for entry in paths.paths {
        let Some(placeholder) = entry.prefix_placeholder else {
            continue;
        };
        let mode = match entry.file_mode.as_deref() {
            None | Some("text") => Mode::Text,
            Some("binary") => Mode::Binary,
            Some(other) => {
                return Err(RelocateError::FileMode {
                    path: entry.path,
                    mode: other.to_owned(),
                });
            }
        };
        rewrites.insert(
            entry.path,
            Placeholder {
                placeholder: placeholder.into_bytes(),
                mode,
            },
        );
    }
    Ok(rewrites)
}

/// One word of a `has_prefix` line, without the quotes it may have.
fn unquoted(word: &str) -> &str {
    word.strip_prefix('"')
        .and_then(|word| word.strip_suffix('"'))
        .unwrap_or(word)
}

/// The rewrites of `info/has_prefix`: a line is `PLACEHOLDER MODE PATH`, or
/// `PATH` alone for a text file with [`DEFAULT_PLACEHOLDER`].
#[tauten::pure]
pub fn from_has_prefix(text: &str) -> Result<Rewrites, RelocateError> {
    let mut rewrites = Rewrites::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let words: Vec<&str> = line.split_whitespace().map(unquoted).collect();
        let (placeholder, mode, path) = match words.as_slice() {
            [path] => (DEFAULT_PLACEHOLDER, "text", *path),
            [placeholder, mode, path] => (*placeholder, *mode, *path),
            _ => continue,
        };
        let mode = match mode {
            "text" => Mode::Text,
            "binary" => Mode::Binary,
            other => {
                return Err(RelocateError::FileMode {
                    path: path.to_owned(),
                    mode: other.to_owned(),
                });
            }
        };
        rewrites.insert(
            path.to_owned(),
            Placeholder {
                placeholder: placeholder.as_bytes().to_vec(),
                mode,
            },
        );
    }
    Ok(rewrites)
}

/// Where `needle` next starts in `haystack` at or after `from`.
fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
        .and_then(|at| at.checked_add(from))
}

/// `bytes` with every occurrence of `old` replaced by `new`.
fn replace_all(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(found) = find(bytes, old, at) {
        out.extend_from_slice(bytes.get(at..found).unwrap_or_default());
        out.extend_from_slice(new);
        at = found.saturating_add(old.len());
    }
    out.extend_from_slice(bytes.get(at..).unwrap_or_default());
    out
}

/// The bytes of a file that held `rule.placeholder`, for the prefix
/// `prefix`.
///
/// # Errors
///
/// [`RelocateError::TooLong`] for a binary file when `prefix` is longer
/// than the placeholder.
#[tauten::pure]
pub fn rewrite(bytes: &[u8], rule: &Placeholder, prefix: &[u8]) -> Result<Vec<u8>, RelocateError> {
    let old = rule.placeholder.as_slice();
    match rule.mode {
        Mode::Text => Ok(replace_all(bytes, old, prefix)),
        Mode::Binary => {
            if find(bytes, old, 0).is_none() {
                return Ok(bytes.to_vec());
            }
            if prefix.len() > old.len() {
                return Err(RelocateError::TooLong {
                    prefix: String::from_utf8_lossy(prefix).into_owned(),
                    placeholder: old.len(),
                });
            }
            let mut out = bytes.to_vec();
            let mut at = 0;
            while let Some(start) = find(bytes, old, at) {
                // The C string runs to the next NUL, or to the end.
                let end = bytes
                    .get(start..)
                    .and_then(|rest| rest.iter().position(|byte| *byte == 0))
                    .and_then(|length| start.checked_add(length))
                    .unwrap_or(bytes.len());
                let string = bytes.get(start..end).unwrap_or_default();
                let mut replaced = replace_all(string, old, prefix);
                replaced.resize(string.len(), 0);
                if let Some(slot) = out.get_mut(start..end) {
                    slot.copy_from_slice(&replaced);
                }
                at = end;
            }
            Ok(out)
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(17)]
    fn kani_relocate_binary_preserves_offsets() {
        let bytes: [u8; 16] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let slice = &bytes[..len];

        let old_buf: [u8; 4] = kani::any();
        let old_len: usize = kani::any();
        kani::assume((1..=old_buf.len()).contains(&old_len));
        let placeholder = old_buf[..old_len].to_vec();

        let new_buf: [u8; 6] = kani::any();
        let new_len: usize = kani::any();
        kani::assume(new_len <= new_buf.len());
        let prefix = &new_buf[..new_len];

        let rule = Placeholder {
            placeholder: placeholder.clone(),
            mode: Mode::Binary,
        };
        let result = rewrite(slice, &rule, prefix);
        let matched = find(slice, &placeholder, 0).is_some();
        if matched && prefix.len() > placeholder.len() {
            assert!(matches!(result, Err(RelocateError::TooLong { .. })));
            return;
        }
        let out = result.expect("valid binary rewrite must succeed");
        assert_eq!(out.len(), slice.len());
        let mut touched = [false; 16];
        let mut at = 0;
        while let Some(start) = find(slice, &placeholder, at) {
            let end = slice[start..]
                .iter()
                .position(|&byte| byte == 0)
                .map_or(slice.len(), |n| start + n);
            for flag in &mut touched[start..end] {
                *flag = true;
            }
            at = end;
        }
        let mut i = 0;
        while i < slice.len() {
            if !touched[i] {
                assert_eq!(out[i], slice[i]);
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "/build/placehold_placehold_placehold";

    fn rule(mode: Mode) -> Placeholder {
        Placeholder {
            placeholder: OLD.as_bytes().to_vec(),
            mode,
        }
    }

    #[test]
    fn a_text_file_gets_the_prefix_wherever_the_placeholder_was() {
        let script = format!("#!{OLD}/bin/sh\nexec {OLD}/libexec/x \"$@\"\n");
        let out = rewrite(script.as_bytes(), &rule(Mode::Text), b"/s/store/ab").unwrap();
        assert_eq!(
            out,
            b"#!/s/store/ab/bin/sh\nexec /s/store/ab/libexec/x \"$@\"\n"
        );
        let longer = vec![b'p'; 300];
        let out = rewrite(script.as_bytes(), &rule(Mode::Text), &longer).unwrap();
        assert!(out.windows(300).any(|window| window == longer.as_slice()));
    }

    #[test]
    fn a_binary_file_keeps_its_length_and_every_offset() {
        let mut bytes = b"\x7fELF\0".to_vec();
        bytes.extend_from_slice(format!("{OLD}/lib:{OLD}/lib64").as_bytes());
        bytes.push(0);
        let tail = b"after\0".to_vec();
        bytes.extend_from_slice(&tail);
        let out = rewrite(&bytes, &rule(Mode::Binary), b"/s/x").unwrap();
        assert_eq!(out.len(), bytes.len());
        let mut expected = b"\x7fELF\0/s/x/lib:/s/x/lib64".to_vec();
        expected.resize(5 + OLD.len() * 2 + "/lib:/lib64".len() + 1, 0);
        expected.extend_from_slice(&tail);
        assert_eq!(out, expected);
    }

    #[test]
    fn a_prefix_longer_than_the_placeholder_is_refused_in_a_binary_file_only() {
        let long = vec![b'p'; OLD.len() + 1];
        let mut bytes = OLD.as_bytes().to_vec();
        bytes.push(0);
        assert!(matches!(
            rewrite(&bytes, &rule(Mode::Binary), &long),
            Err(RelocateError::TooLong { .. })
        ));
        // A binary file without the placeholder is left as it is.
        assert_eq!(
            rewrite(b"nothing\0", &rule(Mode::Binary), &long).unwrap(),
            b"nothing\0"
        );
    }

    #[test]
    fn paths_json_names_the_files_with_a_placeholder_and_their_mode() {
        let json = br#"{"paths_version": 1, "paths": [
            {"_path": "bin/tool", "path_type": "hardlink", "sha256": "00", "size_in_bytes": 1,
             "prefix_placeholder": "/opt/p", "file_mode": "text"},
            {"_path": "lib/libx.so", "path_type": "hardlink", "prefix_placeholder": "/opt/p", "file_mode": "binary"},
            {"_path": "share/doc", "path_type": "hardlink"}
        ]}"#;
        let rewrites = from_paths_json(json).unwrap();
        assert_eq!(rewrites.len(), 2);
        assert_eq!(rewrites["bin/tool"].mode, Mode::Text);
        assert_eq!(rewrites["lib/libx.so"].mode, Mode::Binary);
        assert!(from_paths_json(b"{}").is_err());
        let odd = br#"{"paths": [{"_path": "a", "prefix_placeholder": "/p", "file_mode": "odd"}]}"#;
        assert!(matches!(
            from_paths_json(odd),
            Err(RelocateError::FileMode { .. })
        ));
    }

    #[test]
    fn has_prefix_lines_name_a_placeholder_a_mode_and_a_path_or_a_path_alone() {
        let rewrites =
            from_has_prefix("/opt/p text bin/a\n\"/opt/q\" binary \"lib/b\"\nshare/c\n\n").unwrap();
        assert_eq!(rewrites["bin/a"].placeholder, b"/opt/p");
        assert_eq!(rewrites["lib/b"].mode, Mode::Binary);
        assert_eq!(
            rewrites["share/c"].placeholder,
            DEFAULT_PLACEHOLDER.as_bytes()
        );
    }
}
