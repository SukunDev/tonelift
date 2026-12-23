// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of web/dsp-tutorial/js/dsp/maximizer.js (Dynamic Boost): level-following gain
// boost into a look-ahead peak limiter. Always runs while power is on.

use crate::controls::MaxiParams;

const ENV_BIAS: f32 = 1.0e-24; // MAXI_ENVELOPE_BIAS

struct Channel {
    dly: Vec<f32>,
    ptr: usize,
    max_abs: f32,
    delta: f32,
    env: f32,
    ramp: usize,
}

impl Channel {
    fn new(len: usize) -> Self {
        Channel { dly: vec![0.0; len.max(1)], ptr: 0, max_abs: 0.0, delta: 0.0, env: 0.0, ramp: 0 }
    }

    #[inline]
    fn delay_line(&mut self, value: f32, p: &MaxiParams) -> f32 {
        let out = self.dly[self.ptr];
        self.dly[self.ptr] = value;
        self.ptr += 1;
        if self.ptr >= p.max_delay {
            self.ptr = 0;
        }
        out
    }

    #[inline]
    fn envelope(&mut self, dly_out: f32, new_abs: f32, p: &MaxiParams) -> f32 {
        let steps = (p.max_delay + 1) as f32;
        if self.ramp != 0 {
            let abs_out = dly_out.abs();
            if abs_out > self.env {
                self.env = abs_out;
            }
            if new_abs > self.max_abs {
                self.max_abs = new_abs;
                self.ramp = p.max_delay;
                let tmp = (new_abs - self.env) / steps;
                if tmp > self.delta {
                    self.delta = tmp;
                }
            } else {
                self.ramp -= 1;
            }
            self.env += self.delta;
        } else {
            self.env = (self.env * p.release_beta) + ENV_BIAS;
            let abs_out = dly_out.abs();
            if abs_out > self.env {
                self.env = abs_out;
            }
            if new_abs > self.env {
                self.max_abs = new_abs;
                self.delta = (new_abs - self.env) / steps;
                self.env += self.delta;
                self.ramp = p.max_delay;
            }
        }
        if self.env > p.max_output { (dly_out * p.max_output) / self.env } else { dly_out }
    }
}

pub(crate) struct Maximizer {
    a0: f64,
    filt_gain: f64,
    level: f64,
    left: Channel,
    right: Channel,
    last_gain: f32,
}

impl Maximizer {
    pub fn new(fs: f32, max_delay: usize) -> Self {
        let omega = 6.283185 * 0.1 / fs as f64; // MAXIMIZE_LEVEL_FILT_CUTOFF 0.1 Hz
        let c = omega.cos();
        let root2 = (c * c - 4.0 * c + 3.0).sqrt();
        let d = 2.0 - c - root2;
        Maximizer {
            a0: d as f32 as f64, // (realtype) cast, stored in a double
            filt_gain: (1.0 - d) as f32 as f64,
            level: 0.0,
            left: Channel::new(max_delay),
            right: Channel::new(max_delay),
            last_gain: 1.0,
        }
    }

    /// Average boost gain (linear) applied during the last buffer.
    pub fn last_gain(&self) -> f32 {
        self.last_gain
    }

    pub fn process(&mut self, buf: &mut [f32], stereo: bool, p: &MaxiParams) {
        let ch = if stereo { 2 } else { 1 };
        let mut gain_sum = 0.0f64;
        let n = buf.len() / ch;
        for frame in buf.chunks_exact_mut(ch) {
            let in1 = frame[0];
            let in2 = if stereo { frame[1] } else { in1 };
            let in_sqr = in1 * in1; // left channel only
            self.level = self.level * self.a0 + in_sqr as f64 * self.filt_gain; // double
            let sqrt_level = self.level.sqrt() as f32;
            let result = p.gain_boost * sqrt_level;
            let gb = if result > p.target_level {
                (p.target_level / sqrt_level).max(1.06)
            } else {
                p.gain_boost
            };
            gain_sum += gb as f64;

            let w1 = (gb * p.max_output) * in1;
            let d1 = self.left.delay_line(w1, p);
            let out1 = self.left.envelope(d1, w1.abs(), p);

            if stereo {
                let w2 = (gb * p.max_output) * in2;
                let d2 = self.right.delay_line(w2, p);
                let out2 = self.right.envelope(d2, w2.abs(), p);
                // kerWetDry(wet 1, dry 0)
                frame[0] = (out1 * 1.0f32) + (0.0f32 * in1);
                frame[1] = (out2 * 1.0f32) + (0.0f32 * in2);
            } else {
                let o1 = (out1 * 1.0f32) + (0.0f32 * in1);
                let o2 = (0.0f32 * 1.0f32) + (0.0f32 * 0.0f32);
                frame[0] = o1 + o2;
            }
        }
        if n > 0 {
            self.last_gain = (gain_sum / n as f64) as f32;
        }
    }
}
