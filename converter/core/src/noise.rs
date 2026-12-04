use crate::*;
use std::f32::consts::PI;
use rustfft::FftPlanner;
use rayon::prelude::*;
use num_complex::Complex;

pub const NOISE_BANDS: usize = 48;

pub const NOISE_LO: f32 = 200.0;

pub const NOISE_HI: f32 = 16000.0;

pub const NOISE_K: f32 = 8.0;

pub fn noise_band(b: usize) -> (f32, f32, f32) {
    let r = (NOISE_HI / NOISE_LO).powf(1.0 / NOISE_BANDS as f32);
    let lo = NOISE_LO * r.powi(b as i32);
    let hi = lo * r;
    let fc = (lo * hi).sqrt();
    (lo, hi, fc / (hi - lo) * NOISE_Q_SCALE_PCT as f32 / 100.0)
}

pub const NOISE_Q_SCALE_PCT: u32 = 50;

pub const NOISE_INDEPENDENT: bool = true;

pub const NOISE_FIT_N: usize = 2048;

pub struct Biquad { pub b0: f32, pub b2: f32, pub a1: f32, pub a2: f32, pub x1: f32, pub x2: f32, pub y1: f32, pub y2: f32 }

impl Biquad {
    pub fn bandpass(fc: f32, q: f32, sr: f32) -> Self {
        let w0 = 2.0 * PI * fc / sr;
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Biquad { b0: alpha / a0, b2: -alpha / a0, a1: -2.0 * w0.cos() / a0, a2: (1.0 - alpha) / a0, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }
    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1; self.x1 = x; self.y2 = self.y1; self.y1 = y;
        y
    }
}

pub struct BandFilter { pub a: Biquad, pub b: Biquad }

impl BandFilter {
    pub fn new(band: usize, sr: f32) -> Self {
        let (lo, hi, q) = noise_band(band);
        let fc = (lo * hi).sqrt();
        BandFilter { a: Biquad::bandpass(fc, q, sr), b: Biquad::bandpass(fc, q, sr) }
    }
    pub fn run(&mut self, x: f32) -> f32 { let y = self.a.run(x); self.b.run(y) }
}

pub fn leak_matrix() -> Vec<Vec<f32>> {
    let n = 2048usize;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let edges: Vec<(f32, f32)> = (0..NOISE_BANDS).map(|b| { let (lo, hi, _) = noise_band(b); (lo, hi) }).collect();
    let src = white_noise(44100 * 3, 11);
    let cols: Vec<Vec<f32>> = (0..NOISE_BANDS).into_par_iter().map(|s| {
        let mut f = BandFilter::new(s, 44100.0);
        let out: Vec<f32> = src.iter().map(|&x| f.run(x)).collect();
        let mut acc = vec![0.0f32; NOISE_BANDS];
        let frames = 50;
        for k in 0..frames {
            let c = 8820 + k * 2000;
            let p = band_powers(&out, c, n, &window, &fft, &edges, 1.0);
            for b in 0..NOISE_BANDS { acc[b] += p[b] / frames as f32; }
        }
        acc
    }).collect();
    (0..NOISE_BANDS).map(|b| (0..NOISE_BANDS).map(|s| cols[s][b]).collect()).collect()
}

pub fn nnls(m: &[Vec<f32>], r: &[f32]) -> Vec<f32> {
    let n = r.len();
    let mut x: Vec<f32> = (0..n).map(|i| (r[i] / m[i][i].max(1e-12)).max(0.0)).collect();
    let col_sq: Vec<f32> = (0..n).map(|j| m.iter().map(|row| row[j] * row[j]).sum::<f32>().max(1e-20)).collect();
    let mut res: Vec<f32> = (0..n).map(|i| (0..n).map(|j| m[i][j] * x[j]).sum::<f32>() - r[i]).collect();
    for _ in 0..60 {
        for j in 0..n {
            let grad: f32 = (0..n).map(|i| m[i][j] * res[i]).sum();
            let new = (x[j] - grad / col_sq[j]).max(0.0);
            let d = new - x[j];
            if d != 0.0 {
                for i in 0..n { res[i] += m[i][j] * d; }
                x[j] = new;
            }
        }
    }
    x
}

pub static NOISE_CLIP_BYTES: &[u8] = include_bytes!("noise44.f32");

pub fn real_noise(total: usize, b: usize) -> Vec<f32> {
    let clip: Vec<f32> = NOISE_CLIP_BYTES.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let slot = ((b + 1) % 3 + 1) as f64;
    let off = ((slot * 0.9) % 3.95 * 44100.0) as usize;
    (0..total).map(|i| clip[(i + off) % clip.len()]).collect()
}

pub fn white_noise(len: usize, seed: u64) -> Vec<f32> {
    let mut r = seed.max(1);
    (0..len).map(|_| {
        r ^= r << 13; r ^= r >> 7; r ^= r << 17;
        ((r >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0) * 3.0f32.sqrt()
    }).collect()
}

pub fn band_powers(sig: &[f32], centre: usize, n: usize, window: &[f32], fft: &std::sync::Arc<dyn rustfft::Fft<f32>>, edges: &[(f32, f32)], gain: f32) -> Vec<f32> {
    let start = centre.saturating_sub(n / 2);
    let mut buf: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(sig.get(start + i).copied().unwrap_or(0.0) * window[i] * gain, 0.0)).collect();
    fft.process(&mut buf);
    let wsum: f32 = window.iter().map(|w| w * w).sum();
    edges.iter().map(|&(lo, hi)| {
        let b0 = ((lo * n as f32 / 44100.0) as usize).max(1);
        let b1 = ((hi * n as f32 / 44100.0) as usize).max(b0 + 1).min(n / 2);
        2.0 * buf[b0..b1].iter().map(|c| c.norm_sqr()).sum::<f32>() / (n as f32 * wsum)
    }).collect()
}

pub fn band_tonality(sig: &[f32], centre: usize, n: usize, window: &[f32], fft: &std::sync::Arc<dyn rustfft::Fft<f32>>, edges: &[(f32, f32)], min_hz: f32) -> Vec<f32> {
    let start = centre.saturating_sub(n / 2);
    let mut buf: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(sig.get(start + i).copied().unwrap_or(0.0) * window[i], 0.0)).collect();
    fft.process(&mut buf);
    edges.iter().map(|&(lo, hi)| {
        if lo < min_hz { return 1.0; }
        let b0 = ((lo * n as f32 / 44100.0) as usize).max(1);
        let b1 = ((hi * n as f32 / 44100.0) as usize).min(n / 2);
        if b1 < b0 + 6 { return 1.0; }
        let p: Vec<f64> = buf[b0..b1].iter().map(|c| c.norm_sqr() as f64 + 1e-20).collect();
        let am = p.iter().sum::<f64>() / p.len() as f64;
        if am < 1e-14 { return 1.0; }
        let gm = (p.iter().map(|v| v.ln()).sum::<f64>() / p.len() as f64).exp();
        ((1.0 - (gm / am) / 0.5615) * TONAL_GAIN_PCT as f64 / 100.0).clamp(0.0, 1.0) as f32
    }).collect()
}

pub fn add_noise_layer(data: &mut DecodedData, orig: &[f32], update_hz: f32, ramp_ms: f32, templates: &[f32]) {
    fit_sine_levels(data, orig, update_hz, ramp_ms, templates);
    let nf = data.frames.len();
    if nf == 0 || orig.is_empty() { return; }
    let mut sines_only = data.clone();
    sines_only.num_noise_bands = 0;
    sines_only.noise_frames = vec![vec![]; nf];
    let sines = simulate_roblox_raw(&sines_only, update_hz, ramp_ms, templates);
    let n = 2048usize;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let noise_edges: Vec<(f32, f32)> = (0..NOISE_BANDS).map(|b| { let (lo, hi, _) = noise_band(b); (lo, hi) }).collect();
    let fit_edges: Vec<(f32, f32)> = (0..16).map(|b| (100.0 * 20.0f32.powf(b as f32 / 16.0), 100.0 * 20.0f32.powf((b + 1) as f32 / 16.0))).collect();
    let centres: Vec<usize> = (0..nf).map(|fi| (((fi as f32 + 0.5) / data.fps) * 44100.0) as usize).collect();
    let fit: Vec<(f32, f32)> = centres.par_iter().map(|&c| {
        let po = band_powers(orig, c, n, &window, &fft, &fit_edges, 1.0);
        let ps = band_powers(&sines, c, n, &window, &fft, &fit_edges, 1.0);
        (po.iter().zip(&ps).map(|(a, b)| a * b).sum::<f32>(), ps.iter().map(|b| b * b).sum::<f32>())
    }).collect();
    let (num, den) = fit.iter().fold((0.0f64, 0.0f64), |acc, x| (acc.0 + x.0 as f64, acc.1 + x.1 as f64));
    let g2 = (num / den.max(1e-30)) as f32;
    if !(g2 > 0.0) { return; }
    let leak = leak_matrix();
    let scale = data.global_norm * NOISE_K;
    let n2 = NOISE_FIT_N;
    let fft2 = planner.plan_fft_forward(n2);
    let window2: Vec<f32> = (0..n2).map(|i| hann(i, n2)).collect();
    let hits = if NOISE_HITS { detect_noise_hits(orig, data.fps, nf) } else { vec![0.0f32; nf] };
    data.transients = hits.iter().map(|&h| if h > 0.0 { (1.0 + ((h - 1.0) * 254.0).round()) / 255.0 } else { 0.0 }).collect();
    let nh = 1024usize;
    let ffth = planner.plan_fft_forward(nh);
    let windowh: Vec<f32> = (0..nh).map(|i| hann(i, nh)).collect();
    let fps_l = data.fps;
    let hit_count = hits.iter().filter(|h| **h > 0.0).count();
    data.noise_frames = (0..nf).into_par_iter().map(|fi| {
        let c = centres[fi];
        let (po, ps) = if hits[fi] > 0.0 {
            let t = (fi as f32 + (hits[fi] - 1.0)) / fps_l;
            let hc = (t * 44100.0) as usize + nh / 2;
            (band_powers(orig, hc, nh, &windowh, &ffth, &noise_edges, 1.0), band_powers(&sines, hc, nh, &windowh, &ffth, &noise_edges, 1.0))
        } else {
            (band_powers(orig, c, n2, &window2, &fft2, &noise_edges, 1.0), band_powers(&sines, c, n2, &window2, &fft2, &noise_edges, 1.0))
        };
        let min_hz = NOISE_MIN_HZ.load(std::sync::atomic::Ordering::Relaxed) as f32;
        let residual: Vec<f32> = (0..NOISE_BANDS).map(|b| if noise_band(b).0 < min_hz { 0.0 } else { (po[b] / g2 - ps[b]).max(0.0) }).collect();
        let x = nnls(&leak, &residual);
        let k = NOISE_SCALE_PCT.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0;
        x.iter().map(|p| (p.max(0.0).sqrt() * k / scale).clamp(0.0, 1.0)).collect()
    }).collect();
    data.num_noise_bands = NOISE_BANDS;
    let busy = data.noise_frames.iter().flatten().filter(|v| **v > 0.0).count();
    log!("Noise layer: g2={:.4} active band-frames {}/{} hits {}", g2, busy, nf * NOISE_BANDS, hit_count);
}

pub const NOISE_HITS: bool = false;

pub const NOISE_SOURCES: u32 = 3;

pub const HIT_RISE_DB: u32 = 9;

pub const HIT_MAX_PER_SEC: u32 = 12;

pub fn detect_noise_hits(orig: &[f32], fps: f32, nf: usize) -> Vec<f32> {
    let n = 256usize;
    let hop = 128usize;
    let sr = 44100.0f32;
    let mut out = vec![0.0f32; nf];
    if orig.len() < n * 4 { return out; }
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let lo = (2000.0 / (sr / n as f32)) as usize;
    let hi = ((16000.0 / (sr / n as f32)) as usize).min(n / 2);
    let blocks = (orig.len() - n) / hop;
    let e: Vec<f32> = (0..blocks).into_par_iter().map(|i| {
        let mut b: Vec<Complex<f32>> = (0..n).map(|k| Complex::new(orig[i * hop + k] * win[k], 0.0)).collect();
        fft.process(&mut b);
        10.0 * (b[lo..hi].iter().map(|c| c.norm_sqr()).sum::<f32>() + 1e-12).log10()
    }).collect();
    let top = e.iter().cloned().fold(f32::MIN, f32::max);
    let rise_db = HIT_RISE_DB as f32;
    let mut cand: Vec<(usize, f32)> = Vec::new();
    for i in 7..blocks.saturating_sub(4) {
        if e[i] < top - 45.0 { continue; }
        let before = e[i - 7..i - 2].iter().cloned().fold(f32::MAX, f32::min);
        let d = e[i] - before;
        if d < rise_db { continue; }
        let dn = |j: usize| e[j] - e[j.saturating_sub(7)..j.saturating_sub(2)].iter().cloned().fold(f32::MAX, f32::min);
        if (1..=3).any(|k| dn(i + k) > d) || (1..=3).any(|k| i >= k + 6 && dn(i - k) >= d) { continue; }
        cand.push((i, d));
    }
    let max_per_sec = HIT_MAX_PER_SEC as usize;
    cand.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let mut taken: Vec<usize> = Vec::new();
    let mut per_sec: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let min_gap = (0.06 * sr / hop as f32) as usize;
    for (i, _) in cand {
        if taken.iter().any(|&j| (j as isize - i as isize).unsigned_abs() < min_gap) { continue; }
        let t = (i * hop + hop * 3 / 4) as f32 / sr;
        let sec = t as usize;
        let c = per_sec.entry(sec).or_insert(0);
        if *c >= max_per_sec { continue; }
        let fi = (t * fps) as usize;
        if fi < 2 || fi >= nf || out[fi] > 0.0 { continue; }
        *c += 1;
        taken.push(i);
        out[fi] = 1.0 + (t * fps - fi as f32).clamp(0.0, 0.999);
    }
    out
}

pub fn render_noise_ch(data: &DecodedData, update_hz: f32, ramp_ms: f32, total: usize, ch: Option<bool>) -> Vec<f32> {
    let nb = data.num_noise_bands.min(NOISE_BANDS);
    if nb == 0 { return vec![0.0; total]; }
    let sr = 44100.0f32;
    let nf = data.noise_frames.len();
    let tick_len = (sr / update_hz.max(1.0)) as usize;
    let ramp = ((ramp_ms / 1000.0 * sr) as usize).min(tick_len.max(1));
    let shared = white_noise(total, 0x9E3779B97F4A7C15);
    let indep = NOISE_INDEPENDENT;
    let scale = data.global_norm * NOISE_K;
    (0..nb).into_par_iter().fold(|| vec![0.0f32; total], |mut acc, b| {
        let own;
        let srcs = NOISE_SOURCES.max(1) as u64;
        let rn = real_noise(total, b);
        let src: &[f32] = if !rn.is_empty() { &rn } else if indep { own = white_noise(total, 0x9E3779B97F4A7C15 ^ (((b as u64 % srcs) + 1) * 0x2545F4914F6CDD1D)); &own } else { &shared };
        let mut f = BandFilter::new(b, sr);
        let mut prev = 0.0f32;
        let mut k = 0usize;
        while tick_start(k, update_hz) < total {
            let fi = ((k as f64 * data.fps as f64 / update_hz as f64 + 1e-6) as usize).min(nf - 1);
            let target = data.noise_frames[fi].get(b).copied().unwrap_or(0.0) * scale * pan_gain(data.noise_pans.get(fi).and_then(|r| r.get(b)).copied(), ch);
            let start = tick_start(k, update_hz).min(total);
            let end = tick_start(k + 1, update_hz).min(total);
            let hv = data.transients.get(fi).copied().unwrap_or(0.0);
            let gate_until = if hv > 0.0 && NOISE_HITS {
                let frac = ((hv * 255.0).round() - 1.0).max(0.0) / 254.0;
                (((fi as f64 + frac as f64) / data.fps as f64) * sr as f64).ceil() as usize
            } else { 0 };
            for s in start..end {
                let gated = s < gate_until;
                let x = if gated { 0.0 } else { src[s] };
                let y = f.run(x);
                let into = s - start;
                let g = if into < ramp { prev + (target - prev) * (into as f32 + 1.0) / ramp as f32 } else { target };
                acc[s] += y * g;
            }
            prev = target;
            k += 1;
        }
        acc
    }).reduce(|| vec![0.0f32; total], |mut a, b| { for (x, y) in a.iter_mut().zip(b.iter()) { *x += *y; } a })
}
