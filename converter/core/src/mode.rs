use crate::*;
use rustfft::FftPlanner;
use rayon::prelude::*;
use num_complex::Complex;

pub static SINE_MAX_HZ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(20000);

pub fn hf_peakiness(x: &[f32]) -> f32 {
    let n = 4096usize;
    let sr = 44100.0f32;
    if x.len() < n * 4 { return 0.0; }
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let lo = (5000.0 / (sr / n as f32)) as usize;
    let hi = (15000.0 / (sr / n as f32)) as usize;
    let len = x.len().min(44100 * 90);
    let starts: Vec<usize> = (0..(len - n) / 4096).map(|i| i * 4096).collect();
    let v: Vec<f32> = starts.par_iter().filter_map(|&p| {
        let mut b: Vec<Complex<f32>> = (0..n).map(|i| Complex::new(x[p + i] * win[i], 0.0)).collect();
        fft.process(&mut b);
        let e: f32 = (lo..hi).map(|k| b[k].norm_sqr()).sum();
        if e < 1e-6 { return None; }
        let db: Vec<f32> = (lo..hi).map(|k| 10.0 * (b[k].norm_sqr() + 1e-12).log10()).collect();
        let sm: Vec<f32> = (0..db.len()).map(|i| { let a = i.saturating_sub(40); let z = (i + 40).min(db.len()); db[a..z].iter().sum::<f32>() / (z - a) as f32 }).collect();
        Some(db.iter().zip(sm.iter()).map(|(d, s)| (d - s).abs()).sum::<f32>() / db.len() as f32)
    }).collect();
    if v.is_empty() { 0.0 } else { v.iter().sum::<f32>() / v.len() as f32 }
}

pub fn reset_hf_mode() {
    SINE_MAX_HZ.store(20000, std::sync::atomic::Ordering::Relaxed);
    NOISE_SCALE_PCT.store(70, std::sync::atomic::Ordering::Relaxed);
}

pub fn choose_hf_mode(orig: &[f32]) {
    let p = hf_peakiness(orig);
    if TONAL_MODE {
        if p > 0.0 && p < 5.5 {
            TONAL_ACTIVE.store(true, std::sync::atomic::Ordering::Relaxed);
            SINE_MAX_HZ.store(20000, std::sync::atomic::Ordering::Relaxed);
            NOISE_SCALE_PCT.store(100, std::sync::atomic::Ordering::Relaxed);
            NOISE_MIN_HZ.store(TONAL_MIN_HZ, std::sync::atomic::Ordering::Relaxed);
            log!("Highs: noisy original (peakiness {:.2}) -> automatic tonal/noise split above {} Hz", p, TONAL_MIN_HZ);
        } else {
            TONAL_ACTIVE.store(false, std::sync::atomic::Ordering::Relaxed);
            reset_hf_mode();
            NOISE_MIN_HZ.store(4000, std::sync::atomic::Ordering::Relaxed);
            log!("Highs: tonal original (peakiness {:.2}) -> sines across the full range", p);
        }
        return;
    }
    if p > 0.0 && p < 5.5 {
        SINE_MAX_HZ.store(8000, std::sync::atomic::Ordering::Relaxed);
        NOISE_SCALE_PCT.store(100, std::sync::atomic::Ordering::Relaxed);
        log!("Highs: noisy original (peakiness {:.2}) -> sines below 8 kHz, noise above", p);
    } else {
        reset_hf_mode();
        log!("Highs: tonal original (peakiness {:.2}) -> sines across the full range", p);
    }
}

pub static NOISE_MIN_HZ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(4000);

pub static NOISE_SCALE_PCT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(70);

pub const TONAL_MODE: bool = true;

pub const TONAL_GAIN_PCT: u32 = 300;

pub static TONAL_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub const TONAL_MIN_HZ: u32 = 2000;
