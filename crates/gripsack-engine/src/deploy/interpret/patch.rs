//! Spec: docs/spec/patch.md
//!
//! What converge does with the keys of a file, besides the splice.

use super::super::keys;
use super::super::stage::store_keys;
use super::{Interpreter, Kind, Record, Turn, write_record};
use crate::port::{Fs, ObjectKind};
use gripsack_kernel::deploy::Live;
use std::io;

/// The document the switch makes of `bytes`, or `None` when it cannot be read
/// or holds values nothing consented to: then it was changed since it was
/// observed, and is observed again.
pub(super) fn patched(turn: &Turn<'_>, bytes: Option<&[u8]>) -> Option<Vec<u8>> {
    let reading = keys::reading(bytes, turn.view()).ok()?;
    let admitted = turn.admitted.map(|admitted| admitted.object);
    let ours = match keys::standing_in_the_way(&reading.live) {
        Some(standing) => admitted == Some(standing),
        None => true,
    };
    ours.then(|| reading.text.into_bytes())
}

impl Turn<'_> {
    /// A key that goes and that someone changed keeps their value; what it
    /// had before Gripsack gets a record before anything is written.
    pub(super) fn forsake<F: Fs>(
        &self,
        it: &Interpreter<'_, '_, F>,
        dir: &F::Dir,
    ) -> io::Result<()> {
        let Some(keys) = self.from.and_then(|slot| slot.keys.as_ref()) else {
            return Ok(());
        };
        let place = &self.place;
        match it.fs.metadata(dir, &place.name) {
            Ok(meta) if meta.kind == ObjectKind::File => {}
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        let bytes = it.fs.read(dir, &place.name)?;
        let Ok(reading) = keys::reading(Some(&bytes), self.view()) else {
            return Ok(());
        };
        if reading.forsaken.is_empty() || matches!(reading.live, Live::Node { .. }) {
            return Ok(());
        }
        let kept = store_keys(it.fs, it.home, place, keys.format, &reading.forsaken)
            .map_err(|error| io::Error::other(error.to_string()))?;
        let record = Record {
            destination: self.destination().to_owned(),
            object: kept.object,
            perm: kept.perm,
            generation: it.switch.entering,
            kind: Kind::Unrestored,
            inside: Vec::new(),
        };
        write_record(it.fs, &it.layout.displaced, &record)
    }
}
