//! Spec: docs/spec/store.md
//!
//! The two forms of a Conda archive, unpacked into one directory: a
//! `.tar.bz2` is a tar, and a `.conda` is a zip that holds two zstd tars,
//! `pkg-NAME.tar.zst` with the files and `info-NAME.tar.zst` with `info/`.
//! Both go through the tar unpacker. A symlink may name another package's
//! file; the assembled prefix checks that the target actually exists.

use super::{
    UnpackError, expanded,
    links::Scope,
    paths::{self, TreeRecorder},
    tar, zip,
};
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
    recorder: &mut TreeRecorder,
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
        return tar::extract(
            root,
            std::slice::from_mut(&mut tarball),
            limits,
            Scope::CondaPackage,
            recorder,
        );
    }
    if file_name.ends_with(".conda") {
        return modern(root, spool, file, limits, recorder);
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
    recorder: &mut TreeRecorder,
) -> Result<(), UnpackError> {
    zip::metadata_bounds(file, limits)?;
    let mut archive = ::zip::ZipArchive::new(file)?;
    let (mut payload, mut info) = (None, None);
    let mut remaining = limits.expanded_bytes.get();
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
        let slot = if inner.starts_with("pkg-") {
            &mut payload
        } else if inner.starts_with("info-") {
            &mut info
        } else {
            continue;
        };
        if slot.is_some() {
            return Err(paths::violation(
                Path::new(&name),
                "duplicate Conda component tarball",
            ));
        }
        let mut decoder = zstd::stream::read::Decoder::new(zip::decoded(raw, limits)?)?;
        decoder.window_log_max(limits.decoder_bytes.get().ilog2().min(31))?;
        let mut tarball = expanded(spool, decoder, remaining)?;
        remaining -= tarball.stream_position()?;
        *slot = Some(tarball);
    }
    let (Some(payload), Some(info)) = (payload, info) else {
        return Err(paths::violation(
            Path::new(".conda"),
            "a .conda archive holds exactly one pkg- and one info- tarball",
        ));
    };
    tar::extract(
        root,
        &mut [payload, info],
        limits,
        Scope::CondaPackage,
        recorder,
    )
}
