//! Spec: docs/spec/lock.md
//!
//! What is pinned for a download by its source: the release and the asset a
//! `github:` tool asks for, or the file a `url:` tool names.

use super::download::{Asked, behind};
use super::job::{Listing, Pinning, PreparedPin};
use super::report::Held;
use crate::fetch::bearer::token_help;
use crate::fetch::download::bare_name;
use crate::fetch::github::{self, Asset, ListError, Release, Repository, Wanted};
use crate::fetch::mirrors;
use crate::port::{Fs, Net, Spool};
use gripsack_kernel::glob::Glob;
use gripsack_kernel::select::{self, Libc, Pick};
use gripsack_kernel::version;
use gripsack_manifest::diag::{Code, Diagnostic, FetchCode, LockCode};
use gripsack_manifest::model;
use gripsack_manifest::names::{self, GithubHost, HttpsUrl};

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
        let asked = Asked {
            upstream: composed.as_str(),
            url: mirrors::routed(caps.mirrors, &route),
            via: mirrors::via(caps.mirrors, &route),
            bytes: repository.host.is_some(),
            host: repository.host.map(GithubHost::as_str),
            expected: asset.sha256,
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
        })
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
        })
    }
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
