//! Spec: docs/spec/store.md
//!
//! The Conda helper protocol, version 5: `solve` and `download`, and nothing
//! else (D-0025). One process serves one request: one frame on standard
//! input, one frame on standard output.
//!
//! A frame is an 8-byte little-endian length and then that many bytes of
//! JSON, `{"protocol": 5, "payload": {...}}`. Both directions are bounded,
//! and an unknown field, another version, a short frame and bytes after the
//! frame are errors, never defaults.
//!
//! This file names nothing but `std`, `serde`, `serde_json` and `thiserror`,
//! because `tools/conda-helper` compiles it as its own module: the engine and
//! the helper cannot disagree about a frame, and the helper's pinned build
//! does not depend on the rest of the engine.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::num::NonZeroU64;

/// The only protocol version spoken.
pub const PROTOCOL_VERSION: u64 = 5;
/// The length that precedes a frame's JSON.
pub const FRAME_HEADER_BYTES: usize = 8;
/// The most JSON one request may be: 32 MiB.
pub const MAX_REQUEST_BYTES: u64 = 32 * 1024 * 1024;
/// The most JSON one response may be: 32 MiB.
pub const MAX_RESPONSE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("a frame of {actual} bytes exceeds the limit of {limit}")]
    Oversize { limit: u64, actual: u64 },
    #[error("the frame is shorter than its length says")]
    Truncated,
    #[error("bytes follow the frame")]
    TrailingBytes,
    #[error("the frame is not a message of the protocol: {0}")]
    Malformed(#[source] serde_json::Error),
    #[error("helper protocol {0}, and this side speaks {PROTOCOL_VERSION}")]
    Version(u64),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message<T> {
    protocol: u64,
    payload: T,
}

/// A Conda version as text: letters, digits, `.`, `_`, `+`, `!` and `-`, and
/// at least one of them. A frame with another one is malformed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CondaVersion(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the version {0:?} is not one")]
pub struct InvalidVersion(String);

impl CondaVersion {
    /// Whether `text` is a version. Nothing that is one means something in
    /// a URL or a path.
    fn is_version(text: &str) -> bool {
        !text.is_empty()
            && text.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'!' | b'-')
            })
    }

    /// `MAJOR.MINOR`.
    pub fn major_minor(major: u32, minor: u32) -> Self {
        Self(format!("{major}.{minor}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<u32> for CondaVersion {
    fn from(number: u32) -> Self {
        Self(number.to_string())
    }
}

impl TryFrom<String> for CondaVersion {
    type Error = InvalidVersion;

    fn try_from(text: String) -> Result<Self, InvalidVersion> {
        if Self::is_version(&text) {
            Ok(Self(text))
        } else {
            Err(InvalidVersion(text))
        }
    }
}

impl From<CondaVersion> for String {
    fn from(version: CondaVersion) -> Self {
        version.0
    }
}

/// A package the machine provides, such as `__glibc` `2.28` `0`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VirtualPackage {
    pub name: String,
    pub version: CondaVersion,
    pub build: String,
}

/// `solve`: choose the packages of one tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolveRequest {
    pub attempt: u64,
    /// `https` URLs in priority order, already routed through the mirrors.
    pub channels: Vec<String>,
    /// Match specifications: the package with its version, then `with`.
    pub specs: Vec<String>,
    /// The Conda subdirectory, `linux-64`.
    pub platform: String,
    pub virtual_packages: Vec<VirtualPackage>,
    /// Optional persistent repodata cache directory (advisory, mode `0700`; `#864`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_dir: Option<String>,
}

/// One archive to download: where to ask, and what the answer must hash to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub url: String,
    /// 64 lowercase hexadecimal digits.
    pub sha256: String,
}

/// `download`: fetch archives into a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadRequest {
    pub attempt: u64,
    pub archives: Vec<Archive>,
    /// An absolute path to an existing, empty directory. Each archive
    /// becomes one file there, named by its `sha256`.
    pub directory: String,
    /// The most bytes one archive may have.
    pub max_bytes: NonZeroU64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    Solve(SolveRequest),
    Download(DownloadRequest),
}

impl Request {
    pub fn attempt(&self) -> u64 {
        match self {
            Self::Solve(request) => request.attempt,
            Self::Download(request) => request.attempt,
        }
    }
}

/// One package of a solve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolvedPackage {
    pub name: String,
    pub version: CondaVersion,
    pub build: String,
    /// `linux-64` or `noarch`.
    pub subdir: String,
    /// The archive's name in that subdirectory.
    pub file_name: String,
    /// 64 lowercase hexadecimal digits.
    pub sha256: String,
    pub size: u64,
    /// Which of the request's `channels` it came from, counted from zero.
    /// No URL is part of an answer: the engine composes it.
    pub channel: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolvedResponse {
    pub attempt: u64,
    pub packages: Vec<SolvedPackage>,
}

/// One file the helper wrote, named by `sha256` in the request's directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadedFile {
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadedResponse {
    pub attempt: u64,
    pub files: Vec<DownloadedFile>,
}

/// The request failed. `attempt` is absent when no request could be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorResponse {
    pub attempt: Option<u64>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Solved(SolvedResponse),
    Downloaded(DownloadedResponse),
    Error(ErrorResponse),
}

fn encode<T: Serialize>(payload: &T, limit: u64) -> Result<Vec<u8>, FrameError> {
    let message = Message {
        protocol: PROTOCOL_VERSION,
        payload,
    };
    let json = serde_json::to_vec(&message).map_err(FrameError::Malformed)?;
    let length = json.len() as u64;
    if length > limit {
        return Err(FrameError::Oversize {
            limit,
            actual: length,
        });
    }
    let mut frame = Vec::with_capacity(FRAME_HEADER_BYTES.saturating_add(json.len()));
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&json);
    Ok(frame)
}

fn decode<T: DeserializeOwned>(frame: &[u8], limit: u64) -> Result<T, FrameError> {
    let (header, rest) = frame
        .split_first_chunk::<FRAME_HEADER_BYTES>()
        .ok_or(FrameError::Truncated)?;
    let length = u64::from_le_bytes(*header);
    if length > limit {
        return Err(FrameError::Oversize {
            limit,
            actual: length,
        });
    }
    let length = usize::try_from(length).map_err(|_| FrameError::Truncated)?;
    let (json, trailing) = rest.split_at_checked(length).ok_or(FrameError::Truncated)?;
    if !trailing.is_empty() {
        return Err(FrameError::TrailingBytes);
    }
    // The version is read before the payload, so another version is said to
    // be one and not a payload with unknown fields.
    let message: Message<serde_json::Value> =
        serde_json::from_slice(json).map_err(FrameError::Malformed)?;
    if message.protocol != PROTOCOL_VERSION {
        return Err(FrameError::Version(message.protocol));
    }
    serde_json::from_value(message.payload).map_err(FrameError::Malformed)
}

/// The one frame a helper process is given.
pub fn encode_request(request: &Request) -> Result<Vec<u8>, FrameError> {
    encode(request, MAX_REQUEST_BYTES)
}

/// Everything the helper read from standard input, as one request.
pub fn decode_request(frame: &[u8]) -> Result<Request, FrameError> {
    decode(frame, MAX_REQUEST_BYTES)
}

/// The one frame a helper process prints.
pub fn encode_response(response: &Response) -> Result<Vec<u8>, FrameError> {
    encode(response, MAX_RESPONSE_BYTES)
}

/// Everything the helper printed, as one response.
pub fn decode_response(frame: &[u8]) -> Result<Response, FrameError> {
    decode(frame, MAX_RESPONSE_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> CondaVersion {
        text.to_owned().try_into().unwrap()
    }

    fn solve() -> Request {
        Request::Solve(SolveRequest {
            attempt: 7,
            channels: vec!["https://conda.anaconda.org/conda-forge".into()],
            specs: vec!["python 3.13".into(), "pip".into()],
            platform: "linux-64".into(),
            virtual_packages: vec![VirtualPackage {
                name: "__glibc".into(),
                version: version("2.28"),
                build: "0".into(),
            }],
            cache_dir: None,
        })
    }

    fn download() -> Request {
        Request::Download(DownloadRequest {
            attempt: 8,
            archives: vec![Archive {
                url: "https://conda.anaconda.org/conda-forge/noarch/pip-25.conda".into(),
                sha256: "ab".repeat(32),
            }],
            directory: "/state/staging/3".into(),
            max_bytes: NonZeroU64::new(1024).unwrap(),
        })
    }

    fn responses() -> [Response; 3] {
        [
            Response::Solved(SolvedResponse {
                attempt: 7,
                packages: vec![SolvedPackage {
                    name: "pip".into(),
                    version: version("25"),
                    build: "pyh_0".into(),
                    subdir: "noarch".into(),
                    file_name: "pip-25-pyh_0.conda".into(),
                    sha256: "cd".repeat(32),
                    size: 12,
                    channel: 0,
                }],
            }),
            Response::Downloaded(DownloadedResponse {
                attempt: 8,
                files: vec![DownloadedFile {
                    sha256: "ab".repeat(32),
                    size: 12,
                }],
            }),
            Response::Error(ErrorResponse {
                attempt: None,
                message: "no".into(),
            }),
        ]
    }

    /// A frame around `json`, whatever it says.
    fn framed(json: &str) -> Vec<u8> {
        let mut frame = (json.len() as u64).to_le_bytes().to_vec();
        frame.extend_from_slice(json.as_bytes());
        frame
    }

    #[test]
    fn every_message_survives_its_frame() {
        for request in [solve(), download()] {
            let frame = encode_request(&request).unwrap();
            assert_eq!(decode_request(&frame).unwrap(), request);
        }
        for response in responses() {
            let frame = encode_response(&response).unwrap();
            assert_eq!(decode_response(&frame).unwrap(), response);
        }
    }

    #[test]
    fn the_wire_form_is_the_one_the_spec_gives() {
        let frame = encode_request(&download()).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&frame[8..]).unwrap();
        assert_eq!(json["protocol"], 5);
        assert_eq!(json["payload"]["kind"], "download");
        assert_eq!(json["payload"]["attempt"], 8);
        assert_eq!(
            u64::from_le_bytes(frame[..8].try_into().unwrap()),
            frame.len() as u64 - 8
        );
    }

    #[test]
    fn a_version_that_is_not_one_and_a_limit_of_zero_are_malformed() {
        for text in ["1!2.0_rc1+local-3", "4.18"] {
            assert_eq!(version(text).as_str(), text);
            assert_eq!(serde_json::to_value(version(text)).unwrap(), text);
        }
        for text in ["", "1 2", "1/2", "../1", "1?x", "é"] {
            let mut message: serde_json::Value =
                serde_json::from_slice(&encode_response(&responses()[0]).unwrap()[8..]).unwrap();
            message["payload"]["packages"][0]["version"] = text.into();
            assert!(
                matches!(
                    decode_response(&framed(&message.to_string())),
                    Err(FrameError::Malformed(_))
                ),
                "{text:?}"
            );
        }
        let mut message: serde_json::Value =
            serde_json::from_slice(&encode_request(&download()).unwrap()[8..]).unwrap();
        message["payload"]["max_bytes"] = 0.into();
        assert!(matches!(
            decode_request(&framed(&message.to_string())),
            Err(FrameError::Malformed(_))
        ));
    }

    #[test]
    fn only_solve_and_download_are_requests() {
        for kind in ["resolve", "materialize", "import_pixi", "install_wheels"] {
            let frame = framed(&format!(
                r#"{{"protocol":5,"payload":{{"kind":"{kind}","attempt":1}}}}"#
            ));
            assert!(
                matches!(decode_request(&frame), Err(FrameError::Malformed(_))),
                "{kind}"
            );
        }
    }

    #[test]
    fn another_version_is_refused_as_a_version() {
        let old = framed(r#"{"protocol":4,"payload":{"kind":"resolve","attempt":1}}"#);
        assert!(matches!(decode_request(&old), Err(FrameError::Version(4))));
        let response = framed(r#"{"protocol":6,"payload":{"kind":"solved"}}"#);
        assert!(matches!(
            decode_response(&response),
            Err(FrameError::Version(6))
        ));
    }

    #[test]
    fn an_unknown_or_a_missing_field_is_refused() {
        let unknown = framed(
            r#"{"protocol":5,"payload":{"kind":"solve","attempt":1,"channels":[],"specs":[],"platform":"linux-64","virtual_packages":[],"wheels":[]}}"#,
        );
        assert!(matches!(
            decode_request(&unknown),
            Err(FrameError::Malformed(_))
        ));
        let missing = framed(r#"{"protocol":5,"payload":{"kind":"solve","attempt":1}}"#);
        assert!(matches!(
            decode_request(&missing),
            Err(FrameError::Malformed(_))
        ));
        let outside = framed(r#"{"protocol":5,"payload":{"kind":"error","message":"x"},"x":1}"#);
        assert!(matches!(
            decode_response(&outside),
            Err(FrameError::Malformed(_))
        ));
    }

    #[test]
    fn a_frame_is_exactly_its_length() {
        let frame = encode_request(&solve()).unwrap();
        for cut in [0, 3, 8, frame.len() - 1] {
            assert!(
                matches!(decode_request(&frame[..cut]), Err(FrameError::Truncated)),
                "{cut}"
            );
        }
        let mut longer = frame.clone();
        longer.push(b'\n');
        assert!(matches!(
            decode_request(&longer),
            Err(FrameError::TrailingBytes)
        ));
    }

    #[test]
    fn a_length_over_the_limit_is_refused_before_the_body_is_read() {
        let frame = (MAX_RESPONSE_BYTES + 1).to_le_bytes();
        assert!(matches!(
            decode_response(&frame),
            Err(FrameError::Oversize { .. })
        ));
        assert!(matches!(
            encode(&"too long", 4),
            Err(FrameError::Oversize { limit: 4, .. })
        ));
    }
}
