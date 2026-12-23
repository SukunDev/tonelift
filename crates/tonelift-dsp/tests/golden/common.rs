// Shared by tests/golden.rs and examples/golden.rs: the test signals, the scenarios and
// how a scenario's key=value arguments become engine settings. The same arguments are
// passed to FxSound's engine (tools/fxsound-ref/harness).

#![allow(dead_code)]

use tonelift_dsp::{Engine, Settings, clamp_band_freq};
use sha2::{Digest, Sha256};

pub struct Scenario {
    pub name: &'static str,
    pub signal: Signal,
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Harmonic tones, a little noise and a loud passage (FxSound's signal A).
    Music,
    /// Quiet but audible for 12 s, then moderate (FxSound's signal B, for Volume Leveling).
    Level,
    /// Music on the front, LFE and rear channels only: centre and sides are silent.
    Sparse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signal {
    pub kind: Kind,
    pub rate: u32,
    pub channels: usize,
    pub seconds: f64,
}

impl Signal {
    pub fn id(&self) -> String {
        format!("{:?}_{}_{}ch_{}s", self.kind, self.rate, self.channels, self.seconds).to_lowercase()
    }
}

/// mulberry32, as in FxSound's run-golden.js.
fn rng(mut seed: u32) -> impl FnMut() -> f64 {
    move || {
        seed = seed.wrapping_add(0x6D2B_79F5);
        let mut t = (seed ^ (seed >> 15)).wrapping_mul(1 | seed);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        (t ^ (t >> 14)) as f64 / 4294967296.0
    }
}

const TONES: [f64; 5] = [110.0, 220.0, 440.0, 1760.0, 5000.0];

/// Per-channel tone weights: FxSound's L/R mix for the front pair, distinct mixes for the
/// rest so every group carries different material.
fn weights(channels: usize, c: usize) -> [f64; 5] {
    let front = [[0.30, 0.15, 0.20, 0.06, 0.02], [0.20, 0.25, 0.20, 0.03, 0.04]];
    match (channels, c) {
        (1, _) => [0.25, 0.20, 0.20, 0.05, 0.03],
        (_, 0 | 1) => front[c],
        (6 | 8, 2) => [0.05, 0.30, 0.25, 0.04, 0.0],   // centre: voice-like
        (6 | 8, 3) => [0.45, 0.0, 0.0, 0.0, 0.0],      // LFE
        (_, c) if c % 2 == 0 => [0.10, 0.10, 0.15, 0.05, 0.05],
        _ => [0.12, 0.08, 0.10, 0.06, 0.03],
    }
}

pub fn generate(sig: &Signal) -> Vec<f32> {
    let fs = sig.rate as f64;
    let ch = sig.channels;
    let n = (sig.seconds * fs) as usize;
    let mut buf = vec![0.0f32; n * ch];
    match sig.kind {
        Kind::Music | Kind::Sparse => {
            let mut r = rng(12345);
            let w: Vec<[f64; 5]> = (0..ch).map(|c| weights(ch, c)).collect();
            for i in 0..n {
                let t = i as f64 / fs;
                let env = (-(t % 1.0) * 2.0).exp() * if (2.5..3.0).contains(&t) { 1.8 } else { 1.0 };
                let s: Vec<f64> = TONES.iter().map(|f| (2.0 * std::f64::consts::PI * f * t).sin()).collect();
                let noise = (r() * 2.0 - 1.0) * 0.01;
                for c in 0..ch {
                    let silent = sig.kind == Kind::Sparse && (c == 2 || c >= 6);
                    if silent {
                        continue;
                    }
                    let v: f64 = w[c].iter().zip(&s).map(|(a, b)| a * b).sum();
                    let nz = if c % 2 == 0 { noise } else { -noise };
                    buf[i * ch + c] = ((v + nz) * env * 0.8) as f32;
                }
            }
        }
        Kind::Level => {
            for i in 0..n {
                let t = i as f64 / fs;
                let amp = if t < 12.0 { 0.015 } else { 0.25 };
                let s = (2.0 * std::f64::consts::PI * 330.0 * t).sin()
                    + 0.5 * (2.0 * std::f64::consts::PI * 990.0 * t).sin();
                for c in 0..ch {
                    buf[i * ch + c] = (amp * s * if c % 2 == 1 { 0.9 } else { 1.0 }) as f32;
                }
            }
        }
    }
    buf
}

fn arg<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter().rev().find_map(|a| a.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

fn list(args: &[String], key: &str) -> Vec<f64> {
    arg(args, key).map(|v| v.split(',').map(|x| x.parse().unwrap()).collect()).unwrap_or_default()
}

pub fn frames(args: &[String]) -> usize {
    arg(args, "frames").map_or(441, |v| v.parse().unwrap())
}

/// The settings the harness ends up with for these arguments (see harness.cpp's order).
#[allow(clippy::field_reassign_with_default)]
pub fn settings_from(args: &[String]) -> Settings {
    let num = |k: &str, d: f64| arg(args, k).map_or(d, |v| v.parse().unwrap());
    let mut s = Settings::default();
    s.power = num("power", 1.0) != 0.0;
    s.eq = num("eq", 1.0) != 0.0;
    s.num_bands = num("bands", 10.0) as usize;
    s.gains = [0.0; tonelift_dsp::MAX_BANDS];
    s.set_filter_q(num("q", 1.0)); // also resets the band frequencies
    for (f, v) in s.freqs.iter_mut().zip(list(args, "freqs")) {
        *f = clamp_band_freq(v);
    }
    for (g, v) in s.gains.iter_mut().zip(list(args, "gains")).take(s.num_bands) {
        *g = v;
    }
    s.master_gain_db = num("mg", 0.0);
    s.balance_db = num("bal", 0.0);
    s.normalization_db = num("norm", 0.0);
    s.volume_leveling = num("vl", 0.0);
    s.fidelity = num("fid", 0.0);
    s.ambience = num("amb", 0.0);
    s.surround = num("sur", 0.0);
    s.dynamic_boost = num("dyn", 0.0);
    s.bass = num("bass", 0.0);
    s
}

pub fn render(input: &[f32], sig: &Signal, args: &[String]) -> Vec<f32> {
    let mut out = input.to_vec();
    let mut engine = Engine::with_channels(sig.rate as f64, sig.channels, settings_from(args));
    for chunk in out.chunks_mut(frames(args) * sig.channels) {
        engine.process(chunk);
    }
    out
}

pub fn sha(samples: &[f32]) -> String {
    let mut h = Sha256::new();
    for s in samples {
        h.update(s.to_le_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

const EQ: &str = "gains=0,-12,0,0,0,12,0,0,6,0";
const ALL: [&str; 9] = ["gains=0,-12,0,0,0,12,0,0,6,0", "mg=-4", "bal=4", "fid=5", "amb=5", "sur=5", "dyn=5", "bass=5", "vl=2"];

pub fn scenarios() -> Vec<Scenario> {
    let sig = |kind, rate, channels, seconds| Signal { kind, rate, channels, seconds };
    let a = sig(Kind::Music, 44100, 2, 4.0);
    let b = sig(Kind::Level, 44100, 2, 16.0);
    let mut v = Vec::new();
    let mut add = |name: &'static str, signal: Signal, args: &[&str]| {
        v.push(Scenario { name, signal, args: args.iter().map(|s| s.to_string()).collect() });
    };
    let with = |extra: &[&'static str]| -> Vec<&'static str> { ALL.iter().copied().chain(extra.iter().copied()).collect() };

    // FxSound's own scenarios (web/dsp-tutorial/tests/golden/run-golden.js), 44.1 kHz stereo.
    add("neutral", a, &[]);
    add("eq_gains", a, &[EQ]);
    add("eq_gains_q3", a, &[EQ, "q=3"]);
    add("mg_bal_a", a, &["mg=6", "bal=-10"]);
    add("mg_bal_b", a, &["mg=-10", "bal=12"]);
    add("fid5", a, &["fid=5"]);
    add("fid10", a, &["fid=10"]);
    add("amb1", a, &["amb=1"]);
    add("amb2", a, &["amb=2"]);
    add("amb3", a, &["amb=3"]);
    add("amb5", a, &["amb=5"]);
    add("amb10", a, &["amb=10"]);
    add("sur5", a, &["sur=5"]);
    add("sur10", a, &["sur=10"]);
    add("dyn0_hot", a, &["mg=12"]);
    add("dyn3", a, &["dyn=3"]);
    add("dyn5", a, &["dyn=5"]);
    add("dyn10", a, &["dyn=10"]);
    add("bass5", a, &["bass=5"]);
    add("bass10", a, &["bass=10"]);
    add("all", a, &ALL);
    add("eq_off", a, &["eq=0", "mg=6", "fid=5"]);
    add("power_off", a, &["power=0", "mg=6", "fid=5", "vl=2"]);
    add("vl2", b, &["vl=2"]);
    add("vl4", b, &["vl=4"]);
    add("norm_m12", a, &["norm=-12", "mg=6"]);
    add("fractional", a, &["fid=2.5", "amb=6.5", "sur=7.3", "dyn=1.5", "bass=8.8", "q=1.5", "vl=0.5"]);

    // Sample rates, including the reduced internal rate above 48 kHz.
    for (name, rate) in [
        ("rate_16000", 16000), ("rate_22050", 22050), ("rate_32000", 32000), ("rate_48000", 48000),
        ("rate_88200", 88200), ("rate_96000", 96000), ("rate_176400", 176400), ("rate_192000", 192000),
    ] {
        let frames: &'static str = Box::leak(format!("frames={}", rate / 100).into_boxed_str());
        add(name, sig(Kind::Music, rate, 2, 3.0), &with(&[frames]));
    }
    add("rate_96000_odd_buffer", sig(Kind::Music, 96000, 2, 3.0), &with(&["frames=1001"]));
    add("rate_192000_odd_buffer", sig(Kind::Music, 192000, 2, 2.0), &with(&["frames=1023"]));
    add("rate_8000_unsupported", sig(Kind::Music, 8000, 2, 3.0), &with(&["frames=80"]));
    add("vl2_48000", sig(Kind::Level, 48000, 2, 16.0), &["vl=2", "frames=512"]);
    add("frames_512", sig(Kind::Music, 48000, 2, 3.0), &with(&["frames=512"]));
    add("frames_20000", sig(Kind::Music, 48000, 2, 3.0), &with(&["frames=20000"]));

    // Channel layouts.
    let m48 = |ch| sig(Kind::Music, 48000, ch, 3.0);
    add("mono_all", m48(1), &with(&["frames=480"]));
    add("mono_fid10", m48(1), &["fid=10", "frames=480"]);
    add("mono_amb10", m48(1), &["amb=10", "frames=480"]);
    add("mono_sur10", m48(1), &["sur=10", "frames=480"]);
    add("mono_bass10", m48(1), &["bass=10", "frames=480"]);
    add("mono_dyn10", m48(1), &["dyn=10", "mg=6", "frames=480"]);
    add("mono_vl2", sig(Kind::Level, 48000, 1, 16.0), &["vl=2", "frames=480"]);
    add("mono_96000", sig(Kind::Music, 96000, 1, 3.0), &with(&["frames=960"]));
    add("quad_all", m48(4), &with(&["frames=480"]));
    add("ch3_all", m48(3), &with(&["frames=480"]));
    add("surround51_all", m48(6), &with(&["frames=480"]));
    add("surround51_eq", m48(6), &[EQ, "mg=3", "frames=480"]);
    add("surround51_low_bands", m48(6), &["gains=6,-6,9,-9,3,0,0,0,0,0", "bass=5", "frames=480"]);
    add("surround71_bands31", m48(8), &["bands=31", "gains=9,6,-9,3,-3,0,0,0,0,0,0,0,0,0,0,6,0,0,0,0,0,0,0,0,0,0,0,-6,0,0,3", "frames=480"]);
    add("surround51_vl2", sig(Kind::Level, 48000, 6, 16.0), &["vl=2", "frames=480"]);
    add("surround51_sparse", sig(Kind::Sparse, 48000, 6, 3.0), &with(&["frames=480"]));
    add("surround71_all", m48(8), &with(&["frames=480"]));
    add("surround71_sparse", sig(Kind::Sparse, 48000, 8, 3.0), &with(&["frames=480"]));
    add("surround71_96000", sig(Kind::Music, 96000, 8, 2.0), &with(&["frames=960"]));
    add("surround51_power_off", m48(6), &["power=0", "mg=6", "fid=5", "frames=480"]);

    // Band counts and band frequencies.
    let m = sig(Kind::Music, 48000, 2, 3.0);
    add("bands5", m, &["bands=5", "gains=6,-6,3,-3,9", "frames=480"]);
    add("bands15", m, &["bands=15", "gains=3,0,-6,0,6,0,-3,0,9,0,-9,0,3,0,-3", "frames=480"]);
    add("bands20", m, &["bands=20", "gains=0,4,0,-4,0,8,0,-8,0,12,0,-12,0,6,0,-6,0,3,0,-3", "frames=480"]);
    add("bands31", m, &["bands=31", "gains=2,-2,4,-4,6,-6,8,-8,10,-10,12,-12,0,0,3,-3,5,-5,7,-7,9,-9,11,-11,1,-1,2,-2,3,-3,4", "frames=480"]);
    add("bands31_q2_all", m, &["bands=31", "q=2", "gains=2,-2,4,-4,6,-6,8,-8,10,-10,12,-12,0,0,3,-3,5,-5,7,-7,9,-9,11,-11,1,-1,2,-2,3,-3,4", "fid=5", "amb=5", "sur=5", "dyn=5", "bass=5", "frames=480"]);
    add("custom_freqs", m, &["freqs=62.5,115,250,450,630,1250,2700,5300,7500,13000", "gains=0,0,1,2,0,-1,0,-1,-2,0", "q=1.5", "frames=480"]);
    add("custom_freqs_extreme", m, &["freqs=5,30,90,300,900,3000,9000,15000,21000,25000", EQ, "frames=480"]);
    add("bands31_32000", sig(Kind::Music, 32000, 2, 3.0), &["bands=31", "gains=2,-2,4,-4,6,-6,8,-8,10,-10,12,-12,0,0,3,-3,5,-5,7,-7,9,-9,11,-11,1,-1,2,-2,3,-3,4", "frames=320"]);
    v
}
