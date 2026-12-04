use std::f32::consts::PI;

pub const ROBLOX_PACKET_FRAMES: usize = 128;

pub const MAGIC: &[u8; 4] = b"RSYN";

pub const DB_FLOOR:     f32   = -96.0;

pub const LEGACY_DB_FLOOR: f32 = -72.0;

pub fn quant_vol(v: f32, db: bool) -> u8 {
    if !db { return quant_u8(v); }
    if v <= 10.0f32.powf(DB_FLOOR / 20.0) { return 0; }
    let norm = (20.0 * v.log10() - DB_FLOOR) / -DB_FLOOR;
    (1.0 + norm * 254.0).round().clamp(1.0, 255.0) as u8
}

pub fn dequant_vol(b: u8, db: bool, floor: f32) -> f32 {
    if !db { return b as f32 / 255.0; }
    if b == 0 { return 0.0; }
    10.0f32.powf((floor + (b - 1) as f32 / 254.0 * -floor) / 20.0)
}

#[derive(Clone)]
pub struct DecodedData {
    pub fps: f32,
    pub num_osc: usize,
    pub num_noise_bands: usize,
    pub frames:Vec<Vec<(f32,f32)>>,
    pub noise_frames:Vec<Vec<f32>>,
    pub transients:Vec<f32>,
    pub init_phases:Vec<f32>,
    pub global_norm:f32,
    pub original_peak:f32,
    pub onsets:Vec<Onset>,
    pub pans:Vec<Vec<u8>>,
    pub noise_pans:Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Onset {
    pub frame: usize,
    pub bin: usize,
    pub offset: f32,
    pub phase: f32,
    pub strength: f32,
}

pub fn slice_data(data: &DecodedData, first: usize, last: usize) -> DecodedData {
    let mut d = data.clone();
    let last = last.min(d.frames.len());
    let first = first.min(last);
    d.frames = d.frames[first..last].to_vec();
    if d.noise_frames.len() >= last { d.noise_frames = d.noise_frames[first..last].to_vec(); } else { d.noise_frames = vec![vec![]; last - first]; }
    if d.transients.len() >= last { d.transients = d.transients[first..last].to_vec(); } else { d.transients = vec![0.0; last - first]; }
    d.onsets = d.onsets.iter().filter(|o| o.frame >= first && o.frame < last).map(|o| Onset { frame: o.frame - first, ..*o }).collect();
    if d.pans.len() >= last { d.pans = d.pans[first..last].to_vec(); } else { d.pans = vec![]; }
    if d.noise_pans.len() >= last { d.noise_pans = d.noise_pans[first..last].to_vec(); } else { d.noise_pans = vec![]; }
    d
}

pub const PAN_STEPS: u8 = 20;

pub const PAN_CENTRE: u8 = 10;

pub fn cents_to_freq(cents: i32) -> f32 {
    (cents as f32 / 100.0).clamp(20.0, 20000.0)
}

pub fn normalise_phase(mut phase: f32) -> f32 {
    let tau = 2.0 * PI;
    phase %= tau;
    if phase < 0.0 {
        phase += tau;
    }
    phase
}

pub fn phase_to_u16(phase: f32) -> u16 {
    (normalise_phase(phase) / (2.0 * PI) * 65535.0)
        .round()
        .clamp(0.0, 65535.0) as u16
}

pub fn u16_to_phase(value: u16) -> f32 {
    value as f32 / 65535.0 * 2.0 * PI
}

pub fn quant_u8(v: f32) -> u8 {
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

pub fn write_var_u32(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push(((value & 0x7F) as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

pub fn read_var_u32(bytes: &[u8], cur: &mut usize) -> Result<u32, Box<dyn std::error::Error>> {
    let mut value = 0u32;
    let mut shift = 0u32;
    loop {
        if *cur >= bytes.len() || shift > 28 {
            return Err("Bad varint".into());
        }
        let b = bytes[*cur];
        *cur += 1;
        value |= ((b & 0x7F) as u32) << shift;
        if b & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

pub fn zigzag_decode_i32(value: u32) -> i32 {
    ((value >> 1) as i32) ^ (-((value & 1) as i32))
}
