//! Spec: docs/spec/manifest.md
//!
//! GitHub accounts and hosts, and the URLs that are fetched.

use super::{Checked, Invalid, lower_or_digit};
use std::fmt;

text_newtype!(
    /// A GitHub account: letters, digits, `-` and `_`, at most 39 bytes.
    Owner
);

impl Owner {
    /// Accepts a GitHub account.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with a letter or a digit, is longer than 39 bytes, or holds a character other than letters, digits, `-` and `_`.
    pub fn new(text: &str) -> Checked<Self> {
        let bytes = text.as_bytes();
        match bytes.first() {
            None => return Err(Invalid("the owner is empty")),
            Some(first) if !first.is_ascii_alphanumeric() => {
                return Err(Invalid("an owner starts with a letter or a digit"));
            }
            Some(_) => {}
        }
        if bytes.len() > 39 {
            return Err(Invalid("an owner is at most 39 bytes"));
        }
        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Invalid("an owner has only letters, digits, `-` and `_`"));
        }
        Ok(Owner(text.to_owned()))
    }
}

text_newtype!(
    /// A GitHub repository: letters, digits, `.`, `_` and `-`, at most 100 bytes.
    Repo
);

impl Repo {
    /// Accepts a GitHub repository name.
    ///
    /// # Errors
    ///
    /// `text` is empty, `.` or `..`, is longer than 100 bytes, or holds a character other than letters, digits, `.`, `_` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        if text.is_empty() {
            return Err(Invalid("the repository is empty"));
        }
        if text == "." || text == ".." {
            return Err(Invalid("`.` and `..` are not repositories"));
        }
        if text.len() > 100 {
            return Err(Invalid("a repository is at most 100 bytes"));
        }
        if !text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(Invalid(
                "a repository has only letters, digits, `.`, `_` and `-`",
            ));
        }
        Ok(Repo(text.to_owned()))
    }
}

/// A DNS name: labels of `[a-z0-9-]` (letters of either case when
/// `any_case`), none empty or with `-` at an end, at most 253 bytes.
#[tauten::pure]
fn dns_name(text: &str, any_case: bool) -> Checked<usize> {
    if text.is_empty() {
        return Err(Invalid("the host is empty"));
    }
    if text.len() > 253 {
        return Err(Invalid("a host name is at most 253 bytes"));
    }
    let mut labels = 0usize;
    for label in text.split('.') {
        let letters = label.bytes().all(|byte| {
            lower_or_digit(byte) || byte == b'-' || (any_case && byte.is_ascii_uppercase())
        });
        if label.is_empty() || !letters || label.starts_with('-') || label.ends_with('-') {
            return Err(Invalid(
                "a host is a DNS name: labels of letters, digits and `-`, separated by `.`",
            ));
        }
        labels = labels.saturating_add(1);
    }
    Ok(labels)
}

text_newtype!(
    /// The name of a GitHub Enterprise Server: a DNS name in lower case with
    /// at least two labels, and not `github.com`.
    GithubHost
);

impl GithubHost {
    /// Accepts a GitHub Enterprise Server host.
    ///
    /// # Errors
    ///
    /// `text` has a scheme, user, path or port, has upper-case letters, is not a DNS name of at least two labels, or is `github.com`.
    pub fn new(text: &str) -> Checked<Self> {
        if text.contains("://") {
            return Err(Invalid("a host is a name, without a scheme"));
        }
        if text.contains('@') {
            return Err(Invalid("a host is a name, without a user"));
        }
        if text.contains('/') {
            return Err(Invalid("a host is a name, without a path"));
        }
        if text.contains(':') {
            return Err(Invalid("a host is a name, without a port"));
        }
        if text.bytes().any(|byte| byte.is_ascii_uppercase()) {
            return Err(Invalid("a host is written in lower case"));
        }
        if dns_name(text, false)? < 2 {
            return Err(Invalid(
                "a host has at least two labels, as in `ghe.corp.example`",
            ));
        }
        if text == "github.com" {
            return Err(Invalid("`github.com` is what no `host` means"));
        }
        Ok(GithubHost(text.to_owned()))
    }
}

/// A URL taken apart. Nothing is decoded or normalized.
struct Url<'a> {
    scheme: &'a str,
    user: Option<&'a str>,
    path: &'a str,
    query: bool,
    fragment: bool,
}

#[tauten::pure]
fn url(text: &str) -> Checked<Url<'_>> {
    if !text.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Invalid(
            "a URL has no space, control character or character outside ASCII (percent-encode it)",
        ));
    }
    let Some((scheme, rest)) = text.split_once("://") else {
        return Err(Invalid("a URL starts with a scheme, as in `https://`"));
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((user, host_port)) => (Some(user), host_port),
        None => (None, authority),
    };
    let (host, port) = match host_port.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (host_port, None),
    };
    dns_name(host, true)?;
    let numeric = |port: &str| {
        !port.is_empty() && port.len() <= 5 && port.bytes().all(|byte| byte.is_ascii_digit())
    };
    if !port.is_none_or(numeric) {
        return Err(Invalid("the port is not a number"));
    }
    let (before_fragment, fragment) = match tail.split_once('#') {
        Some((before, _)) => (before, true),
        None => (tail, false),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((path, _)) => (path, true),
        None => (before_fragment, false),
    };
    Ok(Url {
        scheme,
        user,
        path,
        query,
        fragment,
    })
}

const NO_CREDENTIALS: Invalid =
    Invalid("a URL holds no user or password; a token comes from the environment");

text_newtype!(
    /// An `https` URL without credentials.
    HttpsUrl
);

impl HttpsUrl {
    /// Accepts an `https` URL.
    ///
    /// # Errors
    ///
    /// `text` is not a URL, its scheme is not `https`, or it holds a user or password.
    pub fn new(text: &str) -> Checked<Self> {
        let parts = url(text)?;
        if parts.scheme != "https" {
            return Err(Invalid("only `https://` is fetched"));
        }
        if parts.user.is_some() {
            return Err(NO_CREDENTIALS);
        }
        Ok(HttpsUrl(text.to_owned()))
    }
}

text_newtype!(
    /// The URL of a Git repository: `https://` without a user, or `ssh://`
    /// with at most a user name; no query and no fragment.
    GitUrl
);

impl GitUrl {
    /// Accepts a Git repository URL.
    ///
    /// # Errors
    ///
    /// `text` is not a URL, its scheme is not `https` or `ssh`, it holds a password or an invalid user, it has a query or fragment, or it names no repository.
    pub fn new(text: &str) -> Checked<Self> {
        let parts = url(text)?;
        match (parts.scheme, parts.user) {
            ("https", None) | ("ssh", None) => {}
            ("https", Some(_)) => return Err(NO_CREDENTIALS),
            ("ssh", Some(user)) => {
                let plain = !user.is_empty()
                    && user
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
                if !plain {
                    return Err(Invalid("an `ssh://` URL holds a user name and no password"));
                }
            }
            _ => return Err(Invalid("a Git URL is `https://` or `ssh://`")),
        }
        if parts.query || parts.fragment {
            return Err(Invalid("a Git URL has no query and no fragment"));
        }
        if parts.path.len() < 2 {
            return Err(Invalid("a Git URL names a repository after the host"));
        }
        Ok(GitUrl(text.to_owned()))
    }
}

text_newtype!(
    /// The start of a set of URLs: an [`HttpsUrl`] with no query or fragment
    /// whose path ends in `/`.
    UrlPrefix
);

impl UrlPrefix {
    /// Accepts a mirror prefix.
    ///
    /// # Errors
    ///
    /// `text` is not an `https` URL, holds a user or password, has a query or fragment, or its path does not end in `/`.
    pub fn new(text: &str) -> Checked<Self> {
        let parts = url(text)?;
        if parts.scheme != "https" {
            return Err(Invalid("a mirror rule is an `https://` prefix"));
        }
        if parts.user.is_some() {
            return Err(Invalid(
                "a mirror rule holds no user or password; credentials are never written in the file",
            ));
        }
        if parts.query || parts.fragment {
            return Err(Invalid("a prefix has no query and no fragment"));
        }
        if !parts.path.ends_with('/') {
            return Err(Invalid("a prefix ends in `/`"));
        }
        Ok(UrlPrefix(text.to_owned()))
    }
}
