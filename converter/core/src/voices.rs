use crate::*;
use rayon::prelude::*;

pub const GRID_LO:      f32   = 27.5;

pub const GRID_SPLIT: bool = false;

pub const DEFAULT_VOICES: usize = 300;

pub fn grid_bins(bpo: f32) -> usize {
    (bpo * (20000.0f32 / GRID_LO).log2()).ceil() as usize
}

pub fn grid_freq(bin: usize, bpo: f32) -> f32 {
    GRID_LO * 2.0f32.powf(bin as f32 / bpo)
}

pub fn freq_to_bin(freq: f32, bpo: f32, bins: usize) -> usize {
    (bpo * (freq / GRID_LO).log2()).round().clamp(0.0, (bins - 1) as f32) as usize
}

pub fn partial_energy(p: &[SpearPoint]) -> f32 {
    p.windows(2).map(|w| (w[1].0 - w[0].0).max(0.0) * (w[0].2 + w[1].2) * 0.5).sum()
}

pub const VOICE_GAP_MS: u32 = 30;

pub const VOICE_START_GAP_MS: u32 = 70;

pub fn allocate_voices(tracks: &[Vec<SpearPoint>], pool: usize) -> (Vec<Vec<usize>>, Vec<bool>) {
    let mut taken = vec![false; tracks.len()];
    let mut channels: Vec<Vec<(f32, f32, usize)>> = vec![Vec::new(); pool];
    if pool == 0 { return (Vec::new(), taken); }
    let mut order: Vec<usize> = (0..tracks.len()).filter(|&i| tracks[i].len() >= 2).collect();
    let energy: Vec<f32> = tracks.iter().map(|p| partial_energy(p)).collect();
    order.sort_by(|a, b| energy[*b].partial_cmp(&energy[*a]).unwrap());
    let gap = VOICE_GAP_MS as f32 / 1000.0;
    let start_gap = VOICE_START_GAP_MS as f32 / 1000.0;
    for i in order {
        let (s, e) = (tracks[i][0].0, tracks[i][tracks[i].len() - 1].0);
        if s < 0.03 { continue; }
        for ch in channels.iter_mut() {
            let pos = ch.partition_point(|x| x.0 < s);
            let prev_ok = pos == 0 || (ch[pos - 1].1 + gap <= s && ch[pos - 1].0 + start_gap <= s);
            let next_ok = pos >= ch.len() || (e + gap <= ch[pos].0 && s + start_gap <= ch[pos].0);
            if prev_ok && next_ok {
                ch.insert(pos, (s, e, i));
                taken[i] = true;
                break;
            }
        }
    }
    (channels.into_iter().map(|c| c.into_iter().map(|x| x.2).collect()).collect(), taken)
}

pub const GRID_LOCK_SHARE_PCT: u32 = 70;

pub const PHASE_LOCK_MAXDEV_PM: u32 = 30;

pub fn wrap_pi(x: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    (x + std::f64::consts::PI).rem_euclid(tau) - std::f64::consts::PI
}

pub fn spear_phase_at(pts: &[SpearPoint], t: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let n = pts.len();
    if t <= pts[0].0 as f64 || n < 2 {
        return pts[0].3 as f64 - tau * pts[0].1 as f64 * (pts[0].0 as f64 - t);
    }
    if t >= pts[n - 1].0 as f64 {
        return pts[n - 1].3 as f64 + tau * pts[n - 1].1 as f64 * (t - pts[n - 1].0 as f64);
    }
    let i = pts.partition_point(|p| (p.0 as f64) <= t).saturating_sub(1).min(n - 2);
    let (t0, f0, p0) = (pts[i].0 as f64, pts[i].1 as f64, pts[i].3 as f64);
    let (t1, f1, p1) = (pts[i + 1].0 as f64, pts[i + 1].1 as f64, pts[i + 1].3 as f64);
    let dur = t1 - t0;
    if dur <= 0.0 { return p0; }
    let w0 = tau * f0;
    let w1 = tau * f1;
    let m = (((p0 + w0 * dur - p1) + (w1 - w0) * dur / 2.0) / tau).round();
    let x = p1 - p0 - w0 * dur + tau * m;
    let alpha = 3.0 / (dur * dur) * x - (w1 - w0) / dur;
    let beta = -2.0 / (dur * dur * dur) * x + (w1 - w0) / (dur * dur);
    let lt = t - t0;
    p0 + w0 * lt + alpha * lt * lt + beta * lt * lt * lt
}

pub fn phase_lock_channels(tracks: &[Vec<SpearPoint>], ch_frames: &mut [Vec<(f32, f32)>], ch_track: &[Vec<Option<usize>>], onsets: &[Onset], bins: usize, fps: f32) {
    let maxdev = PHASE_LOCK_MAXDEV_PM as f64 / 1000.0;
    if maxdev <= 0.0 { return; }
    let nf = ch_frames.len();
    if nf == 0 { return; }
    let has_phase: Vec<bool> = tracks.iter().map(|p| p.iter().any(|q| q.3 != 0.0)).collect();
    let onset_off: std::collections::HashMap<(usize, usize), f64> = onsets.iter().filter(|o| o.bin >= bins).map(|o| ((o.bin - bins, o.frame), o.offset as f64)).collect();
    let tau = std::f64::consts::TAU;
    let dt = 1.0 / fps as f64;
    let width = ch_frames[0].len();
    let cols: Vec<Vec<f32>> = (0..width).into_par_iter().map(|c| {
        let mut out = vec![0.0f32; nf];
        let mut psi = 0.0f64;
        for fi in 0..nf {
            let tk = fi as f64 * dt;
            let tk1 = tk + dt;
            let (f_nom, amp) = ch_frames[fi][c];
            let (p0, t0) = match onset_off.get(&(c, fi)) { Some(&off) => (0.0, tk + off), None => (psi, tk) };
            let mut f = f_nom as f64;
            let next_onset = onset_off.contains_key(&(c, fi + 1));
            let target = if fi + 1 < nf { ch_track[fi + 1][c].or(ch_track[fi][c]) } else { ch_track[fi][c] };
            if !next_onset {
                if let Some(ti) = target {
                    let pts = &tracks[ti];
                    let covers = (pts[pts.len() - 1].0 as f64) >= tk1 || ch_track.get(fi + 1).map(|r| r[c] == Some(ti)).unwrap_or(false);
                    if has_phase[ti] && covers {
                        let phi = spear_phase_at(pts, tk1) + std::f64::consts::FRAC_PI_2;
                        let span = tk1 - t0;
                        if span > 1e-4 {
                            let err = wrap_pi(phi - (p0 + tau * f * span));
                            let lim = if amp <= 0.0 { 0.5 / span } else { maxdev * f };
                            f += (err / (tau * span)).clamp(-lim, lim);
                        }
                    }
                }
            }
            f = (f.clamp(20.0, 20000.0) * 100.0).round() / 100.0;
            out[fi] = f as f32;
            psi = (p0 + tau * f * (tk1 - t0)).rem_euclid(tau);
        }
        out
    }).collect();
    for (c, col) in cols.into_iter().enumerate() {
        for fi in 0..nf { ch_frames[fi][c].0 = col[fi]; }
    }
}

pub const GRID_HF_MODE: u32 = 1;

pub const GRID_HF_CUT_HZ: u32 = 3000;

pub const GRID_HF_ONLY_SPLIT: bool = false;

pub fn tracks_to_grid(tracks: &[Vec<SpearPoint>], target_fps: f32, bpo: f32, use_onsets: bool, voices: usize) -> DecodedData {
    let max_hz = SINE_MAX_HZ.load(std::sync::atomic::Ordering::Relaxed) as f32;
    let filtered: Vec<Vec<SpearPoint>>;
    let tracks: &[Vec<SpearPoint>] = if max_hz < 20000.0 {
        filtered = tracks.iter().map(|p| { let mut f: Vec<f32> = p.iter().map(|q| q.1).collect(); f.sort_by(|a, b| a.partial_cmp(b).unwrap()); if f.is_empty() || f[f.len() / 2] > max_hz { Vec::new() } else { p.clone() } }).collect();
        &filtered
    } else { tracks };
    let duration = tracks_duration(tracks);
    let target_fps = target_fps.clamp(1.0, 120.0);
    let bins = grid_bins(bpo);
    let num_frames = ((duration * target_fps) as usize + 2).min(72000);
    let sub = 4usize;
    let sub_t = |fi: usize, k: usize| (fi as f32 + (k as f32 + 0.5) / sub as f32) / target_fps;

    let (channels, taken) = allocate_voices(tracks, voices);
    let grid_onsets = if use_onsets { detect_onsets(tracks, &taken, target_fps, bpo, bins, num_frames) } else { vec![] };
    let mut candidates = grid_onsets;
    if use_onsets {
        for (c, list) in channels.iter().enumerate() {
            for &ti in list {
                let pts = &tracks[ti];
                let t_first = pts[0].0;
                let strength = pts.iter().take_while(|q| q.0 <= t_first + 0.03).map(|q| q.2).fold(0.0f32, f32::max);
                if let Some(o) = onset_at_zero(t_first, pts[0].1, pts[0].3 + std::f32::consts::FRAC_PI_2, target_fps, bins + c, strength, num_frames) {
                    candidates.push(o);
                }
            }
        }
    }
    let total_candidates = candidates.len();
    let mut onsets = cap_onsets(candidates, target_fps);
    let kept_channel: std::collections::HashSet<(usize, usize)> = onsets.iter().filter(|o| o.bin >= bins).map(|o| (o.bin, o.frame)).collect();
    let onset_at: std::collections::HashMap<(usize, usize), f32> = onsets.iter()
        .map(|o| ((o.frame, o.bin), o.frame as f32 / target_fps + o.offset))
        .collect();

    let mut power = vec![vec![0.0f32; bins]; num_frames];
    let mut dom: Vec<Vec<(usize, f32, f32)>> = vec![vec![(usize::MAX, 0.0, 0.0); bins]; num_frames];
    let mut local: Vec<(usize, usize, f32, f32, u32)> = Vec::new();
    for (ti, pts) in tracks.iter().enumerate() {
        if pts.len() < 2 || taken[ti] { continue; }
        local.clear();
        let (t_first, t_last) = (pts[0].0, pts[pts.len() - 1].0);
        let first = (t_first * target_fps).floor() as usize;
        let last = ((t_last * target_fps).ceil() as usize).min(num_frames - 1);
        let mut seg = 0usize;
        for fi in first..=last {
            for k in 0..sub {
                let t = sub_t(fi, k);
                if t < t_first || t > t_last { continue; }
                while seg + 2 < pts.len() && pts[seg + 1].0 <= t { seg += 1; }
                let (t0, f0, a0, _) = pts[seg];
                let (t1, f1, a1, _) = pts[seg + 1];
                let alpha = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
                let freq = f0 + (f1 - f0) * alpha;
                let amp = (a0 + (a1 - a0) * alpha).max(0.0);
                let bin = freq_to_bin(freq, bpo, bins);
                if let Some(&onset_t) = onset_at.get(&(fi, bin)) {
                    if t < onset_t { continue; }
                }
                let pw = amp * amp / sub as f32;
                if GRID_SPLIT {
                    let pos = (bpo * (freq / GRID_LO).log2()).clamp(0.0, (bins - 1) as f32);
                    let lo = pos.floor() as usize;
                    let hi = (lo + 1).min(bins - 1);
                    let w = pos - lo as f32;
                    power[fi][lo] += pw * (1.0 - w);
                    power[fi][hi] += pw * w;
                } else {
                    power[fi][bin] += pw;
                }
                match local.last_mut() {
                    Some(e) if e.0 == fi && e.1 == bin => { e.2 += pw; e.3 += freq; e.4 += 1; }
                    _ => local.push((fi, bin, pw, freq, 1)),
                }
            }
        }
        for &(fi, bin, pw, fsum, n) in local.iter() {
            if pw > dom[fi][bin].1 { dom[fi][bin] = (ti, pw, fsum / n as f32); }
        }
    }
    for o in onsets.iter().filter(|o| o.bin < bins) {
        let onset_t = o.frame as f32 / target_fps + o.offset;
        let kept = (0..sub).filter(|&k| sub_t(o.frame, k) >= onset_t).count();
        if kept > 0 { power[o.frame][o.bin] *= sub as f32 / kept as f32; }
    }

    let nch = channels.len();
    let mut ch_frames: Vec<Vec<(f32, f32)>> = vec![vec![(440.0, 0.0); nch]; num_frames];
    let mut ch_track: Vec<Vec<Option<usize>>> = vec![vec![None; nch]; num_frames];
    let ch_onsets: Vec<Vec<Onset>> = channels.par_iter().enumerate().map(|(c, list)| {
        let out: Vec<Onset> = Vec::new();
        let mut col: Vec<(usize, f32, f32, usize)> = Vec::new();
        for &ti in list {
            let pts = &tracks[ti];
            let (t_first, t_last) = (pts[0].0, pts[pts.len() - 1].0);
            let first = (t_first * target_fps).floor() as usize;
            let last = ((t_last * target_fps).ceil() as usize).min(num_frames - 1);
            if first >= num_frames { continue; }
            let mut seg = 0usize;
            for fi in first..=last {
                let (mut pw, mut fw, mut kept) = (0.0f32, 0.0f32, 0usize);
                for k in 0..sub {
                    let t = sub_t(fi, k);
                    if t < t_first || t > t_last { continue; }
                    while seg + 2 < pts.len() && pts[seg + 1].0 <= t { seg += 1; }
                    let (t0, f0, a0, _) = pts[seg];
                    let (t1, f1, a1, _) = pts[seg + 1];
                    let alpha = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
                    let a = (a0 + (a1 - a0) * alpha).max(0.0);
                    pw += a * a;
                    fw += f0 + (f1 - f0) * alpha;
                    kept += 1;
                }
                if kept == 0 { continue; }
                let freq = if fi == first { pts[0].1 } else { fw / kept as f32 };
                let has_onset = kept_channel.contains(&(bins + c, fi));
                let amp = if fi == first && has_onset { (pw / kept as f32).sqrt() } else { (pw / sub as f32).sqrt() };
                col.push((fi, freq, amp, ti));
            }
        }
        (col, out)
    }).map(|(col, out)| (col, out)).collect::<Vec<_>>().into_iter().enumerate().map(|(c, (col, out))| {
        let mut last_freq = col.first().map(|x| x.1).unwrap_or(440.0);
        let mut ci = 0usize;
        for fi in 0..num_frames {
            if ci < col.len() && col[ci].0 == fi {
                ch_frames[fi][c] = (col[ci].1, col[ci].2);
                ch_track[fi][c] = Some(col[ci].3);
                last_freq = col[ci].1;
                ci += 1;
            } else {
                let upcoming = if ci < col.len() { col[ci].1 } else { last_freq };
                ch_frames[fi][c] = (if ci == 0 { upcoming } else { last_freq }, 0.0);
            }
        }
        out
    }).collect();
    drop(ch_onsets);
    onsets.sort_by_key(|o| (o.frame, o.bin));
    phase_lock_channels(tracks, &mut ch_frames, &ch_track, &onsets, bins, target_fps);
    log!("Onsets: kept {} of {} candidates (max {}/s)", onsets.len(), total_candidates, MAX_ONSETS_PER_SEC);

    let share = GRID_LOCK_SHARE_PCT as f32 / 100.0;
    let mut grid_frames: Vec<Vec<(f32, f32)>> = (0..num_frames).map(|fi| (0..bins).map(|b| (grid_freq(b, bpo), power[fi][b].sqrt())).collect()).collect();
    let mut grid_track: Vec<Vec<Option<usize>>> = vec![vec![None; bins]; num_frames];
    if share > 0.0 {
        for fi in 0..num_frames {
            for b in 0..bins {
                let (ti, pw, f) = dom[fi][b];
                if ti != usize::MAX && power[fi][b] > 0.0 && pw >= share * power[fi][b] {
                    grid_frames[fi][b].0 = f;
                    grid_track[fi][b] = Some(ti);
                }
            }
        }
        phase_lock_channels(tracks, &mut grid_frames, &grid_track, &onsets, 0, target_fps);
    }
    let cut_mode = GRID_HF_MODE;
    let cut_hz = GRID_HF_CUT_HZ as f32;
    if cut_mode > 0 && (!GRID_HF_ONLY_SPLIT || TONAL_ACTIVE.load(std::sync::atomic::Ordering::Relaxed)) {
        for fi in 0..num_frames {
            for b in 0..bins {
                if grid_freq(b, bpo) < cut_hz { continue; }
                if cut_mode == 2 || grid_track[fi][b].is_none() { grid_frames[fi][b].1 = 0.0; }
            }
        }
    }
    drop(dom);
    let mut frames: Vec<Vec<(f32,f32)>> = Vec::with_capacity(num_frames);
    let mut peak_amp = 0.0f32;
    for (fi, _p) in power.into_iter().enumerate() {
        let mut frame: Vec<(f32, f32)> = grid_frames[fi].clone();
        frame.extend_from_slice(&ch_frames[fi]);
        peak_amp = frame.iter().map(|f| f.1).fold(peak_amp, f32::max);
        frames.push(frame);
    }

    if peak_amp > 1e-6 {
        for frame in &mut frames {
            for (_, amp) in frame.iter_mut() {
                *amp = (*amp / peak_amp).clamp(0.0, 1.0);
            }
        }
    }

    let peak_fi = frames.iter().enumerate()
        .max_by(|a,b| {
            let ra: f32 = a.1.iter().map(|(_,v)| v*v).sum();
            let rb: f32 = b.1.iter().map(|(_,v)| v*v).sum();
            ra.partial_cmp(&rb).unwrap()
        })
        .map(|(i,_)| i).unwrap_or(0);
    let sum_sq: f32 = frames[peak_fi].iter().map(|(_,v)| v*v).sum();
    let expected_rms = (0.5 * sum_sq).sqrt().max(1e-6);
    let global_norm = (0.04 / expected_rms).clamp(0.0005, 0.8);
    let num_osc = bins + nch;
    let in_voices = taken.iter().filter(|t| **t).count();

    log!("SDIF: {} partials -> {} grid bins + {} voices ({} partials on voices), {} frames {:.1}s norm={:.4}", tracks.len(), bins, nch, in_voices, num_frames, duration, global_norm);

    DecodedData {
        fps: target_fps,
        num_osc,
        num_noise_bands: 0,
        frames,
        noise_frames: vec![vec![]; num_frames],
        transients:   vec![0.0; num_frames],
        init_phases: vec![0.0; num_osc],
        global_norm,
        original_peak: 0.4,
        onsets,
        pans: vec![],
        noise_pans: vec![],
    }
}

pub fn pick_template(freq: f32, templates: &[f32]) -> f32 {
    templates.iter().copied().min_by(|&a, &b| {
        let score = |base: f32| {
            let ratio = freq / base;
            let penalty = if ratio < 0.01 || ratio > 20.0 { 100.0 } else { 0.0 };
            (ratio.log2()).abs() + penalty
        };
        score(a).partial_cmp(&score(b)).unwrap()
    }).unwrap_or(440.0)
}

pub const GRID_BPO: f32 = 4.0;


pub const MAX_OSC: usize = 340;

pub fn limit_oscillators(data: &mut DecodedData, limit: usize) {
    let mut energy: Vec<(f64, usize)> = (0..data.num_osc).map(|o| (data.frames.iter().map(|f| f.get(o).map(|x| (x.1 as f64).powi(2)).unwrap_or(0.0)).sum::<f64>(), o)).collect();
    let used = energy.iter().filter(|e| e.0 > 0.0).count();
    if used <= limit { return; }
    energy.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let mut keep = vec![false; data.num_osc];
    for e in energy.iter().take(limit) { keep[e.1] = true; }
    for f in data.frames.iter_mut() { for (o, x) in f.iter_mut().enumerate() { if !keep[o] { x.1 = 0.0; } } }
    data.onsets.retain(|o| keep.get(o.bin).copied().unwrap_or(false));
    log!("Oscillator limit: kept {} of {}", limit, used);
}

pub fn cap_polyphony(data: &mut DecodedData, cap: usize) {
    for f in data.frames.iter_mut() {
        let mut act: Vec<usize> = (0..f.len()).filter(|&o| f[o].1 > 0.0).collect();
        if act.len() <= cap { continue; }
        act.sort_by(|&x, &y| f[x].0.partial_cmp(&f[y].0).unwrap());
        let mut score: Vec<(f32, usize)> = act.iter().enumerate().map(|(k, &o)| {
            let (fo, ao) = f[o];
            let mut neighbour = 0.0f32;
            let mut q = k;
            while q > 0 && f[act[q - 1]].0 > fo * 0.87 { q -= 1; neighbour = neighbour.max(f[act[q]].1); }
            let mut q = k;
            while q + 1 < act.len() && f[act[q + 1]].0 < fo * 1.15 { q += 1; neighbour = neighbour.max(f[act[q]].1); }
            let masked = if neighbour > 0.0 { 20.0 * (ao / neighbour).log10() } else { 20.0 };
            (masked.min(20.0) + 6.0 * ao.max(1e-9).log10(), o)
        }).collect();
        score.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
        for &(_, o) in score.iter().take(act.len() - cap) { f[o].1 = 0.0; }
    }
}
