//! Spec: docs/spec/store.md
//!
//! The `format` of the state directory (#480). The file holds `1` or `2`; it
//! is written when the directory is made and read by every command that opens
//! the directory, so state another release wrote is refused with `E0502` and
//! nothing in it is changed (D8).

use super::StoreError;
use super::replace::replace;
use crate::port::{Fs, FsRead, Name};
use std::io;

/// The name of the marker.
pub const FORMAT: &str = "format";

/// Refined state-directory `format` schema version (`#906`): `1` or `2` (D-0116).
#[tauten::refined(value == 1 || value == 2)]
pub struct StateFormatVersion(u32);

/// What `format` holds by default, a line.
const VERSION: &str = "1";

/// Format written before any generation that carries a `mode: "whole"` slot
/// (D-0116, #736). Older 1.0–1.4 binaries refuse it upfront with `E0502`.
const VERSION_WHOLE: &str = "2";

/// What a state directory without `format` may hold and still be new: the
/// lock files' directory, which the adapter makes on the first lock, and a
/// marker whose write was cut short.
const BEFORE_FORMAT: [&str; 2] = ["locks", "format.new"];

/// Whether the state directory `dir` is one this release reads: its
/// `format` is `1` or `2`, or it has none and holds nothing yet (`Ok(false)`:
/// the caller that makes the directory writes it).
///
/// # Errors
///
/// `E0502` for a directory with another `format`, or with none and
/// legacy entries; `E0514` if 1.0 layout entries remain without `format`;
/// what the port refuses.
pub fn check<F: FsRead>(fs: &F, dir: &F::Dir) -> Result<bool, StoreError> {
    match fs.read(dir, &Name::new(FORMAT).map_err(io::Error::from)?) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let trimmed = text.trim_end_matches('\n');
            if trimmed
                .parse::<u32>()
                .ok()
                .and_then(StateFormatVersion::try_new)
                .is_some()
                && matches!(trimmed, VERSION | VERSION_WHOLE)
            {
                Ok(true)
            } else {
                Err(StoreError::Predates {
                    format: Some(text.trim().chars().take(40).collect()),
                })
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let entries = fs.read_dir(dir)?;
            if entries.iter().any(|name| {
                matches!(
                    name.as_os_str().as_encoded_bytes(),
                    b"store" | b"generations" | b"roots"
                )
            }) {
                return Err(StoreError::DamagedState);
            }
            let earlier = entries.iter().any(|name| {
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
        replace(fs, dir, FORMAT, format!("{VERSION}\n").as_bytes())?;
    }
    Ok(())
}

/// Atomically upgrade `$GRIPSACK_HOME/format` to `2` before writing any
/// generation that contains a `mode: "whole"` slot (D-0116, #736).
///
/// # Errors
///
/// What [`check`] refuses; what the port refuses.
pub fn upgrade_format_v2<F: Fs>(fs: &F, dir: &F::Dir) -> Result<(), StoreError> {
    let exists = check(fs, dir)?;
    if exists {
        let bytes = fs.read(dir, &Name::new(FORMAT).map_err(io::Error::from)?)?;
        let text = String::from_utf8_lossy(&bytes);
        if text.trim_end_matches('\n') == VERSION_WHOLE {
            return Ok(());
        }
    }
    replace(fs, dir, FORMAT, format!("{VERSION_WHOLE}\n").as_bytes())?;
    Ok(())
}
