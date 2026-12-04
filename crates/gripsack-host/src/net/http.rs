//! Spec: docs/spec/store.md
//!
//! The client behind `RealNet`: its connection pools, the proxy, the trust
//! roots and the tokens, all taken once from a `NetEnv`. No client is global.
//!
//! Credentials (D-0028): a token is bound to one API prefix and goes out only
//! with a request whose URL that prefix starts. Which request that is, is
//! `fetch::bearer` of the engine, asked for the first URL and for every
//! redirect; this module only holds the secrets and adds the header.

mod body;
mod failure;
mod port;
mod request;
pub(crate) mod retry;
mod retry_budget;
mod roots;
mod tls;
pub use failure::{HttpFailure, HttpFailureKind};
pub use port::RealNet;
pub use retry::RetryStopReason;

use gripsack_engine::fetch::bearer::sent;
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub struct Client {
    agents: OnceLock<(ureq::Agent, ureq::Agent)>,
    certificates: roots::Locations,
    proxy: Proxy,
    policy: Policy,
    /// Requests and redirects are `https` only. A unit test of the transfer
    /// path over a plain loopback socket clears it; nothing else does.
    https_only: bool,
    cooldowns: Mutex<std::collections::BTreeMap<String, request::Cooldown>>,
}

/// The proxy of this run: the first of these that is set.
const PROXY_VARIABLES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];

enum Proxy {
    None,
    Through(ureq::Proxy),
    /// The variable holds something this client cannot use. A request that
    /// would go through the proxy is refused: going direct instead would be
    /// a route the user did not choose.
    Unusable,
}

/// One credential (docs/spec/store.md, D-0028). Deliberately not `Debug`:
/// authentication material never enters a log or a diagnostic.
struct Token {
    /// The variable that supplied it, for a diagnostic.
    variable: &'static str,
    /// The whole `Authorization` value.
    header: String,
}

/// Deliberately not `Debug`, for its tokens.
struct Policy {
    no_proxy: String,
    /// The URL prefix of each token, in the order of `tokens`: what
    /// `Net::tokens` returns.
    prefixes: Vec<String>,
    tokens: Vec<Token>,
}

/// The first of `names` that is set to something, as a header value. A value
/// that could not be one header line is not a token.
fn token(env: &crate::net::NetEnv, names: [&'static str; 2]) -> Option<Token> {
    names.into_iter().find_map(|variable| {
        let value = env.var(variable)?;
        let value = value.trim();
        (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic())).then(|| Token {
            variable,
            header: format!("Bearer {value}"),
        })
    })
}

/// `GH_HOST` as the bare DNS name the spec asks for, in lower case. Anything
/// else (a scheme, a port, a path, a user) binds the enterprise token to
/// nothing.
fn enterprise_host(env: &crate::net::NetEnv) -> Option<String> {
    let host = env.var("GH_HOST")?.trim().to_ascii_lowercase();
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    host.split('.').all(label).then_some(host)
}

impl Policy {
    fn from_env(env: &crate::net::NetEnv) -> Self {
        let mut prefixes = Vec::new();
        let mut tokens = Vec::new();
        if let Some(public) = token(env, ["GH_TOKEN", "GITHUB_TOKEN"]) {
            prefixes.push("https://api.github.com/".to_owned());
            tokens.push(public);
        }
        if let Some(host) = enterprise_host(env)
            && let Some(enterprise) = token(env, ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"])
        {
            prefixes.push(format!("https://{host}/api/v3/"));
            tokens.push(enterprise);
        }
        Self {
            no_proxy: env
                .var("NO_PROXY")
                .or_else(|| env.var("no_proxy"))
                .unwrap_or_default(),
            prefixes,
            tokens,
        }
    }

    /// The token that goes out with a request for `url` when the caller
    /// named `token`: asked for the first URL and for every redirect.
    // claim: NET-2
    fn sent(&self, url: &str, token: Option<usize>) -> Option<&Token> {
        self.tokens.get(sent(url, token, &self.prefixes)?)
    }

    fn bypasses(&self, url: &str) -> bool {
        let Some((host, port)) = host_port(url) else {
            return false;
        };
        self.no_proxy
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .any(|entry| entry_matches(entry, &host, port.as_deref()))
    }
}

impl Client {
    pub fn from_env(env: &crate::net::NetEnv) -> Self {
        let proxy = PROXY_VARIABLES
            .into_iter()
            .find_map(|name| env.var(name).filter(|url| !url.trim().is_empty()))
            .map_or(Proxy::None, |url| match ureq::Proxy::new(url.trim()) {
                Ok(proxy) => Proxy::Through(proxy),
                Err(_) => Proxy::Unusable,
            });
        Self {
            agents: OnceLock::new(),
            certificates: roots::Locations::capture(env),
            proxy,
            policy: Policy::from_env(env),
            https_only: true,
            cooldowns: Mutex::new(Default::default()),
        }
    }

    /// The URL prefixes a token is held for.
    pub fn prefixes(&self) -> &[String] {
        &self.policy.prefixes
    }

    /// Whether a request for `url` would need the proxy that cannot be used.
    fn proxy_unusable(&self, url: &str) -> bool {
        matches!(self.proxy, Proxy::Unusable) && !self.policy.bypasses(url)
    }

    /// One request, never a redirect: `request.rs` follows those itself, so
    /// that every hop is asked again whether it carries a token.
    fn request(&self, url: &str) -> ureq::Request {
        let (direct, proxied) = self.agents.get_or_init(|| {
            let tls = tls_config(&self.certificates);
            let builder = || {
                ureq::AgentBuilder::new()
                    .tls_connector(Arc::clone(&tls))
                    .https_only(self.https_only)
                    .timeout_connect(Duration::from_secs(30))
                    .timeout(Duration::from_secs(600))
                    .try_proxy_from_env(false)
                    .redirects(0)
            };
            let direct = builder().build();
            let proxied = match &self.proxy {
                Proxy::Through(proxy) => builder().proxy(proxy.clone()).build(),
                Proxy::None | Proxy::Unusable => direct.clone(),
            };
            (direct, proxied)
        });
        if self.policy.bypasses(url) {
            direct.get(url)
        } else {
            proxied.get(url)
        }
    }
}

/// Use the same URL parser as the transport. Splitting authority text by hand
/// can attach a token to a different host when backslashes/userinfo normalize.
pub(crate) fn host_port(value: &str) -> Option<(String, Option<String>)> {
    let url = url::Url::parse(value).ok()?;
    let host = url
        .host_str()?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    Some((host, url.port().map(|port| port.to_string())))
}

fn entry_matches(entry: &str, host: &str, port: Option<&str>) -> bool {
    if entry == "*" {
        return true;
    }
    let (entry_host, entry_port) = match entry.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => (host, Some(port)),
        _ => (entry, None),
    };
    if entry_port.is_some_and(|wanted| Some(wanted) != port) {
        return false;
    }
    let entry_host = entry_host.trim_start_matches('.').to_ascii_lowercase();
    host == entry_host
        || host
            .strip_suffix(&entry_host)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn tls_config(locations: &roots::Locations) -> Arc<tls::Connector> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    locations.load(&mut roots);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        // The fixed ring provider supports Rustls's default TLS 1.2/1.3 suites.
        .with_safe_default_protocol_versions()
        .expect("ring provider supports the default TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(tls::Connector {
        config: Arc::new(config),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::NetEnv;

    fn env(pairs: &[(&str, &str)]) -> NetEnv {
        NetEnv::from_pairs(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).into())),
        )
    }

    fn policy(pairs: &[(&str, &str)]) -> Policy {
        Policy::from_env(&env(pairs))
    }

    const BOTH: &[(&str, &str)] = &[
        ("GH_TOKEN", "public-canary"),
        ("GH_ENTERPRISE_TOKEN", "enterprise-canary"),
        ("GH_HOST", "ghe.corp.example"),
    ];

    // claim: NET-2
    #[test]
    fn each_token_is_bound_to_its_api_prefix_and_goes_nowhere_else() {
        let policy = policy(BOTH);
        assert_eq!(
            policy.prefixes,
            [
                "https://api.github.com/",
                "https://ghe.corp.example/api/v3/"
            ]
        );
        let header = |url, token| policy.sent(url, token).map(|token| token.header.as_str());
        assert_eq!(
            header("https://api.github.com/repos/o/r/releases", Some(0)),
            Some("Bearer public-canary")
        );
        assert_eq!(
            header("https://ghe.corp.example/api/v3/repos/o/r", Some(1)),
            Some("Bearer enterprise-canary")
        );
        for url in [
            "https://github.com/o/r/releases/download/v1/a",
            "https://objects.githubusercontent.com/a",
            "https://ghe.corp.example/o/r/releases/download/v1/a",
            "https://mirror.corp.example/api.github.com/repos",
            "https://api.github.com.corp.example/repos",
            "https://corp.example\\@api.github.com/repos",
            "http://api.github.com/repos",
            "http://ghe.corp.example/api/v3/repos",
        ] {
            for token in [None, Some(0), Some(1), Some(2)] {
                assert!(header(url, token).is_none(), "{url} {token:?}");
            }
        }
        // The index of the other token, and no index.
        assert!(header("https://api.github.com/repos", Some(1)).is_none());
        assert!(header("https://ghe.corp.example/api/v3/repos", Some(0)).is_none());
        assert!(header("https://api.github.com/repos", None).is_none());
    }

    #[test]
    fn the_names_and_the_precedence_are_those_of_gh() {
        let header = |pairs: &[(&str, &str)]| {
            let policy = policy(pairs);
            policy
                .tokens
                .first()
                .map(|token| (token.variable, token.header.clone()))
        };
        assert_eq!(
            header(&[("GH_TOKEN", "a"), ("GITHUB_TOKEN", "b")]),
            Some(("GH_TOKEN", "Bearer a".to_owned()))
        );
        assert_eq!(
            header(&[("GH_TOKEN", " "), ("GITHUB_TOKEN", " b\n")]),
            Some(("GITHUB_TOKEN", "Bearer b".to_owned()))
        );
        assert_eq!(
            header(&[
                ("GH_HOST", "GHE.corp.example"),
                ("GH_ENTERPRISE_TOKEN", "a"),
                ("GITHUB_ENTERPRISE_TOKEN", "b"),
            ]),
            Some(("GH_ENTERPRISE_TOKEN", "Bearer a".to_owned()))
        );
        assert_eq!(
            header(&[
                ("GH_HOST", "ghe.corp.example"),
                ("GITHUB_ENTERPRISE_TOKEN", "b")
            ]),
            Some(("GITHUB_ENTERPRISE_TOKEN", "Bearer b".to_owned()))
        );
        // A value that is not one header line is not a token.
        assert!(header(&[("GH_TOKEN", "a\r\nX-Other: b")]).is_none());
        assert!(header(&[]).is_none());
    }

    #[test]
    fn an_enterprise_token_without_a_plain_host_name_is_bound_to_nothing() {
        for host in [
            None,
            Some(""),
            Some("https://ghe.corp.example"),
            Some("ghe.corp.example:8443"),
            Some("ghe.corp.example/api/v3"),
            Some("user@ghe.corp.example"),
            Some("ghe..corp.example"),
            Some("-ghe.corp.example"),
        ] {
            let mut pairs = vec![("GH_ENTERPRISE_TOKEN", "enterprise-canary")];
            pairs.extend(host.map(|host| ("GH_HOST", host)));
            let policy = policy(&pairs);
            assert!(policy.prefixes.is_empty(), "{host:?}");
            assert!(policy.tokens.is_empty(), "{host:?}");
        }
        // The host alone holds no token either.
        assert!(
            policy(&[("GH_HOST", "ghe.corp.example")])
                .prefixes
                .is_empty()
        );
    }

    #[test]
    fn the_proxy_is_the_https_one_and_a_value_that_is_no_proxy_is_refused() {
        let through = |pairs: &[(&str, &str)]| Client::from_env(&env(pairs)).proxy;
        assert!(matches!(through(&[]), Proxy::None));
        assert!(matches!(
            through(&[("HTTP_PROXY", "http://127.0.0.1:1")]),
            Proxy::None
        ));
        for name in PROXY_VARIABLES {
            assert!(
                matches!(through(&[(name, "http://127.0.0.1:1")]), Proxy::Through(_)),
                "{name}"
            );
        }
        let client = Client::from_env(&env(&[
            ("HTTPS_PROXY", "nonsense://proxy.corp.example"),
            ("NO_PROXY", "direct.corp.example"),
        ]));
        assert!(matches!(client.proxy, Proxy::Unusable));
        assert!(client.proxy_unusable("https://api.github.com/repos"));
        assert!(!client.proxy_unusable("https://direct.corp.example/a"));
    }

    #[test]
    fn proxy_bypass_preserves_domain_and_port_boundaries() {
        let policy = policy(&[("NO_PROXY", ".internal:81,localhost")]);
        assert!(policy.bypasses("http://sub.internal:81/a"));
        assert!(!policy.bypasses("http://sub.internal:82/a"));
        assert!(!policy.bypasses("http://notinternal:81/a"));
        assert!(policy.bypasses("http://localhost/a"));
        assert_eq!(
            host_port("http://[::1]:8080/a"),
            Some(("::1".into(), Some("8080".into())))
        );
    }
}
