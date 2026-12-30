//! Spec: docs/spec/env.md
//!
//! The closed environment of a supervised process: those of a launch's
//! variables the boundary admits, and nothing inherited from `grip`. No
//! credential or loader variable crosses it.
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
};

#[derive(Debug, Clone)]
pub struct OperatorEnvironment {
    values: BTreeMap<OsString, OsString>,
}

impl OperatorEnvironment {
    /// Those of `values` the boundary admits. There is no `PATH` search: a
    /// program is named by an absolute path.
    pub fn closed(values: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        Self {
            values: values
                .into_iter()
                .filter(|(key, _)| key.to_str().is_some_and(operator_key))
                .collect(),
        }
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&OsStr, &OsStr)> + Clone {
        self.values
            .iter()
            .map(|(key, value)| (key.as_os_str(), value.as_os_str()))
    }
}

#[tauten::pure]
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
