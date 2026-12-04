//! Spec: docs/spec/env.md
//!
//! Snapshot operator-owned native inputs. No repository value enters it.
//! No ambient credential or loader-variable inheritance is implicit.
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessRole {
    /// The out-of-process Conda helper (`tools/conda-helper`).
    Helper,
    /// A hook body run by the deploy driver.
    Hook,
    /// A short probe run to measure a fact (the GNU loader capability check).
    Fact,
}

#[derive(Debug, Clone)]
pub struct OperatorEnvironment {
    values: BTreeMap<OsString, OsString>,
    search_path: Vec<PathBuf>,
}

/// Executable lookup retains the winning spelling for authority admission;
/// canonical identity alone loses a repository alias or source-spelled PATH.
#[derive(Debug)]
pub struct ResolvedProgram {
    declared: PathBuf,
    canonical: PathBuf,
}

impl ResolvedProgram {
    fn new(declared: PathBuf) -> io::Result<Self> {
        let canonical = declared.canonicalize()?;
        Ok(Self {
            declared,
            canonical,
        })
    }

    pub fn declared(&self) -> &Path {
        &self.declared
    }

    pub fn canonical(&self) -> &Path {
        &self.canonical
    }
}

impl OperatorEnvironment {
    pub fn capture() -> io::Result<Self> {
        Self::admit(std::env::vars_os())
    }

    /// Admission is also used by isolated fixtures: supplied values are the
    /// operator snapshot, not a repository-controlled replacement environment.
    pub fn admit(values: impl IntoIterator<Item = (OsString, OsString)>) -> io::Result<Self> {
        let mut admitted = BTreeMap::new();
        for (key, value) in values {
            let Some(name) = key.to_str() else {
                continue;
            };
            if operator_key(name) {
                admitted.insert(key, value);
            }
        }
        let path = admitted
            .entry(OsString::from("PATH"))
            .or_insert_with(|| OsString::from("/usr/bin:/bin"));
        let search_path: Vec<_> = std::env::split_paths(path).collect();
        if search_path.iter().any(|entry| !entry.is_absolute()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "native process PATH contains an empty or relative search directory",
            ));
        }
        Ok(Self {
            values: admitted,
            search_path,
        })
    }

    /// The environment of a launch that inherits nothing: those of `values`
    /// the boundary admits, and no default `PATH`. A program is then named
    /// by an absolute path.
    pub fn closed(values: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            values: values
                .into_iter()
                .filter(|(key, _)| key.to_str().is_some_and(operator_key))
                .collect(),
            search_path: Vec::new(),
        }
    }

    /// An admitted operator value from this immutable snapshot. Missing values
    /// never fall back to the ambient environment .
    pub fn var_os(&self, name: &OsStr) -> Option<&OsStr> {
        self.values.get(name).map(OsString::as_os_str)
    }

    /// The operator's executable lookup space, not a recursive read grant.
    pub fn search_directories(&self) -> &[PathBuf] {
        &self.search_path
    }

    pub fn resolve(&self, program: &Path) -> io::Result<ResolvedProgram> {
        if program.is_absolute() {
            return ResolvedProgram::new(program.to_owned());
        }
        if program.components().count() != 1 || program.file_name() != Some(program.as_os_str()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a native executable must be absolute or a single operator-PATH name",
            ));
        }
        for directory in &self.search_path {
            let path = directory.join(program);
            match std::fs::metadata(&path) {
                Ok(metadata) => {
                    use std::os::unix::fs::PermissionsExt;
                    if metadata.is_file() && metadata.permissions().mode() & 0o111 != 0 {
                        return ResolvedProgram::new(path);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "executable is absent from operator PATH",
        ))
    }

    pub(crate) fn entries(
        &self,
        _role: ProcessRole,
    ) -> impl Iterator<Item = (&OsStr, &OsStr)> + Clone {
        self.values
            .iter()
            .map(|(key, value)| (key.as_os_str(), value.as_os_str()))
    }
}

fn operator_key(name: &str) -> bool {
    matches!(
        name,
        "HOME"
            | "USER"
            | "LOGNAME"
            | "PATH"
            | "LANG"
            | "TZ"
            | "TMPDIR"
            | "TMP"
            | "TEMP"
            | "XDG_CONFIG_HOME"
            | "XDG_DATA_HOME"
            | "XDG_CACHE_HOME"
            | "XDG_STATE_HOME"
            | "XDG_RUNTIME_DIR"
            | "DBUS_SESSION_BUS_ADDRESS"
            | "HTTPS_PROXY"
            | "ALL_PROXY"
            | "NO_PROXY"
            | "https_proxy"
            | "all_proxy"
            | "no_proxy"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
    ) || (name.starts_with("LC_")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
}
