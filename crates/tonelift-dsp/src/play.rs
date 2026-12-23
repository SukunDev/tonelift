// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of web/dsp-tutorial/js/dsp/play.js: the effects chain
// Clarity -> Ambience -> Surround -> Bass Boost -> Dynamic Boost.

use crate::aural::Aural;
use crate::controls::{BassParams, EffectParams};
use crate::lex::Lex;
use crate::maximizer::Maximizer;
use crate::wide;

const BIAS: f32 = 1.0e-30;

#[derive(Default)]
struct BassState {
    w1: f32,
    w2: f32,
    v1: f32,
    v2: f32,
}

pub(crate) struct Play {
    aural: Aural,
    lex: Lex,
    bass: BassState,
    pub maxi: Maximizer,
}

impl Play {
    pub fn new(fs: f32, roomsize: f32, max_delay: usize) -> Self {
        Play {
            aural: Aural::default(),
            lex: Lex::new(fs, roomsize),
            bass: BassState::default(),
            maxi: Maximizer::new(fs, max_delay),
        }
    }

    /// Bass boost: 90 Hz peaking biquad, transposed direct form II with a1 == b1.
    fn bass(&mut self, buf: &mut [f32], stereo: bool, p: &BassParams) {
        let c = &p.coeffs;
        let s = &mut self.bass;
        let ch = if stereo { 2 } else { 1 };
        for frame in buf.chunks_exact_mut(ch) {
            let in1 = frame[0];
            let out1 = s.w1 + (c.b0 * (in1 + BIAS));
            s.w1 = ((in1 - out1) * c.b1) + s.w2;
            s.w2 = (c.b2 * in1) - (c.a2 * out1);
            if stereo {
                let in2 = frame[1];
                let out2 = s.v1 + (c.b0 * (in2 + BIAS));
                s.v1 = ((in2 - out2) * c.b1) + s.v2;
                s.v2 = (c.b2 * in2) - (c.a2 * out2);
                frame[0] = out1;
                frame[1] = out2;
            } else {
                // Mono: out2 is 0, so the summed output is not doubled (Play32, 7/28/09).
                frame[0] = out1 + 0.0f32;
            }
        }
    }

    /// One buffer through the chain: interleaved stereo, or mono when `stereo` is false.
    pub fn process(&mut self, buf: &mut [f32], stereo: bool, p: &EffectParams) {
        if p.aural.on {
            self.aural.process(buf, stereo, &p.aural);
        }
        if p.lex.on {
            self.lex.process(buf, stereo, &p.lex);
        }
        if p.wide.on {
            wide::process(buf, stereo, &p.wide);
        }
        if p.bass.on {
            self.bass(buf, stereo, &p.bass);
        }
        self.maxi.process(buf, stereo, &p.maxi); // always runs: it is also the safety limiter
    }
}
