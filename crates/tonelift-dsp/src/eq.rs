// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of web/dsp-tutorial/js/dsp/sos.js, which ports:
//   ptutil/Filt/FiltCalcBiqd.cpp               filtBW2ANGLE, filtCalcParametric
//   ptutil/DspUtil/GraphicEq/GraphicEqSet.cpp  band layout, Q, gain, balance, leveling setters
//   ptutil/SOS/SosProcess.cpp                  sosProcessBuffer (stereo), normalization,
//                                              applyVolumeLeveling
// In FxSound all of these run inside ONE stage, before the effects.

use crate::engine::Settings;

const PI: f64 = 3.141592653589793238462643;
const SPN: f64 = 1.65436e-24;
const SOS_FLOAT_BIAS: f32 = 1.0e-30;

/// Most bands the equalizer supports (GRAPHIC_EQ_MAX_NUM_BANDS).
pub const MAX_BANDS: usize = 31;
/// Band counts the FxSound app offers.
pub const BAND_COUNTS: [usize; 5] = [5, 10, 15, 20, 31];
/// Most channels the engine processes (DAW_MAX_NUM_CHANNELS).
pub const MAX_CHANNELS: usize = 8;

const GRAPHIC_EQ_MIN_BAND_FREQ: f32 = 10.0;
const GRAPHIC_EQ_MAX_BAND_FREQ: f32 = 21000.0;
const GRAPHIC_EQ_MAX_BOOST_OR_CUT: f64 = 20.0;

/// Centre frequencies of the 10-band layout (k10BandDefaultFreqs).
pub const BANDS_10: [f32; 10] = [
    62.5, 115.734, 214.311, 396.85, 734.867, 1360.79, 2519.84, 4666.12, 8640.48, 16000.0,
];
const BANDS_5: [f32; 5] = [62.5, 250.0, 1000.0, 4000.0, 16000.0];
const BANDS_15: [f32; 15] = [
    25.0, 40.0, 63.0, 100.0, 160.0, 250.0, 400.0, 630.0, 1000.0, 1600.0, 2500.0, 4000.0, 6300.0,
    10000.0, 16000.0,
];
const BANDS_20: [f32; 20] = [
    20.0, 31.5, 40.0, 63.0, 80.0, 125.0, 160.0, 250.0, 315.0, 500.0, 630.0, 1000.0, 1250.0, 2000.0,
    2500.0, 4000.0, 5000.0, 8000.0, 10000.0, 16000.0,
];
const BANDS_31: [f32; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10000.0, 12500.0, 16000.0, 20000.0,
];

/// A band layout (GraphicEqReSetAllBandFreqs): its default centres and the spectrum edges
/// the shared Q is computed from.
pub struct Layout {
    pub freqs: &'static [f32],
    pub min: f32,
    pub max: f32,
}

/// The layout for `num_bands`, which must be one of [`BAND_COUNTS`].
pub fn layout(num_bands: usize) -> Option<Layout> {
    let (freqs, min, max): (&'static [f32], f32, f32) = match num_bands {
        5 => (&BANDS_5, 62.5, 16000.0),
        10 => (&BANDS_10, 62.5, 16000.0),
        15 => (&BANDS_15, 25.0, 16000.0),
        20 => (&BANDS_20, 20.0, 16000.0),
        31 => (&BANDS_31, 20.0, 20000.0),
        _ => return None,
    };
    Some(Layout { freqs, min, max })
}

/// Band frequencies are kept within what the engine accepts (GraphicEqSetBandFreq).
pub fn clamp_band_freq(hz: f64) -> f64 {
    (hz as f32).clamp(GRAPHIC_EQ_MIN_BAND_FREQ, GRAPHIC_EQ_MAX_BAND_FREQ) as f64
}

/// Peaking biquad. The numerator and denominator share b1 (a1 == b1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    pub on: bool,
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a2: f32,
}

impl Biquad {
    pub const OFF: Biquad = Biquad { on: false, b0: 1.0, b1: 0.0, b2: 0.0, a2: 0.0 };
}

fn bw2angle(a: f32, bandwidth: f32) -> f32 {
    let two_pi = (2.0 * PI) as f32;
    let t = ((two_pi * bandwidth) as f64).tan() as f32;
    let a2 = a * a;
    let a4 = a2 * a2;
    let mut d = (2.0 * a2) * t;
    let sn = (1.0 + a4) * t;
    let cs = 1.0 - a4;
    let mag = ((sn * sn) + (cs * cs)).sqrt();
    d /= mag;
    let delta = (sn as f64).atan2(cs as f64) as f32;
    let asnd = (d as f64).asin() as f32;
    let mut theta = 0.5f32 * ((PI as f32 - asnd) - delta);
    let tmp = 0.5f32 * (asnd - delta);
    if tmp > 0.0 && tmp < theta {
        theta = tmp;
    }
    if bandwidth >= 0.5 {
        theta = 0.005;
    }
    theta / two_pi
}

/// filtCalcParametric: peaking boost/cut biquad.
pub(crate) fn calc_parametric(samp_freq: f32, center_freq: f32, boost: f32, q: f32) -> Biquad {
    if boost == 0.0 {
        return Biquad::OFF;
    }
    let mut q = q;
    if center_freq < 60.0 {
        let max_q = ((center_freq - 20.0) * (19.0f32 / 40.0f32)) + 1.0;
        if q > max_q {
            q = max_q;
        }
    }
    let abs_boost = boost.abs();
    if abs_boost < 6.0 {
        let max_q = (abs_boost * ((20.0f32 - 0.2f32) / 6.0f32)) + 0.2f32;
        if q > max_q {
            q = max_q;
        }
    }
    let center = center_freq / samp_freq;
    let bandwidth = center / q;
    let a = ((PI as f32 * (center - 0.25f32)) as f64).tan() as f32;
    let asq = a * a;
    let big_a = 10.0f64.powf((boost / 20.0f32) as f64) as f32;
    let sqrt2 = 2.0f64.sqrt() as f32;
    let big_f = if boost < 6.0 && boost > -6.0 {
        big_a.sqrt()
    } else if big_a > 1.0 {
        big_a / sqrt2
    } else {
        big_a * sqrt2
    };
    let xfmbw = bw2angle(a, bandwidth);
    let c = 1.0f32 / (((2.0 * PI) as f32 * xfmbw) as f64).tan() as f32;
    let f2 = big_f * big_f;
    let tmp = (big_a * big_a) - f2;
    let alphad = if (tmp as f64).abs() <= SPN {
        c
    } else {
        (((c * c) * (f2 - 1.0)) / tmp).sqrt()
    };
    let alphan = big_a * alphad;
    let a2plus1 = 1.0f32 + asq;
    let ma2plus1 = 1.0f32 - asq;
    let b0 = a2plus1 + (alphan * ma2plus1);
    let b1 = 4.0f32 * a;
    let b2 = a2plus1 - (alphan * ma2plus1);
    let a0 = a2plus1 + (alphad * ma2plus1);
    let a2 = a2plus1 - (alphad * ma2plus1);
    let recip = 1.0f32 / a0;
    Biquad { on: true, b0: b0 * recip, b1: b1 * recip, b2: b2 * recip, a2: a2 * recip }
}

/// Q shared by every band, from the layout's edges and the Filter Q control (1..3).
pub(crate) fn band_q(num_bands: usize, q_multiplier: f64) -> f32 {
    let Some(l) = layout(num_bands) else { return 1.0 };
    let r = (l.max as f64 / l.min as f64).powf(1.0 / (num_bands as f64 - 1.0));
    let q = (r.sqrt() / (r - 1.0)) as f32;
    let q = q * q_multiplier as f32;
    if q < 1.0 { 1.0 } else { q }
}

// ---- Volume Leveling constants (SosProcess.cpp) ---------------------------------
mod k {
    pub const CEILING: f32 = 1.0;
    pub const ATTACK_ALPHA: f32 = 0.10;
    pub const RELEASE_ALPHA_FAST: f32 = 0.05;
    pub const RELEASE_ALPHA_SLOW: f32 = 0.02;
    pub const RELEASE_GAP_THRESHOLD: f32 = 0.15;
    pub const PREDICTION_STRENGTH: f32 = 0.35;
    pub const PREDICTION_CLAMP: f32 = 0.15;
    pub const PREDICTION_MISS_RATIO: f32 = 0.35;
    pub const SIDECHAIN_HPF_HZ: f32 = 120.0;
    pub const TONE_LOW_HZ: f32 = 180.0;
    pub const TONE_BODY_HZ: f32 = 1200.0;
    pub const TONE_PRESENCE_HZ: f32 = 4500.0;
    pub const MIN_RATIO_PER_BUFFER: f32 = 0.8912509381337456;
    pub const TONALITY_DB_RANGE: f32 = 7.0;
    pub const TONALITY_SMOOTHING: f32 = 0.08;
    pub const MUFFLED_TARGET_BOOST: f32 = 0.12;
    pub const CLEAR_TARGET_REDUCTION: f32 = 0.18;
    pub const CLEAR_CEILING_REDUCTION: f32 = 0.08;
    pub const HEADROOM_TIME_SECONDS: f32 = 60.0;
    pub const HEADROOM_TARGET_BOOST: f32 = 0.08;
    pub const HEADROOM_TARGET_REDUCTION: f32 = 0.14;
    pub const HEADROOM_COMFORT_THRESHOLD: f32 = 0.18;
    pub const HEADROOM_NEAR_CEILING_THRESHOLD: f32 = 0.985;
    pub const HEADROOM_HIT_THRESHOLD: f32 = 0.002;
    pub const VERY_QUIET_RMS_THRESHOLD: f32 = 0.035;
    pub const QUIET_AUDIBLE_PEAK_THRESHOLD: f32 = 0.0035;
    pub const QUIET_FULL_BOOST_PEAK: f32 = 0.02;
    pub const QUIET_MAX_GAIN: f32 = 10.0;
    pub const QUIET_RELEASE_ALPHA: f32 = 0.18;
    pub const QUIET_ACTIVATION_SECONDS: f32 = 10.0;
    pub const QUIET_ACTIVATION_RAMP_SECONDS: f32 = 2.0;
    pub const QUIET_FLOOR_RELEASE_RMS_THRESHOLD: f32 = 0.06;
    pub const QUIET_FLOOR_RELEASE_ALPHA: f32 = 0.02;
    pub const QUIET_FLOOR_SILENCE_DECAY_ALPHA: f32 = 0.08;
    pub const QUIET_PEAK_BUCKET_SECONDS: f32 = 1.0;
    pub const QUIET_PEAK_TARGET_RATIO: f32 = 0.98;
    pub const QUIET_PEAK_FLOOR_RAISE_TIME_SECONDS: f32 = 6.0;
    pub const PI: f32 = 3.14159265358979323846;
    pub const HISTORY_SIZE: usize = 6;
    pub const PEAK_WINDOW_SIZE: usize = 30;
}

#[inline]
fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    lo.max(v.min(hi))
}

fn one_pole_alpha(cutoff: f32, fs: f32) -> f32 {
    let dt = 1.0f32 / fs;
    let rc = 1.0f32 / ((2.0f32 * k::PI) * cutoff);
    dt / (rc + dt)
}

/// Per-channel state of one section (state1/state2, or state3/state4 for the right channel).
#[derive(Clone, Copy, Default)]
struct SectionState {
    s1: [f32; MAX_CHANNELS],
    s2: [f32; MAX_CHANNELS],
}

struct Leveling {
    gain: f32,
    power_history: [f32; k::HISTORY_SIZE],
    power_sum: f32,
    power_index: usize,
    power_count: usize,
    prev_avg: f32,
    prev_pred: f32,
    alpha_fs: f32,
    sc_alpha: f32,
    low_a: f32,
    body_a: f32,
    pres_a: f32,
    sc_prev_in: [f32; MAX_CHANNELS],
    sc_prev_out: [f32; MAX_CHANNELS],
    tone: [[f32; 3]; MAX_CHANNELS],
    tonality: f32,
    headroom: f32,
    quiet_duration: f32,
    quiet_floor: f32,
    peak_history: [f32; k::PEAK_WINDOW_SIZE],
    peak_index: usize,
    peak_count: usize,
    bucket_max: f32,
    bucket_seconds: f32,
}

impl Leveling {
    fn new() -> Self {
        Leveling {
            gain: 1.0,
            power_history: [0.0; k::HISTORY_SIZE],
            power_sum: 0.0,
            power_index: 0,
            power_count: 0,
            prev_avg: 0.0,
            prev_pred: 0.0,
            alpha_fs: 0.0,
            sc_alpha: 0.0,
            low_a: 0.0,
            body_a: 0.0,
            pres_a: 0.0,
            sc_prev_in: [0.0; MAX_CHANNELS],
            sc_prev_out: [0.0; MAX_CHANNELS],
            tone: [[0.0; 3]; MAX_CHANNELS],
            tonality: 0.0,
            headroom: 0.0,
            quiet_duration: 0.0,
            quiet_floor: 1.0,
            peak_history: [0.0; k::PEAK_WINDOW_SIZE],
            peak_index: 0,
            peak_count: 0,
            bucket_max: 0.0,
            bucket_seconds: 0.0,
        }
    }
}

/// One FxSound graphic-EQ stage (sosHdlType + GraphicEqHdlType state).
pub(crate) struct EqStage {
    fs: f32,
    q: f32,
    num_bands: usize,
    sections: [Biquad; MAX_BANDS],
    state: [SectionState; MAX_BANDS],
    master_gain: f32,
    balance_left: f32,
    balance_right: f32,
    target_rms: f32,
    normalization_gain: f32,
    vl_target_rms: f32,
    vl: Leveling,
}

impl EqStage {
    pub fn new(fs: f64, settings: &Settings) -> Self {
        let mut eq = EqStage {
            fs: fs as f32,
            q: 1.0,
            num_bands: 0,
            sections: [Biquad::OFF; MAX_BANDS],
            state: [SectionState::default(); MAX_BANDS],
            master_gain: 1.0,
            balance_left: 1.0,
            balance_right: 1.0,
            target_rms: 1.0,
            normalization_gain: 1.0,
            vl_target_rms: 0.0,
            vl: Leveling::new(),
        };
        eq.update(settings);
        eq
    }

    /// Recomputes every coefficient from the settings, keeping filter and leveling state.
    pub fn update(&mut self, s: &Settings) {
        self.num_bands = s.num_bands.min(MAX_BANDS);
        let q = band_q(self.num_bands, s.q_multiplier);
        self.q = q;
        for (i, section) in self.sections.iter_mut().enumerate() {
            let g = if i < self.num_bands { s.gains[i] } else { 0.0 };
            let freq = clamp_band_freq(s.freqs[i]) as f32;
            // GraphicEqSetBandBoostCut: 0 dB, or a band at or above Nyquist, is not run.
            *section = if i >= self.num_bands || g == 0.0 || freq * 2.0 >= self.fs {
                Biquad::OFF
            } else {
                let g = g.clamp(-GRAPHIC_EQ_MAX_BOOST_OR_CUT, GRAPHIC_EQ_MAX_BOOST_OR_CUT);
                calc_parametric(self.fs, freq, g as f32, q)
            };
        }
        self.master_gain = db_to_gain(s.master_gain_db as f32);
        let bal = s.balance_db as f32;
        self.balance_left = 1.0;
        self.balance_right = 1.0;
        if bal > 0.0 {
            self.balance_left = db_to_gain(-bal);
        } else if bal < 0.0 {
            self.balance_right = db_to_gain(bal);
        }
        self.target_rms = db_to_gain(s.normalization_db as f32);
        let vl = s.volume_leveling.clamp(0.0, 4.0) as f32;
        self.vl_target_rms = (vl / 4.0) * 0.5;
    }

    pub fn q(&self) -> f32 {
        self.q
    }

    pub fn leveling_gain(&self) -> f32 {
        self.vl.gain
    }

    /// Power off but EQ on: GraphicEqProcess_MasterGainOnly (every channel, no balance).
    pub fn process_master_gain_only(&self, buf: &mut [f32]) {
        for x in buf.iter_mut() {
            *x *= self.master_gain;
        }
    }

    /// GraphicEqProcess for 1, 2, 6 or 8 interleaved channels, in place.
    pub fn process(&mut self, buf: &mut [f32], ch: usize) {
        match ch {
            1 => self.process_mono(buf),
            2 => self.process_stereo(buf),
            6 | 8 => self.process_surround(buf, ch),
            _ => {}
        }
    }

    fn process_mono(&mut self, buf: &mut [f32]) {
        let n = buf.len();
        let mg = self.master_gain;
        for x in buf.iter_mut() {
            let mut in1 = *x;
            let mut out1 = in1;
            for (c, st) in self.sections[..self.num_bands].iter().zip(self.state.iter_mut()) {
                if !c.on {
                    continue;
                }
                out1 = (st.s1[0] + c.b0 * in1) + SOS_FLOAT_BIAS;
                st.s1[0] = ((in1 - out1) * c.b1) + st.s2[0];
                st.s2[0] = (c.b2 * in1) - (c.a2 * out1);
                in1 = out1;
            }
            *x = out1 * mg;
        }
        // Normalization is stereo-only in the engine.
        self.apply_volume_leveling(buf, n, 1, None);
    }

    /// sosProcessBuffer, stereo.
    fn process_stereo(&mut self, buf: &mut [f32]) {
        let n = buf.len() / 2;
        let mg = self.master_gain;
        let (bl, br) = (self.balance_left, self.balance_right);
        let normalize = self.target_rms != 1.0;
        let mut sum_squares = 0.0f32;
        for frame in buf.as_chunks_mut::<2>().0 {
            let (mut in1, mut in2) = (frame[0], frame[1]);
            let (mut out1, mut out2) = (in1, in2);
            for (c, st) in self.sections[..self.num_bands].iter().zip(self.state.iter_mut()) {
                if !c.on {
                    continue;
                }
                out1 = (st.s1[0] + c.b0 * in1) + SOS_FLOAT_BIAS;
                st.s1[0] = ((in1 - out1) * c.b1) + st.s2[0];
                st.s2[0] = (c.b2 * in1) - (c.a2 * out1);
                in1 = out1;
                out2 = (st.s1[1] + c.b0 * in2) + SOS_FLOAT_BIAS;
                st.s1[1] = ((in2 - out2) * c.b1) + st.s2[1];
                st.s2[1] = (c.b2 * in2) - (c.a2 * out2);
                in2 = out2;
            }
            frame[0] = (out1 * mg) * bl;
            frame[1] = (out2 * mg) * br;
            if normalize {
                sum_squares += (frame[0] * frame[0]) + (frame[1] * frame[1]);
            }
        }
        if normalize {
            self.normalize(buf, n, sum_squares);
        }
        self.apply_volume_leveling(buf, n, 2, None);
    }

    /// sosProcessSurroundBuffer: the LFE channel (index 3) gets only the two lowest bands,
    /// every other channel only the bands above them. Master gain only, no balance.
    fn process_surround(&mut self, buf: &mut [f32], ch: usize) {
        let n = buf.len() / ch;
        let mg = self.master_gain;
        let num = self.num_bands;
        for frame in buf.chunks_exact_mut(ch) {
            for (k, x) in frame.iter_mut().enumerate() {
                let (start, end) = if k == 3 { (0, 2.min(num)) } else { (2.min(num), num) };
                let mut input = *x;
                let mut out = input;
                for i in start..end {
                    let c = &self.sections[i];
                    if !c.on {
                        continue;
                    }
                    let st = &mut self.state[i];
                    out = (st.s1[k] + c.b0 * input) + SOS_FLOAT_BIAS;
                    st.s1[k] = ((input - out) * c.b1) + st.s2[k];
                    st.s2[k] = (c.b2 * input) - (c.a2 * out);
                    input = out;
                }
                *x = out * mg;
            }
        }
        self.apply_volume_leveling(buf, n, ch, Some(3));
    }

    /// "NORMALIZATION NEW" block of sosProcessBuffer.
    fn normalize(&mut self, buf: &mut [f32], n: usize, sum_squares: f32) {
        let mut current_rms = (sum_squares / (n * 2) as f32).sqrt();
        if current_rms < 1e-6 {
            current_rms = 1e-6;
        }
        let target_gain = (self.target_rms / current_rms).clamp(0.01, 1.0);
        let diff = (target_gain - self.normalization_gain).abs();
        let smoothing = if target_gain > self.normalization_gain {
            0.0005f32 + (diff * 0.001f32)
        } else {
            1.0
        };
        let smoothing = smoothing.min(0.5);
        self.normalization_gain += (target_gain - self.normalization_gain) * smoothing;
        for x in buf.iter_mut() {
            *x *= self.normalization_gain;
        }
    }

    fn update_quiet_peak_window(&mut self, post_peak: f32, dur: f32) {
        let v = &mut self.vl;
        v.bucket_max = v.bucket_max.max(post_peak);
        v.bucket_seconds += dur;
        while v.bucket_seconds >= k::QUIET_PEAK_BUCKET_SECONDS {
            v.peak_history[v.peak_index] = v.bucket_max;
            v.peak_index = (v.peak_index + 1) % k::PEAK_WINDOW_SIZE;
            if v.peak_count < k::PEAK_WINDOW_SIZE {
                v.peak_count += 1;
            }
            v.bucket_seconds -= k::QUIET_PEAK_BUCKET_SECONDS;
            v.bucket_max = 0.0;
        }
    }

    fn quiet_peak_window_max(&self) -> f32 {
        let v = &self.vl;
        v.peak_history[..v.peak_count].iter().fold(v.bucket_max, |m, &p| m.max(p))
    }

    /// applyVolumeLeveling (SosProcess.cpp): `ch` interleaved channels, optionally
    /// leaving one (the LFE) out of both the analysis and the gain.
    fn apply_volume_leveling(&mut self, buf: &mut [f32], n: usize, ch: usize, excluded: Option<usize>) {
        if self.vl_target_rms <= 0.0 || n == 0 || ch == 0 {
            self.vl.gain = 1.0;
            return;
        }
        let analyzed = ch - usize::from(excluded.is_some_and(|e| e < ch));
        if analyzed == 0 {
            return;
        }
        let fs = if self.fs > 1000.0 { self.fs } else { 48000.0 };
        let v = &mut self.vl;
        if v.alpha_fs != fs {
            let dt = 1.0f32 / fs;
            let rc = 1.0f32 / ((2.0f32 * k::PI) * k::SIDECHAIN_HPF_HZ);
            v.sc_alpha = rc / (rc + dt);
            v.low_a = one_pole_alpha(k::TONE_LOW_HZ, fs);
            v.body_a = one_pole_alpha(k::TONE_BODY_HZ, fs);
            v.pres_a = one_pole_alpha(k::TONE_PRESENCE_HZ, fs);
            v.alpha_fs = fs;
        }

        let (mut sum_squares, mut peak) = (0.0f32, 0.0f32);
        let (mut low, mut body, mut pres, mut air) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for frame in buf.chunks_exact(ch) {
            for (c, &value) in frame.iter().enumerate() {
                if Some(c) == excluded {
                    continue;
                }
                let sc = v.sc_alpha * ((v.sc_prev_out[c] + value) - v.sc_prev_in[c]);
                v.sc_prev_in[c] = value;
                v.sc_prev_out[c] = sc;
                sum_squares += sc * sc;
                let av = sc.abs();
                if av > peak {
                    peak = av;
                }
                let t = &mut v.tone[c];
                t[0] += v.low_a * (value - t[0]);
                t[1] += v.body_a * (value - t[1]);
                t[2] += v.pres_a * (value - t[2]);
                let lb = t[0];
                let bb = t[1] - t[0];
                let pb = t[2] - t[1];
                let ab = value - t[2];
                low += lb * lb;
                body += bb * bb;
                pres += pb * pb;
                air += ab * ab;
            }
        }

        let current_power = sum_squares / (n * analyzed) as f32;
        let current_rms = current_power.sqrt();
        let mut gain_start = v.gain;
        let mut gain_end = gain_start;
        let h_reduce = v.headroom.max(0.0);
        let h_boost = (-v.headroom).max(0.0);
        let mut floor = v.quiet_floor.max(1.0);
        let quiet_before = v.quiet_duration;
        let num = (pres + (air * 0.75f32)) + 1e-12f32;
        let den = ((body * 1.15f32) + (low * 0.85f32)) + 1e-12f32;
        let tonality_db = (10.0 * ((num / den) as f64).log10()) as f32;
        let target_tonality = clamp(tonality_db / k::TONALITY_DB_RANGE, -1.0, 1.0);
        v.tonality = (v.tonality * (1.0 - k::TONALITY_SMOOTHING))
            + (target_tonality * k::TONALITY_SMOOTHING);

        let clear = v.tonality.max(0.0);
        let muffled = (-v.tonality).max(0.0);
        let dur = (n as f64 / fs as f64) as f32;
        let up_auth = clamp((1.0f32 - (h_reduce * 1.5f32)) + (h_boost * 0.25f32), 0.0, 1.0);
        let down_auth = clamp(0.35f32 + (up_auth * 0.65f32), 0.35, 1.0);
        let g_muffled = muffled * up_auth;
        let g_clear = clear * down_auth;
        let eff_target = self.vl_target_rms
            * ((((1.0f32 + (g_muffled * k::MUFFLED_TARGET_BOOST))
                - (g_clear * k::CLEAR_TARGET_REDUCTION))
                + (h_boost * k::HEADROOM_TARGET_BOOST))
                - (h_reduce * k::HEADROOM_TARGET_REDUCTION));
        let ceiling = clamp(
            k::CEILING * (1.0f32 - (g_clear * k::CLEAR_CEILING_REDUCTION)),
            0.92,
            k::CEILING,
        );
        let mut max_gain_cap = (eff_target / 0.125f32).max(floor);

        if v.power_count == k::HISTORY_SIZE {
            v.power_sum -= v.power_history[v.power_index];
        } else {
            v.power_count += 1;
        }
        v.power_history[v.power_index] = current_power;
        v.power_sum += current_power;
        v.power_index = (v.power_index + 1) % k::HISTORY_SIZE;

        let mut averaged = current_rms;
        if v.power_count > 0 {
            averaged = (v.power_sum / v.power_count as f32).sqrt();
        }

        let mut predicted = averaged;
        let mut missed = false;
        if v.prev_avg > 1e-6 {
            let pd = v.prev_pred - v.prev_avg;
            let ad = averaged - v.prev_avg;
            let miss_threshold = (v.prev_avg * 0.01f32).max(1e-5);
            if pd.abs() > miss_threshold {
                let wrong = (pd * ad) < 0.0;
                let overshot = ad.abs() < (pd.abs() * k::PREDICTION_MISS_RATIO);
                if wrong || overshot {
                    missed = true;
                }
            }
        }
        if v.prev_avg > 1e-6 {
            let gradient = averaged - v.prev_avg;
            predicted += gradient * k::PREDICTION_STRENGTH;
            predicted = clamp(
                predicted,
                averaged * (1.0 - k::PREDICTION_CLAMP),
                averaged * (1.0 + k::PREDICTION_CLAMP),
            );
        }
        if missed {
            predicted = averaged;
        }
        predicted = predicted.max(1e-6);
        v.prev_avg = averaged;
        v.prev_pred = predicted;

        if current_rms > 1e-6 {
            let q_activation = clamp(
                (v.quiet_duration - k::QUIET_ACTIVATION_SECONDS) / k::QUIET_ACTIVATION_RAMP_SECONDS,
                0.0,
                1.0,
            );
            let q_rms = clamp(
                (k::VERY_QUIET_RMS_THRESHOLD - predicted) / k::VERY_QUIET_RMS_THRESHOLD,
                0.0,
                1.0,
            );
            let q_peak = clamp(
                (peak - k::QUIET_AUDIBLE_PEAK_THRESHOLD)
                    / (k::QUIET_FULL_BOOST_PEAK - k::QUIET_AUDIBLE_PEAK_THRESHOLD),
                0.0,
                1.0,
            );
            let q_boost = (q_rms * q_peak) * q_activation;
            if q_boost > 0.0 {
                let q_cap = max_gain_cap.max(k::QUIET_MAX_GAIN);
                max_gain_cap += (q_cap - max_gain_cap) * q_boost;
            }
            let mut desired = eff_target / predicted;
            desired = desired.min(max_gain_cap);
            desired = desired.max(floor);
            let mut alpha = k::ATTACK_ALPHA;
            if desired >= v.gain {
                let gap = desired - v.gain;
                let ratio = gap / v.gain.max(1e-6);
                alpha = if ratio > k::RELEASE_GAP_THRESHOLD {
                    k::RELEASE_ALPHA_SLOW
                } else {
                    k::RELEASE_ALPHA_FAST
                };
                alpha *= clamp((1.0f32 + (g_muffled * 0.20f32)) - (g_clear * 0.35f32), 0.55, 1.20);
                alpha = alpha.max(k::QUIET_RELEASE_ALPHA * q_boost);
            }
            gain_end = (v.gain * (1.0f32 - alpha)) + (desired * alpha);
        }

        if gain_end < gain_start {
            let min_end = gain_start * k::MIN_RATIO_PER_BUFFER;
            if gain_end < min_end {
                gain_end = min_end;
            }
        }
        if peak > 1e-6 {
            let safe = ceiling / peak;
            if gain_end > safe {
                gain_end = safe;
            }
            if gain_start > safe {
                gain_start = safe;
            }
        }
        gain_start = clamp(gain_start, 0.0, max_gain_cap);
        gain_end = clamp(gain_end, 0.0, max_gain_cap);
        v.gain = gain_end;

        let (mut post_sum, mut post_peak, mut hits) = (0.0f32, 0.0f32, 0usize);
        for (sm, frame) in buf.chunks_exact_mut(ch).enumerate() {
            let tt = (sm as f64 / n as f64) as f32;
            let g = gain_start + (tt * (gain_end - gain_start));
            for (c, x) in frame.iter_mut().enumerate() {
                if Some(c) == excluded {
                    continue;
                }
                let mut o = *x * g;
                let oa = o.abs();
                post_sum += o * o;
                if oa > post_peak {
                    post_peak = oa;
                }
                if oa >= ceiling * k::HEADROOM_NEAR_CEILING_THRESHOLD {
                    hits += 1;
                }
                if o > ceiling {
                    o = ceiling;
                } else if o < -ceiling {
                    o = -ceiling;
                }
                *x = o;
            }
        }

        let post_rms = (post_sum / (n * analyzed) as f32).sqrt();
        self.update_quiet_peak_window(post_peak, dur);
        let rolling = self.quiet_peak_window_max();
        let v = &mut self.vl;
        if peak > k::QUIET_AUDIBLE_PEAK_THRESHOLD && post_rms < k::VERY_QUIET_RMS_THRESHOLD {
            v.quiet_duration += dur;
        } else {
            v.quiet_duration = 0.0;
        }

        if quiet_before >= k::QUIET_ACTIVATION_SECONDS
            && gain_end > eff_target / 0.125f32
            && gain_end > floor
        {
            floor = gain_end;
        }
        let window_ready = v.peak_count == k::PEAK_WINDOW_SIZE;
        let floor_active = quiet_before >= k::QUIET_ACTIVATION_SECONDS || floor > 1.0;
        let peak_target = ceiling * k::QUIET_PEAK_TARGET_RATIO;
        let headroom_avail =
            rolling > k::QUIET_AUDIBLE_PEAK_THRESHOLD && rolling < peak_target && h_reduce < 0.25;
        if window_ready && floor_active && headroom_avail {
            let desired_floor = clamp(floor * (peak_target / rolling.max(1e-6)), floor, k::QUIET_MAX_GAIN);
            let raise = clamp(dur / k::QUIET_PEAK_FLOOR_RAISE_TIME_SECONDS, 0.0005, 0.05);
            floor = (floor * (1.0f32 - raise)) + (desired_floor * raise);
        }
        if peak <= k::QUIET_AUDIBLE_PEAK_THRESHOLD {
            floor += (1.0f32 - floor) * k::QUIET_FLOOR_SILENCE_DECAY_ALPHA;
        } else if post_rms > k::QUIET_FLOOR_RELEASE_RMS_THRESHOLD {
            floor += (1.0f32 - floor) * k::QUIET_FLOOR_RELEASE_ALPHA;
        }
        if floor < 1.0001 {
            floor = 1.0;
        }
        v.quiet_floor = floor;

        let hit_ratio = hits as f32 / (n * analyzed) as f32;
        let headroom_ratio = clamp((ceiling - post_peak) / ceiling, 0.0, 1.0);
        let mut target_hs = 0.0f32;
        if hit_ratio > k::HEADROOM_HIT_THRESHOLD {
            target_hs = clamp(hit_ratio / 0.02f32, 0.0, 1.0);
        } else if post_peak >= ceiling * k::HEADROOM_NEAR_CEILING_THRESHOLD {
            target_hs = clamp(
                ((post_peak / ceiling) - k::HEADROOM_NEAR_CEILING_THRESHOLD)
                    / (1.0f32 - k::HEADROOM_NEAR_CEILING_THRESHOLD),
                0.0,
                1.0,
            );
        } else if headroom_ratio > k::HEADROOM_COMFORT_THRESHOLD {
            target_hs = -clamp((headroom_ratio - k::HEADROOM_COMFORT_THRESHOLD) / 0.25f32, 0.0, 1.0);
        }
        let h_alpha = clamp(dur / k::HEADROOM_TIME_SECONDS, 0.0005, 0.05);
        v.headroom = (v.headroom * (1.0f32 - h_alpha)) + (target_hs * h_alpha);
    }
}

/// 10^(db/20), with the division in float and the power in double, as the engine does.
fn db_to_gain(db: f32) -> f32 {
    10.0f64.powf((db / 20.0f32) as f64) as f32
}
