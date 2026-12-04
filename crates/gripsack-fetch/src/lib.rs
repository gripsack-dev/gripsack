//! Bounded acquisition: built-in transports with reusable clients.
//!
//! Command-owned acquisition combines bounded transports with reusable clients.

mod build_env;
mod conda_pins;
mod context;
pub mod fetch;
pub mod host;
pub(crate) mod http;
mod identity;
mod limits;
pub mod placeholders;
pub mod resolve;
pub mod spool;
pub mod throttle;

pub use context::FetchContext;
pub use fetch::{FetchError, FetchOutcome, conda_helper, resolve_git_head};
pub use host::{AssetTarget, DENO_RELEASE, resolve as resolve_host_asset};
pub use http::{HttpFailure, HttpFailureKind, RetryStopReason};
pub use identity::{DownloadHash, FetchIdentity};
pub use limits::FetchLimits;
pub use placeholders::{PlaceholderError, expand_platform};
pub use resolve::ResolvedRelease;
