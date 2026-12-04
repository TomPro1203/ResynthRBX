use crate::*;
use rustfft::FftPlanner;
use rayon::prelude::*;
use num_complex::Complex;

pub const ENVELOPE_MATCH_LO_HZ: u32 = 60;

pub const ENVELOPE_MATCH_PCT: u32 = 100;

pub const ENVELOPE_MATCH_BANDS: u32 = 24;

pub const ENVELOPE_MATCH_PASSES: u32 = 1;

pub const ENVELOPE_MATCH_MAX_DB: u32 = 6;

pub const FINE_FIT_MODE: u32 = 1;

pub const FINE_FIT_PASSES: u32 = 1;

pub const FINE_FIT_N: usize = 3072;

pub fn fine_fit_volumes(data: &mut DecodedData, orig: &[f32]) {
    let mode = FINE_FIT_MODE;
    if mode == 0 { return; }
    let nf = data.frames.len();
    if nf < 3 || orig.is_empty() { return; }
    let n = FINE_FIT_N;
    let sr = 44100.0f32;
    let df = sr / n as f32;
    let kern = hann_kernel(n);
    let res = 16.0f32;
    let half = 4.0f32;
    let kern_sum: f32 = { let mut sm = 0.0; for k in -4i32..=4 { let idx = ((k as f32 + half) * res).round() as usize; sm += kern[idx]; } sm };
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let tonal_on = TONAL_MODE && TONAL_ACTIVE.load(std::sync::atomic::Ordering::Relaxed);
    let tonal_min = TONAL_MIN_HZ as f32;
    let nb = 24usize;
    let (lo_hz, hi_hz) = (60.0f32, 16000.0f32);
    let edges: Vec<(f32, f32)> = (0..nb).map(|b| (lo_hz * (hi_hz / lo_hz).powf(b as f32 / nb as f32), lo_hz * (hi_hz / lo_hz).powf((b + 1) as f32 / nb as f32))).collect();
    let fps = data.fps;
    let frames_ro = &data.frames;
    let per_frame: Vec<(Vec<f32>, f64, f64)> = (0..nf).into_par_iter().map(|fi| {
        let c = (((fi as f32 + 0.5) / fps) * sr) as usize;
        let start = c.saturating_sub(n / 2);
        let mut buf: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(orig.get(start + i).copied().unwrap_or(0.0) * window[i], 0.0)).collect();
        fft.process(&mut buf);
        let po: Vec<f32> = buf[..n / 2].iter().map(|v| v.norm_sqr()).collect();
        let tau_b: Vec<f32> = if tonal_on {
            let w2: Vec<f32> = window.clone();
            let _ = w2;
            edges.iter().map(|&(lo, hi)| {
                if lo < tonal_min { return 1.0; }
                let b0 = ((lo / df) as usize).max(1); let b1 = ((hi / df) as usize).min(n / 2);
                if b1 < b0 + 6 { return 1.0; }
                let p: Vec<f64> = po[b0..b1].iter().map(|v| *v as f64 + 1e-20).collect();
                let am = p.iter().sum::<f64>() / p.len() as f64;
                if am < 1e-14 { return 1.0; }
                let gm = (p.iter().map(|v| v.ln()).sum::<f64>() / p.len() as f64).exp();
                ((1.0 - (gm / am) / 0.5615) * TONAL_GAIN_PCT as f64 / 100.0).clamp(0.0, 1.0) as f32
            }).collect()
        } else { vec![1.0; nb] };
        let frame = &frames_ro[fi];
        let mut model = vec![0.0f32; n / 2];
        let mut contrib: Vec<(usize, i32, f32)> = Vec::new();
        for (oi, &(f, a)) in frame.iter().enumerate() {
            if a <= 0.0 || f <= 0.0 || f >= sr / 2.0 - 100.0 { continue; }
            let pos = f / df;
            let centre = pos.round() as i32;
            for k in (centre - 4)..=(centre + 4) {
                if k < 1 || k as usize >= n / 2 { continue; }
                let off = k as f32 - pos;
                if off.abs() > half { continue; }
                let w = kern[((off + half) * res).round() as usize];
                model[k as usize] += a * a * w;
                contrib.push((oi, k, w));
            }
        }
        let band_of = |k: usize| -> usize { let f = k as f32 * df; let p = ((f.max(lo_hz) / lo_hz).ln() / (hi_hz / lo_hz).ln() * nb as f32) as usize; p.min(nb - 1) };
        let mut e = vec![0.0f32; frame.len()];
        let mut tot_o = 0.0f64; let mut tot_m = 0.0f64;
        for &(oi, k, w) in &contrib {
            let a = frame[oi].1;
            let m = model[k as usize];
            if m <= 0.0 { continue; }
            let t = tau_b[band_of(k as usize)];
            e[oi] += t * po[k as usize] * (a * a * w) / m;
        }
        for k in 1..n / 2 { if model[k] > 0.0 { tot_o += (po[k] * tau_b[band_of(k)]) as f64; tot_m += model[k] as f64; } }
        (e, tot_o, tot_m)
    }).collect();
    let (so, sm) = per_frame.iter().fold((0.0f64, 0.0f64), |a, x| (a.0 + x.1, a.1 + x.2));
    if so <= 0.0 || sm <= 0.0 { return; }
    let scale = (so / sm) as f32;
    let lim_up = (6.0f32 / 20.0 * std::f32::consts::LN_10).exp();
    let lim_dn = (-9.0f32 / 20.0 * std::f32::consts::LN_10).exp();
    let gains: Vec<Vec<f32>> = (0..nf).map(|fi| {
        data.frames[fi].iter().enumerate().map(|(oi, &(_, a))| {
            if a <= 0.0 { return 1.0; }
            let model_e = a * a * kern_sum;
            let target = per_frame[fi].0[oi] / scale;
            if model_e <= 0.0 { return 1.0; }
            (target / model_e).sqrt().clamp(lim_dn, lim_up)
        }).collect()
    }).collect();
    let mut peak = 0.0f32;
    for fi in 0..nf {
        for oi in 0..data.frames[fi].len() {
            let a = fi.saturating_sub(1); let z = (fi + 1).min(nf - 1);
            let lg = (gains[a][oi].ln() + 2.0 * gains[fi][oi].ln() + gains[z][oi].ln()) / 4.0;
            let g = if mode == 2 { (0.5 * lg).exp() } else { lg.exp() };
            data.frames[fi][oi].1 *= g;
            peak = peak.max(data.frames[fi][oi].1);
        }
    }
    if peak > 1.0 {
        for frame in data.frames.iter_mut() { for (_, amp) in frame.iter_mut() { *amp /= peak; } }
        data.global_norm *= peak;
    }
    log!("Fine fit: mode {} n {} scale {:.3e} peak {:.2}", mode, n, scale, peak);
}

pub fn match_band_envelope(data: &mut DecodedData, orig: &[f32], update_hz: f32, ramp_ms: f32, templates: &[f32]) {
    let strength = ENVELOPE_MATCH_PCT as f32 / 100.0;
    if strength <= 0.0 { return; }
    let max_db = ENVELOPE_MATCH_MAX_DB as f32;
    let nf = data.frames.len();
    if nf < 3 || orig.is_empty() { return; }
    let mut sines_only = data.clone();
    sines_only.num_noise_bands = 0;
    sines_only.noise_frames = vec![vec![]; nf];
    let sines = simulate_roblox_raw(&sines_only, update_hz, ramp_ms, templates);
    let n = 2048usize;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let nb = ENVELOPE_MATCH_BANDS as usize;
    let (lo_hz, hi_hz) = (ENVELOPE_MATCH_LO_HZ as f32, (SINE_MAX_HZ.load(std::sync::atomic::Ordering::Relaxed) as f32).min(16000.0));
    let edges: Vec<(f32, f32)> = (0..nb).map(|b| (lo_hz * (hi_hz / lo_hz).powf(b as f32 / nb as f32), lo_hz * (hi_hz / lo_hz).powf((b + 1) as f32 / nb as f32))).collect();
    let centres: Vec<usize> = (0..nf).map(|fi| (((fi as f32 + 0.5) / data.fps) * 44100.0) as usize).collect();
    let pw: Vec<(Vec<f32>, Vec<f32>)> = centres.par_iter().map(|&c| (band_powers(orig, c, n, &window, &fft, &edges, 1.0), band_powers(&sines, c, n, &window, &fft, &edges, 1.0))).collect();
    let (so, ss) = pw.iter().fold((0.0f64, 0.0f64), |a, (o, s)| (a.0 + o.iter().sum::<f32>() as f64, a.1 + s.iter().sum::<f32>() as f64));
    if ss <= 0.0 || so <= 0.0 { return; }
    let g2 = (so / ss) as f32;
    let mean_band: Vec<f32> = (0..nb).map(|b| pw.iter().map(|(_, s)| s[b]).sum::<f32>() / nf as f32).collect();
    let lim = max_db / 20.0 * std::f32::consts::LN_10;
    let tonal_on = TONAL_MODE && TONAL_ACTIVE.load(std::sync::atomic::Ordering::Relaxed);
    let tonal_min = TONAL_MIN_HZ as f32;
    let tau: Vec<Vec<f32>> = if tonal_on {
        let raw_tau: Vec<Vec<f32>> = centres.par_iter().map(|&c| band_tonality(orig, c, n, &window, &fft, &edges, tonal_min)).collect();
        (0..nf).map(|fi| (0..nb).map(|b| {
            let a = fi.saturating_sub(2); let z = (fi + 3).min(nf);
            raw_tau[a..z].iter().map(|r| r[b]).sum::<f32>() / (z - a) as f32
        }).collect()).collect()
    } else { vec![vec![1.0; nb]; nf] };
    let lim_down = if tonal_on { 40.0 / 20.0 * std::f32::consts::LN_10 } else { lim };
    let raw: Vec<Vec<f32>> = pw.iter().enumerate().map(|(fi, (o, s))| (0..nb).map(|b| {
        let eps = mean_band[b] * 0.01 + 1e-12;
        let r = (tau[fi][b] * o[b] / g2 + eps) / (s[b] + eps);
        (0.5 * r.ln() * strength).clamp(-lim_down, lim)
    }).collect()).collect();
    let logc: Vec<Vec<f32>> = (0..nf).map(|fi| (0..nb).map(|b| {
        let a = raw[fi.saturating_sub(1)][b]; let m = raw[fi][b]; let z = raw[(fi + 1).min(nf - 1)][b];
        0.25 * a + 0.5 * m + 0.25 * z
    }).collect()).collect();
    let pos = |f: f32| -> f32 { ((f.max(1.0) / lo_hz).ln() / (hi_hz / lo_hz).ln() * nb as f32 - 0.5).clamp(0.0, (nb - 1) as f32) };
    let mut peak = 0.0f32;
    for (fi, frame) in data.frames.iter_mut().enumerate() {
        for (freq, amp) in frame.iter_mut() {
            if *amp <= 0.0 { continue; }
            let p = pos(*freq);
            let i = p.floor() as usize; let j = (i + 1).min(nb - 1); let w = p - i as f32;
            let c = (logc[fi][i] * (1.0 - w) + logc[fi][j] * w).exp();
            *amp *= c;
            peak = peak.max(*amp);
        }
    }
    if peak > 1.0 {
        for frame in data.frames.iter_mut() { for (_, amp) in frame.iter_mut() { *amp /= peak; } }
        data.global_norm *= peak;
    }
    log!("Envelope match: g2={:.3} strength {:.2} max {:.0} dB peak {:.2}", g2, strength, max_db, peak);
}

pub fn fit_sine_levels(data: &mut DecodedData, orig: &[f32], update_hz: f32, ramp_ms: f32, templates: &[f32]) {
    for _ in 0..ENVELOPE_MATCH_PASSES { match_band_envelope(data, orig, update_hz, ramp_ms, templates); }
    for _ in 0..FINE_FIT_PASSES { fine_fit_volumes(data, orig); }
}

pub const RESIDUAL_GAIN: f32 = 1.0;

pub const RESIDUAL_PASSES: usize = 3;

pub const FAST_RESIDUAL_PASSES: usize = 1;

pub const CLOSED_LOOP_ITERS: usize = 4;

pub const RESIDUAL_DUP_TOL: f32 = 0.01;

pub fn residual_tracks(orig: &[f32], tracks: &[Vec<SpearPoint>], update_hz: f32, voices: usize) -> Vec<Vec<SpearPoint>> {
    let mut first = tracks_to_grid(tracks, update_hz, GRID_BPO, true, voices);
    fit_sine_levels(&mut first, orig, update_hz, 1.3, &[1000.0]);
    let Ok(mut tonal) = decode_b64(&v4::pack_v4(&first, true, false)) else { return Vec::new() };
    drop(first);
    for f in tonal.noise_frames.iter_mut() { for v in f.iter_mut() { *v = 0.0; } }
    let sim = simulate_roblox_raw(&tonal, update_hz, 1.3, &[1000.0]);
    let n = sim.len().min(orig.len());
    let den = sim[..n].iter().map(|b| (b * b) as f64).sum::<f64>();
    if den <= 1e-12 { return Vec::new(); }
    let g = (orig[..n].iter().zip(sim[..n].iter()).map(|(a, b)| (a * b) as f64).sum::<f64>() / den) as f32;
    let resid: Vec<f32> = (0..n).map(|k| orig[k] - g * sim[k]).collect();
    drop(sim);
    let mut found = analyze_multires(&resid, false, &|_| {});
    let span = |t: &Vec<SpearPoint>| (t[0].0, t[t.len() - 1].0, t.iter().map(|p| p.1).sum::<f32>() / t.len() as f32);
    let mut index: Vec<(f32, f32, f32)> = tracks.iter().map(|t| span(t)).collect();
    index.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap());
    found.retain(|t| {
        let (t0, t1, f) = span(t);
        let lo = index.partition_point(|x| x.2 < f * (1.0 - RESIDUAL_DUP_TOL));
        let mut overlap = 0.0f32;
        for x in &index[lo..] {
            if x.2 > f * (1.0 + RESIDUAL_DUP_TOL) { break; }
            overlap += (t1.min(x.1) - t0.max(x.0)).max(0.0);
        }
        overlap < 0.5 * (t1 - t0)
    });
    for t in found.iter_mut() { for p in t.iter_mut() { p.2 *= RESIDUAL_GAIN; } }
    found
}

pub fn closed_loop(data: &mut DecodedData, orig: &[f32], update_hz: f32, iters: usize, progress: &dyn Fn(f32)) {
    let n = 2048usize;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let df = 44100.0 / n as f32;
    let spec = |x: &[f32], c: usize| -> Vec<f32> {
        let st = c as isize - n as isize / 2;
        let mut b: Vec<Complex<f32>> = (0..n).map(|i| {
            let j = st + i as isize;
            Complex::new(if j >= 0 && (j as usize) < x.len() { x[j as usize] } else { 0.0 } * win[i], 0.0)
        }).collect();
        fft.process(&mut b);
        b[..n / 2].iter().map(|c| c.norm()).collect()
    };
    for it in 0..iters {
        progress(it as f32 / iters as f32);
        let sim = simulate_roblox_raw(data, update_hz, 1.3, &[1000.0]);
        let m = sim.len().min(orig.len());
        let den = sim[..m].iter().map(|b| (b * b) as f64).sum::<f64>();
        if den <= 1e-12 { return; }
        let g = (orig[..m].iter().zip(sim[..m].iter()).map(|(a, b)| (a * b) as f64).sum::<f64>() / den) as f32;
        let fps = data.fps;
        let num_osc = data.num_osc;
        let frames = &data.frames;
        let ratios: Vec<Vec<f32>> = (0..frames.len()).into_par_iter().map(|fi| {
            let c = (((fi as f32 + 0.5) / fps) * 44100.0) as usize;
            if c >= m || frames[fi].iter().all(|x| x.1 <= 0.0) { return vec![1.0; num_osc]; }
            let so = spec(orig, c);
            let ss = spec(&sim, c);
            (0..num_osc).map(|o| {
                let (f, v) = frames[fi][o];
                if v <= 0.0 { return 1.0; }
                let k = (f / df).round() as usize;
                if k < 2 || k + 2 >= n / 2 { return 1.0; }
                let a = so[k - 1..=k + 1].iter().map(|x| x * x).sum::<f32>().sqrt();
                let b = ss[k - 1..=k + 1].iter().map(|x| x * x).sum::<f32>().sqrt() * g;
                if b <= 1e-9 { return 1.0; }
                (a / b).sqrt().clamp(1.0 / 1.5, 1.5)
            }).collect()
        }).collect();
        for (fi, r) in ratios.iter().enumerate() { for o in 0..num_osc { data.frames[fi][o].1 *= r[o]; } }
    }
}

pub const HF_REFIT_ITERS: usize = 1;
pub const HF_REFIT_MIN_HZ: f32 = 2000.0;

pub fn hf_short_refit(data: &mut DecodedData, orig: &[f32], update_hz: f32) {
    if data.frames.is_empty() { return; }
    let n = 512usize;
    let mut planner = rustfft::FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let edges: Vec<(f32, f32)> = (0..6).map(|b| { let lo = HF_REFIT_MIN_HZ * 2f32.powf(b as f32 * 0.5); (lo, lo * 2f32.sqrt()) }).collect();
    let frame_len = 44100.0 / data.fps;
    for _ in 0..HF_REFIT_ITERS {
        let sim = simulate_roblox_raw(data, update_hz, 1.3, &[1000.0]);
        let m = sim.len().min(orig.len());
        let den = sim[..m].iter().map(|b| (b * b) as f64).sum::<f64>();
        if den <= 1e-12 { return; }
        let g = (orig[..m].iter().zip(sim[..m].iter()).map(|(a, b)| (a * b) as f64).sum::<f64>() / den) as f32;
        let ratios: Vec<Vec<f32>> = (0..data.frames.len()).into_par_iter().map(|fi| {
            let start = (fi as f32 * frame_len) as usize;
            let mut po = vec![0.0f32; edges.len()];
            let mut ps = vec![0.0f32; edges.len()];
            for k in 0..3 {
                let c = start + (k as f32 * frame_len / 2.0) as usize;
                let a = band_powers(orig, c, n, &window, &fft, &edges, 1.0);
                let b = band_powers(&sim, c, n, &window, &fft, &edges, g);
                for e in 0..edges.len() { po[e] += a[e]; ps[e] += b[e]; }
            }
            po.iter().zip(ps.iter()).map(|(a, b)| if *b > 1e-12 { (a / b).sqrt().clamp(0.25, 1.0) } else { 1.0 }).collect()
        }).collect();
        for (fi, r) in ratios.iter().enumerate() {
            for o in 0..data.num_osc {
                let (f, v) = data.frames[fi][o];
                if v <= 0.0 || f < edges[0].0 { continue; }
                if let Some(e) = edges.iter().position(|&(lo, hi)| f >= lo && f < hi) { data.frames[fi][o].1 = v * r[e]; }
                else if f >= edges[edges.len() - 1].1 { data.frames[fi][o].1 = v * r[edges.len() - 1]; }
            }
        }
    }
}
