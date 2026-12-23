//! Regenerates the golden reference: runs every scenario through FxSound's own engine,
//! built natively by tools/fxsound-ref/build.sh, and records SHA-256 hashes of the
//! outputs in tests/golden/manifest.json. Raw samples go to target/golden/ so a failing
//! test can say where the outputs first diverge.
//!
//!   tools/fxsound-ref/build.sh <path-to-fxsound-app>
//!   cargo run --release -p tonelift-dsp --example golden

#[path = "../tests/golden/common.rs"]
mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let harness = root.join("target/fxsound-ref/harness");
    assert!(harness.exists(), "build the reference first: tools/fxsound-ref/build.sh <fxsound-app>");
    let raw = root.join("target/golden");
    std::fs::create_dir_all(raw.join("out")).unwrap();

    let mut inputs = BTreeMap::new();
    let mut scenarios = serde_json::Map::new();
    for sc in common::scenarios() {
        let id = sc.signal.id();
        let input_path = raw.join(format!("in_{id}.f32"));
        if !inputs.contains_key(&id) {
            let samples = common::generate(&sc.signal);
            let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(&input_path, bytes).unwrap();
            inputs.insert(id.clone(), common::sha(&samples));
        }
        let out_path = raw.join(format!("out/{}.f32", sc.name));
        let status = Command::new(&harness)
            .arg(&input_path)
            .arg(&out_path)
            .arg(format!("rate={}", sc.signal.rate))
            .arg(format!("ch={}", sc.signal.channels))
            .args(&sc.args)
            .status()
            .unwrap();
        assert!(status.success(), "harness failed on {}", sc.name);
        let out: Vec<f32> = std::fs::read(&out_path)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        scenarios.insert(sc.name.to_string(), serde_json::json!({ "signal": id, "sha256": common::sha(&out) }));
        println!("{:<28} {}", sc.name, sc.args.join(" "));
    }
    let manifest = serde_json::json!({
        "reference": "FxSound engine (dsp/), built by tools/fxsound-ref",
        "inputs": inputs,
        "scenarios": scenarios,
    });
    let path = root.join("crates/tonelift-dsp/tests/golden/manifest.json");
    std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap() + "\n").unwrap();
    println!("\nwrote {}", path.display());
}
