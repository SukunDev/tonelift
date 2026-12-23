// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of web/dsp-tutorial/js/dsp/aural.js (Clarity / "Fidelity" exciter): high-pass a
// copy of the signal, push it through a sine waveshaper and mix it back in.

use crate::controls::AuralParams;

const BIAS: f32 = 1.0e-30;

#[derive(Default)]
struct Channel {
    out1: f32,
    out2: f32,
    in1: f32,
    in2: f32,
}

impl Channel {
    /// The exciter's output for one channel, before the wet/dry mix.
    #[inline]
    fn excite(&mut self, x: f32, p: &AuralParams) -> f32 {
        let mut h = (self.out1 * p.a1) + (self.out2 * p.a0);
        self.out2 = self.out1;
        h += (((x + BIAS) - (2.0 * self.in1)) + self.in2) * p.gain;
        self.out1 = h;
        self.in2 = self.in1;
        self.in1 = x;
        h *= p.drive;
        let odd = (h as f64).sin() as f32;
        let even = if h > 0.0 { h } else { 0.0 };
        x + ((p.even * even) + (p.odd * odd))
    }

    #[inline]
    fn tick(&mut self, x: f32, p: &AuralParams) -> f32 {
        let out = self.excite(x, p);
        (out * p.wet) + (p.dry * x) // kerWetDry
    }
}

#[derive(Default)]
pub(crate) struct Aural {
    left: Channel,
    right: Channel,
}

impl Aural {
    pub fn process(&mut self, buf: &mut [f32], stereo: bool, p: &AuralParams) {
        if stereo {
            for frame in buf.as_chunks_mut::<2>().0 {
                frame[0] = self.left.tick(frame[0], p);
                frame[1] = self.right.tick(frame[1], p);
            }
        } else {
            // Mono: only the left channel runs; the right output stays 0 and its dry input
            // is zeroed before the two outputs are summed.
            for x in buf.iter_mut() {
                let out1 = (self.left.excite(*x, p) * p.wet) + (p.dry * *x);
                let out2 = (0.0f32 * p.wet) + (p.dry * 0.0f32);
                *x = out1 + out2;
            }
        }
    }
}
