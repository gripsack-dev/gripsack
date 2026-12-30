//! Spec: docs/spec/lock.md
//!
//! The releases of a `github:` tool, as the API of its host lists them:
//! which URL lists them, what a tag is as a version, and where an asset is
//! fetched from. github.com and another GitHub differ in two places only,
//! the API's prefix and the route of an asset's bytes.

use super::bearer::bearer;
use super::mirrors::{Through, Via, routed, via};
use crate::port::{Net, NetError, NetLimits};
use crate::store::Sha256;
use gripsack_kernel::mirror::Rule;
use gripsack_kernel::version::Tag;
use gripsack_manifest::names::{GithubHost, Owner, Repo};
use serde::Deserialize;
use std::io::Read;

/// The most releases one request lists; the API allows no more.
const PER_PAGE: usize = 100;
/// The most pages read: a thousand releases, newest first.
const PAGES: usize = 10;
/// The most bytes of one page.
const PAGE_BYTES: u64 = 64 * 1024 * 1024;

/// A repository on github.com or on another GitHub.
#[derive(Debug, Clone, Copy)]
pub struct Repository<'a> {
    pub host: Option<&'a GithubHost>,
    pub owner: &'a Owner,
    pub repo: &'a Repo,
}

/// One release, as far as locking reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

/// One file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// The number the host's API gave the asset.
    pub id: u64,
    /// The SHA-256 the API reports for the asset, when it reports one.
    pub sha256: Option<Sha256>,
}

/// Why the releases could not be listed.
#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error("{url}{}: {source}", Through(via.as_ref()))]
    Request {
        /// The URL as it was requested, behind a mirror when one applies.
        url: String,
        #[source]
        source: NetError,
        /// The mirror rule that routed it, when one did.
        via: Option<Via>,
    },
    #[error("{url}: the answer is not a list of releases: {reason}")]
    Answer { url: String, reason: String },
}

#[derive(Deserialize)]
struct WireRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<WireAsset>,
}

#[derive(Deserialize)]
struct WireAsset {
    id: u64,
    name: String,
    #[serde(default)]
    digest: Option<String>,
}

/// `sha256:HEX`, the form the API writes; anything else is no digest.
fn digest(text: Option<&str>) -> Option<Sha256> {
    text.and_then(|text| text.strip_prefix("sha256:"))
        .and_then(Sha256::from_hex)
}

/// The releases one page of the API's answer lists, and how many entries
/// the page had. A draft is not a release yet and is left out.
#[tauten::pure]
pub fn parse(body: &[u8]) -> Result<(Vec<Release>, usize), serde_json::Error> {
    let wire: Vec<WireRelease> = serde_json::from_slice(body)?;
    let listed = wire.len();
    let releases = wire
        .into_iter()
        .filter(|release| !release.draft)
        .map(|release| Release {
            tag: release.tag_name,
            prerelease: release.prerelease,
            assets: release
                .assets
                .into_iter()
                .map(|asset| Asset {
                    sha256: digest(asset.digest.as_deref()),
                    name: asset.name,
                    id: asset.id,
                })
                .collect(),
        })
        .collect();
    Ok((releases, listed))
}

impl Repository<'_> {
    /// The prefix of the host's API: the one place it takes a token.
    pub fn api(&self) -> String {
        match self.host {
            None => String::from("https://api.github.com/"),
            Some(host) => format!("https://{host}/api/v3/"),
        }
    }

    /// The host that serves the repository's pages and downloads.
    fn web(&self) -> &str {
        self.host.map_or("github.com", GithubHost::as_str)
    }

    /// One page of the release list, newest first.
    pub fn releases(&self, page: usize) -> String {
        format!(
            "{}repos/{}/{}/releases?per_page={PER_PAGE}&page={page}",
            self.api(),
            self.owner,
            self.repo
        )
    }

    /// Upstream's URL of an asset, composed from the declaration, the tag
    /// and the asset's name: what the lock records, on either kind of host.
    pub fn asset(&self, tag: &str, name: &str) -> Option<String> {
        let base = format!("https://{}/", self.web());
        let mut url = url::Url::parse(&base).ok()?;
        url.path_segments_mut().ok()?.extend([
            self.owner.as_str(),
            self.repo.as_str(),
            "releases",
            "download",
            tag,
            name,
        ]);
        Some(url.into())
    }

    /// Where another GitHub serves the bytes of the asset `id`: its API,
    /// asked for bytes.
    pub fn asset_route(&self, id: u64) -> String {
        format!(
            "{}repos/{}/{}/releases/assets/{id}",
            self.api(),
            self.owner,
            self.repo
        )
    }

    /// One page, read and parsed: the releases it lists and how many entries
    /// it had.
    fn page<N: Net>(
        &self,
        net: &N,
        mirrors: &[Rule],
        bounds: NetLimits,
        page: usize,
    ) -> Result<(Vec<Release>, usize), ListError> {
        let upstream = self.releases(page);
        let url = routed(mirrors, &upstream);
        let token = bearer(url.as_bytes(), net.tokens());
        let request = |source| ListError::Request {
            url: url.clone(),
            source,
            via: via(mirrors, &upstream),
        };
        let mut body = net.get(&url, token, mirrors, bounds).map_err(request)?;
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes)
            .map_err(|error| request(NetError::Other(error)))?;
        parse(&bytes).map_err(|error| ListError::Answer {
            url: url.clone(),
            reason: error.to_string(),
        })
    }

    /// Every release of the repository, newest first, through the mirrors.
    ///
    /// Page 1 is read alone; the API does not say how many pages follow, so
    /// the rest are asked for `width` at a time, and the answers are taken in
    /// page order exactly as one request after another would take them: the
    /// list ends at the first page that is not full, and the error reported
    /// is that of the lowest page the serial reading would have reached.
    /// Answers past the first short page, and errors of such pages, are
    /// dropped. At most `width - 1` requests are wasted, each past the last
    /// page (which answers `[]`). `width` is the share of the command's
    /// four-request window this lookup may use (`1` reads serially). Never
    /// stops on a match: the API orders by creation, not by version.
    pub fn list<N: Net>(
        &self,
        net: &N,
        mirrors: &[Rule],
        limits: NetLimits,
        width: usize,
    ) -> Result<Vec<Release>, ListError> {
        let bounds = NetLimits {
            bytes: limits.bytes.min(PAGE_BYTES),
            time: limits.time,
        };
        let (mut releases, listed) = self.page(net, mirrors, bounds, 1)?;
        if listed < PER_PAGE {
            return Ok(releases);
        }
        let pages: Vec<usize> = (2..=PAGES).collect();
        for batch in pages.chunks(width.max(1)) {
            let answers: Vec<_> = if let [page] = batch {
                vec![self.page(net, mirrors, bounds, *page)]
            } else {
                std::thread::scope(|scope| {
                    let started: Vec<_> = batch
                        .iter()
                        .map(|&page| {
                            std::thread::Builder::new()
                                .spawn_scoped(scope, move || self.page(net, mirrors, bounds, page))
                                .map_err(|_| page)
                        })
                        .collect();
                    started
                        .into_iter()
                        .map(|worker| match worker {
                            Ok(handle) => handle.join().unwrap_or_else(|_| {
                                Err(ListError::Answer {
                                    url: String::from("the release list"),
                                    reason: String::from("a page worker stopped"),
                                })
                            }),
                            // The OS declined a thread: read that page here.
                            Err(page) => self.page(net, mirrors, bounds, page),
                        })
                        .collect()
                })
            };
            for answer in answers {
                let (found, listed) = answer?;
                releases.extend(found);
                if listed < PER_PAGE {
                    return Ok(releases);
                }
            }
        }
        Ok(releases)
    }
}

/// The numbers of a dotted version: digits, then `.` and digits as long as
/// they follow. `None` when a number does not fit.
fn numbers(text: &str) -> Option<(Vec<u64>, &str)> {
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let (number, after) = rest.split_at_checked(digits)?;
        if number.is_empty() {
            return Some((parts, rest));
        }
        parts.push(number.parse().ok()?);
        rest = after;
        match after.strip_prefix('.') {
            Some(next) if next.starts_with(|c: char| c.is_ascii_digit()) => rest = next,
            _ => return Some((parts, rest)),
        }
    }
}

/// A release's tag as `version::choose` reads it: its leading numeric
/// components after an optional `v`, none when the tag is not a version.
#[tauten::pure]
pub fn tag(name: &str, prerelease: bool) -> Tag {
    let parts = numbers(name.strip_prefix('v').unwrap_or(name))
        .map(|(parts, _)| parts)
        .unwrap_or_default();
    Tag { parts, prerelease }
}

/// What a tool's version asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// The greatest version that starts with these numbers; none is any.
    Prefix(Vec<u64>),
    /// The tag with exactly this name, pre-release or not.
    Named(String),
}

/// The requirement the manifest gave: numbers separated by dots are a
/// prefix (`"14"` is `[14]`), no requirement is the empty prefix, and
/// anything else (`nightly`, `v2.4.0`) names a tag.
#[tauten::pure]
pub fn wanted(requirement: Option<&str>) -> Wanted {
    let Some(requirement) = requirement else {
        return Wanted::Prefix(Vec::new());
    };
    match numbers(requirement) {
        Some((parts, "")) if !parts.is_empty() => Wanted::Prefix(parts),
        _ => Wanted::Named(requirement.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_its_leading_numbers_after_an_optional_v() {
        for (name, parts) in [
            ("v14.1.1", vec![14, 1, 1]),
            ("14.1.1", vec![14, 1, 1]),
            ("0.10", vec![0, 10]),
            ("v2", vec![2]),
            ("1.2.3-rc1", vec![1, 2, 3]),
            ("1.2.x", vec![1, 2]),
            ("2024.01.05", vec![2024, 1, 5]),
            ("jq-1.7.1", vec![]),
            ("nightly", vec![]),
            ("vv1", vec![]),
            ("", vec![]),
            ("99999999999999999999999.1", vec![]),
        ] {
            assert_eq!(tag(name, false).parts, parts, "{name}");
        }
        assert!(tag("v1", true).prerelease);
    }

    #[test]
    fn a_requirement_is_a_numeric_prefix_or_the_name_of_a_tag() {
        assert_eq!(wanted(None), Wanted::Prefix(vec![]));
        assert_eq!(wanted(Some("14")), Wanted::Prefix(vec![14]));
        assert_eq!(wanted(Some("0.10.2")), Wanted::Prefix(vec![0, 10, 2]));
        for name in ["nightly", "v14", "14.", "14.x", "1.2-rc1", ""] {
            assert_eq!(wanted(Some(name)), Wanted::Named(name.to_owned()));
        }
    }

    #[test]
    fn a_page_lists_releases_without_drafts_and_reads_the_digest() {
        let digest = "a".repeat(64);
        let body = format!(
            r#"[
              {{"tag_name": "v2", "draft": true, "assets": []}},
              {{"tag_name": "v1", "prerelease": true, "unknown": 1, "assets": [
                 {{"id": 7, "name": "a.tar.gz", "digest": "sha256:{digest}", "size": 3}},
                 {{"id": 8, "name": "b", "digest": null}},
                 {{"id": 9, "name": "c", "digest": "md5:00"}}
              ]}}
            ]"#
        );
        let (releases, listed) = parse(body.as_bytes()).unwrap();
        assert_eq!(listed, 2);
        assert_eq!(releases.len(), 1);
        let release = &releases[0];
        assert_eq!((release.tag.as_str(), release.prerelease), ("v1", true));
        assert_eq!(release.assets[0].sha256, Sha256::from_hex(&digest));
        assert_eq!(release.assets[1].sha256, None);
        assert_eq!(release.assets[2].sha256, None);
        assert!(parse(b"{\"message\": \"Not Found\"}").is_err());
    }
}
