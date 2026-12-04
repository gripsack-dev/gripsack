#![allow(dead_code)]
#[path = "../../vendor/ubi/ubi/src/arch.rs"]
mod arch;
#[path = "../../vendor/ubi/ubi/src/extension.rs"]
mod extension;
#[path = "../../vendor/ubi/ubi/src/os.rs"]
mod os;
#[path = "../../vendor/ubi/ubi/src/picker.rs"]
mod picker;
mod ubi {
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Asset {
        pub(crate) name: String,
        pub(crate) url: url::Url,
    }
}
use platforms::Platform;
use serde_json::{json, Value};

fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let truth: Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/truth.json")).unwrap()).unwrap();
    let platform = Platform::find("x86_64-unknown-linux-gnu").unwrap().clone();
    let mut out = serde_json::Map::new();
    for (name, t) in truth.as_object().unwrap() {
        let listing: Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/assets/{name}.json")).unwrap()).unwrap();
        let assets: Vec<ubi::Asset> = listing["assets"].as_array().unwrap().iter().map(|a| ubi::Asset {
            name: a["name"].as_str().unwrap().to_string(),
            url: url::Url::parse("https://example.invalid/x").unwrap(),
        }).collect();
        let mut row = serde_json::Map::new();
        for (key, is_musl) in [("glibc_host", false), ("musl_host", true)] {
            let mut p = picker::AssetPicker::new(None, None, platform.clone(), is_musl, false);
            let r = p.pick_asset(assets.clone());
            row.insert(key.into(), match r { Ok(a) => json!(a.name), Err(e) => json!(format!("ERROR: {e}").chars().take(160).collect::<String>()) });
        }
        row.insert("truth".into(), t["asset"].clone());
        out.insert(name.clone(), Value::Object(row));
    }
    println!("{}", serde_json::to_string_pretty(&Value::Object(out)).unwrap());
}
