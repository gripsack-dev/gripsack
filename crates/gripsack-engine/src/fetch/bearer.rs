//! Spec: docs/spec/store.md
//!
//! Which request carries a token (D-0028): the token whose prefix starts the
//! URL about to be requested, else none. A prefix is a whole API root such as
//! `https://api.github.com/`, so a match fixes the scheme and the host; a
//! look-alike host, another path of the same host, a redirect target and a
//! mirror start with no prefix and get no token.
//!
//! The decision is the kernel's `mirror::bearer` and `mirror::sent`, where
//! `NET-1` is proved. These two only hand it the prefixes as bytes.
//!
//! [`token_help`] is what a request the server refused says about its token
//! (`NET-6`): the variable it came from, or what to set so that one is sent.
//! It reads names from `Net::credentials` and never a token.

use crate::port::{Net, NetError, TokenHost};
use gripsack_kernel::mirror;

/// The prefixes as the kernel takes them.
fn holders<P: AsRef<[u8]>>(prefixes: &[P]) -> Vec<Vec<u8>> {
    prefixes
        .iter()
        .map(|prefix| prefix.as_ref().to_vec())
        .collect()
}

/// The index of the token to send with `url`: the longest of `prefixes` that
/// starts it, the first of equals, or none. An empty prefix matches nothing.
// claim: NET-1
#[tauten::pure]
pub fn bearer<P: AsRef<[u8]>>(url: &[u8], prefixes: &[P]) -> Option<usize> {
    mirror::bearer(&holders(prefixes), url)
}

/// The token a request for `url` carries when the caller named `token`: that
/// one, and only while it is the one [`bearer`] gives for `url`. An adapter
/// asks this for the first URL and again for each redirect, so a wrong index
/// and a redirect out of the API both end with no token.
// claim: NET-2
#[tauten::pure]
pub fn sent<P: AsRef<[u8]>>(url: &str, token: Option<usize>, prefixes: &[P]) -> Option<usize> {
    mirror::sent(&holders(prefixes), url.as_bytes(), token)
}

/// The help line of a request for `url` that the server answered with an
/// error status. `host` is the tool's `host`, for a tool on another GitHub.
///
/// A request that carried a token names the variable that supplied it. One
/// for a tool with `host` that carried none says so, says what `GH_HOST`
/// holds and what to set (docs/spec/store.md, Credentials). Nothing is said
/// when the server did not answer, since no token would have changed that,
/// or when a token is set for the host and the route is a mirror's, which
/// never receives one.
// claim: NET-6
pub fn token_help<N: Net>(
    net: &N,
    url: &str,
    host: Option<&str>,
    error: &NetError,
) -> Option<String> {
    let NetError::Status {
        code,
        api,
        variable,
    } = error
    else {
        return None;
    };
    let denied = matches!(code, 401 | 403);
    if let Some(variable) = variable {
        if denied {
            return Some(format!(
                "the token from {variable} was refused: check that it is valid and may read the repository"
            ));
        }
        return Some(format!(
            "the request carried the token from {variable}: check that it is valid and may read the repository"
        ));
    }
    let credentials = net.credentials();
    let Some(api) = api.as_deref() else {
        return (denied
            && (host.is_some()
                || url.starts_with("https://github.com/")
                || url.starts_with("https://api.github.com/")))
        .then(|| "no token was sent: GitHub tokens are only sent to their own API".to_owned());
    };
    // A redirect can reach an API for which a token is already configured
    // without being allowed to gain that token.
    if denied
        && net.tokens().iter().any(|prefix| {
            prefix
                .strip_prefix("https://")
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(configured, _)| configured == api)
        })
    {
        return Some(format!(
            "no token was sent to {api}: a redirect cannot acquire a GitHub token"
        ));
    }
    if api == "api.github.com" {
        return denied.then(|| {
            "no token was sent (set GH_TOKEN or GITHUB_TOKEN for api.github.com)".to_owned()
        });
    }
    if host != Some(api) && !matches!(&credentials.host, TokenHost::Named(named) if named == api) {
        return None;
    }
    let host = api;
    let set = format!("set GH_HOST={host} and GH_ENTERPRISE_TOKEN");
    match &credentials.host {
        TokenHost::Unset => Some(format!("no token was sent: GH_HOST is unset; {set}")),
        TokenHost::NotAHost => Some(format!(
            "no token was sent: GH_HOST is not a host name; {set}"
        )),
        TokenHost::Named(named) if named != host => {
            Some(format!("no token was sent: GH_HOST is {named}; {set}"))
        }
        TokenHost::Named(_) => {
            if denied {
                Some(format!(
                    "no token was sent (set GH_ENTERPRISE_TOKEN or GITHUB_ENTERPRISE_TOKEN for {host})"
                ))
            } else {
                Some(String::from("no token was sent: set GH_ENTERPRISE_TOKEN"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::MemNet;

    const PUBLIC: &str = "https://api.github.com/";
    const ENTERPRISE: &str = "https://ghe.corp.example/api/v3/";

    // claim: NET-1
    #[test]
    fn a_token_goes_to_its_own_api_and_nowhere_else() {
        let prefixes = [PUBLIC, ENTERPRISE];
        for (url, want) in [
            ("https://api.github.com/repos/o/r/releases", Some(0)),
            ("https://api.github.com/", Some(0)),
            (
                "https://ghe.corp.example/api/v3/repos/o/r/releases",
                Some(1),
            ),
            (
                "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/7",
                Some(1),
            ),
            // The API root itself, without its final slash.
            ("https://api.github.com", None),
            ("https://ghe.corp.example/api/v3", None),
            // Another path of the enterprise host: its assets and its pages.
            ("https://ghe.corp.example/o/r/releases/download/v1/a", None),
            ("https://ghe.corp.example/api/v4/repos", None),
            // Asset hosts, redirect targets, a mirror.
            ("https://github.com/o/r/releases/download/v1/a.tar.gz", None),
            ("https://objects.githubusercontent.com/a?sig=1", None),
            ("https://uploads.github.com/repos/o/r", None),
            ("https://mirror.corp.example/api.github.com/repos", None),
            // Look-alikes of the host.
            ("https://api.github.com.corp.example/repos", None),
            ("https://api.github.com@corp.example/repos", None),
            ("https://api.github.com:8443/repos", None),
            ("https://xapi.github.com/repos", None),
            ("https://API.github.com/repos", None),
            // Not https, or not a URL.
            ("http://api.github.com/repos", None),
            ("git+https://api.github.com/repos", None),
            (" https://api.github.com/repos", None),
            ("", None),
        ] {
            assert_eq!(bearer(url.as_bytes(), &prefixes), want, "{url}");
        }
    }

    // claim: NET-1
    #[test]
    fn the_index_names_a_prefix_that_starts_the_url_and_none_means_no_prefix_does() {
        let pool = [
            "",
            "https://a.test/",
            "https://a.test/api/v3/",
            "https://a.test/api/",
            "https://b.test/",
            "https://a.test/",
        ];
        let urls = [
            "https://a.test/",
            "https://a.test/api/v3/x",
            "https://a.test/api/x",
            "https://b.test/api/v3/x",
            "https://c.test/",
            "https://a.test",
        ];
        // Every subset of the pool, in pool order.
        for mask in 0u32..(1 << pool.len()) {
            let prefixes: Vec<&str> = pool
                .iter()
                .enumerate()
                .filter(|(bit, _)| mask & (1 << bit) != 0)
                .map(|(_, prefix)| *prefix)
                .collect();
            for url in urls {
                let starts = |prefix: &str| !prefix.is_empty() && url.starts_with(prefix);
                match bearer(url.as_bytes(), &prefixes) {
                    Some(index) => {
                        let chosen = prefixes[index];
                        assert!(starts(chosen), "{url} {prefixes:?}");
                        assert!(
                            prefixes
                                .iter()
                                .filter(|other| starts(other))
                                .all(|other| other.len() <= chosen.len()),
                            "{url} {prefixes:?}"
                        );
                    }
                    None => assert!(
                        !prefixes.iter().any(|prefix| starts(prefix)),
                        "{url} {prefixes:?}"
                    ),
                }
            }
        }
    }

    // claim: NET-2
    #[test]
    fn a_named_token_is_sent_only_with_a_url_of_its_own_prefix() {
        let prefixes = [PUBLIC, ENTERPRISE];
        let public = "https://api.github.com/repos/o/r";
        let enterprise = "https://ghe.corp.example/api/v3/repos/o/r";
        let asset = "https://objects.githubusercontent.com/a";
        for (url, token, want) in [
            (public, Some(0), Some(0)),
            (enterprise, Some(1), Some(1)),
            (public, None, None),
            (public, Some(1), None),
            (enterprise, Some(0), None),
            (asset, Some(0), None),
            (asset, Some(1), None),
            (public, Some(2), None),
        ] {
            assert_eq!(sent(url, token, &prefixes), want, "{url} {token:?}");
        }
    }

    // claim: NET-6
    #[test]
    fn a_refused_request_says_which_token_it_carried_or_what_to_set() {
        const HOST: &str = "ghe.corp.example";
        let route = "https://ghe.corp.example/api/v3/repos/o/r/releases/assets/7";
        let help = |net: &MemNet, url: &str, host: Option<&str>| {
            let variable = bearer(url.as_bytes(), net.tokens())
                .and_then(|index| net.credentials().variables.get(index).copied());
            token_help(net, url, host, &NetError::response(404, url, variable)).unwrap_or_default()
        };
        let named = |host: &str| TokenHost::Named(host.to_owned());

        // The three lines of a request without a token.
        assert_eq!(
            help(&MemNet::new(), route, Some(HOST)),
            "no token was sent: GH_HOST is unset; set GH_HOST=ghe.corp.example and GH_ENTERPRISE_TOKEN"
        );
        let other = MemNet::new()
            .gh_host(named("other.corp.example"))
            .token("https://other.corp.example/api/v3/");
        assert_eq!(
            help(&other, route, Some(HOST)),
            "no token was sent: GH_HOST is other.corp.example; set GH_HOST=ghe.corp.example and GH_ENTERPRISE_TOKEN"
        );
        assert_eq!(
            help(&MemNet::new().gh_host(named(HOST)), route, Some(HOST)),
            "no token was sent: set GH_ENTERPRISE_TOKEN"
        );
        // A value that is no host name is not repeated.
        assert_eq!(
            help(
                &MemNet::new().gh_host(TokenHost::NotAHost),
                route,
                Some(HOST)
            ),
            "no token was sent: GH_HOST is not a host name; set GH_HOST=ghe.corp.example and GH_ENTERPRISE_TOKEN"
        );
        // The token of github.com's API is no token for this host.
        let public = MemNet::new().token(PUBLIC);
        assert!(
            help(&public, route, Some(HOST)).starts_with("no token was sent: GH_HOST is unset")
        );

        // A request that carried one names the variable, on either API.
        let both = MemNet::new()
            .token(PUBLIC)
            .token(ENTERPRISE)
            .gh_host(named(HOST));
        assert_eq!(
            help(&both, route, Some(HOST)),
            "the request carried the token from GH_ENTERPRISE_TOKEN: check that it is valid and may read the repository"
        );
        assert_eq!(
            help(&both, "https://api.github.com/repos/o/r/releases", None),
            "the request carried the token from GH_TOKEN: check that it is valid and may read the repository"
        );

        // Nothing to say: github.com without a token, a mirror's route for
        // a host that has its token, and a server that did not answer.
        assert_eq!(
            token_help(
                &MemNet::new(),
                PUBLIC,
                None,
                &NetError::response(404, PUBLIC, None)
            ),
            None
        );
        let mirrored = "https://mirror.corp.example/ghe/repos/o/r/releases/assets/7";
        assert_eq!(
            token_help(
                &both,
                mirrored,
                Some(HOST),
                &NetError::response(404, mirrored, None)
            ),
            None
        );
        for error in [
            NetError::TimedOut,
            NetError::NotHttps,
            NetError::TooLarge { limit: 1 },
            NetError::Other(std::io::ErrorKind::ConnectionRefused.into()),
        ] {
            assert_eq!(token_help(&MemNet::new(), route, Some(HOST), &error), None);
            assert_eq!(token_help(&both, route, Some(HOST), &error), None);
        }
    }

    #[test]
    fn nothing_to_send_without_a_token() {
        let none: [&str; 0] = [];
        assert_eq!(bearer(b"https://api.github.com/repos", &none), None);
    }
}
