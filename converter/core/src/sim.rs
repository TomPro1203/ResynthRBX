use crate::*;
use rayon::prelude::*;

pub fn tick_start(k: usize, update_hz: f32) -> usize {
    (k as f64 * 44100.0 / update_hz.max(1.0) as f64).round() as usize
}

pub fn simulate_roblox(data: &DecodedData, update_hz: f32, ramp_ms: f32, templates: &[f32]) -> Vec<f32> {
    let mut audio = simulate_roblox_raw(data, update_hz, ramp_ms, templates);
    normalise_peak(&mut audio, 0.9);
    audio
}

pub fn simulate_roblox_raw(data: &DecodedData, update_hz: f32, ramp_ms: f32, templates: &[f32]) -> Vec<f32> {
    simulate_roblox_ch(data, update_hz, ramp_ms, templates, None)
}

pub fn simulate_roblox_stereo(data: &DecodedData, update_hz: f32, ramp_ms: f32, templates: &[f32]) -> (Vec<f32>, Vec<f32>) {
    (simulate_roblox_ch(data, update_hz, ramp_ms, templates, Some(false)), simulate_roblox_ch(data, update_hz, ramp_ms, templates, Some(true)))
}

pub fn simulate_roblox_ch(data: &DecodedData, update_hz: f32, ramp_ms: f32, templates: &[f32], ch: Option<bool>) -> Vec<f32> {
    let sr = 44100.0f32;
    let nf = data.frames.len();
    if nf == 0 { return vec![]; }
    let total = (nf as f32 / data.fps * sr) as usize;
    let tick_len = (sr / update_hz.max(1.0)) as usize;
    let num_ticks = ((total as f64 / 44100.0 * update_hz as f64).ceil() as usize) + 1;
    let tick_frame: Vec<usize> = (0..num_ticks)
        .map(|k| ((k as f64 * data.fps as f64 / update_hz as f64 + 1e-6) as usize).min(nf - 1))
        .collect();
    let scale = data.global_norm;
    let ramp = ((ramp_ms / 1000.0 * sr) as usize).min(tick_len.max(1));
    let mut audio = (0..data.num_osc).into_par_iter()
        .fold(|| vec![0.0f32; total], |mut acc, oi| {
            let init = data.frames[0][oi].0;
            let base = pick_template(init, templates);
            let my_onsets: Vec<(usize, f64, f64)> = data.onsets.iter()
                .filter(|o| o.bin == oi)
                .map(|o| { let t_on = o.frame as f64 / data.fps as f64 + o.offset as f64; ((t_on * sr as f64).ceil() as usize, t_on, o.phase as f64) })
                .collect();
            let tau = std::f64::consts::TAU;
            let mut next_onset = 0usize;
            let mut psi = data.init_phases.get(oi).copied().unwrap_or(0.0) as f64;
            let mut prev_amp = 0.0f32;
            let mut prev_f = 0.0f64;
            for (k, &fi) in tick_frame.iter().enumerate() {
                let (freq, vol) = data.frames[fi][oi];
                let f = (base * (freq / base).clamp(0.01, 20.0)) as f64;
                let start = tick_start(k, update_hz).min(total);
                let end = tick_start(k + 1, update_hz).min(total);
                let tk = k as f64 / update_hz as f64;
                let tk1 = (k + 1) as f64 / update_hz as f64;
                let amp = (vol * scale).clamp(0.0, 3.0) * pan_gain(data.pans.get(fi).and_then(|r| r.get(oi)).copied(), ch);
                let mut onset_here = None;
                while next_onset < my_onsets.len() && my_onsets[next_onset].0 < end {
                    if my_onsets[next_onset].0 >= start { onset_here = Some(my_onsets[next_onset]); }
                    next_onset += 1;
                }
                if onset_here.is_none() && amp < 1e-6 && prev_amp < 1e-6 {
                    psi = (psi + tau * f * (tk1 - tk)).rem_euclid(tau);
                    prev_f = f;
                    continue;
                }
                let sr64 = sr as f64;
                let mut seg = |from: usize, to: usize, p0: f64, freq: f64, amp_at: &dyn Fn(usize) -> f32| {
                    if from >= to { return; }
                    let w = tau * freq / sr64;
                    let (mut sn, mut cs) = p0.sin_cos();
                    let (sw, cw) = w.sin_cos();
                    for s in from..to {
                        acc[s] += sn as f32 * amp_at(s);
                        let nsn = sn * cw + cs * sw;
                        cs = cs * cw - sn * sw;
                        sn = nsn;
                    }
                };
                match onset_here {
                    Some((at, t_on, oph)) => {
                        let at = at.clamp(start, end);
                        let pa = prev_amp;
                        seg(start, at, psi + tau * prev_f * (start as f64 / sr64 - tk), prev_f, &|s| { let into = s - start; if into < ramp { pa * (1.0 - (into as f32 + 1.0) / ramp as f32) } else { 0.0 } });
                        seg(at, end, oph + tau * f * (at as f64 / sr64 - t_on), f, &|_| amp);
                    }
                    None => {
                        let pa = prev_amp;
                        seg(start, end, psi + tau * f * (start as f64 / sr64 - tk), f, &|s| { let into = s - start; if into < ramp { pa + (amp - pa) * (into as f32 + 1.0) / ramp as f32 } else { amp } });
                    }
                }
                psi = match onset_here { Some((_, t_on, oph)) => oph + tau * f * (tk1 - t_on), None => psi + tau * f * (tk1 - tk) }.rem_euclid(tau);
                prev_amp = amp;
                prev_f = f;
            }
            acc
        })
        .reduce(|| vec![0.0f32; total], |mut a, b| {
            for (x, y) in a.iter_mut().zip(b.iter()) { *x += *y; }
            a
        });
    let noise = render_noise_ch(data, update_hz, ramp_ms, audio.len(), ch);
    for (a, n) in audio.iter_mut().zip(noise.iter()) { *a += *n; }
    audio
}

pub fn pan_gain(pan: Option<u8>, ch: Option<bool>) -> f32 {
    let p = pan.unwrap_or(PAN_CENTRE).min(PAN_STEPS) as f32 / PAN_STEPS as f32;
    match ch { None => 1.0, Some(false) => 2.0 * (1.0 - p), Some(true) => 2.0 * p }
}

pub fn end_phases(data: &DecodedData, update_hz: f32, templates: &[f32]) -> Vec<f32> {
    let sr = 44100.0f64;
    let nf = data.frames.len();
    if nf == 0 { return data.init_phases.clone(); }
    let ticks = ((nf as f64 / data.fps as f64) * update_hz as f64).round() as usize;
    let tau = std::f64::consts::TAU;
    (0..data.num_osc).map(|oi| {
        let base = pick_template(data.frames[0][oi].0, templates);
        let my_onsets: Vec<(usize, f64, f64)> = data.onsets.iter()
            .filter(|o| o.bin == oi)
            .map(|o| { let t_on = o.frame as f64 / data.fps as f64 + o.offset as f64; ((t_on * sr).ceil() as usize, t_on, o.phase as f64) })
            .collect();
        let mut next_onset = 0usize;
        let mut psi = data.init_phases.get(oi).copied().unwrap_or(0.0) as f64;
        for k in 0..ticks {
            let fi = ((k as f64 * data.fps as f64 / update_hz as f64 + 1e-6) as usize).min(nf - 1);
            let freq = data.frames[fi][oi].0;
            let f = (base * (freq / base).clamp(0.01, 20.0)) as f64;
            let start = tick_start(k, update_hz);
            let end = tick_start(k + 1, update_hz);
            let tk = k as f64 / update_hz as f64;
            let tk1 = (k + 1) as f64 / update_hz as f64;
            let mut onset_here = None;
            while next_onset < my_onsets.len() && my_onsets[next_onset].0 < end {
                if my_onsets[next_onset].0 >= start { onset_here = Some(my_onsets[next_onset]); }
                next_onset += 1;
            }
            psi = match onset_here { Some((_, t_on, oph)) => oph + tau * f * (tk1 - t_on), None => psi + tau * f * (tk1 - tk) }.rem_euclid(tau);
        }
        psi as f32
    }).collect()
}
