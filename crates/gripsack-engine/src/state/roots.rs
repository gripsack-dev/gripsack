//! Spec: docs/spec/env.md
//!
//! The files under `roots/`, as whoever reads them does: what one says, and
//! which names are a write that was cut short.

use crate::port::Name;
use crate::store::Sha256;
use std::path::PathBuf;

/// Subdirectory of `$GRIPSACK_HOME` holding per-(workspace, environment)
/// atomic view pointers (`views/HASH -> ../envs/DIGEST/tools`).
pub const VIEWS: &str = "views";

/// What one root file says.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RootFile {
    pub objects: Vec<Sha256>,
    pub envs: Vec<Sha256>,
    pub workspace: Option<PathBuf>,
    /// (projects) the environment's name; `default` for the default.
    pub environment: Option<String>,
}

/// Parse a root file; `None` for a line that is none of its forms.
pub fn parse_root(text: &str) -> Option<RootFile> {
    let mut root = RootFile::default();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(env) = line.strip_prefix("env ") {
            root.envs.push(Sha256::from_hex(env.trim())?);
        } else if let Some(path) = line.strip_prefix("workspace ") {
            let path = PathBuf::from(path.trim());
            if !path.is_absolute() || root.workspace.is_some() {
                return None;
            }
            root.workspace = Some(path);
        } else if let Some(name) = line.strip_prefix("environment ") {
            if root.environment.is_some() {
                return None;
            }
            root.environment = Some(name.trim().to_owned());
        } else {
            root.objects.push(Sha256::from_hex(line)?);
        }
    }
    Some(root)
}

/// Whether `name` under `roots/projects/` is a write `env::roots::record` has not
/// finished: `HASH.new` and a number.
pub fn unfinished(name: &Name) -> bool {
    name.as_os_str()
        .to_str()
        .and_then(|text| text.split_once(".new"))
        .is_some_and(|(_, number)| number.bytes().all(|byte| byte.is_ascii_digit()))
}
