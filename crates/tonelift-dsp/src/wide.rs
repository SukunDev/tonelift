// Copyright (C) 2025  FxSound LLC; Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Port of dsp/ptechDsp/wide/Wide32/Wide32.c (Surround): mid/side widener. Follows the
// engine as of FxSound commit 0fef3a8, which computes the gain factors in float (the
// JavaScript port predates that and uses double).

use crate::controls::WideParams;

pub(crate) fn process(buf: &mut [f32], stereo: bool, p: &WideParams) {
    let side = 1.0f32 + 3.0f32 * p.intensity;
    let comp = 1.0f32 - 0.3f32 * p.intensity;
    let tick = |in1: f32, in2: f32| {
        let mut mono = (in1 + in2) * 0.5f32;
        let l = in1 - mono;
        let r = in2 - mono;
        mono *= comp;
        (mono + (side * l), mono + (side * r))
    };
    if stereo {
        for frame in buf.as_chunks_mut::<2>().0 {
            (frame[0], frame[1]) = tick(frame[0], frame[1]);
        }
    } else {
        // Mono: the kernel sees the sample on both inputs, halves both outputs, and the
        // two are summed back into one.
        for x in buf.iter_mut() {
            let (mut out1, mut out2) = tick(*x, *x);
            out1 *= 0.5f32;
            out2 *= 0.5f32;
            *x = out1 + out2;
        }
    }
}
