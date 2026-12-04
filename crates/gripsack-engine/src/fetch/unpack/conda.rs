//! Spec: docs/spec/store.md
//!
//! The two forms of a Conda archive, unpacked into one directory: a
//! `.tar.bz2` is a tar, and a `.conda` is a zip that holds two zstd tars,
//! `pkg-NAME.tar.zst` with the files and `info-NAME.tar.zst` with `info/`.
//! Both go through the tar unpacker, so the same names, links and bounds
//! are admitted as for any other archive.

use super::{UnpackError, expanded, paths, tar, zip};
use crate::fetch::limits::FetchLimits;
use crate::port::{Fs, Spool};
use std::io::{Read, Seek};
use std::path::Path;

/// The memory a bzip2 decoder of the largest block size needs.
const BZIP2_DECODER_BYTES: u64 = 8 * 1024 * 1024;

pub(super) fn extract<S: Fs, P: Spool, R: Read + Seek>(
    root: &paths::Root<'_, S>,
    spool: &P,
    file: &mut R,
    file_name: &str,
    limits: FetchLimits,
) -> Result<(), UnpackError> {
    if file_name.ends_with(".tar.bz2") {
        if limits.decoder_bytes.get() < BZIP2_DECODER_BYTES {
            return Err(UnpackError::PayloadTooLarge {
                what: "bzip2 decoder memory".into(),
                limit: limits.decoder_bytes.get(),
            });
        }
        let decoder = bzip2::read::BzDecoder::new(&mut *file);
        let mut tarball = expanded(spool, decoder, limits.expanded_bytes.get())?;
        return tar::extract(root, &mut tarball, limits);
    }
    if file_name.ends_with(".conda") {
        return modern(root, spool, file, limits);
    }
    Err(UnpackError::Unsupported(format!(
        "{file_name} is neither a .conda nor a .tar.bz2 archive"
    )))
}

fn modern<S: Fs, P: Spool, R: Read + Seek>(
    root: &paths::Root<'_, S>,
    spool: &P,
    file: &mut R,
    limits: FetchLimits,
) -> Result<(), UnpackError> {
    zip::metadata_bounds(file, limits)?;
    let mut archive = ::zip::ZipArchive::new(file)?;
    let (mut payloads, mut infos) = (0usize, 0usize);
    for index in 0..archive.len() {
        let raw = archive.by_index_raw(index)?;
        let name = raw.name()?.into_owned();
        let Some(inner) = name.strip_suffix(".tar.zst") else {
            // `metadata.json`, and whatever a later format adds beside it.
            continue;
        };
        if raw.encrypted() {
            return Err(paths::violation(
                Path::new(&name),
                "encrypted ZIP entries are unsupported",
            ));
        }
        if inner.starts_with("pkg-") {
            payloads = payloads.saturating_add(1);
        } else if inner.starts_with("info-") {
            infos = infos.saturating_add(1);
        } else {
            continue;
        }
        let mut decoder = zstd::stream::read::Decoder::new(zip::decoded(raw, limits)?)?;
        decoder.window_log_max(limits.decoder_bytes.get().ilog2().min(31))?;
        let mut tarball = expanded(spool, decoder, limits.expanded_bytes.get())?;
        tar::extract(root, &mut tarball, limits)?;
    }
    if (payloads, infos) != (1, 1) {
        return Err(paths::violation(
            Path::new(".conda"),
            "a .conda archive holds exactly one pkg- and one info- tarball",
        ));
    }
    Ok(())
}
