// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of web/dsp-tutorial/js/dsp/controls.js, which ports:
//   ptutil/Qnt/Qntitor.cpp, Qnt2But.cpp, Qntitor2.cpp, QntitoBoostCut.cpp
//   ptutil/Filt/Fil12But.cpp     filtDesign2ndButHighPass, filtDesignSimple1rstLowPass
//   ptutil/dfxp/dfxpComm.cpp     slider -> DSP parameter mapping (MUSIC2 mode)
//   DfxDspPrivate.cpp            setEffectValue (slider 0..10 -> knob 0..1 -> MIDI)

use crate::eq::{Biquad, calc_parametric};

const TWO_PI: f64 = 6.283185307; // pt_defs.h
const MIDI_MAX: usize = 127;
const TABLE_LEN: usize = MIDI_MAX + 1;

type Table = [f32; TABLE_LEN];

fn linear_table(min: f32, max: f32) -> Table {
    let mut t = [0.0f32; TABLE_LEN];
    let scale = ((max as f64 - min as f64) / MIDI_MAX as f64) as f32;
    for (i, v) in t.iter_mut().enumerate() {
        *v = min + scale * i as f32;
    }
    t[MIDI_MAX] = max; // "Hard set endpoint"
    t
}

fn exp_table(min: f32, max: f32) -> Table {
    let mut t = [0.0f32; TABLE_LEN];
    let factor = ((max / min) as f64).powf(1.0 / MIDI_MAX as f64) as f32;
    t[0] = min;
    t[MIDI_MAX] = max;
    for i in 1..MIDI_MAX {
        t[i] = t[i - 1] * factor;
    }
    t
}

/// QNT_RESPONSE_MAXI_BOOST_DSP: piecewise dB grid built with float loops, then dB -> linear.
fn maxi_boost_dsp_table() -> Table {
    let mut t = [0.0f32; TABLE_LEN];
    t[0] = 0.0;
    t[MIDI_MAX] = 30.0;
    let mut index = 0;
    let (s1, s2, s3) = (0.1f32, 0.2f32, 0.5f32);
    let mut v = 0u32;
    loop {
        let tmp = v as f32 * s1;
        if tmp >= 6.0 {
            break;
        }
        t[index] = tmp;
        index += 1;
        v += 1;
    }
    v = 0;
    loop {
        let tmp = (v as f32 * s2) + 6.0;
        if tmp >= 12.0 {
            break;
        }
        t[index] = tmp;
        index += 1;
        v += 1;
    }
    v = 0;
    loop {
        let tmp = (v as f32 * s3) + 12.0;
        if tmp >= 30.0 {
            break;
        }
        t[index] = tmp;
        index += 1;
        v += 1;
    }
    t[126] = t[127];
    for x in t.iter_mut() {
        *x = 10.0f64.powf(*x as f64 / 20.0) as f32;
    }
    t
}

struct HighPass {
    gain: f32,
    a1: f32,
    a0: f32,
}

fn butterworth_high_pass(omega: f32) -> HighPass {
    let omega2 = omega * omega;
    let two_root2_omega = (2.0 * 2.0f64.sqrt()) as f32 * omega;
    let tmp = 1.0f32 / ((4.0 + omega2) + two_root2_omega);
    HighPass {
        gain: 4.0 * tmp,
        a1: (8.0 - (2.0 * omega2)) * tmp,                   // stored already negated
        a0: ((two_root2_omega - 4.0) - omega2) * tmp,       // stored already negated
    }
}

fn simple_lowpass_coeff(omega: f32) -> f32 {
    let cos = (omega as f64).cos() as f32;
    let root = (((cos * cos) - (4.0 * cos)) + 3.0).sqrt();
    (2.0 - cos) - root
}

#[derive(Clone, Copy, Debug)]
pub struct AuralParams {
    pub on: bool,
    pub drive: f32,
    pub odd: f32,
    pub even: f32,
    pub gain: f32,
    pub a1: f32,
    pub a0: f32,
    pub wet: f32,
    pub dry: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct LexParams {
    pub on: bool,
    pub decay: f32,
    pub lat6: f32,
    pub wet: f32,
    pub dry: f32,
    pub roomsize: f32,
    pub bandwidth: f32,
    pub one_minus_bandwidth: f32,
    pub damping: f32,
    pub one_minus_damping: f32,
    pub lat1: f32,
    pub lat3: f32,
    pub lat5: f32,
    pub pre_delay: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct WideParams {
    pub on: bool,
    pub intensity: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct BassParams {
    pub on: bool,
    pub coeffs: Biquad,
}

#[derive(Clone, Copy, Debug)]
pub struct MaxiParams {
    pub gain_boost: f32,
    pub release_beta: f32,
    pub target_level: f32,
    pub max_output: f32,
    pub max_delay: usize,
}

/// Every DSP parameter the effects chain uses, derived from the five sliders.
#[derive(Clone, Copy, Debug)]
pub struct EffectParams {
    pub aural: AuralParams,
    pub lex: LexParams,
    pub wide: WideParams,
    pub bass: BassParams,
    pub maxi: MaxiParams,
}

/// Sample-rate dependent and slider-dependent lookup tables, computed once so that
/// changing a slider in the audio thread never allocates.
pub(crate) struct Tables {
    fs: f32,
    aural: HighPass,
    lex_roomsize: f32,
    lex_bandwidth: f32,
    lex_damping: f32,
    maxi_release_beta: f32,
    maxi_max_delay: usize,
    fidelity: Table,
    ambience: Table,
    surround: Table,
    dynamic_boost: Table,
    bass: [Biquad; TABLE_LEN],
}

impl Tables {
    pub fn new(fs: f64) -> Self {
        let fs = fs as f32;
        let period = 1.0f32 / fs;
        // c_play.h MIDI values
        const AURAL_TUNE: usize = 53;
        const ROOM_SIZE: usize = 64;
        const ROLLOFF: usize = 89;
        const DAMPING: usize = 81;
        const RELEASE_BETA: usize = 85;

        // Aural high-pass tune (MIDI 53 on a 500 Hz .. 10 kHz exponential omega grid)
        let omega_min = ((TWO_PI as f32) * 500.0) * period;
        let omega_max = ((TWO_PI as f32) * 10000.0) * period;
        let factor = ((omega_max / omega_min) as f64).powf(1.0 / MIDI_MAX as f64) as f32;
        let mut omega = omega_min;
        for _ in 1..=AURAL_TUNE {
            omega *= factor;
        }

        // Lex rolloff/damping: 1..20 kHz exponential knob -> one-pole lowpass coefficients
        let knob = exp_table(1.0, 20.0);
        let lowpass_at = |m: usize| {
            let freq = knob[m] * 1.0e3f32;
            simple_lowpass_coeff(((TWO_PI as f32) * freq) * period)
        };

        // Maximizer release: 0.1 .. 100 ms exponential time constant -> exponential beta
        let tc = exp_table(0.1, 100.0)[RELEASE_BETA];
        let beta = (-((1.0f32 / ((tc * 0.001f32) * fs)) as f64)).exp() as f32;

        // dfxp_InitStaticQnts
        let drive_max =
            ((TWO_PI / 4.0 * 1.8 * 2.0 * 0.75) as f32) * 0.8f32; // c_aural.h * FIDELITY scale
        let bass_factor = 15.0f32 / 127.0f32; // DSP_PLY_BASSBOOST 0..15 dB, 90 Hz, Q 2.5
        let mut bass = [Biquad::OFF; TABLE_LEN];
        for (i, b) in bass.iter_mut().enumerate() {
            *b = calc_parametric(fs, 90.0, i as f32 * bass_factor, 2.5);
        }

        Tables {
            fs,
            aural: butterworth_high_pass(omega),
            lex_roomsize: linear_table(0.5, 1.5)[ROOM_SIZE],
            lex_bandwidth: lowpass_at(ROLLOFF),
            lex_damping: lowpass_at(DAMPING),
            maxi_release_beta: beta,
            maxi_max_delay: (fs * 0.00075f32) as usize,
            fidelity: linear_table(0.0, drive_max),
            ambience: exp_table(0.095, 0.95),
            surround: linear_table(0.0, 0.7),
            dynamic_boost: maxi_boost_dsp_table(),
            bass,
        }
    }

    pub fn fs(&self) -> f32 {
        self.fs
    }

    pub fn lex_roomsize(&self) -> f32 {
        self.lex_roomsize
    }

    pub fn maxi_max_delay(&self) -> usize {
        self.maxi_max_delay
    }

    /// dfxpComm.cpp mapping in the default MUSIC2 mode.
    pub fn effect_params(
        &self,
        fidelity: f64,
        ambience: f64,
        surround: f64,
        dynamic_boost: f64,
        bass: f64,
    ) -> EffectParams {
        let m_fid = slider_to_midi(fidelity);
        let m_amb = slider_to_midi(ambience);
        let m_sur = slider_to_midi(surround);
        let m_dyn = slider_to_midi(dynamic_boost);
        let m_bass = slider_to_midi(bass);

        // Ambience (dfxp_CommunicateAmbience + bypass), MUSIC2 warp x0.34
        let pc = (m_amb as f64 * 0.34) as usize;
        let roomsize = self.lex_roomsize;
        let decay = (self.ambience[pc] as f64).powf(roomsize as f64) as f32;
        let lat6 = (decay + 0.15f32).clamp(0.25, 0.5);
        let (wet, dry) = if pc > 40 {
            ((0.21 * 1.3) as f32, (0.69 * 1.3) as f32)
        } else {
            let pcf = pc as f64;
            let wet = ((pcf - 12.0) * (1.0 / (40.0 - 12.0)) * (0.21 * 1.3)) as f32;
            let b = ((40.0 - pcf) * (1.0 / (40.0 - 12.0))) as f32;
            let dry = 0.897f32 + (b * (1.0 - 0.897f64) as f32);
            (wet, dry)
        };
        let ambience_on = ambience != 0.0 && m_amb > 12; // bypass uses the raw MIDI value

        // Dynamic Boost (dfxp_CommunicateDynamicBoost), MUSIC2 warp x1.8, then x0.7
        let mut pc_boost = (1.8f32 * m_dyn as f32) as usize;
        if pc_boost > MIDI_MAX {
            pc_boost = MIDI_MAX;
        }
        if dynamic_boost == 0.0 {
            pc_boost = 0; // button off -> MIDI 0
        }
        let pc_boost = (pc_boost as f32 * 0.7f32) as usize;

        EffectParams {
            aural: AuralParams {
                on: fidelity != 0.0,
                drive: self.fidelity[m_fid],
                odd: 1.5,
                even: 0.0,
                gain: self.aural.gain,
                a1: self.aural.a1,
                a0: self.aural.a0,
                wet: 0.377953,
                dry: 0.622047,
            },
            lex: LexParams {
                on: ambience_on,
                decay,
                lat6,
                wet,
                dry,
                roomsize,
                bandwidth: self.lex_bandwidth,
                one_minus_bandwidth: 1.0 - self.lex_bandwidth,
                damping: self.lex_damping,
                one_minus_damping: 1.0 - self.lex_damping,
                lat1: 0.75,
                lat3: 0.625,
                lat5: 0.70,
                pre_delay: 1,
            },
            wide: WideParams { on: surround != 0.0, intensity: self.surround[m_sur] },
            bass: BassParams { on: bass != 0.0, coeffs: self.bass[m_bass] },
            maxi: MaxiParams {
                gain_boost: self.dynamic_boost[pc_boost],
                release_beta: self.maxi_release_beta,
                target_level: 0.32,
                max_output: 0.966051,
                max_delay: self.maxi_max_delay,
            },
        }
    }
}

/// DfxDspPrivate::setEffectValue -> dfxpSetKnobValue(value/10) -> qntRToICalc.
/// Maps a slider value (0..10) to the engine's 0..127 MIDI scale.
pub fn slider_to_midi(slider: f64) -> usize {
    let knob = slider as f32 / 10.0f32;
    let m = ((knob - 0.0) * 127.0f32) + 0.5f32;
    (m.max(0.0) as usize).min(MIDI_MAX)
}
