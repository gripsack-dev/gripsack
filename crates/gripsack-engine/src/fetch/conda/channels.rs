//! Spec: docs/spec/store.md
//!
//! Where a channel is, and where one of its packages is. The lock holds the
//! upstream URL of every package, composed here from the declared channel,
//! the `subdir` and the file name, and never copied from an answer of the
//! helper or of a mirror.

/// The host a channel written as a name is on.
pub const DEFAULT_CHANNEL_BASE: &str = "https://conda.anaconda.org";
/// The channel of a tool that declares none.
pub const DEFAULT_CHANNEL: &str = "conda-forge";

/// The URL of a channel as `gripsack.toml` writes it: a name such as
/// `conda-forge` or `nvidia/label/cuda-12` is under [`DEFAULT_CHANNEL_BASE`],
/// an `https://` URL is itself. No trailing `/`. The manifest reader has
/// checked the text (`names::Channel`).
pub fn channel_url(channel: &str) -> String {
    let channel = channel.trim_end_matches('/');
    if channel.contains("://") {
        channel.to_owned()
    } else {
        format!("{DEFAULT_CHANNEL_BASE}/{channel}")
    }
}

/// The URLs of a tool's channels in priority order: the declared ones, or
/// `conda-forge` when it declares none.
pub fn channel_urls<'a>(declared: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let urls: Vec<String> = declared.into_iter().map(channel_url).collect();
    if urls.is_empty() {
        vec![channel_url(DEFAULT_CHANNEL)]
    } else {
        urls
    }
}

/// The upstream URL of one archive.
pub fn package_url(channel: &str, subdir: &str, file_name: &str) -> String {
    format!("{channel}/{subdir}/{file_name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_under_the_default_host_and_a_url_is_itself() {
        for (written, url) in [
            ("conda-forge", "https://conda.anaconda.org/conda-forge"),
            (
                "nvidia/label/cuda-12",
                "https://conda.anaconda.org/nvidia/label/cuda-12",
            ),
            ("https://repo.corp.example/c", "https://repo.corp.example/c"),
            (
                "https://repo.corp.example/c/",
                "https://repo.corp.example/c",
            ),
        ] {
            assert_eq!(channel_url(written), url);
        }
    }

    #[test]
    fn no_channel_means_conda_forge() {
        assert_eq!(channel_urls([]), ["https://conda.anaconda.org/conda-forge"]);
        assert_eq!(
            channel_urls(["bioconda", "conda-forge"]),
            [
                "https://conda.anaconda.org/bioconda",
                "https://conda.anaconda.org/conda-forge"
            ]
        );
    }

    #[test]
    fn a_package_url_is_channel_subdir_and_file_name() {
        assert_eq!(
            package_url(
                "https://conda.anaconda.org/conda-forge",
                "noarch",
                "pip-25.0-pyh_0.conda"
            ),
            "https://conda.anaconda.org/conda-forge/noarch/pip-25.0-pyh_0.conda"
        );
    }
}
