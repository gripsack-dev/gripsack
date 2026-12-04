//! Prototype for gripsack-dev/gripsack#492: resolve the owner's GitHub tools through the
//! aqua registry (data pinned at one commit) with the `aqua-registry` crate, offline.
//! usage: aqua-proto REGISTRY.yaml TRUTH.json
use aqua_registry::ParsedRegistry;
use serde_json::{json, Value};
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let yaml = std::fs::read_to_string(&args[1]).unwrap();
    let truth: Value = serde_json::from_str(&std::fs::read_to_string(&args[2]).unwrap()).unwrap();
    let t0 = Instant::now();
    let reg = ParsedRegistry::parse_yaml(&yaml).expect("registry parses");
    eprintln!("parsed registry in {:?}", t0.elapsed());
    let mut out = serde_json::Map::new();
    for (name, t) in truth.as_object().unwrap() {
        let repo = t["repo"].as_str().unwrap();
        let tag = t["tag"].as_str().unwrap();
        let mut row = serde_json::Map::new();
        match reg.package(repo) {
            Err(e) => {
                row.insert("error".into(), json!(e.to_string()));
            }
            Ok(pkg) => {
                for libc in [None, Some("musl"), Some("gnu")] {
                    let p = pkg.clone().with_version_libc(&[tag], "linux", "amd64", libc);
                    let key = libc.unwrap_or("default");
                    let asset = p.asset(tag, "linux", "amd64").map_err(|e| e.to_string());
                    let format = p.format(tag, "linux", "amd64").map(str::to_string).map_err(|e| e.to_string());
                    let files: Vec<Value> = if p.files.is_empty() {
                        vec![json!({"name": p.repo_name, "src": null})]
                    } else {
                        p.files.iter().map(|f| json!({
                            "name": f.name,
                            "src": f.src(&p, tag, "linux", "amd64").ok().flatten(),
                        })).collect()
                    };
                    row.insert(key.into(), json!({
                        "type": format!("{:?}", p.package_type()),
                        "asset": asset.as_ref().ok(),
                        "asset_error": asset.as_ref().err(),
                        "format": format.ok(),
                        "files": files,
                        "supported_envs": p.supported_envs,
                        "checksum": p.checksum.as_ref().map(|c| c.enabled()),
                        "cosign": p.cosign.is_some(),
                        "slsa": p.slsa_provenance.is_some(),
                        "attestations": p.github_artifact_attestations.is_some(),
                        "minisign": p.minisign.is_some(),
                        "no_asset": p.no_asset,
                        "error_message": p.error_message,
                    }));
                }
            }
        }
        out.insert(name.clone(), Value::Object(row));
    }
    println!("{}", serde_json::to_string_pretty(&Value::Object(out)).unwrap());
}
