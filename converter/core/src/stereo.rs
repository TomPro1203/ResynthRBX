use crate::*;
use rustfft::FftPlanner;
use rayon::prelude::*;
use num_complex::Complex;

pub const PAN_MEDIAN_HALF: usize = 5;

pub const PAN_HYST: usize = 3;

pub fn estimate_pans(data: &mut DecodedData, left: &[f32], right: &[f32]) {
    let nf = data.frames.len();
    if nf == 0 || left.is_empty() || right.is_empty() { return; }
    let n = 4096usize;
    let sr = 44100.0f32;
    let df = sr / n as f32;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let num_osc = data.num_osc;
    let nb = data.num_noise_bands.min(NOISE_BANDS);
    let edges: Vec<(usize, usize)> = (0..nb).map(|b| { let (lo, hi, _) = noise_band(b); (((lo / df) as usize).max(1), ((hi / df) as usize).min(n / 2 - 1)) }).collect();
    let spec = |sig: &[f32], c: usize| -> Vec<f32> {
        let start = c as isize - n as isize / 2;
        let mut buf: Vec<Complex<f32>> = (0..n).map(|i| { let j = start + i as isize; Complex::new(if j >= 0 { sig.get(j as usize).copied().unwrap_or(0.0) } else { 0.0 } * window[i], 0.0) }).collect();
        fft.process(&mut buf);
        buf[..n / 2].iter().map(|c| c.norm()).collect()
    };
    let raw: Vec<(Vec<f32>, Vec<f32>)> = (0..nf).into_par_iter().map(|fi| {
        let c = (((fi as f32 + 0.5) / data.fps) * sr) as usize;
        let ml = spec(left, c);
        let mr = spec(right, c);
        let osc: Vec<f32> = (0..num_osc).map(|oi| {
            let (f, v) = data.frames[fi][oi];
            if v <= 0.0 { return f32::NAN; }
            let k = (f / df).round() as usize;
            if k < 1 || k + 1 >= n / 2 { return f32::NAN; }
            let l: f32 = ml[k - 1..=k + 1].iter().sum();
            let r: f32 = mr[k - 1..=k + 1].iter().sum();
            if l + r < 1e-6 { f32::NAN } else { r / (l + r) }
        }).collect();
        let bands: Vec<f32> = edges.iter().map(|&(lo, hi)| {
            if hi <= lo { return f32::NAN; }
            let l = ml[lo..hi].iter().map(|x| x * x).sum::<f32>().sqrt();
            let r = mr[lo..hi].iter().map(|x| x * x).sum::<f32>().sqrt();
            if l + r < 1e-6 { f32::NAN } else { r / (l + r) }
        }).collect();
        (osc, bands)
    }).collect();
    let smooth = |series: Vec<f32>| -> Vec<u8> {
        let mut out = vec![PAN_CENTRE; series.len()];
        let mut held = 0.5f32;
        let mut last_q = PAN_CENTRE;
        for i in 0..series.len() {
            let half = PAN_MEDIAN_HALF;
            let mut w: Vec<f32> = series[i.saturating_sub(half)..(i + half + 1).min(series.len())].iter().copied().filter(|x| x.is_finite()).collect();
            if !w.is_empty() {
                w.sort_by(|a, b| a.partial_cmp(b).unwrap());
                held = w[w.len() / 2];
            }
            let q = (held * PAN_STEPS as f32).round().clamp(0.0, PAN_STEPS as f32) as u8;
            if (q as i32 - last_q as i32).abs() >= PAN_HYST as i32 || (q == PAN_CENTRE && last_q != PAN_CENTRE && (held - 0.5).abs() < 0.03) { last_q = q; }
            out[i] = last_q;
        }
        out
    };
    let osc_cols: Vec<Vec<u8>> = (0..num_osc).into_par_iter().map(|oi| smooth(raw.iter().map(|r| r.0[oi]).collect())).collect();
    let band_cols: Vec<Vec<u8>> = (0..nb).into_par_iter().map(|b| smooth(raw.iter().map(|r| r.1[b]).collect())).collect();
    data.pans = (0..nf).map(|fi| (0..num_osc).map(|oi| osc_cols[oi][fi]).collect()).collect();
    data.noise_pans = (0..nf).map(|fi| (0..data.num_noise_bands).map(|b| band_cols.get(b).map(|c| c[fi]).unwrap_or(PAN_CENTRE)).collect()).collect();
    if data.pans.iter().chain(data.noise_pans.iter()).all(|r| r.iter().all(|&p| p == PAN_CENTRE)) {
        data.pans.clear();
        data.noise_pans.clear();
    }
}
