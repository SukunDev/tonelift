// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The wire protocol between Tonelift's daemon and its clients (the TUI, the CLI, status bars).
//
// Newline-delimited JSON over a Unix stream socket: each request is one line, and the
// daemon answers it with one line, in order. For example:
//
//   -> {"cmd":"power","on":false}
//   <- {"ok":{"type":"done","revision":7}}
//   -> {"cmd":"load_preset","name":"Nope"}
//   <- {"error":"no preset named \"Nope\""}
//
// `Sound` is also the format of the settings and preset files, so it is written to be
// readable: only the bands in use, effects by name.

use tonelift_dsp::{BAND_COUNTS, Settings, clamp_band_freq, layout};

/// Band frequency range, Hz.
const MIN_FREQ: f64 = 10.0;
const MAX_FREQ: f64 = 21000.0;
use serde::{Deserialize, Serialize};

/// Bumped whenever a request or reply changes incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;

/// Effect levels, 0..10 as the sliders show them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    pub clarity: f64,
    pub ambience: f64,
    pub surround: f64,
    pub dynamic_boost: f64,
    pub bass: f64,
}

/// The equalizer: `bands` bands, with a gain and centre frequency each.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    /// The preset's EQ switch, kept for fidelity with FxSound's presets.
    pub on: bool,
    /// 5, 10, 15, 20 or 31.
    pub bands: usize,
    /// Filter Q multiplier, 1..3.
    pub filter_q: f64,
    /// dB, -12..12, one per band. Missing bands are 0.
    pub gains: Vec<f64>,
    /// Hz, one per band. Missing bands sit on their default frequency.
    pub freqs: Vec<f64>,
}

/// Every control of the engine (what the TUI shows).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    /// dB, -20..20.
    pub master_gain: f64,
    /// dB, -20..20. Positive turns the left channel down.
    pub balance: f64,
    /// 0..4.
    pub volume_leveling: f64,
    pub effects: Effects,
    pub eq: Equalizer,
}

impl Default for Effects {
    fn default() -> Self {
        Sound::from(&Settings::default()).effects
    }
}

impl Default for Equalizer {
    fn default() -> Self {
        Sound::from(&Settings::default()).eq
    }
}

impl Default for Sound {
    fn default() -> Self {
        Sound::from(&Settings::default())
    }
}

impl From<&Settings> for Sound {
    fn from(s: &Settings) -> Self {
        Sound {
            master_gain: s.master_gain_db,
            balance: s.balance_db,
            volume_leveling: s.volume_leveling,
            effects: Effects {
                clarity: s.fidelity,
                ambience: s.ambience,
                surround: s.surround,
                dynamic_boost: s.dynamic_boost,
                bass: s.bass,
            },
            eq: Equalizer {
                on: s.eq,
                bands: s.num_bands,
                filter_q: s.q_multiplier,
                gains: s.band_gains().to_vec(),
                freqs: s.band_freqs().to_vec(),
            },
        }
    }
}

impl Sound {
    /// Engine settings, with every value checked and brought into its range. The bands
    /// past `eq.bands` come out exactly as in a preset read from a .fac file, so two
    /// settings that sound the same compare equal.
    pub fn to_settings(&self) -> Result<Settings, String> {
        let eq = &self.eq;
        if !BAND_COUNTS.contains(&eq.bands) {
            return Err(format!("eq.bands must be one of {BAND_COUNTS:?}, not {}", eq.bands));
        }
        if eq.gains.len() > eq.bands || eq.freqs.len() > eq.bands {
            return Err(format!("more gains or frequencies than the {} bands", eq.bands));
        }
        let numbers = [self.master_gain, self.balance, self.volume_leveling, eq.filter_q]
            .into_iter()
            .chain([self.effects.clarity, self.effects.ambience, self.effects.surround])
            .chain([self.effects.dynamic_boost, self.effects.bass])
            .chain(eq.gains.iter().copied())
            .chain(eq.freqs.iter().copied());
        if numbers.into_iter().any(|v| !v.is_finite()) {
            return Err("settings contain a value that is not a number".into());
        }

        let mut s = Settings { num_bands: eq.bands, ..Settings::default() };
        let defaults = layout(eq.bands).expect("checked above").freqs;
        for (i, d) in defaults.iter().enumerate() {
            s.freqs[i] = eq.freqs.get(i).map_or(*d as f64, |&f| {
                // Keep in-range values exactly (presets store them as written).
                if (MIN_FREQ..=MAX_FREQ).contains(&f) { f } else { clamp_band_freq(f) }
            });
            s.gains[i] = eq.gains.get(i).map_or(0.0, |g| g.clamp(-12.0, 12.0));
        }
        s.eq = eq.on;
        s.q_multiplier = eq.filter_q.clamp(1.0, 3.0);
        s.master_gain_db = self.master_gain.clamp(-20.0, 20.0);
        s.balance_db = self.balance.clamp(-20.0, 20.0);
        s.volume_leveling = self.volume_leveling.clamp(0.0, 4.0);
        let fx = |v: f64| v.clamp(0.0, 10.0);
        s.fidelity = fx(self.effects.clarity);
        s.ambience = fx(self.effects.ambience);
        s.surround = fx(self.effects.surround);
        s.dynamic_boost = fx(self.effects.dynamic_boost);
        s.bass = fx(self.effects.bass);
        Ok(s)
    }
}

/// The two settings would sound the same (only the bands in use count). Differences far
/// below what any control can set are rounding, not a change.
pub fn same_sound(a: &Settings, b: &Settings) -> bool {
    let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let all_same = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(*a, *b));
    let controls = |s: &Settings| {
        [
            s.master_gain_db,
            s.balance_db,
            s.volume_leveling,
            s.fidelity,
            s.ambience,
            s.surround,
            s.dynamic_boost,
            s.bass,
            s.q_multiplier,
        ]
    };
    a.eq == b.eq
        && all_same(&controls(a), &controls(b))
        && all_same(a.band_gains(), b.band_gains())
        && all_same(a.band_freqs(), b.band_freqs())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// Protocol version and the daemon's pid.
    Hello,
    /// Everything a status display needs, cheap enough to ask 30 times a second.
    Status,
    /// The user's settings, for a client that edits them.
    Get,
    /// Replaces every engine control; `preset` names the preset they started from.
    Set {
        sound: Sound,
        #[serde(default)]
        preset: Option<String>,
    },
    /// Routes system audio through Tonelift (on) or straight to the device (off).
    Power { on: bool },
    /// A/B compare: on passes audio through untouched.
    Bypass { on: bool },
    /// Plays Tonelift's output on this sink.
    Output { sink: String },
    /// Forces the sink's channel count (2, 4, 6 or 8); null follows the output device.
    Channels { channels: Option<usize> },
    /// Output devices Tonelift can play to.
    Devices,
    /// `bands` spectrum levels of Tonelift's output, 0..1, log-spaced from 30 Hz to 18 kHz.
    Spectrum { bands: usize },
    /// Built-in presets, then the user's.
    Presets,
    /// Applies a preset's effects and EQ, as FxSound does.
    LoadPreset { name: String },
    /// Saves the current effects and EQ as a user preset. Another user preset of that
    /// name is only replaced with `overwrite`; the preset currently loaded is updated
    /// either way.
    SavePreset {
        name: String,
        #[serde(default)]
        overwrite: bool,
    },
    DeletePreset { name: String },
    /// Shuts the daemon down: audio goes back to the device.
    Stop,
    /// Turns this connection into a stream of `Summary` replies: the current one at once,
    /// then one each time any of it changes (from any client). Nothing is sent while
    /// nothing changes. The connection takes no further requests; close it to stop.
    Subscribe,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // short-lived, only ever serialized
pub enum Response {
    Ok(Reply),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// The request was carried out; `revision` is the state's new revision.
    Done { revision: u64 },
    Hello { version: u32, pid: u32 },
    Status(Status),
    State(State),
    Devices { devices: Vec<Device> },
    Spectrum { levels: Vec<f32> },
    Presets { presets: Vec<PresetInfo> },
    Summary(Summary),
}

/// What a status bar shows. Unlike `Status` it holds no meters, so it only changes when
/// something a person would notice changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub pid: u32,
    /// System audio goes through Tonelift.
    pub power: bool,
    /// A/B compare is on: the effects are off.
    pub bypass: bool,
    /// Tonelift is in the system's audio path as a smart filter (false with --no_route).
    pub route: bool,
    pub preset: String,
    pub modified: bool,
    /// Sink name of the device Tonelift plays to.
    pub output: String,
    pub output_description: String,
    /// The description without the prefix every device shares ("Headphones").
    pub output_short: String,
    /// "stereo", "quad", "5.1" or "7.1".
    pub layout: String,
    pub channels: usize,
    pub forced_channels: Option<usize>,
    /// Both of Tonelift's streams are running.
    pub streaming: bool,
    pub error: Option<String>,
    /// The daemon runs as the systemd user service.
    pub systemd: bool,
}

/// What the user controls. `revision` goes up whenever any of it changes, from any client.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub revision: u64,
    pub sound: Sound,
    pub preset: String,
    pub power: bool,
    pub bypass: bool,
    /// The device Tonelift plays to.
    pub output: String,
    /// Forced sink channel count; None follows the device.
    pub channels: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub pid: u32,
    pub uptime_secs: u64,
    pub revision: u64,
    pub power: bool,
    pub bypass: bool,
    pub preset: String,
    /// The effects or EQ differ from the preset.
    pub modified: bool,
    pub output: String,
    pub output_description: String,
    #[serde(default)]
    pub output_short: String,
    /// Whether Tonelift is in the system's audio path as a smart filter (off with
    /// --no_route).
    pub route: bool,
    /// "stereo", "quad", "5.1" or "7.1".
    pub layout: String,
    /// Channel labels in the sink's order ("L", "R", "C", "Sub", ...).
    pub labels: Vec<String>,
    pub forced_channels: Option<usize>,
    pub rate: u32,
    /// Frames in the most recent buffer.
    pub quantum: u32,
    pub streaming: bool,
    /// Output peak per channel, linear.
    pub peaks: Vec<f32>,
    pub leveling_gain: f32,
    pub boost_gain: f32,
    pub underruns: u64,
    pub overruns: u64,
    pub error: Option<String>,
    /// The daemon runs as the systemd user service.
    #[serde(default)]
    pub systemd: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub description: String,
    /// The description without the prefix every device shares ("HDMI 1").
    pub short_name: String,
    /// The layout Tonelift's sink takes on this device ("stereo", "5.1", ...).
    pub layout: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PresetInfo {
    pub name: String,
    pub builtin: bool,
    pub sound: Sound,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_round_trips_every_builtin_preset() {
        for p in tonelift_dsp::preset::builtin() {
            let back = Sound::from(&p.settings).to_settings().unwrap();
            assert_eq!(back, p.settings, "{}", p.name);
        }
    }

    /// Every built-in preset on every band count, as a client applies them.
    fn applied_presets() -> Vec<(String, Settings)> {
        let mut all = Vec::new();
        for bands in BAND_COUNTS {
            let mut current = Settings::default();
            current.set_num_bands(bands);
            for p in tonelift_dsp::preset::builtin() {
                all.push((format!("{} on {bands} bands", p.name), p.apply(&current)));
            }
        }
        all
    }

    #[test]
    fn sound_survives_the_wire_and_the_settings_file_exactly() {
        for (name, settings) in applied_presets() {
            let sound = Sound::from(&settings);
            let json = serde_json::to_string(&sound).unwrap();
            assert_eq!(serde_json::from_str::<Sound>(&json).unwrap(), sound, "{name}, JSON");
            let toml = toml::to_string(&sound).unwrap();
            assert_eq!(toml::from_str::<Sound>(&toml).unwrap(), sound, "{name}, TOML");
        }
    }

    #[test]
    fn rounding_in_the_last_digit_is_the_same_sound() {
        // Settings files written before JSON kept numbers exactly hold such values.
        for (name, settings) in applied_presets() {
            let mut off = settings.clone();
            for g in &mut off.gains[..settings.num_bands] {
                *g = g.next_up();
            }
            off.bass = off.bass.next_up();
            assert!(same_sound(&settings, &off), "{name}");
            // The smallest step a person can make is a change.
            off.gains[2] += 0.01;
            assert!(!same_sound(&settings, &off), "{name}");
        }
        let ten = Settings::default();
        let mut five = ten.clone();
        five.set_num_bands(5);
        assert!(!same_sound(&ten, &five));
    }

    #[test]
    fn sound_is_validated() {
        let mut s = Sound::default();
        s.eq.bands = 7;
        assert!(s.to_settings().is_err());
        let mut s = Sound::default();
        s.effects.bass = f64::NAN;
        assert!(s.to_settings().is_err());
        let mut s = Sound::default();
        s.effects.bass = 50.0;
        s.eq.gains = vec![30.0];
        s.eq.freqs = vec![1.0];
        let t = s.to_settings().unwrap();
        assert_eq!((t.bass, t.gains[0], t.freqs[0], t.gains[1]), (10.0, 12.0, 10.0, 0.0));
    }

    #[test]
    fn wire_format() {
        let r: Request = serde_json::from_str(r#"{"cmd":"power","on":false}"#).unwrap();
        assert_eq!(r, Request::Power { on: false });
        let r: Request = serde_json::from_str(r#"{"cmd":"set","sound":{"effects":{"bass":3}}}"#).unwrap();
        let Request::Set { sound, preset: None } = r else { panic!() };
        assert_eq!(sound.effects.bass, 3.0);
        let ok = serde_json::to_string(&Response::Ok(Reply::Done { revision: 7 })).unwrap();
        assert_eq!(ok, r#"{"ok":{"type":"done","revision":7}}"#);
        let err = serde_json::to_string(&Response::Error("no".into())).unwrap();
        assert_eq!(err, r#"{"error":"no"}"#);
    }
}
