//! Release resolution for `github_release` (0002 §8): query the API,
//! pick the asset, return the pin. Runs in the core at lock/update
//! time so API traffic stays inside the throttle domains (0007 §4c).
//!
//! Auth: `GITHUB_TOKEN`/`GH_TOKEN` if set (60/hr anonymous otherwise).
//! `base_url` covers GitHub Enterprise.

use crate::http::RequestKind;
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error(transparent)]
    Acquisition(#[from] crate::FetchError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("no release asset matching {asset:?} in {repo} (have: {})", .available.join(", "))]
    NoAsset {
        repo: String,
        asset: String,
        available: Vec<String>,
    },
    #[error(transparent)]
    Placeholder(#[from] crate::PlaceholderError),
}

impl ResolveError {
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Self::Acquisition(error) => error.http_status(),
            _ => None,
        }
    }
}

/// A resolved release: the pin that goes into the lockfile.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRelease {
    pub version: String,
    pub url: String,
    /// The API asset endpoint, when the registry has one (GitHub) —
    /// the authenticated download path for private releases.
    pub api_url: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
pub(crate) struct Asset {
    name: String,
    browser_download_url: String,
    /// The API asset endpoint — the only download path that honors a
    /// token; the browser URL needs a browser session on private/GHE
    /// releases (enterprise review finding #1).
    url: String,
}

/// Match an asset list against a pattern; pure — unit-tested offline.
/// `assets` is (name, browser URL, API URL).
pub fn pick_asset(
    repo: &str,
    pattern: &str,
    tag: &str,
    assets: &[(String, String, String)],
) -> Result<ResolvedRelease, ResolveError> {
    for candidate in crate::placeholders::asset_patterns(pattern, tag)? {
        if let Some((_, url, api_url)) = assets.iter().find(|(name, _, _)| *name == candidate) {
            return Ok(ResolvedRelease {
                version: tag.to_string(),
                url: url.clone(),
                api_url: Some(api_url.clone()),
            });
        }
    }
    Err(ResolveError::NoAsset {
        repo: repo.to_string(),
        asset: pattern.to_string(),
        available: assets.iter().map(|(n, _, _)| n.clone()).collect(),
    })
}

/// base_url may be the bare GHE host ("https://ghe.example.com") —
/// the API lives under /api/v3; normalize instead of failing on the
/// HTML index page with a JSON parse error (enterprise finding #4).
fn normalize_base(base_url: Option<&str>) -> String {
    match base_url {
        None => "https://api.github.com".to_string(),
        Some(b) if b.trim_end_matches('/') == "https://api.github.com" => {
            b.trim_end_matches('/').to_string()
        }
        Some(b) => {
            let b = b.trim_end_matches('/');
            if b.ends_with("/api/v3") {
                b.to_string()
            } else {
                format!("{b}/api/v3")
            }
        }
    }
}

/// Resolve a release of `repo` to a concrete asset. `version` pins the
/// tag (fetched by `/releases/tags/<tag>`); None resolves latest. Auth
/// is host-scoped (http::auth_header) — tokens never cross hosts.
pub(crate) fn resolve_latest(
    context: &crate::FetchContext,
    repo: &str,
    asset_pattern: &str,
    base_url: Option<&str>,
    version: Option<&str>,
) -> Result<ResolvedRelease, ResolveError> {
    let base = normalize_base(base_url);
    let url = match version {
        Some(tag) => format!("{base}/repos/{repo}/releases/tags/{tag}"),
        None => format!("{base}/repos/{repo}/releases/latest"),
    };
    // One release document per URL per run: several outputs often name the
    // same repository, and every fetch spends API quota.
    let cached = context.release_cache.lock().get(&url).cloned();
    let release = match cached {
        Some(release) => release,
        None => {
            let release: Release = context.json(&url, RequestKind::GithubMetadata)?;
            let release = std::sync::Arc::new(release);
            context
                .release_cache
                .lock()
                .insert(url.clone(), std::sync::Arc::clone(&release));
            release
        }
    };
    let assets: Vec<(String, String, String)> = release
        .assets
        .iter()
        .map(|a| {
            (
                a.name.clone(),
                a.browser_download_url.clone(),
                a.url.clone(),
            )
        })
        .collect();
    pick_asset(repo, asset_pattern, &release.tag_name, &assets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cached_release_document_is_not_fetched_again() {
        // No network: an uncached lookup would fail, a cached one resolves.
        let context = crate::FetchContext::default();
        let url = "https://api.github.com/repos/o/r/releases/latest".to_string();
        let release = Release {
            tag_name: "v1.0".into(),
            assets: vec![Asset {
                name: "tool-1.0-linux.tar.gz".into(),
                browser_download_url: "https://x/linux".into(),
                url: "https://api.x/assets/1".into(),
            }],
        };
        context
            .release_cache
            .lock()
            .insert(url, std::sync::Arc::new(release));
        for _ in 0..2 {
            let resolved =
                resolve_latest(&context, "o/r", "tool-{version}-linux.tar.gz", None, None).unwrap();
            assert_eq!(resolved.url, "https://x/linux");
        }
    }

    fn assets() -> Vec<(String, String, String)> {
        vec![
            (
                "helix-25.07.1-x86_64-linux.tar.xz".into(),
                "https://x/linux".into(),
                "https://api.x/assets/1".into(),
            ),
            (
                "helix-25.07.1-aarch64-macos.tar.xz".into(),
                "https://x/macos".into(),
                "https://api.x/assets/2".into(),
            ),
        ]
    }

    #[test]
    fn picks_expanded_asset() {
        let r = pick_asset(
            "helix-editor/helix",
            "helix-{version}-x86_64-linux.tar.xz",
            "25.07.1",
            &assets(),
        )
        .unwrap();
        assert_eq!(r.url, "https://x/linux");
        assert_eq!(r.version, "25.07.1");
    }

    #[test]
    fn v_prefix_variants_match() {
        let r = pick_asset(
            "r",
            "tool-{version}.tar.gz",
            "v1.2",
            &[(
                "tool-1.2.tar.gz".into(),
                "https://x".into(),
                "https://api.x/1".into(),
            )],
        )
        .unwrap();
        assert_eq!(r.url, "https://x");
    }

    #[test]
    fn missing_asset_lists_available() {
        let err = pick_asset("r", "nope-{version}", "1.0", &assets()).unwrap_err();
        match err {
            ResolveError::NoAsset { available, .. } => {
                assert!(available.iter().any(|a| a.contains("linux")))
            }
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(test)]
mod base_url_tests {
    use super::normalize_base;

    #[test]
    fn bare_ghe_host_gets_api_v3() {
        assert_eq!(
            normalize_base(Some("https://ghe.example.com")),
            "https://ghe.example.com/api/v3"
        );
        assert_eq!(
            normalize_base(Some("https://ghe.example.com/api/v3")),
            "https://ghe.example.com/api/v3"
        );
        assert_eq!(
            normalize_base(Some("https://ghe.example.com/api/v3/")),
            "https://ghe.example.com/api/v3"
        );
        assert_eq!(normalize_base(None), "https://api.github.com");
    }
}
