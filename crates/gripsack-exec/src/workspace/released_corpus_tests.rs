//! #418: the bytes the previous release persisted, read by this binary.
//!
//! The corpus under `tests/released/<version>/` is exported by the upgrade
//! gate's previous-release step (`scripts/upgrade_journey.py
//! --export-corpus`): real metadata, never payloads, with machine paths as
//! placeholders and the originals in `corpus.json`. Refresh it in the same
//! commit that moves `.ci/pilot.json` `external_inputs.previous_release`.
//!
//! A change that makes stored bytes decode differently, re-encode differently
//! or hash differently fails here, in the `test` gate, naming the type, the
//! file and the first differing field — before the cross-version smoke runs.
use super::artifact::PackageReceipt;
use gripsack_host::process::Sha256Digest;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    /// Decoded, re-encoded byte-identically and admitted by its binding
    /// comparison against itself; its digest is recorded by dependents.
    ComparedOnRepublish,
    /// Decoded and re-encoded byte-identically; re-read, never compared.
    Reread,
    /// Generated text the next apply regenerates; read here only for the
    /// digests it records.
    Regenerated,
    /// Decoded by another crate (the CLI); listed so the corpus stays complete.
    ElsewhereDecoded,
}

/// Every persisted type whose bytes outlive a process, with the corpus files
/// it owns. A corpus file no entry claims, or an entry with no corpus file,
/// fails `inventory_and_corpus_cover_each_other`.
const INVENTORY: &[(&str, &str, Rule)] = &[
    (
        "PackageReceipt (incl. CondaRuntimeReceipt)",
        "store/*-workspace-package/package.json",
        Rule::ComparedOnRepublish,
    ),
    ("WorkspaceLock", "gripsack.lock", Rule::Reread),
    (
        "Generation manifest",
        "generations/*/manifest.json",
        Rule::Reread,
    ),
    (
        "generation high-water mark",
        "generations/high-water",
        Rule::Reread,
    ),
    (
        "generation profile.sh",
        "generations/*/env/profile.sh",
        Rule::Regenerated,
    ),
    (
        "RootFile (output roots)",
        "roots/outputs/*.json",
        Rule::Reread,
    ),
    (
        "semantic review record",
        "store/*-semantic-review/snapshot.json",
        Rule::Reread,
    ),
    ("managed launcher wrapper", "launchers/*", Rule::Regenerated),
    (
        "reviewed.json (grip CLI)",
        "reviewed.json",
        Rule::ElsewhereDecoded,
    ),
];

struct Corpus {
    root: PathBuf,
    version: String,
    home: String,
    repo: String,
}

impl Corpus {
    /// The newest corpus: one release back is the contract.
    fn load() -> Self {
        let released = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/released");
        let root = std::fs::read_dir(&released)
            .expect("tests/released exists")
            .map(|entry| entry.expect("corpus entry").path())
            .filter(|path| path.join("corpus.json").is_file())
            .max_by_key(|path| version_key(path))
            .expect("a released corpus with corpus.json");
        let meta: Value =
            serde_json::from_slice(&std::fs::read(root.join("corpus.json")).unwrap()).unwrap();
        let field = |name: &str| meta[name].as_str().expect("corpus.json field").to_owned();
        Self {
            version: field("version"),
            home: field("home"),
            repo: field("repo"),
            root,
        }
    }

    fn files(&self) -> Vec<String> {
        fn walk(root: &Path, directory: &Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else {
                    out.push(
                        path.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &self.root, &mut out);
        out.retain(|name| name != "corpus.json");
        out.sort();
        out
    }

    fn matching(&self, pattern: &str) -> Vec<String> {
        self.files()
            .into_iter()
            .filter(|name| glob(pattern, name))
            .collect()
    }

    /// The exact bytes the previous release wrote (placeholders restored).
    fn bytes(&self, name: &str) -> Vec<u8> {
        String::from_utf8(std::fs::read(self.root.join(name)).unwrap())
            .unwrap()
            .replace("@@REPO@@", &self.repo)
            .replace("@@HOME@@", &self.home)
            .into_bytes()
    }

    fn context(&self, kind: &str, name: &str) -> String {
        format!("{kind} written by {} ({name})", self.version)
    }
}

fn version_key(path: &Path) -> Vec<u64> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            name.split('.')
                .filter_map(|part| part.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `*` matches within one path segment.
fn glob(pattern: &str, name: &str) -> bool {
    let (patterns, names): (Vec<_>, Vec<_>) =
        (pattern.split('/').collect(), name.split('/').collect());
    patterns.len() == names.len()
        && patterns
            .iter()
            .zip(&names)
            .all(|(pattern, name)| match pattern.split_once('*') {
                None => pattern == name,
                Some((prefix, suffix)) => {
                    name.len() >= prefix.len() + suffix.len()
                        && name.starts_with(prefix)
                        && name.ends_with(suffix)
                }
            })
}

/// The first JSON path where two documents differ, for a failure that names
/// the field instead of dumping two receipts.
fn first_difference(left: &Value, right: &Value, path: &str) -> Option<String> {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            let mut keys: Vec<_> = left.keys().chain(right.keys()).collect();
            keys.sort();
            keys.dedup();
            keys.into_iter().find_map(|key| {
                let at = format!("{path}/{key}");
                match (left.get(key), right.get(key)) {
                    (Some(left), Some(right)) => first_difference(left, right, &at),
                    (Some(_), None) => Some(format!("{at} (dropped on re-encode)")),
                    (None, Some(_)) => Some(format!("{at} (added on re-encode)")),
                    (None, None) => None,
                }
            })
        }
        (Value::Array(left), Value::Array(right)) if left.len() == right.len() => left
            .iter()
            .zip(right)
            .enumerate()
            .find_map(|(index, (left, right))| {
                first_difference(left, right, &format!("{path}/{index}"))
            }),
        _ if left == right => None,
        _ => Some(format!(
            "{} ({left} → {right})",
            if path.is_empty() { "/" } else { path }
        )),
    }
}

/// Decode with `decode`, re-encode with `encode`, and require the exact bytes.
fn round_trip<T>(
    corpus: &Corpus,
    kind: &str,
    name: &str,
    decode: impl Fn(&[u8]) -> Result<T, String>,
    encode: impl Fn(&T) -> Vec<u8>,
) -> T {
    let bytes = corpus.bytes(name);
    let context = corpus.context(kind, name);
    let value =
        decode(&bytes).unwrap_or_else(|error| panic!("{context} no longer decodes: {error}"));
    let again = encode(&value);
    if again != bytes {
        let field = match (
            serde_json::from_slice(&bytes),
            serde_json::from_slice(&again),
        ) {
            (Ok(left), Ok(right)) => {
                first_difference(&left, &right, "").unwrap_or_else(|| "formatting only".into())
            }
            _ => "non-JSON bytes".into(),
        };
        panic!("{context} re-encodes differently at {field}");
    }
    value
}

fn json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    serde_json::from_slice(bytes).map_err(|error| error.to_string())
}

#[test]
fn inventory_and_corpus_cover_each_other() {
    let corpus = Corpus::load();
    for (kind, pattern, _) in INVENTORY {
        assert!(
            !corpus.matching(pattern).is_empty(),
            "{kind}: no corpus file matches {pattern} in {} — re-export the corpus",
            corpus.root.display()
        );
    }
    for name in corpus.files() {
        assert!(
            INVENTORY.iter().any(|(_, pattern, _)| glob(pattern, &name)),
            "corpus file {name} belongs to no inventoried type; classify it in INVENTORY"
        );
    }
}

/// Every receipt decodes, re-encodes to the same bytes and is admitted by the
/// real binding comparison; returns this binary's digest of each.
fn package_receipts(corpus: &Corpus) -> BTreeMap<String, (String, Sha256Digest, PackageReceipt)> {
    let mut receipts = BTreeMap::new();
    for name in corpus.matching("store/*-workspace-package/package.json") {
        let receipt: PackageReceipt = round_trip(corpus, "PackageReceipt", &name, json, |value| {
            serde_json::to_vec(value).unwrap()
        });
        let decoded_again: PackageReceipt =
            serde_json::from_slice(&serde_json::to_vec(&receipt).unwrap()).unwrap();
        let differences = receipt.binding_differences(&decoded_again);
        assert!(
            differences.is_empty(),
            "{} is not admitted against itself: {differences:?}",
            corpus.context("PackageReceipt", &name)
        );
        let digest = Sha256Digest::of(&serde_json::to_vec(&receipt).unwrap());
        let package = serde_json::to_value(&receipt).unwrap()["package"]
            .as_str()
            .unwrap()
            .to_owned();
        receipts.insert(package, (name, digest, receipt));
    }
    receipts
}

#[test]
fn package_receipts_decode_reencode_and_bind() {
    let corpus = Corpus::load();
    let receipts = package_receipts(&corpus);
    assert!(
        receipts
            .values()
            .any(|(_, _, receipt)| serde_json::to_value(receipt).unwrap()["conda"].is_object()),
        "the corpus must include a Conda package receipt"
    );
}

/// Dependents and managed launchers record `sha256` of a dependency's whole
/// re-encoded receipt. Whatever this binary computes for the stored bytes must
/// equal what the previous release recorded, or every launcher and dependent
/// refuses after the upgrade without a byte on disk changing.
#[test]
fn recorded_receipt_digests_match_what_this_binary_computes() {
    let corpus = Corpus::load();
    let receipts = package_receipts(&corpus);
    let mut checked = 0;
    for launcher in corpus.matching("launchers/*") {
        let text = String::from_utf8(corpus.bytes(&launcher)).unwrap();
        let words: Vec<&str> = text.split_whitespace().collect();
        let flag = |name: &str| {
            words
                .iter()
                .position(|word| *word == name)
                .map(|index| words[index + 1].trim_matches('\''))
        };
        let (Some(package), Some(recorded)) = (flag("--package"), flag("--receipt")) else {
            continue;
        };
        let (name, digest, _) = receipts
            .get(package)
            .unwrap_or_else(|| panic!("{launcher} names package {package} with no corpus receipt"));
        assert_eq!(
            digest.to_string(),
            recorded,
            "{}: this binary's digest differs from the one {launcher} records",
            corpus.context("PackageReceipt", name)
        );
        checked += 1;
    }
    for (name, _, receipt) in receipts.values() {
        let value = serde_json::to_value(receipt).unwrap();
        let Some(recorded) = value["runtime_receipts"].as_object() else {
            continue;
        };
        for (dependency, recorded) in recorded {
            let (dependency_name, digest, _) = &receipts[dependency];
            assert_eq!(
                Some(digest.to_string().as_str()),
                recorded.as_str(),
                "{}: digest recorded by {name} differs",
                corpus.context("PackageReceipt", dependency_name)
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "the corpus records no receipt digest to check");
}

#[test]
fn workspace_lock_decodes_and_reencodes() {
    let corpus = Corpus::load();
    for name in corpus.matching("gripsack.lock") {
        let lock = round_trip(
            &corpus,
            "WorkspaceLock",
            &name,
            |bytes| {
                gripsack_ir::workspace_model::lock::WorkspaceLock::from_json(
                    std::str::from_utf8(bytes).map_err(|error| error.to_string())?,
                )
                .map_err(|error| error.to_string())
            },
            |lock| serde_json::to_vec_pretty(lock).unwrap(),
        );
        lock.validate()
            .unwrap_or_else(|error| panic!("{}: {error}", corpus.context("WorkspaceLock", &name)));
    }
}

#[test]
fn generation_manifests_decode_and_reencode() {
    let corpus = Corpus::load();
    for name in corpus.matching("generations/*/manifest.json") {
        round_trip(
            &corpus,
            "Generation manifest",
            &name,
            json::<gripsack_host::store::generations::Generation>,
            |generation| serde_json::to_vec_pretty(generation).unwrap(),
        );
    }
    for name in corpus.matching("generations/high-water") {
        let text = String::from_utf8(corpus.bytes(&name)).unwrap();
        text.trim()
            .parse::<u64>()
            .unwrap_or_else(|error| panic!("{}: {error}", corpus.context("high-water", &name)));
    }
}

#[test]
fn output_roots_and_semantic_records_decode_and_reencode() {
    let corpus = Corpus::load();
    for name in corpus.matching("roots/outputs/*.json") {
        round_trip(
            &corpus,
            "RootFile",
            &name,
            json::<super::roots::RootFile>,
            |root| serde_json::to_vec(root).unwrap(),
        );
    }
    for name in corpus.matching("store/*-semantic-review/snapshot.json") {
        round_trip(
            &corpus,
            "semantic review record",
            &name,
            json::<crate::semantic::retention::Record>,
            |record| serde_json::to_vec(record).unwrap(),
        );
    }
}

#[test]
fn a_changed_binding_field_is_named() {
    let corpus = Corpus::load();
    let (name, _, receipt) = package_receipts(&corpus).into_values().next().unwrap();
    let mut changed = serde_json::to_value(&receipt).unwrap();
    changed["producer_root"] = Value::String("/elsewhere".into());
    let changed: PackageReceipt = serde_json::from_value(changed).unwrap();
    assert_eq!(
        receipt.binding_differences(&changed),
        ["producer_root"],
        "{name}"
    );
}

/// The derived side (#414 in general form): a stored Conda receipt whose
/// measured evidence differs from what this binary would measure — a newer
/// scanner, different exclusions, no `required_by` at all — still binds.
#[test]
fn measured_conda_evidence_is_not_binding() {
    let corpus = Corpus::load();
    let (name, _, stored) = package_receipts(&corpus)
        .into_values()
        .find(|(_, _, receipt)| serde_json::to_value(receipt).unwrap()["conda"].is_object())
        .expect("a Conda package receipt in the corpus");
    for measured in [
        serde_json::json!({}),
        serde_json::json!({"libraries": ["libc.so.6"], "loaders": ["/lib64/ld-linux-x86-64.so.2"]}),
        serde_json::json!({"libraries": ["libc.so.6", "libm.so.6", "libstdc++.so.6"],
                           "loaders": ["/lib64/ld-linux-x86-64.so.2"],
                           "required_by": {"libstdc++.so.6": "bin/rg"}}),
    ] {
        let mut current = serde_json::to_value(&stored).unwrap();
        current["conda"]["system"] = measured.clone();
        let current: PackageReceipt = serde_json::from_value(current).unwrap();
        assert!(
            stored.binding_differences(&current).is_empty(),
            "{}: differently measured evidence {measured} must not bind",
            corpus.context("PackageReceipt", &name)
        );
    }
}
