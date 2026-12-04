//! Per-context connection pools and network policy (0042).
//! No client is global: provisioning and artifact contexts capture different
//! environment phases, and a subsequent command can use new proxy/CA settings.

mod body;
mod failure;
mod request;
mod retry;
mod retry_budget;
mod roots;
mod tls;
pub(crate) use failure::safe_location;
pub use failure::{HttpFailure, HttpFailureKind};
pub(crate) use request::RequestKind;
pub(crate) use retry::OPERATION_TIMEOUT;
pub use retry::RetryStopReason;

use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub(crate) struct Client {
    agents: OnceLock<(ureq::Agent, ureq::Agent)>,
    tool_agents: OnceLock<(ureq::Agent, ureq::Agent)>,
    certificates: roots::Locations,
    proxy: Option<ureq::Proxy>,
    policy: Policy,
    cooldowns: Mutex<std::collections::BTreeMap<String, request::Cooldown>>,
}

/// Secret-bearing routes are neither Debug nor serialized.
#[derive(Clone, Copy)]
enum CredentialRoute<'a> {
    Unbound,
    Https(&'a str),
    Insecure,
}

/// Deliberately not Debug: authentication material never enters tracing.
struct Policy {
    no_proxy: String,
    github: Option<String>,
    enterprise_host: Option<String>,
    enterprise: Option<String>,
}

impl Policy {
    fn from_env(build_env: &crate::build_env::BuildProcessEnv) -> Self {
        let token = |primary, fallback| {
            std::env::var(primary)
                .or_else(|_| std::env::var(fallback))
                .ok()
                .filter(|token| !token.trim().is_empty())
                .map(|t| format!("Bearer {t}"))
        };
        Self {
            no_proxy: build_env
                .var("NO_PROXY")
                .or_else(|| build_env.var("no_proxy"))
                .unwrap_or_default(),
            github: token("GITHUB_TOKEN", "GH_TOKEN"),
            enterprise_host: std::env::var("GH_HOST")
                .or_else(|_| std::env::var("GITHUB_HOST"))
                .ok()
                .map(|host| host.trim().to_ascii_lowercase()),
            enterprise: token("GITHUB_ENTERPRISE_TOKEN", "GH_ENTERPRISE_TOKEN"),
        }
    }

    fn header(&self, value: &str) -> Option<&str> {
        match self.route(value) {
            CredentialRoute::Https(header) => Some(header),
            CredentialRoute::Unbound | CredentialRoute::Insecure => None,
        }
    }

    fn route(&self, value: &str) -> CredentialRoute<'_> {
        let Ok(url) = url::Url::parse(value) else {
            return CredentialRoute::Unbound;
        };
        let Some(header) = url.host_str().and_then(|host| self.bound_to(host)) else {
            return CredentialRoute::Unbound;
        };
        if url.scheme() == "https" {
            CredentialRoute::Https(header)
        } else {
            CredentialRoute::Insecure
        }
    }

    fn bound_to(&self, host: &str) -> Option<&str> {
        let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
        if host == "github.com" || host == "api.github.com" {
            self.github.as_deref()
        } else if self.enterprise_host.as_deref() == Some(host.as_str()) {
            self.enterprise.as_deref()
        } else {
            None
        }
    }

    fn authentication(&self, url: &str) -> failure::AuthenticationDisposition {
        use failure::AuthenticationDisposition;
        let host = host_port(url).map(|(host, _)| host);
        if host
            .as_deref()
            .is_some_and(|host| matches!(host, "github.com" | "api.github.com"))
        {
            if self.github.is_some() {
                AuthenticationDisposition::PublicBound
            } else {
                AuthenticationDisposition::Absent
            }
        } else if self.header(url).is_some() {
            AuthenticationDisposition::EnterpriseBound
        } else if self.enterprise.is_some() {
            AuthenticationDisposition::EnterpriseUnbound {
                configured_host: self.enterprise_host.clone(),
            }
        } else {
            AuthenticationDisposition::Absent
        }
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
    pub(crate) fn from_env(build_env: &crate::build_env::BuildProcessEnv) -> Self {
        let proxy = [
            "ALL_PROXY",
            "all_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ]
        .into_iter()
        .find_map(|name| {
            build_env
                .var(name)
                .and_then(|url| ureq::Proxy::new(url).ok())
        });
        Self {
            agents: OnceLock::new(),
            tool_agents: OnceLock::new(),
            certificates: roots::Locations::capture(build_env),
            proxy,
            policy: Policy::from_env(build_env),
            cooldowns: Mutex::new(Default::default()),
        }
    }

    fn request(&self, url: &str) -> ureq::Request {
        self.request_with_tls_policy(url, false)
    }

    fn request_with_tls_policy(&self, url: &str, https_only: bool) -> ureq::Request {
        let agents = if https_only {
            &self.tool_agents
        } else {
            &self.agents
        };
        let (direct, proxied) = agents.get_or_init(|| {
            let tls = tls_config(&self.certificates);
            let builder = || {
                ureq::AgentBuilder::new()
                    .tls_connector(Arc::clone(&tls))
                    .https_only(https_only)
                    .timeout_connect(Duration::from_secs(30))
                    .timeout(Duration::from_secs(600))
                    .try_proxy_from_env(false)
                    .redirect_auth_headers(ureq::RedirectAuthHeaders::Never)
            };
            let direct = builder().build();
            let proxied = match &self.proxy {
                Some(proxy) => builder().proxy(proxy.clone()).build(),
                None => direct.clone(),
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

    fn policy() -> Policy {
        Policy {
            no_proxy: ".internal:81,localhost".into(),
            github: Some("Bearer public".into()),
            enterprise_host: Some("ghe.internal".into()),
            enterprise: Some("Bearer enterprise".into()),
        }
    }

    #[test]
    fn host_binding_survives_url_normalization() {
        let policy = policy();
        assert_eq!(
            policy.header("https://api.github.com/repos/a"),
            Some("Bearer public")
        );
        assert_eq!(
            policy.header("https://ghe.internal/api/v3"),
            Some("Bearer enterprise")
        );
        assert!(policy.header("https://evil.invalid/archive").is_none());
        assert!(
            policy
                .header("https://evil.invalid\\@github.com/archive")
                .is_none()
        );
        assert!(
            policy
                .header("https://github.com.evil.invalid/archive")
                .is_none()
        );
        let mut unbound = policy;
        unbound.enterprise_host = None;
        assert!(unbound.header("https://ghe.internal/archive").is_none());
    }

    #[test]
    fn bound_credentials_require_tls_and_tool_artifact_refuses_cleartext() {
        let policy = policy();
        for (url, expected) in [
            ("http://api.github.com/repos/a", "Bearer public"),
            ("http://ghe.internal/api/v3", "Bearer enterprise"),
        ] {
            assert!(policy.header(url).is_none());
            assert!(
                matches!(policy.route(url), CredentialRoute::Insecure),
                "{expected} would leak to {url}"
            );
        }
        assert!(matches!(
            policy.route("http://unbound.invalid/"),
            CredentialRoute::Unbound
        ));

        let client = Client::from_env(&Default::default());
        let Err(error) = client.download(
            "http://127.0.0.1:9/tool",
            RequestKind::Tool {
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(1),
            },
            1024,
        ) else {
            panic!("an insecure credential route must be refused");
        };
        match error {
            crate::FetchError::Http(failure) => {
                assert_eq!(failure.kind(), HttpFailureKind::InsecureCredential);
                assert_eq!(failure.attempts(), 0);
            }
            other => panic!("expected an HTTP refusal, got {other}"),
        }
    }

    #[test]
    fn credential_routing_model_uses_actual_host_selector() {
        for public in [false, true] {
            for enterprise in [false, true] {
                for bound in [None, Some("enterprise-one"), Some("enterprise-two")] {
                    let policy = Policy {
                        no_proxy: String::new(),
                        github: public.then(|| "public-canary".into()),
                        enterprise: enterprise.then(|| "enterprise-canary".into()),
                        enterprise_host: bound.map(str::to_string),
                    };
                    for host in [
                        "github.com",
                        "api.github.com",
                        "enterprise-one",
                        "enterprise-two",
                    ] {
                        let expected = if matches!(host, "github.com" | "api.github.com") {
                            public.then_some("public-canary")
                        } else if Some(host) == bound {
                            enterprise.then_some("enterprise-canary")
                        } else {
                            None
                        };
                        assert_eq!(policy.header(&format!("https://{host}/resource")), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn proxy_bypass_preserves_domain_and_port_boundaries() {
        let policy = policy();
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
