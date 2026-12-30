//! Spec: docs/spec/manifest.md
//!
//! The newtypes. Each has private fields and one constructor that enforces
//! its invariant, so a function that takes a `RelPath` cannot receive `../x`.
//! A constructor never changes what was written: it accepts or refuses.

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

mod conda;
mod declared;
mod digest;
mod path;
mod url;
mod version;

pub use conda::{Channel, MatchSpec, PackageName};
pub use declared::{CommandName, EnvName, HookName, ProjectName, ToolName, VarName};
pub use digest::Sha256;
pub(crate) use digest::hex;
use path::component;
pub use path::{Destination, ExternalTarget, Glob, RelPath};
pub use url::{GitUrl, GithubHost, HttpsUrl, Owner, Repo, UrlPrefix};
pub use version::{Version, VersionKind, VersionReq};
