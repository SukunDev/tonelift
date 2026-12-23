// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of web/dsp-tutorial/js/dsp/lex.js (Ambience): plate reverb from
// dsp/ptechDsp/Lex/Lex32/Lex32.c, DFX build (modulation oscillator compiled out, so
// lattices 5 and 7 use fixed delays).
//
// Every delay line lives in ONE circular buffer walked by ONE pointer: per sample the
// pointer advances by each segment's length in turn.

use crate::controls::LexParams;

const DENORM_BIAS: f32 = 1.0e-36; // boardrv1.h DSP_DENORM_BIAS

// c_lex.h lengths in seconds (double constants)
const PRE: f64 = 100.0 / 1000.0;
const LAT1: f64 = 4.77 / 1000.0;
const LAT2: f64 = 3.595 / 1000.0;
const LAT3: f64 = 12.73 / 1000.0;
const LAT4: f64 = 9.31 / 1000.0;
const LAT5: f64 = 22.6 / 1000.0;
const MOD: f64 = 2.0 / 1000.0;
const D1: [f64; 4] = [10.1 / 1000.0, 66.9 / 1000.0, 121.9 / 1000.0, 149.6 / 1000.0];
const LAT6: [f64; 3] = [6.28 / 1000.0, 41.26 / 1000.0, 60.5 / 1000.0];
const D2: [f64; 3] = [35.8 / 1000.0, 89.8 / 1000.0, 125.0 / 1000.0];
const LAT7: f64 = 30.5 / 1000.0;
const D3: [f64; 4] = [10.1 / 1000.0, 70.9 / 1000.0, 99.9 / 1000.0, 141.7 / 1000.0];
const LAT8: [f64; 3] = [11.25 / 1000.0, 64.3 / 1000.0, 89.2 / 1000.0];
const D4: [f64; 3] = [4.065 / 1000.0, 67.1 / 1000.0, 106.3 / 1000.0];

pub(crate) struct Lex {
    pre: usize,
    lat1: usize,
    lat2: usize,
    lat3: usize,
    lat4: usize,
    lat5: usize,
    lat5max: usize,
    d1: [usize; 4],
    lat6t1: usize,
    lat6t2: usize,
    lat6: usize,
    d2: [usize; 3],
    lat7: usize,
    lat7max: usize,
    d3: [usize; 4],
    lat8t1: usize,
    lat8t2: usize,
    lat8: usize,
    d4: [usize; 3],
    mem: Vec<f32>,
    ptr: usize,
    bw: f32,
    damp1: f32,
    damp2: f32,
    d4out: f32,
}

impl Lex {
    pub fn new(fs: f32, roomsize: f32) -> Self {
        let flt = |sec: f64| (fs * sec as f32) as usize; // float * float
        let r = (roomsize * fs) as f64;
        let dbl = |sec: f64| (sec * r) as usize; // double * float
        let pre = flt(PRE);
        let lat5 = dbl(LAT5);
        let lat5max = lat5 + flt(MOD) + 1;
        let lat7 = dbl(LAT7);
        let lat7max = lat7 + flt(MOD) + 1;
        let d1 = D1.map(dbl);
        let d2 = D2.map(dbl);
        let d3 = D3.map(dbl);
        let d4 = D4.map(dbl);
        let lat6 = dbl(LAT6[2]);
        let lat8 = dbl(LAT8[2]);
        let (lat1, lat2, lat3, lat4) = (flt(LAT1), flt(LAT2), flt(LAT3), flt(LAT4));
        let len = pre + lat1 + lat2 + lat3 + lat4 + lat5max + d1[3] + lat6 + d2[2] + lat7max
            + d3[3] + lat8 + d4[2];
        Lex {
            pre,
            lat1,
            lat2,
            lat3,
            lat4,
            lat5,
            lat5max,
            d1,
            lat6t1: dbl(LAT6[0]),
            lat6t2: dbl(LAT6[1]),
            lat6,
            d2,
            lat7,
            lat7max,
            d3,
            lat8t1: dbl(LAT8[0]),
            lat8t2: dbl(LAT8[1]),
            lat8,
            d4,
            mem: vec![0.0; len],
            ptr: 0,
            bw: 0.0,
            damp1: 0.0,
            damp2: 0.0,
            d4out: 0.0,
        }
    }

    #[inline]
    fn adv(&mut self, step: usize) {
        self.ptr += step;
        if self.ptr >= self.mem.len() {
            self.ptr -= self.mem.len();
        }
    }

    #[inline]
    fn tap(&self, back: usize) -> f32 {
        let q = if self.ptr >= back { self.ptr - back } else { self.ptr + self.mem.len() - back };
        self.mem[q]
    }

    /// Writes `value` at the pointer and returns what was there.
    #[inline]
    fn swap(&mut self, value: f32) -> f32 {
        std::mem::replace(&mut self.mem[self.ptr], value)
    }

    pub fn process(&mut self, buf: &mut [f32], stereo: bool, p: &LexParams) {
        let ch = if stereo { 2 } else { 1 };
        for frame in buf.chunks_exact_mut(ch) {
            let in1 = frame[0] + DENORM_BIAS;
            let mut in2 = if stereo { frame[1] } else { frame[0] } + DENORM_BIAS;
            let (mut ta, mut tb, mut t1, mut t2, mut t3, mut t4);
            let (mut din, mut dout);

            // pre-delay
            self.adv(self.pre + 1);
            tb = self.tap(p.pre_delay);
            let mut next = self.swap(in1 + in2);

            // bandwidth lowpass
            ta = (tb * p.one_minus_bandwidth) + (p.bandwidth * self.bw);
            self.bw = ta;

            self.adv(self.lat1);
            dout = next;
            din = ta - (p.lat1 * dout);
            next = self.swap(din);
            tb = dout + (p.lat1 * din);

            self.adv(self.lat2);
            dout = next;
            din = tb - (p.lat1 * dout);
            next = self.swap(din);
            ta = dout + (p.lat1 * din);

            self.adv(self.lat3);
            dout = next;
            din = ta - (p.lat3 * dout);
            next = self.swap(din);
            tb = dout + (p.lat3 * din);

            self.adv(self.lat4);
            dout = next;
            din = tb - (p.lat3 * dout);
            self.mem[self.ptr] = din;
            let ido = dout + (p.lat3 * din);

            // Lattice 5 (decay diffuser, fixed delay in the DFX build)
            tb = ido + (p.decay * self.d4out);
            self.adv(self.lat5max);
            dout = self.tap(self.lat5);
            din = tb + (p.lat5 * dout);
            next = self.swap(din);
            ta = dout - (p.lat5 * din);

            // D1: 4 taps
            self.adv(self.d1[3]);
            t4 = next;
            next = self.swap(ta);
            t1 = self.tap(self.d1[0]);
            t2 = self.tap(self.d1[1]);
            t3 = self.tap(self.d1[2]);
            let mut out1 = -t2;
            let mut out2 = t1 + t3;

            // damping lowpass
            ta = (t4 * p.one_minus_damping) + (p.damping * self.damp1);
            self.damp1 = ta;
            ta *= p.decay;

            // Lattice 6 (tapped)
            self.adv(self.lat6);
            dout = next;
            din = ta - (p.lat6 * dout);
            next = self.swap(din);
            tb = dout + (p.lat6 * din);
            t1 = self.tap(self.lat6t1);
            t2 = self.tap(self.lat6t2);
            out1 -= t1;
            out2 -= t2;

            // D2: 3 taps (does not fetch next_out)
            self.adv(self.d2[2]);
            t3 = next;
            self.mem[self.ptr] = tb;
            t1 = self.tap(self.d2[0]);
            t2 = self.tap(self.d2[1]);
            out1 -= t1;
            out2 += t2;

            // Lattice 7
            tb = ido + (p.decay * t3);
            self.adv(self.lat7max);
            dout = self.tap(self.lat7);
            din = tb + (p.lat5 * dout);
            next = self.swap(din);
            ta = dout - (p.lat5 * din);

            // D3: 4 taps
            self.adv(self.d3[3]);
            t4 = next;
            next = self.swap(ta);
            t1 = self.tap(self.d3[0]);
            t2 = self.tap(self.d3[1]);
            t3 = self.tap(self.d3[2]);
            out1 += t1 + t3;
            out2 -= t2;

            ta = (t4 * p.one_minus_damping) + (p.damping * self.damp2);
            self.damp2 = ta;
            ta *= p.decay;

            // Lattice 8 (tapped, uses the lat6 coefficient)
            self.adv(self.lat8);
            dout = next;
            din = ta - (p.lat6 * dout);
            next = self.swap(din);
            tb = dout + (p.lat6 * din);
            t1 = self.tap(self.lat8t1);
            t2 = self.tap(self.lat8t2);
            out1 -= t2;
            out2 -= t1;

            // D4: 3 taps (does not fetch next_out)
            self.adv(self.d4[2]);
            t3 = next;
            self.mem[self.ptr] = tb;
            t1 = self.tap(self.d4[0]);
            t2 = self.tap(self.d4[1]);
            out1 += t2;
            out2 -= t1;
            self.d4out = t3;

            out1 *= (0.6 * 0.5) as f32;
            out2 *= (0.6 * 0.5) as f32;
            if !stereo {
                in2 = 0.0;
                out1 *= 0.5f32;
                out2 *= 0.5f32;
            }
            // kerWetDry (dry uses the biased input)
            let o1 = (out1 * p.wet) + (p.dry * in1);
            let o2 = (out2 * p.wet) + (p.dry * in2);
            if stereo {
                frame[0] = o1;
                frame[1] = o2;
            } else {
                frame[0] = o1 + o2;
            }
        }
    }
}
