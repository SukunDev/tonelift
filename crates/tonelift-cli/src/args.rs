// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Control flags, named and ranged like FxSound's command-line options
// (docs/COMMAND_LINE_OPTIONS.md in the FxSound repository).

use anyhow::{Context, Result, bail};
use clap::Args;
use tonelift_dsp::{BAND_COUNTS, Settings, clamp_band_freq};

#[derive(Args, Debug, Default)]
pub struct ControlArgs {
    /// 0 = off (bypass), 1 = on.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=1))]
    pub power: Option<u8>,
    /// Effect levels 0..10, e.g. "bass:7.5,ambience:4". Names: fidelity|clarity, ambience,
    /// surround, dynamicboost|dynamic_boost, bass|bassboost|bass_boost.
    #[arg(long = "set_effect")]
    pub set_effect: Option<String>,
    /// Number of EQ bands: 5, 10, 15, 20 or 31.
    #[arg(long = "num_bands")]
    pub num_bands: Option<usize>,
    /// EQ band centre frequencies in Hz, e.g. "0:60,1:150". Bands are 0-based.
    #[arg(long = "set_band_freq")]
    pub set_band_freq: Option<String>,
    /// EQ band gains in dB (-12..12), e.g. "0:3,5:-2.5". Bands are 0-based.
    #[arg(long = "set_band_gain")]
    pub set_band_gain: Option<String>,
    /// Master gain in dB, -20..20.
    #[arg(long = "master_gain")]
    pub master_gain: Option<f64>,
    /// Balance in dB, -20..20. Positive turns the left channel down.
    #[arg(long)]
    pub balance: Option<f64>,
    /// EQ filter Q multiplier, 1..3.
    #[arg(long = "filter_q")]
    pub filter_q: Option<f64>,
    /// Volume leveling, 0..4.
    #[arg(long = "volume_leveling")]
    pub volume_leveling: Option<f64>,
}

impl ControlArgs {
    pub fn to_settings(&self) -> Result<Settings> {
        self.apply(Settings::default())
    }

    /// Overrides `base` with whatever flags were given.
    pub fn apply(&self, base: Settings) -> Result<Settings> {
        let mut s = base;
        if let Some(p) = self.power {
            s.power = p == 1;
        }
        // Out-of-range values reset to the default, as FxSound does; steps are rounded.
        if let Some(v) = self.master_gain {
            s.master_gain_db = in_range(v.round(), -20.0, 20.0, 0.0);
        }
        if let Some(v) = self.balance {
            s.balance_db = in_range(v.round(), -20.0, 20.0, 0.0);
        }
        if let Some(n) = self.num_bands
            && !s.set_num_bands(n) {
                bail!("--num_bands must be one of {BAND_COUNTS:?}");
            }
        if let Some(v) = self.filter_q {
            // Like FxSound, this also puts every band back on its default frequency.
            s.set_filter_q(in_range(round_half(v), 1.0, 3.0, 1.0));
        }
        if let Some(list) = &self.set_band_freq {
            for (band, freq) in pairs(list)? {
                let band = band_index(band, s.num_bands)?;
                s.freqs[band] = clamp_band_freq(parse_num(freq)?);
            }
        }
        if let Some(v) = self.volume_leveling {
            s.volume_leveling = in_range(round_half(v), 0.0, 4.0, 0.0);
        }
        if let Some(list) = &self.set_band_gain {
            for (band, gain) in pairs(list)? {
                let band = band_index(band, s.num_bands)?;
                let gain = parse_num(gain)?;
                if !(-12.0..=12.0).contains(&gain) {
                    bail!("band gain {gain} is out of range (-12..12)");
                }
                s.gains[band] = gain;
            }
        }
        if let Some(list) = &self.set_effect {
            for (name, value) in pairs(list)? {
                let value = parse_num(value)?;
                if !(0.0..=10.0).contains(&value) {
                    bail!("effect value {value} is out of range (0..10)");
                }
                let slot = match name.to_ascii_lowercase().as_str() {
                    "fidelity" | "clarity" => &mut s.fidelity,
                    "ambience" => &mut s.ambience,
                    "surround" => &mut s.surround,
                    "dynamicboost" | "dynamic_boost" => &mut s.dynamic_boost,
                    "bass" | "bassboost" | "bass_boost" => &mut s.bass,
                    other => bail!("unknown effect {other:?}"),
                };
                *slot = value;
            }
        }
        Ok(s)
    }
}

fn band_index(text: &str, num_bands: usize) -> Result<usize> {
    let band: usize = text.parse().with_context(|| format!("bad band index {text:?}"))?;
    if band >= num_bands {
        bail!("band {band} is out of range (0..{})", num_bands - 1);
    }
    Ok(band)
}

fn in_range(v: f64, lo: f64, hi: f64, default: f64) -> f64 {
    if (lo..=hi).contains(&v) { v } else { default }
}

fn round_half(v: f64) -> f64 {
    (v * 2.0).round() / 2.0
}

fn parse_num(s: &str) -> Result<f64> {
    s.trim().parse().with_context(|| format!("bad number {s:?}"))
}

fn pairs(list: &str) -> Result<Vec<(&str, &str)>> {
    list.split(',')
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.split_once(':').map(|(a, b)| (a.trim(), b.trim())))
        .collect::<Option<Vec<_>>>()
        .with_context(|| format!("expected name:value pairs, got {list:?}"))
}
