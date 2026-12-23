//! Golden test: the Rust engine must reproduce FxSound's engine bit for bit.
//!
//! tests/golden/manifest.json holds SHA-256 hashes of what FxSound's own C/C++ engine
//! (built natively by tools/fxsound-ref) outputs for each scenario in
//! tests/golden/common.rs. Regenerate with `cargo run --release -p tonelift-dsp --example golden`.

#[path = "golden/common.rs"]
mod common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tonelift_dsp::Engine;
use serde_json::Value;

fn raw_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/golden")
}

fn read_f32(path: &Path) -> Option<Vec<f32>> {
    let bytes = std::fs::read(path).ok()?;
    Some(bytes.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

fn describe_mismatch(name: &str, ours: &[f32], channels: usize) -> String {
    let Some(golden) = read_f32(&raw_dir().join(format!("out/{name}.f32"))) else {
        return "no raw reference output in target/golden to compare against".into();
    };
    let first = ours.iter().zip(&golden).position(|(a, b)| a.to_bits() != b.to_bits());
    let max = ours.iter().zip(&golden).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    let count = ours.iter().zip(&golden).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
    match first {
        Some(i) => format!(
            "{count} samples differ; first at frame {} ch {}: rust {:e} vs fxsound {:e}; max |err| {max:e}",
            i / channels,
            i % channels,
            ours[i],
            golden[i]
        ),
        None => "raw reference output matches; the manifest is stale".into(),
    }
}

#[test]
fn matches_fxsound_engine_bit_for_bit() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/manifest.json");
    let m: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut inputs: HashMap<String, Vec<f32>> = HashMap::new();
    let mut failures = Vec::new();
    let scenarios = common::scenarios();
    for sc in &scenarios {
        let entry = &m["scenarios"][sc.name];
        assert!(!entry.is_null(), "{} is not in the manifest; regenerate it", sc.name);
        let id = sc.signal.id();
        let input = inputs.entry(id.clone()).or_insert_with(|| {
            let s = common::generate(&sc.signal);
            assert_eq!(common::sha(&s), m["inputs"][&id].as_str().unwrap(), "test signal {id} changed");
            s
        });
        let out = common::render(input, &sc.signal, &sc.args);
        if common::sha(&out) == entry["sha256"].as_str().unwrap() {
            eprintln!("PASS  {}", sc.name);
        } else {
            eprintln!("FAIL  {}: {}", sc.name, describe_mismatch(sc.name, &out, sc.signal.channels));
            failures.push(sc.name);
        }
    }
    assert!(failures.is_empty(), "{} of {} scenarios differ: {failures:?}", failures.len(), scenarios.len());
}

#[test]
fn settings_change_keeps_state_and_matches_fresh_engine_when_unchanged() {
    let sig = common::Signal { kind: common::Kind::Level, rate: 44100, channels: 2, seconds: 4.0 };
    let input = common::generate(&sig);
    let args: Vec<String> = ["vl=2", "amb=5", "bass=4"].iter().map(|s| s.to_string()).collect();
    let reference = common::render(&input, &sig, &args);
    let s = common::settings_from(&args);
    let mut out = input.clone();
    let mut engine = Engine::new(44100.0, s.clone());
    for chunk in out.chunks_mut(441 * 2) {
        engine.set_settings(s.clone());
        engine.process(chunk);
    }
    assert!(reference.iter().zip(&out).all(|(a, b)| a.to_bits() == b.to_bits()));
}
