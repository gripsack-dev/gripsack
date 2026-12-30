//! Spec: docs/spec/store.md
//!
//! Which request carries a token, asked of the kernel (`mirror::bearer`,
//! `mirror::sent`): the engine names a token by its index in `Net::tokens`,
//! and an adapter asks again for each URL it is about to request.

use gripsack_kernel::mirror;

/// The prefixes as the kernel takes them.
fn holders<P: AsRef<[u8]>>(prefixes: &[P]) -> Vec<Vec<u8>> {
    prefixes
        .iter()
        .map(|prefix| prefix.as_ref().to_vec())
        .collect()
}

/// The index of the token to send with `url`: the longest of `prefixes` that
/// starts it, the first of equals, or none. An empty prefix matches nothing.
// claim: NET-1
#[tauten::pure]
pub fn bearer<P: AsRef<[u8]>>(url: &[u8], prefixes: &[P]) -> Option<usize> {
    mirror::bearer(&holders(prefixes), url)
}

/// The token a request for `url` carries when the caller named `token`: that
/// one, and only while it is the one [`bearer`] gives for `url`. An adapter
/// asks this for the first URL and again for each redirect, so a wrong index
/// and a redirect out of the API both end with no token.
// claim: NET-2
#[tauten::pure]
pub fn sent<P: AsRef<[u8]>>(url: &str, token: Option<usize>, prefixes: &[P]) -> Option<usize> {
    mirror::sent(&holders(prefixes), url.as_bytes(), token)
}
