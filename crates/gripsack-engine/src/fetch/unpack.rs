//! Spec: docs/spec/store.md
//!
//! Archive unpacking from verified seekable sources (0042; docs/spec/store.md).
//!
//! Every write goes through ONE directory capability on an [`Fs`]: names
//! are single components, an existing ancestor must be a real directory, and
//! the link graph of the whole archive is admitted before the first byte is
//! written. Decoder output is streamed to a [`Spool`] so metadata can be
//! admitted before tar's allocator or extraction sees it; payload size never
//! becomes RAM.

mod budget;
mod conda;
mod links;
mod paths;
mod tar;
#[cfg(test)]
mod tests;
mod zip;

use super::elf;
use super::limits::{FetchLimits, Limited};
use crate::port::{Fs, Permissions, Spool};
use crate::store::{Hasher, tree::Entry as TreeEntry};
use gripsack_kernel::tree::Kind;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) use links::{LinkNode, validate_prefix_symlink};
pub(crate) use paths::strip_one;

#[derive(Debug, thiserror::Error)]
pub enum UnpackError {
    #[error("io: {0}")]
    Io(io::Error),
    #[error("{what} exceeds the {limit} byte cap — refusing to truncate silently")]
    PayloadTooLarge { what: String, limit: u64 },
    #[error("payload exceeds the {limit} entry cap")]
    TooManyEntries { limit: usize },
    #[error("refusing archive entry {entry:?}: {reason}")]
    UnsafeArchive {
        entry: std::path::PathBuf,
        reason: &'static str,
    },
    #[error("zip extract: {0}")]
    Zip(#[from] ::zip::result::ZipError),
    #[error("unsupported fetch: {0}")]
    Unsupported(String),
}

impl From<io::Error> for UnpackError {
    fn from(error: io::Error) -> Self {
        if let Some(limit) = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<super::limits::LimitExceeded>())
        {
            Self::PayloadTooLarge {
                what: limit.what.into(),
                limit: limit.limit,
            }
        } else {
            Self::Io(error)
        }
    }
}

/// What a download turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// A tar or a zip: its entries carry their modes.
    Archive,
    /// One file that is not an archive, stored under the download's name.
    /// It came without a mode, so its bytes decided the one it has
    /// (docs/spec/select.md, "A bare download").
    Bare,
}

/// Unpack `source` (a verified download) into `dest`, a directory capability
/// on `storage`. `bare_name` names a payload that is not an archive.
pub fn unpack<S: Fs, P: Spool, R: Read + Seek>(
    storage: &S,
    dest: &S::Dir,
    spool: &P,
    source: &mut R,
    bare_name: &str,
    limits: FetchLimits,
) -> Result<Payload, UnpackError> {
    unpack_recorded(storage, dest, spool, source, bare_name, limits).map(|(payload, _)| payload)
}

/// [`unpack`], returning the in-flight recorded tree entries so sealing can
/// compute `tree::digest_of` without re-reading every extracted file from disk
/// (`#860`).
pub(crate) fn unpack_recorded<S: Fs, P: Spool, R: Read + Seek>(
    storage: &S,
    dest: &S::Dir,
    spool: &P,
    source: &mut R,
    bare_name: &str,
    limits: FetchLimits,
) -> Result<(Payload, Vec<TreeEntry>), UnpackError> {
    let root = paths::Root::new(storage, dest);
    let mut recorder = paths::TreeRecorder::default();
    let payload = extract(&root, spool, source, bare_name, limits, &mut recorder)?;
    Ok((payload, recorder.into_entries()))
}

/// Unpack `source`, a verified Conda archive, into `dest`. `file_name` says
/// which of the two forms it is: `.conda` or `.tar.bz2`.
pub fn unpack_conda<S: Fs, P: Spool, R: Read + Seek>(
    storage: &S,
    dest: &S::Dir,
    spool: &P,
    source: &mut R,
    file_name: &str,
    limits: FetchLimits,
) -> Result<(), UnpackError> {
    unpack_conda_recorded(storage, dest, spool, source, file_name, limits).map(drop)
}

/// [`unpack_conda`], returning the in-flight recorded tree entries (`#860`).
pub(crate) fn unpack_conda_recorded<S: Fs, P: Spool, R: Read + Seek>(
    storage: &S,
    dest: &S::Dir,
    spool: &P,
    source: &mut R,
    file_name: &str,
    limits: FetchLimits,
) -> Result<Vec<TreeEntry>, UnpackError> {
    source.seek(SeekFrom::Start(0))?;
    let root = paths::Root::new(storage, dest);
    let mut recorder = paths::TreeRecorder::default();
    conda::extract(&root, spool, source, file_name, limits, &mut recorder)?;
    Ok(recorder.into_entries())
}

fn expanded<P: Spool>(spool: &P, reader: impl Read, limit: u64) -> Result<P::File, UnpackError> {
    let mut input = Limited::new(reader, limit, "expanded payload");
    let mut file = spool.create()?;
    io::copy(&mut input, &mut file)?;
    Ok(file)
}

fn extract<S: Fs, P: Spool, R: Read + Seek>(
    root: &paths::Root<'_, S>,
    spool: &P,
    file: &mut R,
    bare_name: &str,
    limits: FetchLimits,
    recorder: &mut paths::TreeRecorder,
) -> Result<Payload, UnpackError> {
    file.seek(SeekFrom::Start(0))?;
    let mut magic = [0; 6];
    let read = file.read(&mut magic)?;
    file.seek(SeekFrom::Start(0))?;
    let magic = magic.get(..read).unwrap_or_default();
    if magic.starts_with(b"PK\x03\x04") || magic.starts_with(b"PK\x05\x06") {
        zip::extract(root, file, limits, recorder)?;
        return Ok(Payload::Archive);
    }
    if magic.starts_with(b"\xfd7zXZ\x00") {
        let stream = xz2::stream::Stream::new_stream_decoder(
            limits.decoder_bytes.get(),
            xz2::stream::CONCATENATED,
        )
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let decoder = xz2::read::XzDecoder::new_stream(&mut *file, stream);
        let mut out = expanded(spool, decoder, limits.expanded_bytes.get())?;
        return plain(
            root,
            &mut out,
            bare_name.strip_suffix(".xz").unwrap_or(bare_name),
            limits,
            recorder,
        );
    }
    if magic.starts_with(&[0x1f, 0x8b]) {
        if limits.decoder_bytes.get() < 128 * 1024 {
            return Err(UnpackError::PayloadTooLarge {
                what: "gzip decoder memory".into(),
                limit: limits.decoder_bytes.get(),
            });
        }
        let decoder = flate2::read::MultiGzDecoder::new(&mut *file);
        let mut out = expanded(spool, decoder, limits.expanded_bytes.get())?;
        return plain(
            root,
            &mut out,
            bare_name.strip_suffix(".gz").unwrap_or(bare_name),
            limits,
            recorder,
        );
    }
    plain(root, file, bare_name, limits, recorder)
}

fn plain<S: Fs, R: Read + Seek>(
    root: &paths::Root<'_, S>,
    file: &mut R,
    bare_name: &str,
    limits: FetchLimits,
    recorder: &mut paths::TreeRecorder,
) -> Result<Payload, UnpackError> {
    file.seek(SeekFrom::Start(0))?;
    let mut buffer = [0; 512];
    let mut length = 0;
    while length < buffer.len() {
        match file.read(buffer.get_mut(length..).unwrap_or_default()) {
            Ok(0) => break,
            Ok(read) => length += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    let prefix = buffer.get(..length).unwrap_or_default();
    file.seek(SeekFrom::Start(0))?;
    let tar = prefix
        .get(257..262)
        .is_some_and(|marker| marker == b"ustar");
    let empty_tar =
        bare_name.ends_with(".tar") && prefix.len() == 512 && prefix.iter().all(|byte| *byte == 0);
    if tar || empty_tar {
        tar::extract(
            root,
            std::slice::from_mut(file),
            limits,
            links::Scope::Complete,
            recorder,
        )?;
        return Ok(Payload::Archive);
    }
    let relative = paths::relative(Path::new(bare_name))?;
    if relative.components().count() != 1 {
        return Err(paths::violation(
            &relative,
            "bare payload needs a single filename",
        ));
    }
    let mut output = root.file(&relative)?;
    let mut hasher = Hasher::new();
    budget::Budget::new(limits).copy(&mut *file, |part| {
        hasher.update(part);
        root.storage().write(&mut output, part).map_err(Into::into)
    })?;
    // A bare download has no mode: it is executable exactly when its bytes
    // are a program or a script.
    let mode = match elf::kind(file) {
        Kind::Program | Kind::Script => 0o755,
        Kind::Dir | Kind::Library | Kind::Other => 0o644,
    };
    root.storage().set_mode(&output, Permissions::new(mode))?;
    recorder.record_file(&relative, mode & 0o111 != 0, hasher.finalize());
    Ok(Payload::Bare)
}
