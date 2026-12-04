use crate::*;
use std::f32::consts::PI;
use rustfft::FftPlanner;
use rayon::prelude::*;
use num_complex::Complex;

pub const MAX_ONSETS_PER_SEC: usize = 100;

pub fn snap_to_zero_crossing(t0: f32, freq: f32, sine_phase: f32) -> f32 {
    let tau = 2.0 * PI;
    let period = 1.0 / freq.max(1.0);
    let ph = sine_phase.rem_euclid(tau);
    let forward = (tau - ph) / tau * period;
    let backward = ph / tau * period;
    if forward <= backward { t0 + forward } else { (t0 - backward).max(0.0) }
}

pub fn onset_at_zero(t0: f32, freq: f32, sine_phase: f32, fps: f32, bin: usize, strength: f32, num_frames: usize) -> Option<Onset> {
    let t = snap_to_zero_crossing(t0, freq, sine_phase);
    let frame = (t * fps) as usize;
    if frame < 1 || frame >= num_frames { return None; }
    let offset = (((t - frame as f32 / fps).max(0.0)) * 48000.0).round() / 48000.0;
    Some(Onset { frame, bin, offset, phase: 0.0, strength })
}

pub const MAX_ONSETS_PER_FRAME: usize = 6;

pub fn cap_onsets(mut list: Vec<Onset>, fps: f32) -> Vec<Onset> {
    list.sort_by(|a, b| b.strength.partial_cmp(&a.strength).unwrap_or(std::cmp::Ordering::Equal));
    let mut per_sec: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let mut per_frame: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    let frame_cap = MAX_ONSETS_PER_FRAME;
    let mut kept: Vec<Onset> = list.into_iter().filter(|o| {
        let sec = (o.frame as f32 / fps) as usize;
        let cf = per_frame.entry(o.frame).or_insert(0);
        if *cf >= frame_cap { return false; }
        let c = per_sec.entry(sec).or_insert(0);
        if *c < MAX_ONSETS_PER_SEC { *c += 1; *cf += 1; true } else { false }
    }).collect();
    kept.sort_by_key(|o| (o.frame, o.bin));
    kept
}

pub struct SpearPartial { pub points: Vec<(f32, f32, f32, f32)> }

pub fn spear_partial_energy(points: &[(f32, f32, f32, f32)]) -> f32 {
    if points.is_empty() {
        return 0.0;
    }
    let integrated: f32 = points.windows(2)
        .map(|w| (w[1].0 - w[0].0).max(0.0) * (w[0].2 + w[1].2) * 0.5)
        .sum();
    integrated.max(points.iter().map(|p| p.2).fold(0.0f32, f32::max))
}

pub fn sort_spear_partials(partials: &mut Vec<SpearPartial>) {
    for partial in partials.iter_mut() {
        partial.points.sort_by(|a,b| a.0.partial_cmp(&b.0).unwrap());
    }
    partials.sort_by(|a,b| {
        spear_partial_energy(&b.points)
            .partial_cmp(&spear_partial_energy(&a.points))
            .unwrap()
    });
}

pub type SpearPoint = (f32, f32, f32, f32);

pub fn tracks_duration(tracks: &[Vec<SpearPoint>]) -> f32 {
    tracks.iter().filter_map(|p| p.last()).map(|p| p.0).fold(0.0f32, f32::max).clamp(1.0, 600.0)
}

pub fn detect_onsets(tracks: &[Vec<SpearPoint>], skip: &[bool], fps: f32, bpo: f32, bins: usize, num_frames: usize) -> Vec<Onset> {
    let res = 1000.0f32;
    let len = (tracks_duration(tracks) * res) as usize + 32;
    let peak = tracks.iter().flat_map(|p| p.iter().map(|q| q.2)).fold(0.0f32, f32::max);
    let floor = peak * 0.01;
    let mut by_bin: Vec<Vec<usize>> = vec![Vec::new(); bins];
    for (i, pts) in tracks.iter().enumerate() {
        if pts.len() >= 2 && !skip[i] {
            by_bin[freq_to_bin(pts[0].1, bpo, bins)].push(i);
        }
    }
    let mut onsets: Vec<Onset> = by_bin.par_iter().enumerate().flat_map_iter(|(bin, ids)| {
        if ids.is_empty() { return Vec::new(); }
        let mut env = vec![0.0f32; len];
        for &i in ids {
            let pts = &tracks[i];
            let m0 = (pts[0].0 * res).ceil() as usize;
            let m1 = ((pts[pts.len() - 1].0 * res) as usize).min(len - 1);
            let mut seg = 0usize;
            for m in m0..=m1 {
                let t = m as f32 / res;
                while seg + 2 < pts.len() && pts[seg + 1].0 <= t { seg += 1; }
                let (t0, _, a0, _) = pts[seg];
                let (t1, _, a1, _) = pts[seg + 1];
                let alpha = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
                let a = a0 + (a1 - a0) * alpha;
                env[m] += a * a;
            }
        }
        let mut starts: Vec<(f32, f32)> = ids.iter().map(|&i| (tracks[i][0].0, tracks[i][0].3 + std::f32::consts::FRAC_PI_2)).collect();
        starts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let mut found = Vec::new();
        let mut last = f32::NEG_INFINITY;
        for (t0, phase) in starts {
            if t0 - last < 0.07 { continue; }
            let m0 = (t0 * res) as usize;
            let before = env[m0.saturating_sub(12)..m0.saturating_sub(2).max(m0.saturating_sub(12))]
                .iter().copied().fold(0.0f32, f32::max).sqrt();
            let after = env[m0..(m0 + 15).min(len)].iter().copied().fold(0.0f32, f32::max).sqrt();
            if after < floor || after < before * 2.0 { continue; }
            if let Some(o) = onset_at_zero(t0, grid_freq(bin, bpo), phase, fps, bin, after, num_frames) {
                found.push(o);
                last = t0;
            }
        }
        found
    }).collect();
    onsets.sort_by_key(|o| (o.frame, o.bin));
    onsets
}

pub const ANALYSIS_HOP: usize = 256;

pub const ANALYSIS_MAX_PEAKS: usize = 400;

pub const ANALYSIS_REL_DB: u32 = 80;

pub const ANALYSIS_GAP: usize = 4;

pub const TRACK_FADE_S: f32 = 0.025;

pub const ANALYSIS_MIN_FRAMES: usize = 16;

pub fn analyze_audio_range(samples: &[f32], sr: f32, w: usize, min_hz: f32, max_hz: f32) -> Vec<Vec<SpearPoint>> {
    let hop = ANALYSIS_HOP;
    let max_peaks = ANALYSIS_MAX_PEAKS;
    let rel_db = ANALYSIS_REL_DB as f32;
    let min_frames = ANALYSIS_MIN_FRAMES;
    let n = w * 2;
    let win: Vec<f32> = (0..w).map(|i| hann(i, w)).collect();
    let wsum: f32 = win.iter().sum();
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let num_frames = if samples.len() > w { (samples.len() - w) / hop + 1 } else { 0 };
    let df = sr / n as f32;
    let abs_floor = 10f32.powf(-90.0 / 20.0);
    let frames: Vec<Vec<(f32, f32, f32)>> = (0..num_frames).into_par_iter().map(|fi| {
        let start = fi * hop;
        let mut buf = vec![Complex::new(0.0f32, 0.0); n];
        for i in 0..w {
            let v = samples[start + i] * win[i];
            let idx = (i + n - w / 2) % n;
            buf[idx] = Complex::new(v, 0.0);
        }
        fft.process(&mut buf);
        let mag: Vec<f32> = buf[..n / 2].iter().map(|c| c.norm()).collect();
        let lo = (30.0 / df) as usize + 1;
        let hi = ((16000.0 / df) as usize).min(n / 2 - 2);
        let top = mag[lo..hi].iter().cloned().fold(0.0f32, f32::max);
        let (lo, hi) = (((min_hz / df) as usize + 1).max(lo), ((max_hz / df) as usize).min(hi).max(lo + 1));
        if top <= 0.0 { return Vec::new(); }
        let thresh = (top * 10f32.powf(-rel_db / 20.0)).max(abs_floor * wsum / 2.0);
        let mut peaks: Vec<(f32, f32, f32)> = Vec::new();
        for k in lo..hi {
            let m = mag[k];
            if m < thresh || m <= mag[k - 1] || m < mag[k + 1] { continue; }
            let (a, b, c) = ((mag[k - 1] + 1e-12).ln(), (m + 1e-12).ln(), (mag[k + 1] + 1e-12).ln());
            let den = a - 2.0 * b + c;
            let p = if den.abs() > 1e-9 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) } else { 0.0 };
            let peak_log = b - 0.25 * (a - c) * p;
            let amp = 2.0 * peak_log.exp() / wsum;
            let freq = (k as f32 + p) * df;
            let kk = if p >= 0.0 { k } else { k - 1 };
            let frac = if p >= 0.0 { p } else { 1.0 + p };
            let ph0 = buf[kk].arg();
            let mut ph1 = buf[kk + 1].arg();
            while ph1 - ph0 > PI { ph1 -= 2.0 * PI; }
            while ph1 - ph0 < -PI { ph1 += 2.0 * PI; }
            let phase = ph0 + (ph1 - ph0) * frac;
            peaks.push((freq, amp, phase));
        }
        if peaks.len() > max_peaks {
            peaks.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap());
            peaks.truncate(max_peaks);
            peaks.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
        }
        peaks
    }).collect();
    let mut done: Vec<Vec<SpearPoint>> = Vec::new();
    let mut active: Vec<Vec<SpearPoint>> = Vec::new();
    let mut missed: Vec<usize> = Vec::new();
    for (fi, peaks) in frames.iter().enumerate() {
        let t = ((fi * hop + w / 2) as f64 / sr as f64) as f32;
        let mut claimed = vec![false; peaks.len()];
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (ai, tr) in active.iter().enumerate() {
            let lf = tr[tr.len() - 1].1;
            let tol = (lf * 0.03).max(15.0);
            let s0 = peaks.partition_point(|p| p.0 < lf - tol);
            for pi in s0..peaks.len() {
                if peaks[pi].0 > lf + tol { break; }
                pairs.push(((peaks[pi].0 - lf).abs() / tol, ai, pi));
            }
        }
        pairs.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
        let mut used_track = vec![false; active.len()];
        for (_, ai, pi) in pairs {
            if used_track[ai] || claimed[pi] { continue; }
            used_track[ai] = true;
            claimed[pi] = true;
            let (f, a, ph) = peaks[pi];
            active[ai].push((t, f, a, ph));
        }
        let mut next_active: Vec<Vec<SpearPoint>> = Vec::new();
        let mut next_missed: Vec<usize> = Vec::new();
        for (ai, tr) in active.into_iter().enumerate() {
            if used_track[ai] { next_active.push(tr); next_missed.push(0); }
            else if missed[ai] < ANALYSIS_GAP { next_active.push(tr); next_missed.push(missed[ai] + 1); }
            else if tr.len() >= min_frames { done.push(tr); }
        }
        for (pi, &(f, a, ph)) in peaks.iter().enumerate() {
            if !claimed[pi] { next_active.push(vec![(t, f, a, ph)]); next_missed.push(0); }
        }
        active = next_active;
        missed = next_missed;
    }
    for tr in active { if tr.len() >= min_frames { done.push(tr); } }
    let mut partials: Vec<SpearPartial> = done.into_iter().map(|points| SpearPartial { points }).collect();
    sort_spear_partials(&mut partials);
    partials.into_iter().map(|p| p.points).collect()
}

pub const MULTIRES_BANDS: [(usize, f32); 2] = [(4096, 1200.0), (1536, f32::INFINITY)];

pub const MULTIRES_MARGIN: f32 = 1.5;

pub fn analyze_multires(orig: &[f32], fade: bool, progress: &dyn Fn(f32)) -> Vec<Vec<SpearPoint>> {
    let mean = |t: &Vec<SpearPoint>| t.iter().map(|p| p.1).sum::<f32>() / t.len().max(1) as f32;
    progress(0.0);
    let bands: Vec<(usize, f32, f32)> = MULTIRES_BANDS.iter().enumerate().map(|(i, &(w, hi))| (w, if i == 0 { 0.0 } else { MULTIRES_BANDS[i - 1].1 }, hi)).collect();
    let parts: Vec<Vec<Vec<SpearPoint>>> = bands.par_iter().map(|&(window, lo, hi)| {
        let tracks = analyze_audio_range(orig, 44100.0, window, (lo / MULTIRES_MARGIN).max(30.0), (hi * MULTIRES_MARGIN).min(16000.0));
        tracks.into_iter().filter(|t| { let m = mean(t); m >= lo && m < hi }).collect()
    }).collect();
    let mut out: Vec<Vec<SpearPoint>> = parts.into_iter().flatten().collect();
    if !fade { return out; }
    for t in out.iter_mut() {
        let a = t[0];
        let b = t[t.len() - 1];
        t.insert(0, (a.0 - TRACK_FADE_S, a.1, 0.0, a.3 - 2.0 * PI * a.1 * TRACK_FADE_S));
        t.push((b.0 + TRACK_FADE_S, b.1, 0.0, b.3 + 2.0 * PI * b.1 * TRACK_FADE_S));
    }
    out
}
