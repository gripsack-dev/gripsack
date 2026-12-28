//! Spec: docs/spec/store.md
//!
//! Verified before unpacked (`STORE-8`). A body arrives whole through
//! [`Net::get`], bounded in bytes and time; it is hashed and compared with
//! the digest the lock names, and only a body that matches is handed on to
//! be read as an archive.

use super::bearer::bearer;
use super::mirrors::{self, Via};
use crate::port::{Net, NetLimits};
use crate::store::{Sha256, StoreError};
use gripsack_kernel::Digest;
use gripsack_kernel::mirror::{self, Rule};
use sha2::Digest as _;
use std::io::{self, Read, Seek, SeekFrom};

/// What to ask for, and what the answer must hash to.
///
/// The spec's `mirror::Fetch`: a request goes out only after
/// [`Fetch::through`] has given its URL to `mirror::route`, whose digest is
/// the one it was given (`MIR-3`, `MIR-4`). A rule has no field for a
/// digest, so the mirrors change where the bytes come from and never what
/// they must hash to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetch {
    url: String,
    sha256: Sha256,
    /// Ask for the resource's bytes: the asset route of a GitHub API.
    bytes: bool,
    /// What the download is called when it is not an archive.
    name: String,
    /// The mirror rule that routed the request, when one did.
    via: Option<Via>,
}

impl Fetch {
    /// The lock's `url` as it is, with the lock's `sha256`.
    pub fn direct(url: impl Into<String>, sha256: Sha256) -> Self {
        let url = url.into();
        Self {
            name: bare_name(&url),
            url,
            sha256,
            bytes: false,
            via: None,
        }
    }

    /// The asset of a tool with `host`: the API route composed from the
    /// lock's `asset_id` (docs/spec/lock.md, "Another GitHub"), asked for
    /// bytes, with the lock's `sha256`. The number is a route: it cannot
    /// change what the digest admits. `upstream` is the lock's `url`, which
    /// names the download as it does on github.com, so the tree is the same
    /// whichever way the bytes came.
    pub fn asset(route: impl Into<String>, upstream: &str, sha256: Sha256) -> Self {
        Self {
            url: route.into(),
            sha256,
            bytes: true,
            name: bare_name(upstream),
            via: None,
        }
    }

    /// The same request routed through the machine's mirrors by
    /// `mirror::route`: its URL rewritten once by the rule with the longest
    /// prefix, its digest the one it had. The name of a bare download stays
    /// upstream's, so the tree is the same whichever way the bytes came
    /// (D-0068).
    #[must_use]
    pub fn through(self, rules: &[Rule]) -> Self {
        let routed = mirror::route(
            rules,
            self.url.as_bytes(),
            Digest::from_bytes(*self.sha256.as_bytes()),
        );
        let via = mirrors::via(rules, &self.url);
        Self {
            url: String::from_utf8(routed.url).unwrap_or(self.url),
            sha256: Sha256::from_bytes(*routed.sha256.as_bytes()),
            bytes: self.bytes,
            name: self.name,
            via,
        }
    }

    /// The mirror rule that routed the request, when one did.
    pub fn via(&self) -> Option<&Via> {
        self.via.as_ref()
    }

    /// The name of the download when it is not an archive.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn sha256(&self) -> Sha256 {
        self.sha256
    }
}

/// SHA-256 of `source` from its start; `source` is left at its start.
pub fn sha256_of<R: Read + Seek>(source: &mut R) -> io::Result<Sha256> {
    source.seek(SeekFrom::Start(0))?;
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let read = match source.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            break;
        }
        digest.update(buffer.get(..read).unwrap_or_default());
    }
    source.seek(SeekFrom::Start(0))?;
    Ok(Sha256::from_bytes(digest.finalize().into()))
}

/// Request `fetch` and return its body only when it hashes to the digest
/// `fetch` carries (`E0301`). A token goes with the request only when
/// `bearer` gives one for this URL, which it does for an API and never for
/// an asset host or a mirror.
///
/// `mirrors` are the rules `fetch` went [`Fetch::through`]: a redirect is
/// routed by them too.
pub fn download<N: Net>(
    net: &N,
    fetch: &Fetch,
    mirrors: &[Rule],
    limits: NetLimits,
) -> Result<N::Body, StoreError> {
    let token = bearer(fetch.url.as_bytes(), net.tokens());
    let answer = if fetch.bytes {
        net.get_bytes(&fetch.url, token, mirrors, limits)
    } else {
        net.get(&fetch.url, token, mirrors, limits)
    };
    let mut body = answer.map_err(|source| StoreError::Download {
        url: fetch.url.clone(),
        source,
        via: fetch.via.clone().map(Box::new),
    })?;
    let actual = match N::prehashed_sha256(&body) {
        Some(bytes) => Sha256::from_bytes(bytes),
        None => sha256_of(&mut body)?,
    };
    if actual != fetch.sha256 {
        return Err(StoreError::DownloadDigest {
            url: fetch.url.clone(),
            expected: fetch.sha256,
            actual,
            via: fetch.via.clone().map(Box::new),
        });
    }
    Ok(body)
}

/// The name of a download that is not an archive: the last segment of the
/// URL's path, unescaped, so a query or a fragment is not part of it (#378).
/// `bin` when the path ends in `/`.
pub fn bare_name(url: &str) -> String {
    let parsed = url::Url::parse(url).ok();
    parsed
        .as_ref()
        .and_then(url::Url::path_segments)
        .and_then(|mut segments| segments.next_back())
        .filter(|segment| !segment.is_empty())
        .map_or_else(|| "bin".to_owned(), unescaped)
}

/// `%XX` as the byte it stands for. A segment that is not UTF-8 afterwards
/// is kept as it was written.
fn unescaped(segment: &str) -> String {
    let mut bytes = Vec::with_capacity(segment.len());
    let mut rest = segment.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let escaped = tail
            .get(..2)
            .filter(|_| first == b'%')
            .and_then(|digits| hex::decode(digits).ok())
            .and_then(|byte| byte.first().copied());
        bytes.push(escaped.unwrap_or(first));
        rest = if escaped.is_some() {
            tail.get(2..).unwrap_or_default()
        } else {
            tail
        };
    }
    String::from_utf8(bytes).unwrap_or_else(|_| segment.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn hashing_leaves_the_source_at_its_start() {
        let mut source = Cursor::new(b"hello".to_vec());
        source.set_position(3);
        assert_eq!(sha256_of(&mut source).unwrap(), Sha256::of(b"hello"));
        assert_eq!(source.position(), 0);
    }

    #[test]
    fn a_bare_name_is_the_last_path_segment_of_the_url() {
        for (url, name) in [
            ("https://x.test/a/tool.tar.gz", "tool.tar.gz"),
            ("https://x.test/a/tool?download=1", "tool"),
            ("https://x.test/a/tool#v1", "tool"),
            ("https://x.test/a/my%20tool", "my tool"),
            ("https://x.test/a/100%25", "100%"),
            ("https://x.test/a/odd%zz", "odd%zz"),
            ("https://x.test/a/latin%ff", "latin%ff"),
            ("https://x.test/a/", "bin"),
            ("https://x.test", "bin"),
        ] {
            assert_eq!(bare_name(url), name, "{url}");
        }
    }
}
