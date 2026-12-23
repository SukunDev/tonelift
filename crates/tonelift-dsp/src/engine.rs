// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of the engine's top level:
//   dfxpUniversal.cpp     buffers above 16384 frames are processed in 16384-frame pieces
//   dfxpProcess.cpp       supported formats; effects run at half or a quarter of the rate
//                         above 48 kHz (internal_rate_ratio)
//   dfxpProcessReal.cpp   dfxpModifyRealtypeSamples: the EQ stage on every channel, then
//                         the effects chain once per channel group:
//                           front (L R), centre, LFE, rear (BL BR), side (SL SR)
//   dfxpComm.cpp          which effects each group runs
//   Comwave.cpp           decimation before, and sample-and-hold after, the effects chain
//
// Power and the engine's EQ switch:
//   power on,  EQ on : EQ stage, then the effects chain
//   power on,  EQ off: effects chain only (master gain, balance, leveling skipped too)
//   power off, EQ on : master gain only
//   power off, EQ off: nothing

use crate::controls::{EffectParams, Tables};
use crate::eq::{self, BANDS_10, EqStage, MAX_BANDS, MAX_CHANNELS};
use crate::play::Play;

/// Frames the engine processes in one piece (DAW_MAX_BUFFER_SIZE).
pub const MAX_BUFFER_FRAMES: usize = 16384;
/// Lowest and highest sample rates the engine processes; others pass through untouched.
pub const MIN_SAMPLE_RATE: f64 = 16000.0;
pub const MAX_SAMPLE_RATE: f64 = 192000.0;
/// Above this rate the effects chain runs at a reduced internal rate.
const MAX_INTERNAL_SAMPLE_RATE: f64 = 48000.0;

/// Every user-facing control, with FxSound's ranges.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub power: bool,
    /// Engine equalizer switch. The FxSound app never turns it off.
    pub eq: bool,
    /// Equalizer bands in use: one of [`crate::BAND_COUNTS`] (5, 10, 15, 20 or 31).
    pub num_bands: usize,
    /// Band gains in dB, -12..12 in the app (the engine clamps at +-20). Only the first
    /// `num_bands` are used.
    pub gains: [f64; MAX_BANDS],
    /// Band centre frequencies in Hz (10..21000). Presets may move them.
    pub freqs: [f64; MAX_BANDS],
    /// Filter Q multiplier, 1..3.
    pub q_multiplier: f64,
    /// Master gain in dB, -20..20.
    pub master_gain_db: f64,
    /// Balance in dB, -20..20. Positive turns the left channel down.
    pub balance_db: f64,
    /// Normalization target in dB. 0 disables it; the app has no control for it.
    pub normalization_db: f64,
    /// Volume leveling, 0..4.
    pub volume_leveling: f64,
    /// Effect sliders, 0..10.
    pub fidelity: f64,
    pub ambience: f64,
    pub surround: f64,
    pub dynamic_boost: f64,
    pub bass: f64,
}

impl Default for Settings {
    fn default() -> Self {
        let mut freqs = [0.0; MAX_BANDS];
        for (f, b) in freqs.iter_mut().zip(BANDS_10) {
            *f = b as f64;
        }
        Settings {
            power: true,
            eq: true,
            num_bands: 10,
            gains: [0.0; MAX_BANDS],
            freqs,
            q_multiplier: 1.0,
            master_gain_db: 0.0,
            balance_db: 0.0,
            normalization_db: 0.0,
            volume_leveling: 0.0,
            fidelity: 0.0,
            ambience: 0.0,
            surround: 0.0,
            dynamic_boost: 0.0,
            bass: 0.0,
        }
    }
}

impl Settings {
    /// The band gains in use.
    pub fn band_gains(&self) -> &[f64] {
        &self.gains[..self.num_bands]
    }

    /// The band frequencies in use.
    pub fn band_freqs(&self) -> &[f64] {
        &self.freqs[..self.num_bands]
    }

    /// Puts every band back on its default frequency for the current band count.
    pub fn reset_band_freqs(&mut self) {
        if let Some(l) = eq::layout(self.num_bands) {
            for (f, d) in self.freqs.iter_mut().zip(l.freqs) {
                *f = *d as f64;
            }
        }
    }

    /// Changes the band count as GraphicEqSetNumBands does: bands move to the new
    /// layout's default frequencies and the gain curve is carried over by position
    /// (nearest band when shrinking, linear interpolation when growing).
    /// Returns false, changing nothing, if `n` is not one of [`crate::BAND_COUNTS`].
    pub fn set_num_bands(&mut self, n: usize) -> bool {
        if eq::layout(n).is_none() {
            return false;
        }
        let old_n = self.num_bands;
        if old_n == n {
            return true;
        }
        let old = self.gains;
        self.num_bands = n;
        self.reset_band_freqs();
        self.gains = [0.0; MAX_BANDS];
        if old_n >= 1 {
            for i in 1..=n {
                self.gains[i - 1] = if old_n == 1 {
                    old[0]
                } else if n < old_n {
                    let src = 1 + (((i as f64 - 1.0) * (old_n as f64 - 1.0) / (n as f64 - 1.0)) + 0.5) as usize;
                    old[src - 1]
                } else {
                    let src = 1.0f32 + (i - 1) as f32 * (old_n as f32 - 1.0) / (n as f32 - 1.0);
                    let lower = src as usize;
                    let frac = src - lower as f32;
                    if lower < old_n {
                        let (a, b) = (old[lower - 1] as f32, old[lower] as f32);
                        (a + (b - a) * frac) as f64
                    } else {
                        old[lower - 1]
                    }
                };
            }
        }
        true
    }

    /// Sets Filter Q as GraphicEqSetFilterQ does, which also returns every band to its
    /// default frequency (the gains stay).
    pub fn set_filter_q(&mut self, q: f64) {
        self.q_multiplier = q;
        self.reset_band_freqs();
    }
}

/// Live gain readings for meters, updated once per processed buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meters {
    /// Volume Leveling gain at the end of the last buffer (linear).
    pub leveling_gain: f32,
    /// Average Dynamic Boost gain on the front channels during the last buffer (linear).
    pub boost_gain: f32,
}

/// The effects chain of one channel group.
struct Group {
    play: Play,
    params: EffectParams,
    stereo: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Front,
    /// Rear and side pairs: no bass boost.
    Surround,
    /// Centre: no widener, no bass boost.
    Center,
    /// LFE: bass boost only.
    Lfe,
}

/// dfxpCommunicateAllButtons: which effects each group runs.
fn group_params(base: &EffectParams, role: Role) -> EffectParams {
    let mut p = *base;
    match role {
        Role::Front => {}
        Role::Surround => p.bass.on = false,
        Role::Center => {
            p.wide.on = false;
            p.bass.on = false;
        }
        Role::Lfe => {
            p.aural.on = false;
            p.lex.on = false;
            p.wide.on = false;
        }
    }
    p
}

/// Stateful processor for one stream format. Construct it once per stream;
/// [`Engine::set_settings`] and [`Engine::process`] never allocate, so both are safe to
/// call from an audio thread.
pub struct Engine {
    sample_rate: f64,
    channels: usize,
    /// The format is one the engine processes (16-192 kHz, 1-8 channels).
    supported: bool,
    /// Effects run at sample_rate / ratio.
    ratio: usize,
    tables: Tables,
    settings: Settings,
    eq: EqStage,
    front: Group,
    rear: Group,
    side: Group,
    center: Group,
    lfe: Group,
    /// Channel groups laid out one after another, for 4, 6 and 8 channels.
    planar: Vec<f32>,
}

impl Engine {
    /// A stereo engine.
    pub fn new(sample_rate: f64, settings: Settings) -> Self {
        Self::with_channels(sample_rate, 2, settings)
    }

    /// An engine for `channels` interleaved channels. 1 (mono), 2, 4 (quad), 6 (5.1) and
    /// 8 (7.1) are processed, in the usual order: FL FR C LFE BL BR SL SR. Any other count,
    /// or a sample rate outside 16..192 kHz, passes through untouched, as in FxSound.
    pub fn with_channels(sample_rate: f64, channels: usize, settings: Settings) -> Self {
        let supported = (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate)
            && (1..=MAX_CHANNELS).contains(&channels);
        let ratio = if sample_rate <= MAX_INTERNAL_SAMPLE_RATE {
            1
        } else if sample_rate < MAX_SAMPLE_RATE {
            2
        } else {
            4
        };
        let internal_rate = (sample_rate as f32 / ratio as f32) as f64;
        let tables = Tables::new(internal_rate);
        let base = effect_params(&tables, &settings);
        let group = |role: Role, stereo: bool| Group {
            play: Play::new(tables.fs(), tables.lex_roomsize(), tables.maxi_max_delay()),
            params: group_params(&base, role),
            stereo,
        };
        let front = group(Role::Front, channels != 1);
        let rear = group(Role::Surround, true);
        let side = group(Role::Surround, true);
        let center = group(Role::Center, false);
        let lfe = group(Role::Lfe, false);
        let planar = if channels > 2 { vec![0.0; MAX_BUFFER_FRAMES * channels] } else { Vec::new() };
        Engine {
            sample_rate,
            channels,
            supported,
            ratio,
            eq: EqStage::new(sample_rate, &settings),
            tables,
            settings,
            front,
            rear,
            side,
            center,
            lfe,
            planar,
        }
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Applies new settings while keeping every filter, reverb and limiter state, so a
    /// slider move does not click.
    pub fn set_settings(&mut self, settings: Settings) {
        let base = effect_params(&self.tables, &settings);
        self.front.params = group_params(&base, Role::Front);
        self.rear.params = group_params(&base, Role::Surround);
        self.side.params = group_params(&base, Role::Surround);
        self.center.params = group_params(&base, Role::Center);
        self.lfe.params = group_params(&base, Role::Lfe);
        self.eq.update(&settings);
        self.settings = settings;
    }

    /// The Q every EQ band currently uses.
    pub fn eq_q(&self) -> f32 {
        self.eq.q()
    }

    pub fn meters(&self) -> Meters {
        Meters { leveling_gain: self.eq.leveling_gain(), boost_gain: self.front.play.maxi.last_gain() }
    }

    /// Processes interleaved samples in place. Trailing samples that do not make a whole
    /// frame are left untouched.
    ///
    /// Volume Leveling adapts once per call (per 16384 frames for longer buffers), so the
    /// buffer size affects its timing, exactly as it does in FxSound.
    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.supported {
            return;
        }
        let ch = self.channels;
        let whole = buf.len() / ch * ch;
        for chunk in buf[..whole].chunks_mut(MAX_BUFFER_FRAMES * ch) {
            self.process_piece(chunk);
        }
    }

    /// dfxpModifyRealtypeSamples for up to MAX_BUFFER_FRAMES frames.
    fn process_piece(&mut self, buf: &mut [f32]) {
        let ch = self.channels;
        let n = buf.len() / ch;
        let s = &self.settings;
        let eq_channels = ch <= 2 || ch == 6 || ch == 8;
        if s.power {
            if s.eq && eq_channels {
                self.eq.process(buf, ch);
            }
        } else {
            if s.eq && eq_channels {
                self.eq.process_master_gain_only(buf);
            }
            return;
        }

        let ratio = self.ratio;
        match ch {
            1 | 2 => com_process(&mut self.front, buf, ratio),
            4 | 6 | 8 => {
                // Split into groups (front pair, centre, LFE, rear pair, side pair), noting
                // which carry any signal: a silent group is not processed at all.
                let planar = &mut self.planar[..n * ch];
                let mut nonzero = [false; MAX_CHANNELS];
                // (channel, offset in units of n samples) for stereo pairs and mono channels
                let (pairs, monos): (ChannelMap, ChannelMap) = match ch {
                    4 => (&[(0, 0), (2, 2)], &[]),
                    6 => (&[(0, 0), (4, 4)], &[(2, 2), (3, 3)]),
                    _ => (&[(0, 0), (4, 4), (6, 6)], &[(2, 2), (3, 3)]),
                };
                for &(c, off) in pairs {
                    for f in 0..n {
                        let (l, r) = (buf[f * ch + c], buf[f * ch + c + 1]);
                        planar[off * n + 2 * f] = l;
                        planar[off * n + 2 * f + 1] = r;
                        nonzero[c] |= l != 0.0 || r != 0.0;
                    }
                }
                for &(c, off) in monos {
                    for f in 0..n {
                        let v = buf[f * ch + c];
                        planar[off * n + f] = v;
                        nonzero[c] |= v != 0.0;
                    }
                }
                com_process(&mut self.front, &mut planar[..2 * n], ratio);
                if ch == 4 {
                    if nonzero[2] {
                        com_process(&mut self.rear, &mut planar[2 * n..4 * n], ratio);
                    }
                } else {
                    if nonzero[2] {
                        com_process(&mut self.center, &mut planar[2 * n..3 * n], ratio);
                    }
                    if nonzero[3] {
                        com_process(&mut self.lfe, &mut planar[3 * n..4 * n], ratio);
                    }
                    if nonzero[4] {
                        com_process(&mut self.rear, &mut planar[4 * n..6 * n], ratio);
                    }
                    if ch == 8 && nonzero[6] {
                        com_process(&mut self.side, &mut planar[6 * n..8 * n], ratio);
                    }
                }
                for &(c, off) in pairs {
                    for f in 0..n {
                        buf[f * ch + c] = planar[off * n + 2 * f];
                        buf[f * ch + c + 1] = planar[off * n + 2 * f + 1];
                    }
                }
                for &(c, off) in monos {
                    for f in 0..n {
                        buf[f * ch + c] = planar[off * n + f];
                    }
                }
            }
            _ => {} // 3, 5 or 7 channels: the engine has no layout for them
        }
    }
}

type ChannelMap = &'static [(usize, usize)];

/// comProcessWaveBuffer: run a group's effects chain, at a reduced rate if needed.
/// Decimation keeps every ratio-th frame; afterwards each processed frame is held for
/// `ratio` frames, and frames past the last whole step repeat the last processed one.
fn com_process(group: &mut Group, data: &mut [f32], ratio: usize) {
    let w = if group.stereo { 2 } else { 1 };
    let frames = data.len() / w;
    if ratio == 1 {
        group.play.process(data, group.stereo, &group.params);
        return;
    }
    let down = frames / ratio;
    let leftover = frames % ratio;
    if down == 0 {
        // The engine would read before the buffer here; leave such a tiny buffer as is.
        return;
    }
    for i in 0..down {
        for c in 0..w {
            data[i * w + c] = data[i * w * ratio + c];
        }
    }
    group.play.process(&mut data[..down * w], group.stereo, &group.params);
    for i in (0..down).rev() {
        for j in 0..ratio {
            for c in 0..w {
                data[(i * ratio + j) * w + c] = data[i * w + c];
            }
        }
    }
    for i in 0..leftover {
        for c in 0..w {
            data[(down * ratio + i) * w + c] = data[(down * ratio - 1) * w + c];
        }
    }
}

fn effect_params(tables: &Tables, s: &Settings) -> EffectParams {
    tables.effect_params(s.fidelity, s.ambience, s.surround, s.dynamic_boost, s.bass)
}
