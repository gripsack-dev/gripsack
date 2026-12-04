//! Spec: docs/spec/store.md
//!
//! One strict root selection shared by publication, inspection and replay,
//! as a function over the unpacked top-level entries (the kernel's `tree::strip`
//! restates it with proofs in #320; this is the 0.63 policy, effect-free).

use std::path::{Path, PathBuf};

/// What a top-level entry of an unpacked payload is, without following links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RootError {
    #[error("single_directory archive root requires exactly one real directory")]
    Empty,
    #[error("single_directory archive root refuses files, links and additional root entries")]
    NotSingleDirectory,
    #[error("archive root directory name is not UTF-8")]
    NotUtf8,
    #[error("archive root directory name is unsafe")]
    Unsafe,
}

/// Select the single top-level directory. `entries` are the payload's top-level
/// names (as bytes) and kinds. Anything else beside it is refused, a link
/// never counts as the directory, and the name is returned literally.
pub fn select_single_directory(entries: &[(Vec<u8>, EntryKind)]) -> Result<String, RootError> {
    let mut iter = entries.iter();
    let (name, kind) = iter.next().ok_or(RootError::Empty)?;
    if iter.next().is_some() || *kind != EntryKind::Dir {
        return Err(RootError::NotSingleDirectory);
    }
    let name = String::from_utf8(name.clone()).map_err(|_| RootError::NotUtf8)?;
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(RootError::Unsafe);
    }
    Ok(name)
}

/// The payload below a producer directory: the selected root, if any.
pub fn payload(producer: &Path, selected: Option<&str>) -> PathBuf {
    selected.map_or_else(|| producer.to_owned(), |root| producer.join(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> (Vec<u8>, EntryKind) {
        (name.as_bytes().to_vec(), kind)
    }

    #[test]
    fn versioned_root_keeps_literal_selector() {
        for version in ["ripgrep-1-x86_64", "ripgrep-2-x86_64"] {
            let selected = select_single_directory(&[entry(version, EntryKind::Dir)]).unwrap();
            assert_eq!(selected, version);
            assert_eq!(
                payload(Path::new("/p"), Some(&selected)),
                Path::new("/p").join(version)
            );
        }
        assert_eq!(payload(Path::new("/p"), None), Path::new("/p"));
    }

    #[test]
    fn refuses_empty_ambiguous_files_metadata_and_root_alias() {
        assert_eq!(select_single_directory(&[]), Err(RootError::Empty));
        assert!(select_single_directory(&[entry("metadata", EntryKind::File)]).is_err());
        assert!(
            select_single_directory(&[
                entry("metadata", EntryKind::File),
                entry("root", EntryKind::Dir)
            ])
            .is_err()
        );
        assert!(
            select_single_directory(&[
                entry("root", EntryKind::Dir),
                entry("second", EntryKind::Dir)
            ])
            .is_err()
        );
        for kind in [EntryKind::Symlink, EntryKind::Other, EntryKind::File] {
            assert!(select_single_directory(&[entry("root", kind)]).is_err());
        }
    }

    #[test]
    fn refuses_unsafe_and_non_utf8_names() {
        for name in [".", "..", "", "a/b", "a\\b"] {
            assert!(
                select_single_directory(&[entry(name, EntryKind::Dir)]).is_err(),
                "{name:?}"
            );
        }
        assert_eq!(
            select_single_directory(&[(vec![0xff, 0xfe], EntryKind::Dir)]),
            Err(RootError::NotUtf8)
        );
    }
}
