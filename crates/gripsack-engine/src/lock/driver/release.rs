//! Spec: docs/spec/lock.md
//!
//! What is pinned for a download by its source: the release and the asset a
//! `github:` tool asks for, or the file a `url:` tool names.

use super::download::{Asked, behind};
use super::job::{Listing, Pinning, PreparedPin};
use super::report::Held;
use crate::fetch::bearer::{bearer, token_help};
use crate::fetch::download::bare_name;
use crate::fetch::github::{self, Asset, ListError, Release, Repository, Wanted};
use crate::fetch::mirrors;
use crate::port::{Fs, Net, NetLimits, Spool};
use crate::store;
use gripsack_kernel::glob::Glob;
use gripsack_kernel::select::{self, Libc, Pick};
use gripsack_kernel::version;
use gripsack_manifest::diag::{Code, Diagnostic, FetchCode, LockCode};
use gripsack_manifest::lock::Trust;
use gripsack_manifest::model;
use gripsack_manifest::names::{self, GithubHost, HttpsUrl};
use std::io::Read;

impl<F: Fs, N: Net, P: Spool> Pinning<'_, F, N, P> {
    pub(super) fn github(
        &self,
        repository: Repository<'_>,
        listed: Listing,
    ) -> Result<PreparedPin<F::Dir>, Diagnostic> {
        let caps = &self.caps;
        let place = format!("{}/{}", repository.owner, repository.repo);
        let releases = listed.map_err(|error| {
                // A request the server refused says which token it carried,
                // or that it carried none and what to set (`NET-6`).
                let (said, via) = match &error {
                    ListError::Request { url, source, via } => (
                        token_help(
                            caps.net,
                            url,
                            repository.host.map(GithubHost::as_str),
                            source,
                        ),
                        via.as_ref(),
                    ),
                    ListError::Answer { .. } => (None, None),
                };
                let refused = self.refuse(
                    Code::Fetch(FetchCode::DownloadFailed),
                    format!("the releases of `{place}` cannot be listed: {error}"),
                );
                if said.is_none() && via.is_some() {
                    return behind(refused);
                }
                refused.help(said.unwrap_or_else(|| match repository.host {
                    Some(host) => format!(
                        "check that `{host}` is reachable, and that `GH_HOST` names it and `GH_ENTERPRISE_TOKEN` holds a token for it"
                    ),
                    None => String::from(
                        "check the network and the repository's name; `GH_TOKEN` raises the API's rate limit",
                    ),
                }))
            })?;
        let release = self.release(&place, &releases)?;
        let held = self.declared.tool.value.version.as_ref().and_then(|req| {
            let tags: Vec<version::Tag> = releases
                .iter()
                .map(|r| github::tag(&r.tag, r.prerelease))
                .collect();
            let newest_idx = version::choose(&tags, &[])?;
            let newest = releases.get(newest_idx)?;
            let newest_tag = tags.get(newest_idx)?;
            let chosen_tag = github::tag(&release.tag, release.prerelease);
            if !chosen_tag.parts.is_empty()
                && version::greater(&newest_tag.parts, &chosen_tag.parts)
            {
                Some(Held {
                    newest: newest.tag.clone(),
                    requirement: req.as_str().to_owned(),
                })
            } else {
                None
            }
        });
        let names: Vec<Vec<u8>> = release
            .assets
            .iter()
            .map(|asset| asset.name.clone().into_bytes())
            .collect();
        let asset = self.asset(release, &names)?;
        let composed = repository
            .asset(&release.tag, &asset.name)
            .and_then(|url| HttpsUrl::new(&url).ok())
            .ok_or_else(|| {
                self.refuse(
                    Code::Fetch(FetchCode::DownloadFailed),
                    format!(
                        "the URL of `{}` in release `{}` cannot be composed",
                        asset.name, release.tag
                    ),
                )
                .help("name another asset with `asset = \"…\"`")
            })?;
        let route = match repository.host {
            None => composed.as_str().to_owned(),
            Some(_) => repository.asset_route(asset.id),
        };
        let published = self.published(&repository, release, asset);
        let trust = match (published, asset.sha256) {
            (Some(_), _) => Trust::Attested,
            (None, Some(_)) => Trust::UpstreamDigest,
            (None, None) => Trust::MirrorTofu,
        };
        let asked = Asked {
            upstream: composed.as_str(),
            url: mirrors::routed(caps.mirrors, &route),
            via: mirrors::via(caps.mirrors, &route),
            bytes: repository.host.is_some(),
            host: repository.host.map(GithubHost::as_str),
            expected: asset.sha256,
            published,
        };
        let staged = self.download(&asked)?;
        let others: Vec<String> = candidates(&names)
            .into_iter()
            .filter(|name| *name != asset.name)
            .map(|name| format!("`{name}`"))
            .collect();
        Ok(PreparedPin {
            staged,
            url: composed,
            asset_id: repository.host.map(|_| asset.id),
            version: release.tag.clone(),
            detail: asset.name.clone(),
            alternatives: Some(others),
            held,
            trust,
        })
    }

    /// The digest the publisher states for `asset` in the release's
    /// `ASSET.sha256`. A file that is absent, cannot be fetched or says
    /// nothing about the asset is no evidence, and no failure.
    fn published(
        &self,
        repository: &Repository<'_>,
        release: &Release,
        asset: &Asset,
    ) -> Option<store::Sha256> {
        let caps = &self.caps;
        let beside = format!("{}.sha256", asset.name);
        let file = release.assets.iter().find(|other| other.name == beside)?;
        let route = match repository.host {
            None => repository.asset(&release.tag, &file.name)?,
            Some(_) => repository.asset_route(file.id),
        };
        let url = mirrors::routed(caps.mirrors, &route);
        let token = bearer(url.as_bytes(), caps.net.tokens());
        let limits = NetLimits {
            bytes: CHECKSUM_BYTES,
            time: caps.time,
        };
        let mut body = match repository.host {
            None => caps.net.get(&url, token, caps.mirrors, limits),
            Some(_) => caps.net.get_bytes(&url, token, caps.mirrors, limits),
        }
        .ok()?;
        let mut text = String::new();
        body.read_to_string(&mut text).ok()?;
        stated_sha256(&text, &asset.name)
    }

    /// The release the tool's version asks for (`E0222`).
    pub(super) fn release<'r>(
        &self,
        place: &str,
        releases: &'r [Release],
    ) -> Result<&'r Release, Diagnostic> {
        let requirement = self
            .declared
            .tool
            .value
            .version
            .as_ref()
            .map(names::VersionReq::as_str);
        let chosen = match github::wanted(requirement) {
            Wanted::Named(name) => releases.iter().find(|release| release.tag == name),
            Wanted::Prefix(wanted) => {
                let tags: Vec<version::Tag> = releases
                    .iter()
                    .map(|release| github::tag(&release.tag, release.prerelease))
                    .collect();
                version::choose(&tags, &wanted).and_then(|index| releases.get(index))
            }
        };
        chosen.ok_or_else(|| {
            let what = match requirement {
                Some(requirement) => {
                    format!("no release of `{place}` satisfies version `{requirement}`")
                }
                None => format!("`{place}` has no release that is a version and not a pre-release"),
            };
            let newest: Vec<String> = releases
                .iter()
                .take(5)
                .map(|release| format!("`{}`", release.tag))
                .collect();
            let diagnostic = self.refuse(Code::Lock(LockCode::NoRelease), what);
            if newest.is_empty() {
                diagnostic
                    .help("the repository publishes no release: use a `git:` or `url:` tool for it")
            } else {
                diagnostic
                    .note(format!("its newest releases: {}", newest.join(", ")))
                    .help("a version is the leading numbers of a release, as in `version = \"14\"`; any other text names one tag exactly")
            }
        })
    }

    /// The asset of the release the rule picks (`E0211` to `E0213`).
    pub(super) fn asset<'r>(
        &self,
        release: &'r Release,
        names: &[Vec<u8>],
    ) -> Result<&'r Asset, Diagnostic> {
        let tool = &self.declared.tool.value;
        let request = match &tool.asset {
            Some(glob) => select::Request::Named(Glob {
                pattern: glob.as_str().as_bytes().to_vec(),
            }),
            None => {
                select::Request::Infer(match self.declared.manifest.defaults().effective_libc() {
                    model::Libc::Musl => Libc::Musl,
                    model::Libc::Gnu => Libc::Gnu,
                })
            }
        };
        let named = |indexes: &[usize]| -> String {
            let names: Vec<String> = indexes
                .iter()
                .filter_map(|index| release.assets.get(*index))
                .map(|asset| format!("`{}`", asset.name))
                .collect();
            names.join(", ")
        };
        let all: Vec<usize> = (0..release.assets.len()).collect();
        let tag = &release.tag;
        match (select::select(names, &request), &tool.asset) {
            (Pick::One(index), _) => release.assets.get(index).ok_or_else(|| {
                self.refuse(
                    Code::Lock(LockCode::NoAsset),
                    format!("release `{tag}` does not have the asset the rule picked"),
                )
                .help("this is a bug in grip: please report it")
            }),
            (Pick::Many(indexes), None) => {
                let first = indexes
                    .first()
                    .and_then(|index| release.assets.get(*index))
                    .map(|asset| asset.name.clone())
                    .unwrap_or_default();
                Err(self
                    .refuse(
                        Code::Lock(LockCode::AmbiguousAsset),
                        format!(
                            "release `{tag}` has {} assets for Linux x86_64 and the rule cannot rank them",
                            indexes.len()
                        ),
                    )
                    .note(format!("the candidates: {}", named(&indexes)))
                    .help(format!(
                        "name the asset in the tool's table, as in `asset = \"{first}\"`"
                    )))
            }
            (Pick::None, None) => {
                let diagnostic = self.refuse(
                    Code::Lock(LockCode::NoAsset),
                    format!("release `{tag}` has no asset for Linux x86_64"),
                );
                Err(if all.is_empty() {
                    diagnostic
                        .help("the release has no assets: use another version, or a `git:` tool")
                } else {
                    diagnostic.note(format!("its assets: {}", named(&all))).help(
                        "name the asset to use with `asset = \"…\"`: a named asset is taken as it is",
                    )
                })
            }
            (Pick::Many(indexes), Some(glob)) => Err(self
                .refuse(
                    Code::Lock(LockCode::AssetNotMatched),
                    format!(
                        "`asset = \"{glob}\"` matches {} assets of release `{tag}`",
                        indexes.len()
                    ),
                )
                .note(format!("it matches: {}", named(&indexes)))
                .help("write a pattern that matches exactly one asset")),
            (Pick::None, Some(glob)) => {
                let diagnostic = self.refuse(
                    Code::Lock(LockCode::AssetNotMatched),
                    format!("`asset = \"{glob}\"` matches no asset of release `{tag}`"),
                );
                Err(if all.is_empty() {
                    diagnostic.help("the release has no assets: use another version")
                } else {
                    diagnostic
                        .note(format!("its assets: {}", named(&all)))
                        .help("write a pattern that matches exactly one asset")
                })
            }
        }
    }

    pub(super) fn url(&self, url: &HttpsUrl) -> Result<PreparedPin<F::Dir>, Diagnostic> {
        let asked = Asked::direct(self.caps.mirrors, url.as_str());
        Ok(PreparedPin {
            staged: self.download(&asked)?,
            url: url.clone(),
            asset_id: None,
            detail: bare_name(url.as_str()),
            version: String::new(),
            alternatives: None,
            held: None,
            trust: Trust::MirrorTofu,
        })
    }
}

/// The most a checksum file may weigh: a line for each of many assets.
const CHECKSUM_BYTES: u64 = 64 * 1024;

/// The SHA-256 a checksum file states for `asset`: its only word, or the line
/// `HEX  ASSET` of `sha256sum`, or the line `SHA256 (ASSET) = HEX`.
#[tauten::pure]
fn stated_sha256(text: &str, asset: &str) -> Option<store::Sha256> {
    let hex = |digest: &str| store::Sha256::from_hex(&digest.to_ascii_lowercase());
    let words: Vec<&str> = text.split_whitespace().collect();
    if let [only] = words.as_slice() {
        return hex(only);
    }
    text.lines().find_map(|line| {
        if let Some((name, digest)) = line
            .strip_prefix("SHA256 (")
            .and_then(|rest| rest.split_once(") = "))
        {
            return (name == asset).then(|| hex(digest.trim())).flatten();
        }
        let (digest, name) = line.split_once(char::is_whitespace)?;
        let name = name.trim().trim_start_matches('*');
        (name.rsplit('/').next() == Some(asset))
            .then(|| hex(digest))
            .flatten()
    })
}

/// The names of a release the asset rule takes as candidates: Linux,
/// x86_64 and not a checksum, a signature or a package.
#[tauten::pure]
fn candidates(names: &[Vec<u8>]) -> Vec<String> {
    names
        .iter()
        .filter(|name| select::candidate(&select::classify(name)))
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}
