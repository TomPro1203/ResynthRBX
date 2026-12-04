use crate::*;
use std::path::PathBuf;
use std::path::Path;

pub struct ConvertResult {
    pub rbxmx: PathBuf,
    pub preview: Option<PathBuf>,
    pub seconds: f32,
    pub score: f32,
    pub stereo: bool,
    pub chunks: usize,
}

pub fn song_name_from(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = String::new();
    for word in stem.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
        let mut cs = word.chars();
        if let Some(f) = cs.next() { out.push(f.to_ascii_uppercase()); out.extend(cs); }
    }
    if out.is_empty() || out.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) { out.insert_str(0, "Song"); }
    out
}

pub fn clean_name(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if s.is_empty() { "Song".into() } else { s }
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub voices: usize,
    pub max_osc: usize,
    pub stereo: bool,
    pub fast: bool,
    pub small: bool,
}

impl Default for Settings {
    fn default() -> Self { Settings { voices: DEFAULT_VOICES, max_osc: MAX_OSC, stereo: true, fast: false, small: false } }
}

pub fn encode(left: &[f32], right: &[f32], settings: &Settings, progress: &dyn Fn(f32, &str)) -> Result<(String, DecodedData), String> {
    let data = encode_data(left, right, settings, progress)?;
    progress(0.85, "Packing");
    let text = v4::pack_v4(&data, true, settings.small);
    Ok((text, data))
}

pub fn encode_data(left: &[f32], right: &[f32], settings: &Settings, progress: &dyn Fn(f32, &str)) -> Result<DecodedData, String> {
    let update_hz = 46.875f32;
    if left.len() < 44100 { return Err("Audio is shorter than 1 second".into()); }
    let orig: Vec<f32> = left.iter().zip(right.iter()).map(|(a, b)| (a + b) * 0.5).collect();
    progress(0.08, "Analysing");
    choose_hf_mode(&orig);
    let mut tracks = analyze_multires(&orig, true, &|p| progress(0.08 + 0.2 * p, "Analysing"));
    let passes = if settings.fast { FAST_RESIDUAL_PASSES } else { RESIDUAL_PASSES };
    for pass in 0..passes {
        progress(0.2 + 0.08 * pass as f32, "Finding missed detail");
        let extra = residual_tracks(&orig, &tracks, update_hz, settings.voices);
        tracks.extend(extra);
    }
    progress(0.45, "Building voices");
    let mut data = tracks_to_grid(&tracks, update_hz, GRID_BPO, true, settings.voices);
    drop(tracks);
    cap_polyphony(&mut data, settings.voices);
    limit_oscillators(&mut data, settings.max_osc);
    progress(0.5, "Fitting volumes and noise");
    add_noise_layer(&mut data, &orig, update_hz, 1.3, &[1000.0]);
    closed_loop(&mut data, &orig, update_hz, CLOSED_LOOP_ITERS, &|p| progress(0.55 + 0.25 * p, "Matching to the original"));
    if settings.stereo {
        progress(0.8, "Stereo");
        estimate_pans(&mut data, left, right);
    }
    Ok(data)
}

pub fn convert(input: &Path, out_dir: &Path, name: &str, settings: &Settings, preview: bool, progress: &dyn Fn(f32, &str)) -> Result<ConvertResult, String> {
    let update_hz = 46.875f32;
    progress(0.02, "Loading audio");
    let bytes = std::fs::read(input).map_err(|e| format!("Can't open {} ({})", input.display(), e))?;
    let (left, right) = load_audio_lr(bytes).map_err(|e| format!("Couldn't read audio: {}", e))?;
    let (b64, data) = encode(&left, &right, settings, progress)?;
    let is_stereo = !data.pans.is_empty();
    drop(data);
    let orig: Vec<f32> = left.iter().zip(right.iter()).map(|(a, b)| (a + b) * 0.5).collect();
    let seconds = orig.len() as f32 / 44100.0;
    std::fs::create_dir_all(out_dir).map_err(|e| format!("Can't make folder {} ({})", out_dir.display(), e))?;
    let rbxmx = out_dir.join(format!("{}.rbxmx", name));
    let chunks = write_rbxmx(&b64, name, &rbxmx)?;
    progress(0.9, "Checking quality");
    let decoded = decode_b64(&b64).map_err(|e| e.to_string())?;
    let secs = seconds.min(30.0);
    let part = slice_data(&decoded, 0, (secs * decoded.fps) as usize + 1);
    let sim = simulate_roblox(&part, update_hz, 1.3, &[1000.0]);
    let len = ((secs * 44100.0) as usize).min(sim.len()).min(orig.len());
    let m = spectral_match(&orig[..len], &sim[..len], 0.0);
    let score = m.score.iter().map(|p| p[1]).sum::<f64>() as f32 / m.score.len().max(1) as f32;
    let preview_path = if preview {
        let p = out_dir.join(format!("{} (Roblox preview).wav", name));
        let (pl, pr) = if is_stereo { simulate_roblox_stereo(&part, update_hz, 1.3, &[1000.0]) } else { (sim.clone(), sim.clone()) };
        let pk = pl.iter().chain(pr.iter()).fold(1e-9f32, |m, x| m.max(x.abs()));
        let spec = hound::WavSpec { channels: 2, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&p, spec).map_err(|e| format!("Can't save {} ({})", p.display(), e))?;
        for i in 0..len.min(pl.len()).min(pr.len()) {
            w.write_sample((pl[i] / pk * 29000.0) as i16).map_err(|e| e.to_string())?;
            w.write_sample((pr[i] / pk * 29000.0) as i16).map_err(|e| e.to_string())?;
        }
        w.finalize().map_err(|e| e.to_string())?;
        Some(p)
    } else { None };
    progress(1.0, "Done");
    Ok(ConvertResult { rbxmx, preview: preview_path, seconds, score, stereo: is_stereo, chunks })
}
