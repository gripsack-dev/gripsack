//! Spec: docs/spec/lock.md
//!
//! One download into `staging/`: ask, hash, compare, unpack and strip; and
//! the diagnostic of each way that fails.

use super::job::Pinning;
use crate::fetch::bearer::{bearer, token_help};
use crate::fetch::download::{bare_name, sha256_of};
use crate::fetch::mirrors::{self, Through, Via};
use crate::fetch::unpack::{self, Payload};
use crate::lock::infer;
use crate::port::{Fs, Net, Spool};
use crate::store::{self, StoreError, object};
use gripsack_kernel::mirror::Rule;
use gripsack_kernel::tree::{self, Entry};
use gripsack_manifest::diag::{BugCode, Code, DeployCode, Diagnostic, FetchCode, Span};
use gripsack_manifest::names::ToolName;
use std::path::Path;

/// What a download is asked from.
pub(super) struct Asked<'a> {
    /// Upstream's URL: what the lock records and what names a bare file.
    pub(super) upstream: &'a str,
    /// The URL that is requested: `upstream` or an API route, through the
    /// mirrors.
    pub(super) url: String,
    /// The mirror rule that routed it, when one did.
    pub(super) via: Option<Via>,
    /// Ask for the resource's bytes (an API's asset route).
    pub(super) bytes: bool,
    /// The tool's `host`, when it is on another GitHub.
    pub(super) host: Option<&'a str>,
    /// The digest the release API reports for the asset.
    pub(super) expected: Option<store::Sha256>,
    /// The digest in the checksum file the publisher put beside the asset.
    pub(super) published: Option<store::Sha256>,
}

impl<'a> Asked<'a> {
    /// A URL that is asked for as it is written, through the mirrors.
    pub(super) fn direct(mirrors: &[Rule], url: &'a str) -> Self {
        Self {
            upstream: url,
            url: mirrors::routed(mirrors, url),
            via: mirrors::via(mirrors, url),
            bytes: false,
            host: None,
            expected: None,
            published: None,
        }
    }
}

/// A tree in `staging/` with what was read from it.
pub(super) struct Staged<D> {
    pub(super) staged: object::Staged<D>,
    /// The entries of the tree as it was unpacked, before `strip`.
    pub(super) entries: Vec<Entry>,
    pub(super) strip: usize,
    pub(super) payload: Payload,
    /// The digest of the download; none for a working tree.
    pub(super) sha256: Option<store::Sha256>,
}

impl<F: Fs, N: Net, P: Spool> Pinning<'_, F, N, P> {
    /// download ─► hash ─► unpack into `staging/` ─► the tree rule ─► ELF
    /// facts and the host check ─► seal ─► publish.
    pub(super) fn download(&self, asked: &Asked<'_>) -> Result<Staged<F::Dir>, Diagnostic> {
        self.unpacked(asked)
            .map_err(|error| self.store_refusal(&error, asked))
    }

    fn unpacked(&self, asked: &Asked<'_>) -> Result<Staged<F::Dir>, StoreError> {
        let caps = &self.caps;
        let token = bearer(asked.url.as_bytes(), caps.net.tokens());
        let answer = self.task().during("download", || {
            if asked.bytes {
                caps.net
                    .get_bytes(&asked.url, token, caps.mirrors, self.bounds())
            } else {
                caps.net.get(&asked.url, token, caps.mirrors, self.bounds())
            }
        });
        let mut body = answer.map_err(|source| StoreError::Download {
            url: asked.url.clone(),
            source,
            via: asked.via.clone().map(Box::new),
        })?;
        // Locking records the digest; every digest the release states for
        // the asset must agree with it.
        let sha256 = match N::prehashed_sha256(&body) {
            Some(bytes) => store::Sha256::from_bytes(bytes),
            None => sha256_of(&mut body)?,
        };
        let stated = [asked.expected, asked.published];
        if let Some(expected) = stated
            .into_iter()
            .flatten()
            .find(|expected| *expected != sha256)
        {
            return Err(StoreError::DownloadDigest {
                url: asked.upstream.to_owned(),
                expected,
                actual: sha256,
                via: asked.via.clone().map(Box::new),
            });
        }
        let home = caps.home;
        let staged = object::stage(home, caps.fs)?;
        let name = bare_name(asked.upstream);
        let unpacked = self
            .task()
            .during("unpack", || {
                unpack::unpack(
                    caps.fs,
                    staged.root(),
                    caps.spool,
                    &mut body,
                    &name,
                    caps.limits,
                )
            })
            .map_err(StoreError::from)
            .and_then(|payload| {
                let entries = infer::entries(caps.fs, staged.root())?;
                Ok((payload, entries))
            });
        let (payload, entries) = match unpacked {
            Ok(unpacked) => unpacked,
            Err(error) => {
                object::abandon(staged, home, caps.fs);
                return Err(error);
            }
        };
        let strip = tree::strip(&entries);
        let staged = if strip == 0 {
            staged
        } else {
            object::hoist(staged, home, caps.fs)?
        };
        Ok(Staged {
            staged,
            entries,
            strip,
            payload,
            sha256: Some(sha256),
        })
    }

    /// A failure of the store while a download was brought in, under the
    /// code docs/spec/store.md gives it.
    pub(super) fn store_refusal(&self, error: &StoreError, asked: &Asked<'_>) -> Diagnostic {
        let upstream = asked.upstream;
        match error {
            StoreError::DownloadDigest {
                expected, actual, ..
            } => self
                .refuse(
                    Code::Fetch(FetchCode::DownloadDigest),
                    format!(
                        "`{upstream}` has sha256 {actual}, and the release lists {expected} for it{}",
                        Through(asked.via.as_ref())
                    ),
                )
                .help("run the command again; if the two still differ, the asset was replaced after its release or changed on the way"),
            StoreError::TreeDigest { .. } => self
                .refuse(Code::Fetch(FetchCode::TreeDigest), error)
                .help("run the command again"),
            StoreError::Download { url, source, via } => {
                let diagnostic = self.refuse(
                    Code::Fetch(FetchCode::DownloadFailed),
                    format!(
                        "`{url}` cannot be downloaded{}: {source}",
                        Through(via.as_deref())
                    ),
                );
                if let Some(said) = token_help(self.caps.net, url, asked.host, source) {
                    diagnostic.help(said)
                } else if via.is_some() {
                    behind(diagnostic)
                } else {
                    diagnostic.help("check the network and the URL, and run the command again")
                }
            }
            StoreError::Unpack(unpack::UnpackError::UnsafeArchive { .. }) => self
                .refuse(Code::Fetch(FetchCode::UnsafeArchive), format!("`{upstream}`: {error}"))
                .help("the archive is not unpacked: report it to its publisher"),
            StoreError::Unpack(
                unpack::UnpackError::PayloadTooLarge { .. }
                | unpack::UnpackError::TooManyEntries { .. },
            ) => self
                .refuse(Code::Fetch(FetchCode::ArchiveLimit), format!("`{upstream}`: {error}"))
                .help("the archive is larger than a tool's may be"),
            StoreError::Unpack(
                unpack::UnpackError::Zip(_) | unpack::UnpackError::Unsupported(_),
            ) => self
                .refuse(Code::Fetch(FetchCode::UnsupportedArchive), format!("`{upstream}`: {error}"))
                .help("tar (plain, gz, xz) and zip are unpacked: name another asset with `asset = \"…\"`"),
            StoreError::DamagedState => self
                .refuse(Code::Deploy(DeployCode::DamagedState), error)
                .help(crate::store::DAMAGED_HELP),
            StoreError::Predates { .. } => self
                .refuse(Code::Deploy(DeployCode::StatePredates), error)
                .help(crate::store::PREDATES_HELP),
            StoreError::Internal(_) => self
                .refuse(Code::Bug(BugCode::Internal), error)
                .help(crate::store::INTERNAL_HELP),
            StoreError::Unpack(unpack::UnpackError::Io(_))
            | StoreError::StateWritable { .. }
            | StoreError::StateNotPrivate { .. }
            | StoreError::Io(_) => state_refusal(self.declared.name, self.declared.tool.span, self.path, error),
        }
    }
}

pub(super) fn state_refusal(
    name: &ToolName,
    span: Span,
    path: &Path,
    error: &StoreError,
) -> Diagnostic {
    Diagnostic::new(
        Code::Deploy(DeployCode::StateDirectory),
        format!(
            "`{name}`: the state directory `{}` cannot be used: {error}",
            path.display()
        ),
    )
    .at(span)
    .help(error.chmod().unwrap_or_else(|| {
        "check its mode and the space left, and run the command again".to_owned()
    }))
}

/// What a request that failed behind a mirror says when locking, after
/// the message that names the rule: a lock is made where upstream answers
/// (docs/spec/store.md, "Locking behind a mirror").
#[tauten::pure]
pub(super) fn behind(diagnostic: Diagnostic) -> Diagnostic {
    diagnostic.help("lock where upstream is reachable, and use `--locked` here")
}
