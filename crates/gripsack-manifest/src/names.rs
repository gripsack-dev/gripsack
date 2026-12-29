//! Spec: docs/spec/manifest.md
//!
//! The newtypes. Each has private fields and one constructor that enforces
//! its invariant, so a function that takes a `RelPath` cannot receive `../x`.
//! A constructor never changes what was written: it accepts or refuses.

use std::fmt;

/// Why a string is not a value of the type: a clause that completes
/// "`TEXT` is not a valid THING: …".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid(pub &'static str);

type Checked<T> = Result<T, Invalid>;

/// A newtype over the string as written.
macro_rules! text_newtype {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// The text as written in the file.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

fn lower_or_digit(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit()
}

/// `[a-z0-9][a-z0-9._+-]*`, at most 64 bytes.
fn name(text: &str) -> Checked<()> {
    let bytes = text.as_bytes();
    match bytes.first() {
        None => return Err(Invalid("it is empty")),
        Some(first) if !lower_or_digit(*first) => {
            return Err(Invalid("it must start with a lower-case letter or a digit"));
        }
        Some(_) => {}
    }
    if bytes.len() > 64 {
        return Err(Invalid("it is longer than 64 bytes"));
    }
    if !bytes
        .iter()
        .all(|byte| lower_or_digit(*byte) || matches!(byte, b'.' | b'_' | b'+' | b'-'))
    {
        return Err(Invalid(
            "only lower-case letters, digits, `.`, `_`, `+` and `-` are allowed",
        ));
    }
    Ok(())
}

text_newtype!(
    /// The name of a tool: `[a-z0-9][a-z0-9._+-]*`, at most 64 bytes.
    ToolName
);
text_newtype!(
    /// The name of an environment: as a tool's, and not `default`.
    EnvName
);
text_newtype!(
    /// The name of a hook: as a tool's.
    HookName
);
text_newtype!(
    /// The prompt name of a project: `[A-Za-z0-9][A-Za-z0-9._+-]*`, at most 64 bytes (`#690`).
    ProjectName
);

impl ProjectName {
    /// Accepts a project prompt name.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with an ASCII letter or digit, is longer than 64 bytes, or holds a character other than ASCII letters, digits, `.`, `_`, `+` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        let bytes = text.as_bytes();
        match bytes.first() {
            None => return Err(Invalid("it is empty")),
            Some(first) if !first.is_ascii_alphanumeric() => {
                return Err(Invalid("it must start with an ASCII letter or a digit"));
            }
            Some(_) => {}
        }
        if bytes.len() > 64 {
            return Err(Invalid("it is longer than 64 bytes"));
        }
        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
        {
            return Err(Invalid(
                "only ASCII letters, digits, `.`, `_`, `+` and `-` are allowed",
            ));
        }
        Ok(ProjectName(text.to_owned()))
    }
}

impl ToolName {
    /// Accepts a tool name.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with a lower-case letter or a digit, is longer than 64 bytes, or holds a character other than lower-case letters, digits, `.`, `_`, `+` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        name(text).map(|()| ToolName(text.to_owned()))
    }
}

impl EnvName {
    /// The name that stands for the top-level tables and is never an
    /// environment's own.
    pub const DEFAULT: &'static str = "default";

    /// Accepts an environment name.
    ///
    /// # Errors
    ///
    /// `text` is `default`, or is not a valid tool name.
    pub fn new(text: &str) -> Checked<Self> {
        if text == Self::DEFAULT {
            return Err(Invalid("`default` names the top-level tables"));
        }
        name(text).map(|()| EnvName(text.to_owned()))
    }
}

impl HookName {
    /// Accepts a hook name.
    ///
    /// # Errors
    ///
    /// `text` is not a valid tool name.
    pub fn new(text: &str) -> Checked<Self> {
        name(text).map(|()| HookName(text.to_owned()))
    }
}

text_newtype!(
    /// The name of a command: one path component.
    CommandName
);

impl CommandName {
    /// Accepts a command name.
    ///
    /// # Errors
    ///
    /// `text` is empty, `.` or `..`, contains `/` or NUL, or is longer than 255 bytes.
    pub fn new(text: &str) -> Checked<Self> {
        component(text)?;
        Ok(CommandName(text.to_owned()))
    }
}

text_newtype!(
    /// The name of a variable: `[A-Za-z_][A-Za-z0-9_]*`, not `PATH`.
    VarName
);

impl VarName {
    /// Accepts a variable name.
    ///
    /// # Errors
    ///
    /// `text` is empty, starts with a digit, holds a character other than letters, digits and `_`, or is `PATH`.
    pub fn new(text: &str) -> Checked<Self> {
        let bytes = text.as_bytes();
        match bytes.first() {
            None => return Err(Invalid("it is empty")),
            Some(first) if !(first.is_ascii_alphabetic() || *first == b'_') => {
                return Err(Invalid("it must start with a letter or `_`"));
            }
            Some(_) => {}
        }
        if !bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            return Err(Invalid("only letters, digits and `_` are allowed"));
        }
        if text == "PATH" {
            return Err(Invalid("`PATH` is composed by grip"));
        }
        Ok(VarName(text.to_owned()))
    }
}

/// One component of a path: not empty, `.` or `..`, no `/`, no NUL, at most
/// 255 bytes.
fn component(text: &str) -> Checked<()> {
    match text {
        "" => Err(Invalid("it has an empty component")),
        "." | ".." => Err(Invalid("`.` and `..` are not allowed")),
        _ if text.contains('/') => Err(Invalid("it contains `/`")),
        _ if text.contains('\0') => Err(Invalid("it contains a NUL character")),
        _ if text.len() > 255 => Err(Invalid("a component is longer than 255 bytes")),
        _ => Ok(()),
    }
}

/// A relative path, `/`-separated, every component valid.
fn relative(text: &str) -> Checked<()> {
    if text.is_empty() {
        return Err(Invalid("it is empty"));
    }
    if text.starts_with('/') {
        return Err(Invalid("it must be relative to the workspace"));
    }
    if text.starts_with("~/") || text == "~" {
        return Err(Invalid("it must be relative to the workspace, not to `~`"));
    }
    text.split('/').try_for_each(component)
}

text_newtype!(
    /// A path inside the workspace or inside a tree: relative,
    /// `/`-separated, no empty, `.` or `..` component, no NUL.
    RelPath
);

impl RelPath {
    /// Accepts a workspace-relative path.
    ///
    /// # Errors
    ///
    /// `text` is empty, absolute, starts with `~`, or has an empty, `.` or `..` component, a NUL, or a component longer than 255 bytes.
    pub fn new(text: &str) -> Checked<Self> {
        relative(text).map(|()| RelPath(text.to_owned()))
    }
}

text_newtype!(
    /// The target of an external link (`{ symlink = "/PATH" }`, #613): an
    /// absolute normalized path, kept as text and never read. No `~`,
    /// variable or glob is expanded, so none is written.
    ExternalTarget
);

impl ExternalTarget {
    /// Accepts the target of an external link.
    ///
    /// # Errors
    ///
    /// `text` is not absolute, is `/` alone, ends with `/`, has an empty, `.` or `..` component, a NUL, `~`, `$` or a glob character.
    pub fn new(text: &str) -> Checked<Self> {
        let Some(rest) = text.strip_prefix('/') else {
            return Err(Invalid(
                "the target of a link is an absolute path, from `/`",
            ));
        };
        if rest.is_empty() {
            return Err(Invalid("`/` alone is not a target"));
        }
        if rest.ends_with('/') {
            return Err(Invalid("it ends with `/`"));
        }
        if text.contains('~') || text.contains('$') {
            return Err(Invalid("`~` and `$` are not expanded: write the path"));
        }
        if text.contains(['*', '?', '[']) {
            return Err(Invalid("a glob is not expanded: write one path"));
        }
        rest.split('/').try_for_each(component)?;
        Ok(ExternalTarget(text.to_owned()))
    }
}

/// Where a file is deployed: `~/` and a relative path, or an absolute
/// normalized path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Destination(String);

impl Destination {
    /// Accepts a destination.
    ///
    /// # Errors
    ///
    /// `text` does not start with `~/` or `/`, names only a directory, or has an invalid path component.
    pub fn new(text: &str) -> Checked<Self> {
        let rest = if let Some(rest) = text.strip_prefix("~/") {
            rest
        } else if let Some(rest) = text.strip_prefix('/') {
            rest
        } else {
            return Err(Invalid("a destination starts with `~/` or `/`"));
        };
        if rest.is_empty() {
            return Err(Invalid(
                "it names a directory, not a file or tree inside it",
            ));
        }
        rest.split('/').try_for_each(component)?;
        Ok(Destination(text.to_owned()))
    }

    /// The destination as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path under `~`, when the destination is one.
    pub fn under_home(&self) -> Option<&str> {
        self.0.strip_prefix("~/")
    }

    /// The spelling that two destinations share when they differ only in
    /// case: they are one destination on every machine.
    pub fn folded(&self) -> String {
        self.0.to_lowercase()
    }
}

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

text_newtype!(
    /// A glob: `*` is any run, `?` is one byte, all else is literal. Over a
    /// path `*` and `?` stop at `/`, and a component `**` matches any number
    /// of components.
    Glob
);

impl Glob {
    /// A glob over one name, such as a release asset's.
    ///
    /// # Errors
    ///
    /// `text` is empty, or contains `/` or NUL.
    pub fn name(text: &str) -> Checked<Self> {
        if text.is_empty() {
            return Err(Invalid("it is empty"));
        }
        if text.contains('/') {
            return Err(Invalid("a name has no `/`"));
        }
        if text.contains('\0') {
            return Err(Invalid("it contains a NUL character"));
        }
        Ok(Glob(text.to_owned()))
    }

    /// A glob over relative paths.
    ///
    /// # Errors
    ///
    /// `text` is not a relative path, or has a component that holds `**` and is not `**`.
    pub fn path(text: &str) -> Checked<Self> {
        relative(text)?;
        if text
            .split('/')
            .any(|part| part.contains("**") && part != "**")
        {
            return Err(Invalid("`**` must be a whole component, as in `**/NAME`"));
        }
        Ok(Glob(text.to_owned()))
    }

    /// A glob over deployed destinations (`~/…` or `/…`).
    ///
    /// # Errors
    ///
    /// `text` does not start with `~/` or `/`, names only a directory, has an
    /// invalid path component, or has a component that holds `**` and is not `**`.
    pub fn destination(text: &str) -> Checked<Self> {
        let rest = if let Some(rest) = text.strip_prefix("~/") {
            rest
        } else if let Some(rest) = text.strip_prefix('/') {
            rest
        } else {
            return Err(Invalid("a destination glob starts with `~/` or `/`"));
        };
        if rest.is_empty() {
            return Err(Invalid("it names a directory, not a destination inside it"));
        }
        rest.split('/').try_for_each(component)?;
        if rest
            .split('/')
            .any(|part| part.contains("**") && part != "**")
        {
            return Err(Invalid("`**` must be a whole component, as in `**/NAME`"));
        }
        Ok(Glob(text.to_owned()))
    }
}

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

/// `[a-z0-9_][a-z0-9._-]*`: the names Conda channels carry.
fn conda_name(text: &str) -> Checked<()> {
    let bytes = text.as_bytes();
    match bytes.first() {
        None => return Err(Invalid("the package name is empty")),
        Some(first) if !(lower_or_digit(*first) || *first == b'_') => {
            return Err(Invalid(
                "a package name starts with a lower-case letter, a digit or `_`",
            ));
        }
        Some(_) => {}
    }
    if bytes.len() > 128 {
        return Err(Invalid("a package name is at most 128 bytes"));
    }
    if !bytes
        .iter()
        .all(|byte| lower_or_digit(*byte) || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err(Invalid(
            "a package name has only lower-case letters, digits, `.`, `_` and `-`",
        ));
    }
    Ok(())
}

text_newtype!(
    /// A Conda package name, in lower case.
    PackageName
);

impl PackageName {
    /// Accepts a Conda package name.
    ///
    /// # Errors
    ///
    /// `text` is empty, does not start with a lower-case letter, a digit or `_`, is longer than 128 bytes, or holds a character other than lower-case letters, digits, `.`, `_` and `-`.
    pub fn new(text: &str) -> Checked<Self> {
        conda_name(text).map(|()| PackageName(text.to_owned()))
    }
}

/// The characters of a version or of a constraint on one.
fn version_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-' | b'!' | b'*')
}

/// A Conda version constraint: clauses joined by `,` or `|`, each an optional
/// operator and a version.
fn conda_constraint(text: &str) -> Checked<()> {
    const OPERATORS: [&str; 8] = [">=", "<=", "==", "!=", "~=", ">", "<", "="];
    for clause in text.split([',', '|']) {
        let version = OPERATORS
            .iter()
            .find_map(|operator| clause.strip_prefix(operator))
            .unwrap_or(clause);
        if version.is_empty() {
            return Err(Invalid("a constraint has no version"));
        }
        if !version.bytes().all(version_byte) {
            return Err(Invalid(
                "a constraint is an operator (`>=`, `<`, `==`, …) and a version, joined by `,` or `|`",
            ));
        }
    }
    Ok(())
}

text_newtype!(
    /// A Conda match specification of `with`: a package name, then optionally
    /// a version constraint (`gxx=15`, `numpy>=2,<3`).
    MatchSpec
);

impl MatchSpec {
    /// The declared package, excluding its optional version constraint.
    pub fn package(&self) -> &str {
        Self::parts(self.as_str()).0
    }

    fn parts(text: &str) -> (&str, &str) {
        text.split_at(
            text.find(['=', '<', '>', '!', '~', ' '])
                .unwrap_or(text.len()),
        )
    }

    /// Accepts a match specification.
    ///
    /// # Errors
    ///
    /// Its package name is not a valid Conda package name, or its constraint is not an operator and a version, joined by `,` or `|`.
    pub fn new(text: &str) -> Checked<Self> {
        let (package, constraint) = Self::parts(text);
        conda_name(package)?;
        if !constraint.is_empty() {
            // `gxx=15` and `gxx 15` say the same; the text is kept as written.
            conda_constraint(constraint.strip_prefix(' ').unwrap_or(constraint))?;
        }
        Ok(MatchSpec(text.to_owned()))
    }
}

text_newtype!(
    /// A Conda channel: a name (`conda-forge`, `nvidia/label/cuda-12`) or an
    /// `https` URL without credentials.
    Channel
);

impl Channel {
    /// Accepts a Conda channel.
    ///
    /// # Errors
    ///
    /// `text` is not a name of letters, digits, `.`, `_` and `-` in `/`-separated segments, or is a URL that is not a valid `https` URL.
    pub fn new(text: &str) -> Checked<Self> {
        if text.contains("://") {
            HttpsUrl::new(text)?;
            return Ok(Channel(text.to_owned()));
        }
        if text.is_empty() {
            return Err(Invalid("the channel is empty"));
        }
        let segment = |part: &str| {
            part.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        if !text.split('/').all(segment) {
            return Err(Invalid(
                "a channel is a name such as `conda-forge` or an `https://` URL",
            ));
        }
        Ok(Channel(text.to_owned()))
    }
}

/// A DNS name: labels of `[a-z0-9-]` (letters of either case when
/// `any_case`), none empty or with `-` at an end, at most 253 bytes.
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

/// A glibc version: `MAJOR.MINOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    major: u32,
    minor: u32,
}

impl Version {
    /// Accepts a glibc version.
    ///
    /// # Errors
    ///
    /// `text` is not two numbers without leading zeros, joined by `.`.
    pub fn new(text: &str) -> Checked<Self> {
        const SHAPE: Invalid = Invalid("a glibc version is two numbers, as in `2.28`");
        let part = |digits: &str| -> Checked<u32> {
            let plain = !digits.is_empty()
                && digits.bytes().all(|byte| byte.is_ascii_digit())
                && (digits == "0" || !digits.starts_with('0'));
            if !plain {
                return Err(SHAPE);
            }
            digits.parse().ok().ok_or(SHAPE)
        };
        let (major, minor) = text.split_once('.').ok_or(SHAPE)?;
        Ok(Version {
            major: part(major)?,
            minor: part(minor)?,
        })
    }

    /// The `MAJOR` part.
    pub fn major(self) -> u32 {
        self.major
    }

    /// The `MINOR` part.
    pub fn minor(self) -> u32 {
        self.minor
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// Which grammar a `version` follows: it limits releases, a Conda solve or
/// names a Git ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionKind {
    /// A release version: the leading parts of a release's version, as `github:` and `url:` tools write it.
    Release,
    /// A Conda constraint, as a `conda:` tool writes it.
    Conda,
    /// A Git branch, tag or commit, as a `git:` tool writes it.
    GitRef,
}

text_newtype!(
    /// What `version` (or `@VERSION`) says: the leading parts of a release
    /// version (`14`, `0.25`), a Conda constraint (`3.13`, `>=3.12,<3.14`),
    /// or a Git branch, tag or commit.
    VersionReq
);

impl VersionReq {
    /// Accepts a `version` of the given kind.
    ///
    /// # Errors
    ///
    /// `text` is empty, is longer than 128 bytes, or does not follow the grammar of `kind`.
    pub fn new(kind: VersionKind, text: &str) -> Checked<Self> {
        if text.is_empty() {
            return Err(Invalid("it is empty"));
        }
        if text.len() > 128 {
            return Err(Invalid("it is longer than 128 bytes"));
        }
        match kind {
            VersionKind::Release => {
                let plain = text
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
                    && text.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-')
                    });
                if !plain {
                    return Err(Invalid(
                        "a release version is the leading parts of a version, as in `14` or `0.25`",
                    ));
                }
            }
            VersionKind::Conda => conda_constraint(text)?,
            VersionKind::GitRef => {
                let plain = text
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
                    && text.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'/')
                    })
                    && !text.contains("..")
                    && !text.contains("//")
                    && !text.ends_with('/');
                if !plain {
                    return Err(Invalid("a Git ref is a branch, a tag or a commit"));
                }
            }
        }
        Ok(VersionReq(text.to_owned()))
    }
}

/// `N` bytes from `2 * N` lower-case hexadecimal digits.
pub(crate) fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != N.checked_mul(2)? {
        return None;
    }
    let digit = |byte: u8| -> Option<u8> {
        let lower = byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        let value = char::from(byte).to_digit(16).filter(|_| lower)?;
        u8::try_from(value).ok()
    };
    let mut bytes = [0u8; N];
    let (pairs, _) = digits.as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = digit(*high)?.checked_mul(16)?.checked_add(digit(*low)?)?;
    }
    Some(bytes)
}

/// A SHA-256, or a tree digest: 32 bytes, written as 64 lower-case
/// hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sha256([u8; 32]);

impl Sha256 {
    /// The digest that `text` writes as 64 lower-case hexadecimal digits.
    ///
    /// # Errors
    ///
    /// `text` is not exactly 64 digits, or one of them is not `0` to `9` or `a` to `f`.
    pub fn new(text: &str) -> Checked<Self> {
        hex(text)
            .map(Sha256)
            .ok_or(Invalid("a SHA-256 is 64 lower-case hexadecimal digits"))
    }

    /// The digest a hasher produced, taken as it is.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Sha256(bytes)
    }

    /// The 32 bytes, for comparing with the digest of bytes just read.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}
