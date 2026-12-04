use crate::*;
use byteorder::{LE, ByteOrder};
use std::f32::consts::PI;

const FREQ_UNIT_CENTI: i32 = 1;
const FLAG_COARSE_UNIT: u8 = 8;
const RICE_LIMIT: u32 = 24;
const C_CENTS: usize = 0;
const C_VOL: usize = C_CENTS + 11 * 12;
const C_SKN: usize = C_VOL + 16 * 36;
const C_SKG: usize = C_SKN + 1;
const C_NCNT: usize = C_SKG + 1;
const C_NGAP: usize = C_NCNT + 1;
const C_NVOL: usize = C_NGAP + 1;
const C_OCNT: usize = C_NVOL + 8;
const C_OGAP: usize = C_OCNT + 1;
const C_OOFF: usize = C_OGAP + 1;
const C_PCNT: usize = C_OOFF + 1;
const C_PGAP: usize = C_PCNT + 2;
const C_TOTAL: usize = C_PGAP + 2;

#[derive(Clone, Copy)]
struct Rice { s: u64, n: u64 }

impl Rice {
    pub fn new() -> Self { Rice { s: 4, n: 1 } }
    pub fn k(&self) -> u32 { let mut k = 0; while (self.n << k) < self.s { k += 1; } k }
    pub fn update(&mut self, u: u64) {
        self.s += u.min(1 << 20);
        self.n += 1;
        if self.n >= 64 { self.s >>= 1; self.n >>= 1; }
    }
}

struct BitWriter { buf: Vec<u8>, bits: usize }

impl BitWriter {
    pub fn new() -> Self { BitWriter { buf: Vec::new(), bits: 0 } }
    pub fn put(&mut self, v: u64, n: u32) {
        for i in 0..n {
            if self.bits % 8 == 0 { self.buf.push(0); }
            if (v >> i) & 1 != 0 { *self.buf.last_mut().unwrap() |= 1 << (self.bits % 8); }
            self.bits += 1;
        }
    }
    pub fn rice(&mut self, ctx: &mut Rice, u: u64) {
        let k = ctx.k();
        let q = u >> k;
        if q < RICE_LIMIT as u64 {
            for _ in 0..q { self.put(1, 1); }
            self.put(0, 1);
            self.put(u & ((1u64 << k) - 1), k);
        } else {
            for _ in 0..RICE_LIMIT { self.put(1, 1); }
            self.put(u, 32);
        }
        ctx.update(u);
    }
}

struct BitReader<'a> { buf: &'a [u8], bit: usize }

impl<'a> BitReader<'a> {
    pub fn get(&mut self, n: u32) -> u64 {
        let mut v = 0u64;
        for i in 0..n {
            let byte = self.buf.get(self.bit / 8).copied().unwrap_or(0);
            if (byte >> (self.bit % 8)) & 1 != 0 { v |= 1 << i; }
            self.bit += 1;
        }
        v
    }
    pub fn rice(&mut self, ctx: &mut Rice) -> u64 {
        let k = ctx.k();
        let mut q = 0u32;
        while q < RICE_LIMIT && self.get(1) == 1 { q += 1; }
        let u = if q == RICE_LIMIT { self.get(32) } else { ((q as u64) << k) | self.get(k) };
        ctx.update(u);
        u
    }
}

fn zz(v: i64) -> u64 { if v >= 0 { (v as u64) << 1 } else { ((-v as u64) << 1) - 1 } }
fn unzz(u: u64) -> i64 { if u & 1 == 0 { (u >> 1) as i64 } else { -(((u + 1) >> 1) as i64) } }
fn bitlen(x: u64) -> usize { (64 - x.leading_zeros()) as usize }
fn octave(units: i32, unit: i32) -> usize { bitlen((units.max(0) / (2000 / unit)) as u64).min(10) }
fn cents_ctx(units: i32, unit: i32, last_d: i64, last_v: u8) -> usize { C_CENTS + octave(units, unit) * 12 + (bitlen(last_d.unsigned_abs()) / 3).min(5) * 2 + (last_v == 0) as usize }
fn vol_ctx(units: i32, unit: i32, last_dv: i64, last_v: u8) -> usize { C_VOL + (last_v as usize >> 4) * 36 + (bitlen(last_dv.unsigned_abs()) / 2).min(5) * 6 + (octave(units, unit) / 2).min(5) }

pub fn pack_v4(data: &DecodedData, vol_db: bool, coarse: bool) -> String {
    let unit: i32 = if coarse { 5 } else { FREQ_UNIT_CENTI };
    let num_frames = data.frames.len();
    let num_osc = data.num_osc.min(u16::MAX as usize);
    let num_noise = data.num_noise_bands.min(u8::MAX as usize);
    let unit_hz = unit as f32 / 100.0;
    let to_units = |f: f32| (f.clamp(20.0, 20000.0) / unit_hz).round() as i32;
    let init: Vec<i32> = (0..num_osc).map(|oi| to_units(data.frames.first().and_then(|f| f.get(oi)).map(|x| x.0).unwrap_or(440.0))).collect();
    let mut units = init.clone();
    let mut ferr = vec![0.0f32; num_osc];
    let mut vol_state = vec![0u8; num_osc];
    let mut last_d = vec![0i64; num_osc];
    let mut last_dv = vec![0i64; num_osc];
    let mut noise_state = vec![0u8; num_noise];
    let stereo = !data.pans.is_empty() || !data.noise_pans.is_empty();
    let mut pan_state = vec![PAN_CENTRE; num_osc];
    let mut noise_pan_state = vec![PAN_CENTRE; num_noise];
    let mut ctx = vec![Rice::new(); C_TOTAL];
    let mut onsets_by_frame: std::collections::HashMap<usize, Vec<Onset>> = std::collections::HashMap::new();
    for o in &data.onsets { onsets_by_frame.entry(o.frame).or_default().push(*o); }
    for list in onsets_by_frame.values_mut() { list.sort_by_key(|o| o.bin); list.dedup_by_key(|o| o.bin); }
    let mut packets: Vec<(u16, Vec<u8>)> = Vec::new();

    for packet_start in (0..num_frames).step_by(ROBLOX_PACKET_FRAMES) {
        let packet_end = (packet_start + ROBLOX_PACKET_FRAMES).min(num_frames);
        let mut w = BitWriter::new();
        for fi in packet_start..packet_end {
            let frame = &data.frames[fi];
            let mut upd: Vec<(usize, i32, u8)> = Vec::new();
            for oi in 0..num_osc {
                let (freq, vol) = frame.get(oi).copied().unwrap_or((units[oi] as f32 * unit_hz, 0.0));
                let q_vol = quant_vol(vol, vol_db);
                let target = (freq + ferr[oi]).clamp(20.0, 20000.0);
                let q = to_units(target);
                ferr[oi] = if vol > 0.0 { (target - q as f32 * unit_hz).clamp(-50.0, 50.0) } else { 0.0 };
                if q != units[oi] || q_vol != vol_state[oi] { upd.push((oi, q, q_vol)); }
            }
            let mut noise_upd: Vec<(usize, u8)> = Vec::new();
            if let Some(bands) = data.noise_frames.get(fi) {
                for bi in 0..num_noise {
                    let q = bands.get(bi).copied().map(|v| quant_vol(v, vol_db)).unwrap_or(0);
                    if q != noise_state[bi] { noise_upd.push((bi, q)); }
                }
            }
            let transient = data.transients.get(fi).copied().map(quant_u8).unwrap_or(0);
            let frame_onsets: &[Onset] = onsets_by_frame.get(&fi).map(|v| v.as_slice()).unwrap_or(&[]);
            let mut pan_upd: [Vec<(usize, u8)>; 2] = [Vec::new(), Vec::new()];
            if let Some(row) = data.pans.get(fi) { for oi in 0..num_osc.min(row.len()) { if row[oi] != pan_state[oi] { pan_upd[0].push((oi, row[oi])); } } }
            if let Some(row) = data.noise_pans.get(fi) { for bi in 0..num_noise.min(row.len()) { if row[bi] != noise_pan_state[bi] { pan_upd[1].push((bi, row[bi])); } } }

            w.put(!upd.is_empty() as u64, 1);
            w.put(!noise_upd.is_empty() as u64, 1);
            w.put((transient > 0) as u64, 1);
            w.put(!frame_onsets.is_empty() as u64, 1);
            w.put(!pan_upd[0].is_empty() as u64, 1);
            w.put(!pan_upd[1].is_empty() as u64, 1);

            if !upd.is_empty() {
                let mut is_upd = vec![false; num_osc];
                for u in &upd { is_upd[u.0] = true; }
                let skipped: Vec<usize> = (0..num_osc).filter(|&o| !is_upd[o]).collect();
                w.rice(&mut ctx[C_SKN], skipped.len() as u64);
                let mut prev = -1i64;
                for &o in &skipped { w.rice(&mut ctx[C_SKG], (o as i64 - prev - 1) as u64); prev = o as i64; }
                for &(oi, q, v) in &upd {
                    let d = (q - units[oi]) as i64;
                    let c = cents_ctx(units[oi], unit, last_d[oi], vol_state[oi]);
                    w.rice(&mut ctx[c], zz(d));
                    let dv = v as i64 - vol_state[oi] as i64;
                    let cv = vol_ctx(units[oi], unit, last_dv[oi], vol_state[oi]);
                    w.rice(&mut ctx[cv], zz(dv));
                    last_d[oi] = d; last_dv[oi] = dv; units[oi] = q; vol_state[oi] = v;
                }
            }
            if !noise_upd.is_empty() {
                w.rice(&mut ctx[C_NCNT], noise_upd.len() as u64);
                let mut prev = -1i64;
                for &(bi, v) in &noise_upd {
                    w.rice(&mut ctx[C_NGAP], (bi as i64 - prev - 1) as u64); prev = bi as i64;
                    let c = C_NVOL + (noise_state[bi] as usize >> 5);
                    w.rice(&mut ctx[c], zz(v as i64 - noise_state[bi] as i64));
                    noise_state[bi] = v;
                }
            }
            if transient > 0 { w.put(transient as u64, 8); }
            if !frame_onsets.is_empty() {
                w.rice(&mut ctx[C_OCNT], frame_onsets.len() as u64);
                let mut prev = -1i64;
                for o in frame_onsets {
                    w.rice(&mut ctx[C_OGAP], (o.bin as i64 - prev - 1).max(0) as u64); prev = o.bin as i64;
                    w.rice(&mut ctx[C_OOFF], (o.offset * 48000.0).round().max(0.0) as u64);
                    w.put(((normalise_phase(o.phase) / (2.0 * PI) * 256.0).round() as u32 % 256) as u64, 8);
                }
            }
            for (side, list) in pan_upd.iter().enumerate() {
                if list.is_empty() { continue; }
                w.rice(&mut ctx[C_PCNT + side], list.len() as u64);
                let mut prev = -1i64;
                for &(idx, pan) in list {
                    w.rice(&mut ctx[C_PGAP + side], (idx as i64 - prev - 1) as u64); prev = idx as i64;
                    w.put(pan as u64, 5);
                    if side == 0 { pan_state[idx] = pan; } else { noise_pan_state[idx] = pan; }
                }
            }
        }
        packets.push(((packet_end - packet_start) as u16, w.buf));
    }

    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    bytes.push(4u8);
    bytes.push((if vol_db { 1u8 } else { 0u8 }) | (if stereo { 2u8 } else { 0u8 }) | 4u8 | (if unit == 5 { FLAG_COARSE_UNIT } else { 0 }));
    bytes.extend_from_slice(&data.fps.to_le_bytes());
    bytes.extend_from_slice(&(num_frames as u32).to_le_bytes());
    bytes.extend_from_slice(&(num_osc as u16).to_le_bytes());
    bytes.push(num_noise as u8);
    bytes.extend_from_slice(&data.global_norm.to_le_bytes());
    bytes.extend_from_slice(&data.original_peak.to_le_bytes());
    bytes.extend_from_slice(&(ROBLOX_PACKET_FRAMES as u16).to_le_bytes());
    for &u in &init { write_var_u32(&mut bytes, u.max(0) as u32); }
    for oi in 0..num_osc {
        let phase = data.init_phases.get(oi).copied().unwrap_or(0.0);
        bytes.extend_from_slice(&phase_to_u16(phase).to_le_bytes());
    }
    bytes.extend_from_slice(&(packets.len() as u32).to_le_bytes());
    for (frame_count, packet) in packets {
        bytes.extend_from_slice(&frame_count.to_le_bytes());
        bytes.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&packet);
    }
    b85_encode(&bytes)
}

pub fn decode_v4(bytes: &[u8]) -> Result<DecodedData, Box<dyn std::error::Error>> {
    let mut cur = 5usize;
    let flags = bytes[cur]; cur += 1;
    let vol_db = flags & 1 != 0;
    let stereo = flags & 2 != 0;
    let db_floor = if flags & 4 != 0 { DB_FLOOR } else { LEGACY_DB_FLOOR };
    let unit = if flags & FLAG_COARSE_UNIT != 0 { 5 } else { 1 };
    let fps = LE::read_f32(&bytes[cur..]); cur += 4;
    let num_frames = LE::read_u32(&bytes[cur..]) as usize; cur += 4;
    let num_osc = LE::read_u16(&bytes[cur..]) as usize; cur += 2;
    let num_noise = bytes[cur] as usize; cur += 1;
    let global_norm = LE::read_f32(&bytes[cur..]); cur += 4;
    let original_peak = LE::read_f32(&bytes[cur..]); cur += 4;
    cur += 2;
    let mut units: Vec<i32> = Vec::with_capacity(num_osc);
    for _ in 0..num_osc { units.push(read_var_u32(bytes, &mut cur)? as i32); }
    let mut init_phases = vec![0.0f32; num_osc];
    for oi in 0..num_osc { init_phases[oi] = u16_to_phase(LE::read_u16(&bytes[cur..])); cur += 2; }
    let num_packets = LE::read_u32(&bytes[cur..]) as usize; cur += 4;
    let mut vol_state = vec![0u8; num_osc];
    let mut last_d = vec![0i64; num_osc];
    let mut last_dv = vec![0i64; num_osc];
    let mut noise_state = vec![0u8; num_noise];
    let mut pan_state = vec![PAN_CENTRE; num_osc];
    let mut noise_pan_state = vec![PAN_CENTRE; num_noise];
    let mut ctx = vec![Rice::new(); C_TOTAL];
    let (mut frames, mut noise_frames, mut transients) = (Vec::with_capacity(num_frames), Vec::with_capacity(num_frames), Vec::with_capacity(num_frames));
    let (mut pans, mut noise_pans) = (Vec::new(), Vec::new());
    let mut onsets: Vec<Onset> = Vec::new();
    let unit_hz = unit as f32 / 100.0;
    for _ in 0..num_packets {
        let frame_count = LE::read_u16(&bytes[cur..]) as usize; cur += 2;
        let len = LE::read_u32(&bytes[cur..]) as usize; cur += 4;
        if cur + len > bytes.len() { return Err("Truncated packet".into()); }
        let mut r = BitReader { buf: &bytes[cur..cur + len], bit: 0 };
        for _ in 0..frame_count {
            if frames.len() >= num_frames { break; }
            let has = r.get(6);
            if has & 1 != 0 {
                let nskip = r.rice(&mut ctx[C_SKN]) as usize;
                let mut skipped = vec![false; num_osc];
                let mut prev = -1i64;
                for _ in 0..nskip { prev += r.rice(&mut ctx[C_SKG]) as i64 + 1; if (prev as usize) < num_osc { skipped[prev as usize] = true; } }
                for oi in 0..num_osc {
                    if skipped[oi] { continue; }
                    let c = cents_ctx(units[oi], unit, last_d[oi], vol_state[oi]);
                    let d = unzz(r.rice(&mut ctx[c]));
                    let cv = vol_ctx(units[oi], unit, last_dv[oi], vol_state[oi]);
                    let dv = unzz(r.rice(&mut ctx[cv]));
                    last_d[oi] = d; last_dv[oi] = dv;
                    units[oi] += d as i32;
                    vol_state[oi] = (vol_state[oi] as i64 + dv).clamp(0, 255) as u8;
                }
            }
            if has & 2 != 0 {
                let n = r.rice(&mut ctx[C_NCNT]) as usize;
                let mut prev = -1i64;
                for _ in 0..n {
                    prev += r.rice(&mut ctx[C_NGAP]) as i64 + 1;
                    let bi = prev as usize;
                    let base = noise_state.get(bi).copied().unwrap_or(0);
                    let c = C_NVOL + (base as usize >> 5);
                    let v = (base as i64 + unzz(r.rice(&mut ctx[c]))).clamp(0, 255) as u8;
                    if bi < num_noise { noise_state[bi] = v; }
                }
            }
            let transient = if has & 4 != 0 { r.get(8) as f32 / 255.0 } else { 0.0 };
            if has & 8 != 0 {
                let n = r.rice(&mut ctx[C_OCNT]) as usize;
                let mut prev = -1i64;
                for _ in 0..n {
                    prev += r.rice(&mut ctx[C_OGAP]) as i64 + 1;
                    let offset = r.rice(&mut ctx[C_OOFF]) as f32 / 48000.0;
                    let phase = r.get(8) as f32 / 256.0 * 2.0 * PI;
                    onsets.push(Onset { frame: frames.len(), bin: prev as usize, offset, phase, strength: 0.0 });
                }
            }
            for side in 0..2 {
                if has & (16 << side) == 0 { continue; }
                let n = r.rice(&mut ctx[C_PCNT + side]) as usize;
                let mut prev = -1i64;
                for _ in 0..n {
                    prev += r.rice(&mut ctx[C_PGAP + side]) as i64 + 1;
                    let pan = r.get(5) as u8;
                    let st = if side == 0 { &mut pan_state } else { &mut noise_pan_state };
                    if let Some(v) = st.get_mut(prev as usize) { *v = pan; }
                }
            }
            if stereo { pans.push(pan_state.clone()); noise_pans.push(noise_pan_state.clone()); }
            frames.push(units.iter().zip(vol_state.iter()).map(|(&u, &v)| ((u as f32 * unit_hz).clamp(20.0, 20000.0), dequant_vol(v, vol_db, db_floor))).collect());
            noise_frames.push(noise_state.iter().map(|&v| dequant_vol(v, vol_db, db_floor)).collect());
            transients.push(transient);
        }
        cur += len;
    }
    Ok(DecodedData { fps, num_osc, num_noise_bands: num_noise, frames, noise_frames, transients, init_phases, global_norm, original_peak, onsets, pans, noise_pans })
}

pub const B85: &[u8] = b"!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\^_`abcdefghijklmnopqrstuvwxy";

pub fn b85_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 5 / 4 + 16);
    out.push('~');
    let mut len = bytes.len() as u32;
    let mut head = [0u8; 5];
    for d in head.iter_mut().rev() { *d = B85[(len % 85) as usize]; len /= 85; }
    out.push_str(std::str::from_utf8(&head).unwrap());
    for chunk in bytes.chunks(4) {
        let mut b = [0u8; 4];
        b[..chunk.len()].copy_from_slice(chunk);
        let mut v = u32::from_be_bytes(b);
        let mut digits = [0u8; 5];
        for d in digits.iter_mut().rev() { *d = B85[(v % 85) as usize]; v /= 85; }
        out.push_str(std::str::from_utf8(&digits).unwrap());
    }
    out
}

pub fn b85_decode(text: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut lut = [255u8; 256];
    for (i, &c) in B85.iter().enumerate() { lut[c as usize] = i as u8; }
    let t: Vec<u8> = text.bytes().filter(|c| lut[*c as usize] != 255).collect();
    if t.len() < 5 { return Err("Truncated base85".into()); }
    let mut len = 0u64;
    for &c in &t[..5] { len = len * 85 + lut[c as usize] as u64; }
    let mut out = Vec::with_capacity(len as usize + 4);
    for group in t[5..].chunks(5) {
        if group.len() < 5 { break; }
        let mut v = 0u64;
        for &c in group { v = v * 85 + lut[c as usize] as u64; }
        out.extend_from_slice(&(v as u32).to_be_bytes());
    }
    out.truncate(len as usize);
    Ok(out)
}
