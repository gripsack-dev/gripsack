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
mod tunnel;
pub use failure::{HttpFailure, HttpFailureKind};
pub use port::RealNet;
pub use retry::RetryStopReason;

use crate::authority::{Clocks, Root};
use gripsack_engine::fetch::bearer::sent;
use gripsack_engine::port::{Credentials, TokenHost};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub struct Client {
    clocks: Clocks,
    /// The verification of every connection, loaded on first use. None only
    /// if the provider supports no protocol version; every request is then
    /// refused.
    tls: OnceLock<Option<Arc<rustls::ClientConfig>>>,
    /// The agent of requests that go straight to their host.
    direct: OnceLock<ureq::Agent>,
    /// The agent of each origin (`HOST:PORT`) that is reached through the
    /// proxy: its connections go to the proxy and are tunnels to that one
    /// origin (`tunnel.rs`), so each keeps its own idle connections.
    tunnels: Mutex<BTreeMap<String, ureq::Agent>>,
    certificates: roots::Locations,
    proxy: Proxy,
    policy: Policy,
    /// Requests and redirects are `https` only. A unit test of the transfer
    /// path over a plain loopback socket clears it; nothing else does.
    https_only: bool,
    cooldowns: request::Cooldowns,
}

/// The proxy of this run: the first of these that is set.
const PROXY_VARIABLES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];

enum Proxy {
    None,
    Through(Arc<tunnel::Proxy>),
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
    /// What `Net::credentials` returns: the variable of each token and
    /// what `GH_HOST` holds.
    credentials: Credentials,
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
/// nothing, and is not kept: it is not a name to print.
fn enterprise_host(env: &crate::net::NetEnv) -> TokenHost {
    let Some(host) = env.var_os("GH_HOST") else {
        return TokenHost::Unset;
    };
    let host = host.to_string_lossy().trim().to_ascii_lowercase();
    if host.is_empty() {
        return TokenHost::Unset;
    }
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if host.split('.').all(label) {
        TokenHost::Named(host)
    } else {
        TokenHost::NotAHost
    }
}

impl Policy {
    fn from_env(env: &crate::net::NetEnv) -> Self {
        let mut prefixes = Vec::new();
        let mut tokens = Vec::new();
        if let Some(public) = token(env, ["GH_TOKEN", "GITHUB_TOKEN"]) {
            prefixes.push("https://api.github.com/".to_owned());
            tokens.push(public);
        }
        let host = enterprise_host(env);
        if let TokenHost::Named(host) = &host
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
            credentials: Credentials {
                variables: tokens.iter().map(|token| token.variable).collect(),
                host,
            },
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
    pub fn from_env(clocks: Clocks, root: &Root, env: &crate::net::NetEnv) -> Self {
        let proxy = PROXY_VARIABLES
            .into_iter()
            .find_map(|name| env.var(name).filter(|url| !url.trim().is_empty()))
            .map_or(Proxy::None, |url| match tunnel::Proxy::parse(&url) {
                Some(proxy) => Proxy::Through(Arc::new(proxy)),
                None => Proxy::Unusable,
            });
        Self {
            clocks,
            tls: OnceLock::new(),
            direct: OnceLock::new(),
            tunnels: Mutex::new(BTreeMap::new()),
            certificates: roots::Locations::capture(env, root),
            proxy,
            policy: Policy::from_env(env),
            https_only: true,
            cooldowns: Default::default(),
        }
    }

    /// The URL prefixes a token is held for.
    pub fn prefixes(&self) -> &[String] {
        &self.policy.prefixes
    }

    /// The names behind the tokens, for a diagnostic.
    pub fn credentials(&self) -> &Credentials {
        &self.policy.credentials
    }

    /// Whether a request for `url` would need the proxy that cannot be used.
    fn proxy_unusable(&self, url: &str) -> bool {
        matches!(self.proxy, Proxy::Unusable) && !self.policy.bypasses(url)
    }

    fn agent(
        &self,
        config: &Arc<rustls::ClientConfig>,
        tunnel: Option<tls::Tunnel>,
    ) -> ureq::Agent {
        let builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(30))
            .timeout(Duration::from_secs(600))
            .try_proxy_from_env(false)
            .redirects(0);
        let builder = match &tunnel {
            // Only TLS goes through a tunnel: a cleartext request would
            // reach the proxy as if the proxy were its origin.
            Some(tunnel) => builder
                .https_only(true)
                .resolver(tunnel::Resolver(Arc::clone(&tunnel.proxy))),
            None => builder.https_only(self.https_only),
        };
        builder
            .tls_connector(Arc::new(tls::Connector {
                config: Arc::clone(config),
                tunnel,
            }))
            .build()
    }

    /// One request, never a redirect: `request.rs` follows those itself, so
    /// that every hop is asked again whether it carries a token. A request
    /// the proxy is for goes through a tunnel to its origin and is written
    /// there as any request to an origin is, with the origin form of its
    /// target. None when there is no TLS configuration to connect with.
    fn request(&self, url: &str) -> Option<ureq::Request> {
        let through = match &self.proxy {
            Proxy::Through(proxy) if !self.policy.bypasses(url) => {
                authority(url).map(|authority| (authority, proxy))
            }
            Proxy::Through(_) | Proxy::None | Proxy::Unusable => None,
        };
        let config = self
            .tls
            .get_or_init(|| tls_config(&self.certificates).ok())
            .as_ref()?;
        let Some((authority, proxy)) = through else {
            return Some(
                self.direct
                    .get_or_init(|| self.agent(config, None))
                    .get(url),
            );
        };
        let mut tunnels = self.tunnels.lock();
        let agent = tunnels.entry(authority.clone()).or_insert_with(|| {
            self.agent(
                config,
                Some(tls::Tunnel {
                    authority,
                    proxy: Arc::clone(proxy),
                }),
            )
        });
        Some(agent.get(url))
    }
}

/// The `HOST:PORT` of an `https` URL as a `CONNECT` names it: an IPv6
/// address in brackets, the port always written.
fn authority(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let port = url.port_or_known_default()?;
    Some(format!("{}:{port}", url.host_str()?))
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

fn tls_config(locations: &roots::Locations) -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    locations.load(&mut roots);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        // The fixed ring provider supports Rustls's default TLS 1.2/1.3 suites.
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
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

    // claim: NET-6
    #[test]
    fn the_adapter_says_which_variables_and_which_host_and_never_a_value() {
        let said = |pairs: &[(&str, &str)]| policy(pairs).credentials;
        let both = said(BOTH);
        assert_eq!(both.variables, ["GH_TOKEN", "GH_ENTERPRISE_TOKEN"]);
        assert_eq!(both.host, TokenHost::Named("ghe.corp.example".into()));
        assert!(!format!("{both:?}").contains("canary"));
        // The other spelling of each, and a host without a token for it.
        let other = said(&[
            ("GITHUB_TOKEN", "a"),
            ("GITHUB_ENTERPRISE_TOKEN", "b"),
            ("GH_HOST", "GHE.corp.example"),
        ]);
        assert_eq!(other.variables, ["GITHUB_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]);
        assert_eq!(other.host, TokenHost::Named("ghe.corp.example".into()));
        let alone = said(&[("GH_HOST", "ghe.corp.example")]);
        assert!(alone.variables.is_empty());
        assert_eq!(alone.host, TokenHost::Named("ghe.corp.example".into()));
        // Unset, empty, and a value that is no host name: not printed, for
        // it may be a URL with a password.
        assert_eq!(said(&[("GH_ENTERPRISE_TOKEN", "b")]).host, TokenHost::Unset);
        assert_eq!(said(&[("GH_HOST", " ")]).host, TokenHost::Unset);
        let url = said(&[
            ("GH_HOST", "https://user:canary@ghe.corp.example"),
            ("GH_ENTERPRISE_TOKEN", "b"),
        ]);
        assert_eq!(url.host, TokenHost::NotAHost);
        assert!(url.variables.is_empty());
        assert!(!format!("{url:?}").contains("canary"));
    }

    #[test]
    fn the_proxy_is_the_https_one_and_a_value_that_is_no_proxy_is_refused() {
        let through = |pairs: &[(&str, &str)]| {
            Client::from_env(
                crate::authority::authority().clocks(),
                crate::authority::authority().tree(),
                &env(pairs),
            )
            .proxy
        };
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
        let client = Client::from_env(
            crate::authority::authority().clocks(),
            crate::authority::authority().tree(),
            &env(&[
                ("HTTPS_PROXY", "nonsense://proxy.corp.example"),
                ("NO_PROXY", "direct.corp.example"),
            ]),
        );
        assert!(matches!(client.proxy, Proxy::Unusable));
        assert!(client.proxy_unusable("https://api.github.com/repos"));
        assert!(!client.proxy_unusable("https://direct.corp.example/a"));
    }

    #[test]
    fn a_tunnel_is_named_by_host_and_port() {
        assert_eq!(
            authority("https://api.github.com/repos/o/r?page=1").as_deref(),
            Some("api.github.com:443")
        );
        assert_eq!(
            authority("https://ghe.corp.example:8443/api/v3/").as_deref(),
            Some("ghe.corp.example:8443")
        );
        assert_eq!(
            authority("https://[::1]:8443/a").as_deref(),
            Some("[::1]:8443")
        );
        assert_eq!(authority("nonsense"), None);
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
