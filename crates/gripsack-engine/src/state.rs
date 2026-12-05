//! Spec: docs/spec/deploy.md
//!
//! The state directory `$GRIPSACK_HOME`: where it is, and its `format`
//! (#480). The file holds `1`; it is written when the directory is made and
//! read by every command that opens the directory, so state another release
//! wrote is refused with `E0502` and nothing in it is changed (D8). The rest
//! of the layout is opened by `store::open_home`, `env::open_state` and
//! `deploy::layout`.

use crate::port::{Fs, FsRead, Host, Name};
use crate::store::StoreError;
use std::io;
use std::path::PathBuf;

/// The name of the marker.
pub const FORMAT: &str = "format";

/// What `format` holds, a line.
const VERSION: &str = "1";

/// What a state directory without `format` may hold and still be new: the
/// lock files' directory, which the adapter makes on the first lock, and a
/// marker whose write was cut short.
const BEFORE_FORMAT: [&str; 2] = ["locks", "format.new"];

/// Whether the state directory `dir` is one this release reads: its
/// `format` is `1`, or it has none and holds nothing yet (`Ok(false)`: the
/// caller that makes the directory writes it).
///
/// # Errors
///
/// `E0502` for a directory with another `format`, or with none and
/// something in it; what the port refuses.
pub fn check<F: FsRead>(fs: &F, dir: &F::Dir) -> Result<bool, StoreError> {
    match fs.read(dir, &Name::new(FORMAT).map_err(io::Error::from)?) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            if text.trim_end_matches('\n') == VERSION {
                Ok(true)
            } else {
                Err(StoreError::Predates {
                    format: Some(text.trim().chars().take(40).collect()),
                })
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let earlier = fs.read_dir(dir)?.iter().any(|name| {
                !BEFORE_FORMAT
                    .iter()
                    .any(|allowed| name.as_os_str() == *allowed)
            });
            if earlier {
                Err(StoreError::Predates { format: None })
            } else {
                Ok(false)
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// [`check`], and write `format` into a directory that is new: under
/// another name, `0600`, synced, renamed, and the directory synced, so the
/// marker is whole or absent.
///
/// # Errors
///
/// What [`check`] refuses; what the port refuses.
pub fn mark<F: Fs>(fs: &F, dir: &F::Dir) -> Result<(), StoreError> {
    if !check(fs, dir)? {
        crate::deploy::commit::replace(fs, dir, FORMAT, format!("{VERSION}\n").as_bytes())?;
    }
    Ok(())
}

/// Where the state directory is: `$GRIPSACK_HOME`, else
/// `~/.local/share/gripsack`. A value that is not an absolute path is not
/// one; `None` when the environment names neither.
pub fn location(host: &Host) -> Option<PathBuf> {
    let absolute = |name: &str| {
        host.var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("GRIPSACK_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share/gripsack")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(variables: &[(&str, &str)]) -> Host {
        Host::new(
            variables
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
            None,
            [],
        )
    }

    #[test]
    fn the_state_directory_is_named_or_under_the_home() {
        for (variables, want) in [
            (
                &[("HOME", "/home/u")][..],
                Some("/home/u/.local/share/gripsack"),
            ),
            (
                &[("HOME", "/home/u"), ("GRIPSACK_HOME", "/state")],
                Some("/state"),
            ),
            (
                &[("HOME", "/home/u"), ("GRIPSACK_HOME", "state")],
                Some("/home/u/.local/share/gripsack"),
            ),
            (&[("HOME", "relative")], None),
            (&[], None),
        ] {
            assert_eq!(location(&host(variables)), want.map(PathBuf::from));
        }
    }
}
