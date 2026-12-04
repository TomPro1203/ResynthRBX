use crate::*;
use std::f32::consts::PI;
use base64::{Engine as _, engine::general_purpose};
use byteorder::{LE, ByteOrder};
use std::path::Path;

pub fn decode_song(bytes: &[u8]) -> Result<DecodedData, Box<dyn std::error::Error>> {
    let mut cur = 4usize;
    if cur + 2 > bytes.len() {
        return Err("Truncated header".into());
    }
    let version = bytes[cur]; cur += 1;
    let flags = bytes[cur]; cur += 1;
    let vol_db = flags & 1 != 0;
    let stereo = flags & 2 != 0;
    let db_floor = if flags & 4 != 0 { DB_FLOOR } else { LEGACY_DB_FLOOR };
    if version != 2 && version != 3 {
        return Err(format!("Unsupported RBX version {}", version).into());
    }
    if cur + 4 + 4 + 2 + 1 + 4 + 4 + 2 > bytes.len() {
        return Err("Truncated metadata".into());
    }
    let fps = LE::read_f32(&bytes[cur..]); cur += 4;
    let num_frames = LE::read_u32(&bytes[cur..]) as usize; cur += 4;
    let num_osc = LE::read_u16(&bytes[cur..]) as usize; cur += 2;
    let num_noise_bands = bytes[cur] as usize; cur += 1;
    let global_norm = LE::read_f32(&bytes[cur..]); cur += 4;
    let original_peak = LE::read_f32(&bytes[cur..]); cur += 4;
    let _packet_frames = LE::read_u16(&bytes[cur..]) as usize; cur += 2;

    let mut cent_state = Vec::with_capacity(num_osc);
    for _ in 0..num_osc {
        cent_state.push(read_var_u32(bytes, &mut cur)? as i32);
    }
    let mut init_phases = vec![0.0f32; num_osc];
    if version >= 3 {
        if cur + num_osc * 2 > bytes.len() {
            return Err("Truncated phase table".into());
        }
        for oi in 0..num_osc {
            init_phases[oi] = u16_to_phase(LE::read_u16(&bytes[cur..]));
            cur += 2;
        }
    }
    if cur + 4 > bytes.len() {
        return Err("Missing packet count".into());
    }
    let num_packets = LE::read_u32(&bytes[cur..]) as usize; cur += 4;

    let mut vol_state = vec![0u8; num_osc];
    let mut noise_state = vec![0u8; num_noise_bands];
    let mut frames = Vec::with_capacity(num_frames);
    let mut noise_frames = Vec::with_capacity(num_frames);
    let mut transients = Vec::with_capacity(num_frames);
    let mut onsets: Vec<Onset> = Vec::new();
    let mut pan_state = vec![PAN_CENTRE; num_osc];
    let mut noise_pan_state = vec![PAN_CENTRE; num_noise_bands];
    let mut pans: Vec<Vec<u8>> = Vec::new();
    let mut noise_pans: Vec<Vec<u8>> = Vec::new();

    for _ in 0..num_packets {
        if cur + 6 > bytes.len() {
            return Err("Truncated packet header".into());
        }
        let frame_count = LE::read_u16(&bytes[cur..]) as usize; cur += 2;
        let packet_len = LE::read_u32(&bytes[cur..]) as usize; cur += 4;
        let packet_end = cur + packet_len;
        if packet_end > bytes.len() {
            return Err("Truncated packet body".into());
        }
        let mut pcur = cur;
        let target_frames = frames.len() + frame_count;
        while pcur < packet_end && frames.len() < target_frames && frames.len() < num_frames {
            let tag = bytes[pcur]; pcur += 1;
            if tag == 0 {
                let repeat = read_var_u32(bytes, &mut pcur)? as usize;
                for _ in 0..repeat {
                    if frames.len() >= target_frames || frames.len() >= num_frames {
                        break;
                    }
                    let frame: Vec<(f32, f32)> = cent_state.iter()
                        .zip(vol_state.iter())
                        .map(|(&c, &v)| (cents_to_freq(c), dequant_vol(v, vol_db, db_floor)))
                        .collect();
                    frames.push(frame);
                    noise_frames.push(noise_state.iter().map(|&v| dequant_vol(v, vol_db, db_floor)).collect());
                    transients.push(0.0);
                    if stereo { pans.push(pan_state.clone()); noise_pans.push(noise_pan_state.clone()); }
                }
                continue;
            }

            if tag & 0x01 != 0 {
                let count = read_var_u32(bytes, &mut pcur)? as usize;
                let mut idx = -1i32;
                for _ in 0..count {
                    idx += read_var_u32(bytes, &mut pcur)? as i32 + 1;
                    let cents_delta = zigzag_decode_i32(read_var_u32(bytes, &mut pcur)?);
                    if pcur >= bytes.len() {
                        return Err("Truncated oscillator update".into());
                    }
                    let vol = bytes[pcur]; pcur += 1;
                    let oi = idx as usize;
                    if oi < num_osc {
                        cent_state[oi] += cents_delta;
                        vol_state[oi] = vol;
                    }
                }
            }

            if tag & 0x02 != 0 {
                let count = read_var_u32(bytes, &mut pcur)? as usize;
                let mut idx = -1i32;
                for _ in 0..count {
                    idx += read_var_u32(bytes, &mut pcur)? as i32 + 1;
                    if pcur >= bytes.len() {
                        return Err("Truncated noise update".into());
                    }
                    let vol = bytes[pcur]; pcur += 1;
                    let bi = idx as usize;
                    if bi < num_noise_bands {
                        noise_state[bi] = vol;
                    }
                }
            }

            let transient = if tag & 0x04 != 0 {
                if pcur >= bytes.len() {
                    return Err("Truncated transient update".into());
                }
                let v = bytes[pcur] as f32 / 255.0;
                pcur += 1;
                v
            } else {
                0.0
            };

            if tag & 0x08 != 0 {
                let count = read_var_u32(bytes, &mut pcur)? as usize;
                let mut idx = -1i32;
                for _ in 0..count {
                    idx += read_var_u32(bytes, &mut pcur)? as i32 + 1;
                    let offset = read_var_u32(bytes, &mut pcur)? as f32 / 48000.0;
                    if pcur >= bytes.len() {
                        return Err("Truncated onset".into());
                    }
                    let phase = bytes[pcur] as f32 / 256.0 * 2.0 * PI;
                    pcur += 1;
                    onsets.push(Onset { frame: frames.len(), bin: idx as usize, offset, phase, strength: 0.0 });
                }
            }

            for (bit, state) in [(0x10u8, &mut pan_state), (0x20u8, &mut noise_pan_state)] {
                if tag & bit == 0 { continue; }
                let count = read_var_u32(bytes, &mut pcur)? as usize;
                let mut idx = -1i32;
                for _ in 0..count {
                    idx += read_var_u32(bytes, &mut pcur)? as i32 + 1;
                    if pcur >= bytes.len() { return Err("Truncated pan update".into()); }
                    let pan = bytes[pcur]; pcur += 1;
                    if let Some(v) = state.get_mut(idx as usize) { *v = pan; }
                }
            }
            if stereo { pans.push(pan_state.clone()); noise_pans.push(noise_pan_state.clone()); }

            let frame: Vec<(f32, f32)> = cent_state.iter()
                .zip(vol_state.iter())
                .map(|(&c, &v)| (cents_to_freq(c), dequant_vol(v, vol_db, db_floor)))
                .collect();
            frames.push(frame);
            noise_frames.push(noise_state.iter().map(|&v| dequant_vol(v, vol_db, db_floor)).collect());
            transients.push(transient);
        }
        cur = packet_end;
    }

    Ok(DecodedData {
        fps,
        num_osc,
        num_noise_bands,
        frames,
        noise_frames,
        transients,
        init_phases,
        global_norm,
        original_peak,
        onsets,
        pans,
        noise_pans,
    })
}

pub fn decode_b64(raw:&str) -> Result<DecodedData, Box<dyn std::error::Error>> {
    if let Some(rest) = raw.trim_start().strip_prefix('~') {
        let bytes = v4::b85_decode(rest)?;
        if bytes.get(4) == Some(&4) { return v4::decode_v4(&bytes); }
        return decode_song(&bytes);
    }
    let clean: String=raw.chars().filter(|c|c.is_alphanumeric()||*c=='+'||*c=='/'||*c=='=').collect();
    let bytes=general_purpose::STANDARD.decode(&clean)?;
    if bytes.starts_with(MAGIC) {
        if bytes.get(4) == Some(&4) { return v4::decode_v4(&bytes); }
        return decode_song(&bytes);
    }

    let mut cur=0usize;
    let fps            =LE::read_f32(&bytes[cur..]); cur+=4;
    let num_frames     =LE::read_u32(&bytes[cur..]) as usize; cur+=4;
    let num_osc        =LE::read_u16(&bytes[cur..]) as usize; cur+=2;
    let num_noise_bands=if cur<bytes.len(){bytes[cur] as usize}else{0}; cur+=1;

    let mut cur_freqs  =vec![440.0f32; num_osc];
    let mut frames     =Vec::with_capacity(num_frames);
    let mut noise_frames=Vec::with_capacity(num_frames);
    let mut transients =Vec::with_capacity(num_frames);

    let frame_size = num_osc * 3 + num_noise_bands;
    for _ in 0..num_frames {
        if cur + frame_size > bytes.len() { break; }
        let mut frame = vec![(0.0f32,0.0f32); num_osc];
        for oi in 0..num_osc {
            let base = cur + oi*3;
            let delta = LE::read_i16(&bytes[base..]) as f32 * 0.01;
            let vol   = bytes[base+2] as f32 / 255.0;
            cur_freqs[oi] += delta;
            frame[oi] = (cur_freqs[oi], vol);
        }
        cur += num_osc * 3;
        let bands: Vec<f32> = (0..num_noise_bands).map(|b| bytes[cur+b] as f32/255.0).collect();
        cur += num_noise_bands;
        frames.push(frame);
        noise_frames.push(bands);
        transients.push(0.0);
    }
    Ok(DecodedData{fps,num_osc,num_noise_bands,frames,noise_frames,transients,
        init_phases:vec![0.0;num_osc], global_norm:0.3, original_peak:1.0, onsets:vec![], pans:vec![], noise_pans:vec![]})
}

pub fn write_rbxmx(b64: &str, name: &str, dst: &Path) -> Result<usize, String> {
    let chunk = 190000usize;
    let bytes = b64.as_bytes();
    let mut out = String::with_capacity(b64.len() + 4096);
    out.push_str("<roblox xmlns:xmime=\"http://www.w3.org/2005/05/xmlmime\" version=\"4\">");
    out.push_str(&format!("<Item class=\"Folder\" referent=\"RBX0\"><Properties><string name=\"Name\">{}</string></Properties>", name));
    let mut n = 0usize;
    for (k, c) in bytes.chunks(chunk).enumerate() {
        n += 1;
        out.push_str(&format!("<Item class=\"ModuleScript\" referent=\"RBX{}\"><Properties><string name=\"Name\">Chunk{}</string><ProtectedString name=\"Source\"><![CDATA[return [==[{}]==]]]></ProtectedString></Properties></Item>", k + 1, k + 1, std::str::from_utf8(c).map_err(|e| e.to_string())?));
    }
    out.push_str("</Item></roblox>");
    std::fs::write(dst, out).map_err(|e| format!("Can't save {} ({})", dst.display(), e))?;
    Ok(n)
}
