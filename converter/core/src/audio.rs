use std::f32::consts::PI;
use rustfft::FftPlanner;
use num_complex::Complex;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::formats::FormatOptions;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::audio::SampleBuffer;

pub fn hann(i: usize, n: usize) -> f32 {
    0.5 * (1.0 - (2.0 * PI * i as f32 / (n as f32 - 1.0)).cos())
}

pub fn normalise_peak(audio: &mut [f32], target: f32) {
    let peak = audio.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    if peak > 1e-9 {
        let scale = target / peak;
        for s in audio.iter_mut() { *s *= scale; }
    }
}

pub fn hann_kernel(n: usize) -> Vec<f32> {
    let res = 16usize;
    let half = 4usize;
    let len = 2 * half * res + 1;
    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(n);
    let win: Vec<f32> = (0..n).map(|i| hann(i, n)).collect();
    let mut out = vec![0.0f32; len];
    let base_bin = n / 8;
    for j in 0..res {
        let frac = j as f32 / res as f32;
        let f = (base_bin as f32 + frac) / n as f32;
        let mut buf: Vec<Complex<f32>> = (0..n).map(|i| Complex::new((2.0 * PI * f * i as f32).cos() * win[i], 0.0)).collect();
        fft.process(&mut buf);
        for k in 0..=(2 * half) {
            let bin = base_bin + k - half;
            let off = k as f32 - half as f32 - frac;
            let idx = ((off + half as f32) * res as f32).round() as isize;
            if idx >= 0 && (idx as usize) < len { out[idx as usize] = buf[bin].norm_sqr(); }
        }
    }
    let mx = out.iter().cloned().fold(0.0f32, f32::max).max(1e-20);
    for v in out.iter_mut() { *v /= mx; }
    for i in 1..len - 1 { if out[i] == 0.0 { out[i] = 0.5 * (out[i - 1] + out[i + 1]); } }
    out
}

pub fn audio_rms(v: &[f32]) -> f32 {
    (v.iter().map(|x|x*x).sum::<f32>()/v.len().max(1) as f32).sqrt()
}

pub fn load_audio_lr(data:Vec<u8>) -> Result<(Vec<f32>,Vec<f32>), Box<dyn std::error::Error>> {
    let cursor=std::io::Cursor::new(data);
    let mss=MediaSourceStream::new(Box::new(cursor),Default::default());
    let probed=symphonia::default::get_probe().format(&Hint::new(),mss,&FormatOptions::default(),&MetadataOptions::default())?;
    let mut format=probed.format;
    let track=format.default_track().ok_or("No track")?;
    let in_sr=track.codec_params.sample_rate.unwrap_or(44100) as f64;
    let mut decoder=symphonia::default::get_codecs().make(&track.codec_params,&DecoderOptions::default())?;
    let mut left=Vec::new();
    let mut right=Vec::new();
    let track_id=track.id;
    loop {
        let packet=match format.next_packet(){
            Ok(p)=>p,
            Err(symphonia::core::errors::Error::ResetRequired)=>{decoder.reset();continue}
            Err(_)=>break,
        };
        if packet.track_id()!=track_id {continue}
        let decoded=match decoder.decode(&packet){
            Ok(d)=>d,
            Err(symphonia::core::errors::Error::DecodeError(_))=>continue,
            Err(e)=>return Err(e.into()),
        };
        let spec=*decoded.spec();
        let nch=spec.channels.count().max(1);
        let mut sb=SampleBuffer::<f32>::new(decoded.capacity() as u64,spec);
        sb.copy_interleaved_ref(decoded);
        let r=nch.min(2)-1;
        for frame in sb.samples().chunks(nch){
            left.push(frame[0]);
            right.push(frame[r]);
        }
    }
    if left.is_empty(){return Err("No audio found in file".into())}
    if (in_sr-44100.0).abs()>0.5 && left.len()>1 {
        let ratio=in_sr/44100.0;
        let rs=|x:&[f32]|{let out_len=((x.len() as f64)/ratio) as usize;(0..out_len).map(|i|{let p=i as f64*ratio;let j=p as usize;let f=(p-j as f64) as f32;let a=x[j];let b=*x.get(j+1).unwrap_or(&a);a+(b-a)*f}).collect::<Vec<f32>>()};
        return Ok((rs(&left),rs(&right)));
    }
    Ok((left,right))
}
