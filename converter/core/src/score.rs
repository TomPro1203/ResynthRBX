use crate::*;
use rustfft::FftPlanner;
use num_complex::Complex;

#[derive(Clone, Default)]
pub struct MatchResult {
    pub text: String,
    pub score: Vec<[f64; 2]>,
    pub bass: Vec<[f64; 2]>,
    pub mids: Vec<[f64; 2]>,
    pub highs: Vec<[f64; 2]>,
}

pub fn spectral_match(reference: &[f32], test: &[f32], start: f32) -> MatchResult {
    let n = 2048usize;
    let hop = 1024usize;
    let sr = 44100.0f32;
    let len = reference.len().min(test.len());
    if len < n * 4 { return MatchResult { text: "Too short to compare".into(), ..Default::default() }; }

    let gain = audio_rms(&reference[..len]).max(1e-9) / audio_rms(&test[..len]).max(1e-9);

    let num_bands = 48usize;
    let edges: Vec<f32> = (0..=num_bands).map(|b| 40.0 * (16000.0f32 / 40.0).powf(b as f32 / num_bands as f32)).collect();
    let region: Vec<usize> = (0..num_bands).map(|b| {
        let c = (edges[b] * edges[b + 1]).sqrt();
        if c < 250.0 { 0 } else if c < 4000.0 { 1 } else { 2 }
    }).collect();
    let bins: Vec<(usize, usize)> = (0..num_bands).map(|b| {
        let lo = ((edges[b] * n as f32 / sr) as usize).max(1);
        let hi = ((edges[b + 1] * n as f32 / sr).ceil() as usize).max(lo + 1).min(n / 2);
        (lo, hi)
    }).collect();

    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let window: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let band_db = |sig: &[f32], at: usize, g: f32| -> Vec<f32> {
        let mut buf: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(sig[at + i] * window[i] * g, 0.0)).collect();
        fft.process(&mut buf);
        bins.iter().map(|&(lo, hi)| {
            let e: f32 = buf[lo..hi].iter().map(|c| c.norm_sqr()).sum::<f32>() / (hi - lo) as f32;
            10.0 * (e + 1e-10).log10()
        }).collect()
    };

    let starts: Vec<usize> = (0..(len - n) / hop).map(|i| i * hop).collect();
    let ref_frames: Vec<Vec<f32>> = starts.iter().map(|&p| band_db(reference, p, 1.0)).collect();
    let test_frames: Vec<Vec<f32>> = starts.iter().map(|&p| band_db(test, p, gain)).collect();
    let loudest = ref_frames.iter().flat_map(|f| f.iter().copied()).fold(f32::MIN, f32::max);

    let bucket_frames = ((0.25 * sr) as usize / hop).max(1);
    let mut out = MatchResult::default();
    let mut total_reg = [0.0f32; 3];
    let mut total_reg_n = [0usize; 3];
    let mut total_abs = 0.0f32;
    let mut total_n = 0usize;
    let mut worst: Vec<(f32, f32)> = Vec::new();

    for (bi, chunk) in ref_frames.chunks(bucket_frames).enumerate() {
        let mut reg = [0.0f32; 3];
        let mut reg_n = [0usize; 3];
        let mut abs = 0.0f32;
        let mut cnt = 0usize;
        for (k, rf) in chunk.iter().enumerate() {
            let tf = &test_frames[bi * bucket_frames + k];
            for b in 0..num_bands {
                if rf[b] < loudest - 60.0 { continue; }
                let d = (tf[b] - rf[b]).clamp(-30.0, 30.0);
                reg[region[b]] += d;
                reg_n[region[b]] += 1;
                abs += d.abs();
                cnt += 1;
            }
        }
        if cnt == 0 { continue; }
        let t = start as f64 + (bi * bucket_frames * hop) as f64 / sr as f64;
        let sc = 100.0 * (-(abs / cnt as f32) / 8.0).exp();
        out.score.push([t, sc as f64]);
        worst.push((t as f32, sc));
        let avg = |i: usize| if reg_n[i] > 0 { reg[i] / reg_n[i] as f32 } else { 0.0 };
        out.bass.push([t, avg(0) as f64]);
        out.mids.push([t, avg(1) as f64]);
        out.highs.push([t, avg(2) as f64]);
        for i in 0..3 { total_reg[i] += reg[i]; total_reg_n[i] += reg_n[i]; }
        total_abs += abs;
        total_n += cnt;
    }
    if total_n == 0 { out.text = "Reference is silent".into(); return out; }

    let mean_abs = total_abs / total_n as f32;
    let avg = |i: usize| if total_reg_n[i] > 0 { total_reg[i] / total_reg_n[i] as f32 } else { 0.0 };
    let describe = |db: f32| if db < -3.0 { "too quiet" } else if db > 3.0 { "too loud" } else { "ok" };
    worst.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    let worst_txt: Vec<String> = worst.iter().take(5).map(|(t, sc)| format!("{:.1}s ({:.0}%)", t, sc)).collect();

    out.text = format!(
        "Spectral match: {:.1}%   (avg error {:.1} dB)\nBass  40-250Hz : {:+.1} dB  {}\nMids 250-4kHz  : {:+.1} dB  {}\nHighs 4-16kHz  : {:+.1} dB  {}\nWorst moments  : {}",
        100.0 * (-mean_abs / 8.0).exp(), mean_abs,
        avg(0), describe(avg(0)), avg(1), describe(avg(1)), avg(2), describe(avg(2)),
        worst_txt.join(", ")
    );
    out
}
