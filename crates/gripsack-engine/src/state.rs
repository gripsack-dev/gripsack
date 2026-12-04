//! Spec: docs/spec/deploy.md
//!
//! The state directory `$GRIPSACK_HOME`: where it is. Its layout lands with
//! #480; the environments' part of it is `env::State`.

use crate::port::Host;
use std::path::PathBuf;

/// Where the state directory is: `$GRIPSACK_HOME`, else
/// `~/.local/share/gripsack`. A value that is not an absolute path is not
/// one; `None` when the environment names neither.
pub fn location(host: &Host) -> Option<PathBuf> {
    let absolute = |name: &str| {
        host.var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    absolute("GRIPSACK_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/share/gripsack")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(variables: &[(&str, &str)]) -> Host {
        Host::new(
            variables
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
            None,
            [],
        )
    }

    #[test]
    fn the_state_directory_is_named_or_under_the_home() {
        for (variables, want) in [
            (
                &[("HOME", "/home/u")][..],
                Some("/home/u/.local/share/gripsack"),
            ),
            (
                &[("HOME", "/home/u"), ("GRIPSACK_HOME", "/state")],
                Some("/state"),
            ),
            (
                &[("HOME", "/home/u"), ("GRIPSACK_HOME", "state")],
                Some("/home/u/.local/share/gripsack"),
            ),
            (&[("HOME", "relative")], None),
            (&[], None),
        ] {
            assert_eq!(location(&host(variables)), want.map(PathBuf::from));
        }
    }
}
