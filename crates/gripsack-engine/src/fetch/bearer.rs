//! Spec: docs/spec/store.md
//!
//! Which request carries a token (D-0028): the token whose prefix starts the
//! URL about to be requested, else none. A prefix is a whole API root such as
//! `https://api.github.com/`, so a match fixes the scheme and the host; a
//! look-alike host, another path of the same host, a redirect target and a
//! mirror start with no prefix and get no token.
//!
//! The spec names this decision `mirror::bearer`, in the kernel, where
//! `NET-1` is proved. It is written here in the kernel's shape (bytes, no
//! string type, nothing but comparison) and moves there with `mirror.rs`.

/// The index of the token to send with `url`: the longest of `prefixes` that
/// starts it, the first of equals, or none. An empty prefix matches nothing.
// claim: NET-1
pub fn bearer<P: AsRef<[u8]>>(url: &[u8], prefixes: &[P]) -> Option<usize> {
    let mut chosen: Option<(usize, usize)> = None;
    for (index, prefix) in prefixes.iter().enumerate() {
        let prefix = prefix.as_ref();
        let longer = chosen.is_none_or(|(_, length)| prefix.len() > length);
        if !prefix.is_empty() && longer && url.starts_with(prefix) {
            chosen = Some((index, prefix.len()));
        }
    }
    chosen.map(|(index, _)| index)
}

/// The token a request for `url` carries when the caller named `token`: that
/// one, and only while it is the one [`bearer`] gives for `url`. An adapter
/// asks this for the first URL and again for each redirect, so a wrong index
/// and a redirect out of the API both end with no token.
// claim: NET-2
pub fn sent<P: AsRef<[u8]>>(url: &str, token: Option<usize>, prefixes: &[P]) -> Option<usize> {
    token.filter(|index| bearer(url.as_bytes(), prefixes) == Some(*index))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn nothing_to_send_without_a_token() {
        let none: [&str; 0] = [];
        assert_eq!(bearer(b"https://api.github.com/repos", &none), None);
    }
}
