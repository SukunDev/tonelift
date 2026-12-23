// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Reader for FxSound's `.fac` preset files (dsp/DfxDspPreset.cpp, getStateInfoFromVals).
//
// The format is plain text, one "value: label" pair per line. What matters:
//   line 3                 preset name
//   "N: Version"           file version (bass boost exists from 3.0)
//   "N: Main k"            effect level as MIDI 0..127: 0 fidelity, 1 surround,
//                          3 ambience, 4 dynamic boost, 5 bass boost
//   "N: Integer[k]"        effect on/off: 0 fidelity, 1 surround, 2 ambience,
//                          3 dynamic boost, 4 bass boost
//   "N: On/Off Flag"       equalizer on/off
//   "F: CF", "G: Boost/Cut"  centre frequency and gain of each EQ band, in order
//
// The app shows an effect as value * 10, where value = MIDI / 127.

use crate::engine::Settings;

/// A preset: a name, the effects it selects and its equalizer curve.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    /// Effects and EQ as stored; `settings.num_bands` is the preset's own band count.
    pub settings: Settings,
}

impl Preset {
    /// Applies the preset onto `current` as FxSound does when one is selected
    /// (DfxDspPrivate::getStateInfoFromVals / getGraphicEqInfoFromVals):
    /// effects and the EQ switch come from the preset; the global controls (master gain,
    /// balance, Filter Q, volume leveling) and the band count stay. If the band counts
    /// match, the preset's gains and frequencies are used; otherwise its gain curve is
    /// resampled onto the current bands and the frequencies stay where they are.
    pub fn apply(&self, current: &Settings) -> Settings {
        let p = &self.settings;
        let mut s = Settings {
            eq: p.eq,
            fidelity: p.fidelity,
            ambience: p.ambience,
            surround: p.surround,
            dynamic_boost: p.dynamic_boost,
            bass: p.bass,
            ..current.clone()
        };
        let (from, to) = (p.num_bands, current.num_bands);
        if from == to {
            s.gains = p.gains;
            s.freqs = p.freqs;
            return s;
        }
        let old = &p.gains;
        for i in 1..=to {
            s.gains[i - 1] = if from < to {
                let src = 1.0f32 + (i - 1) as f32 * (from as f32 - 1.0) / (to as f32 - 1.0);
                let lower = src as usize;
                let frac = src - lower as f32;
                if lower >= 1 && lower < from {
                    let (a, b) = (old[lower - 1] as f32, old[lower] as f32);
                    (a + (b - a) * frac) as f64
                } else {
                    old[from - 1]
                }
            } else {
                let src = 1 + (((i as f64 - 1.0) * (from as f64 - 1.0) / (to as f64 - 1.0)) + 0.5) as usize;
                old[src - 1]
            };
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid .fac preset: {}", self.0)
    }
}

impl std::error::Error for ParseError {}

/// Parses a `.fac` file. Controls the format does not store (master gain, balance,
/// Filter Q, volume leveling) are left at their defaults.
pub fn parse_fac(text: &str) -> Result<Preset, ParseError> {
    let err = |m: &str| ParseError(m.to_string());
    let mut lines = text.lines().map(str::trim);
    let _effect_type = lines.next();
    let _version_line = lines.next();
    let name = lines.next().filter(|l| !l.is_empty()).ok_or_else(|| err("missing name"))?;

    let mut version = 0.0f64;
    let mut main = [0u32; 6];
    let mut on = [false; 5];
    let mut eq_on = true;
    let mut freqs = Vec::new();
    let mut gains = Vec::new();

    for line in text.lines().map(str::trim) {
        let Some((value, label)) = line.split_once(':') else { continue };
        let (value, label) = (value.trim(), label.trim());
        let num = || value.parse::<f64>().map_err(|_| err(&format!("bad number in {line:?}")));
        if label == "Version" {
            version = num()?;
        } else if let Some(k) = label.strip_prefix("Main ") {
            if let Ok(k) = k.parse::<usize>()
                && k < main.len()
            {
                main[k] = num()?.clamp(0.0, 127.0) as u32;
            }
        } else if let Some(k) = label.strip_prefix("Integer[").and_then(|r| r.strip_suffix(']')) {
            if let Ok(k) = k.parse::<usize>()
                && k < on.len()
            {
                on[k] = num()? != 0.0;
            }
        } else if label == "On/Off Flag" {
            eq_on = num()? != 0.0;
        } else if label == "CF" {
            freqs.push(num()?);
        } else if label == "Boost/Cut" {
            gains.push(num()?);
        }
    }

    let level = |main_index: usize, on_index: usize| {
        if on[on_index] { main[main_index] as f64 / 127.0 * 10.0 } else { 0.0 }
    };
    let mut s = Settings {
        eq: eq_on,
        fidelity: level(0, 0),
        surround: level(1, 1),
        ambience: level(3, 2),
        dynamic_boost: level(4, 3),
        bass: if version < 3.0 { 0.0 } else { level(5, 4) },
        ..Settings::default()
    };
    if freqs.len() != gains.len() || freqs.len() > crate::MAX_BANDS {
        return Err(err(&format!(
            "EQ has {} frequencies and {} gains",
            freqs.len(),
            gains.len()
        )));
    }
    if !freqs.is_empty() {
        s.num_bands = freqs.len();
        for i in 0..freqs.len() {
            s.freqs[i] = freqs[i];
            s.gains[i] = gains[i].clamp(-12.0, 12.0);
        }
    }
    Ok(Preset { name: name.to_string(), settings: s })
}

/// FxSound's 12 built-in presets, in the app's order.
pub fn builtin() -> Vec<Preset> {
    const FILES: [&str; 12] = [
        include_str!("../../../presets/01-General.fac"),
        include_str!("../../../presets/02-Music.fac"),
        include_str!("../../../presets/03-Voice.fac"),
        include_str!("../../../presets/04-Volume_Boost.fac"),
        include_str!("../../../presets/05-Gaming.fac"),
        include_str!("../../../presets/06-Classic_Processing.fac"),
        include_str!("../../../presets/07-Light_Processing.fac"),
        include_str!("../../../presets/08-Bass_Boost.fac"),
        include_str!("../../../presets/09-Streaming_Video.fac"),
        include_str!("../../../presets/10-Movies.fac"),
        include_str!("../../../presets/11-TV.fac"),
        include_str!("../../../presets/12-Transcription.fac"),
    ];
    FILES.iter().map(|f| parse_fac(f).expect("built-in preset parses")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slider_to_midi;

    #[test]
    fn builtin_presets_parse_with_expected_names() {
        let names: Vec<_> = builtin().into_iter().map(|p| p.name).collect();
        assert_eq!(names[0], "General");
        assert_eq!(names[1], "Music");
        assert_eq!(names[7], "Bass Boost");
        assert_eq!(names.len(), 12);
    }

    #[test]
    fn general_preset_values() {
        let p = &builtin()[0];
        // Main 0 = 50 (fidelity on), Main 1 = 20 (surround on), ambience off.
        assert_eq!(slider_to_midi(p.settings.fidelity), 50);
        assert_eq!(slider_to_midi(p.settings.surround), 20);
        assert_eq!(p.settings.ambience, 0.0);
        assert_eq!(slider_to_midi(p.settings.dynamic_boost), 60);
        assert_eq!(slider_to_midi(p.settings.bass), 60);
        assert_eq!(p.settings.freqs[1], 115.0);
        assert_eq!(p.settings.gains[3], 2.0);
    }

    #[test]
    fn applying_onto_other_band_counts_resamples_gains() {
        let p = &builtin()[0]; // General: 0 0 1 2 0 -1 0 -1 -2 0
        let mut cur = Settings::default();
        assert!(cur.set_num_bands(5));
        let five = p.apply(&cur);
        assert_eq!(five.band_gains(), &[0.0, 1.0, -1.0, -1.0, 0.0]);
        assert_eq!(five.band_freqs(), &[62.5, 250.0, 1000.0, 4000.0, 16000.0]);
        let ten = p.apply(&Settings::default());
        assert_eq!(ten.band_freqs()[1], 115.0);
    }

    #[test]
    fn midi_round_trips_through_slider_value() {
        for m in 0..=127u32 {
            assert_eq!(slider_to_midi(m as f64 / 127.0 * 10.0), m as usize);
        }
    }
}
