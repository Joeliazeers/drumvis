//! Decode audio files (MP3/WAV/FLAC/OGG/…) into stereo f32 at a target rate.

use anyhow::{anyhow, bail, Context, Result};
use rubato::{FftFixedIn, Resampler};
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

#[derive(Debug, Clone)]
pub struct AudioBuf {
    /// Interleaved stereo samples.
    pub data: Vec<f32>,
    pub sr: u32,
}

impl AudioBuf {
    pub fn frames(&self) -> usize {
        self.data.len() / 2
    }
    pub fn duration(&self) -> f64 {
        self.frames() as f64 / self.sr.max(1) as f64
    }
    pub fn mono(&self) -> Vec<f32> {
        self.data.as_chunks::<2>().0.iter().map(|f| (f[0] + f[1]) * 0.5).collect()
    }
}

pub fn decode_file(path: &Path, target_sr: u32) -> Result<AudioBuf> {
    let file = std::fs::File::open(path).with_context(|| format!("Tidak bisa membuka {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| anyhow!("Format audio tidak dikenali: {e}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .context("File tidak berisi track audio.")?;
    let track_id = track.id;
    let src_sr = track.codec_params.sample_rate.context("Sample rate tidak diketahui.")?;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| anyhow!("Codec audio tidak didukung: {e}"))?;

    let mut stereo: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => {
                if stereo.is_empty() {
                    bail!("Gagal membaca audio: {e}");
                }
                break;
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => bail!("Gagal decode audio: {e}"),
        };
        let spec = *decoded.spec();
        let chans = spec.channels.count().max(1);
        let sb = sample_buf.get_or_insert_with(|| SampleBuffer::new(decoded.capacity() as u64, spec));
        if sb.capacity() < decoded.capacity() * chans {
            *sb = SampleBuffer::new(decoded.capacity() as u64, spec);
        }
        sb.copy_interleaved_ref(decoded);
        for f in sb.samples().chunks(chans) {
            let l = f[0];
            let r = if chans > 1 { f[1] } else { f[0] };
            stereo.push(l);
            stereo.push(r);
        }
    }
    if stereo.is_empty() {
        bail!("File audio kosong.");
    }
    let data = if src_sr == target_sr { stereo } else { resample_stereo(&stereo, src_sr, target_sr)? };
    Ok(AudioBuf { data, sr: target_sr })
}

/// High-quality FFT resampling of interleaved stereo.
pub fn resample_stereo(input: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    const CHUNK: usize = 4096;
    let frames = input.len() / 2;
    let mut rs = FftFixedIn::<f32>::new(from as usize, to as usize, CHUNK, 2, 2).map_err(|e| anyhow!("Resampler: {e}"))?;
    let delay = rs.output_delay();
    let expected = (frames as f64 * to as f64 / from as f64).round() as usize;
    let mut out_l = Vec::with_capacity(expected + CHUNK);
    let mut out_r = Vec::with_capacity(expected + CHUNK);
    let mut pos = 0;
    let mut chans = vec![Vec::with_capacity(CHUNK), Vec::with_capacity(CHUNK)];
    while pos < frames {
        let need = rs.input_frames_next();
        let end = (pos + need).min(frames);
        chans[0].clear();
        chans[1].clear();
        for f in input[pos * 2..end * 2].as_chunks::<2>().0 {
            chans[0].push(f[0]);
            chans[1].push(f[1]);
        }
        let res = if end - pos == need { rs.process(&chans, None) } else { rs.process_partial(Some(&chans), None) }.map_err(|e| anyhow!("Resampler: {e}"))?;
        out_l.extend_from_slice(&res[0]);
        out_r.extend_from_slice(&res[1]);
        pos = end;
    }
    // Flush the resampler's internal delay.
    while out_l.len() < expected + delay {
        let res = rs.process_partial::<Vec<f32>>(None, None).map_err(|e| anyhow!("Resampler: {e}"))?;
        if res[0].is_empty() {
            break;
        }
        out_l.extend_from_slice(&res[0]);
        out_r.extend_from_slice(&res[1]);
    }
    let start = delay.min(out_l.len());
    let end = (start + expected).min(out_l.len());
    let mut out = Vec::with_capacity((end - start) * 2);
    for i in start..end {
        out.push(out_l[i]);
        out.push(out_r[i]);
    }
    out.resize(expected * 2, 0.0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("drumvis-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    /// Minimal 16-bit PCM WAV writer.
    fn write_wav(path: &Path, sr: u32, channels: u16, samples: &[i16]) {
        let data_len = (samples.len() * 2) as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&sr.to_le_bytes());
        b.extend_from_slice(&(sr * channels as u32 * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn decode_resample_duration() {
        let p = temp_path("mono44k.wav");
        let samples: Vec<i16> = (0..44_100).map(|i| ((i as f32 / 44_100.0 * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16).collect();
        write_wav(&p, 44_100, 1, &samples);
        let buf = decode_file(&p, 48_000).unwrap();
        assert_eq!(buf.sr, 48_000);
        assert!((buf.duration() - 1.0).abs() < 0.01, "duration {}", buf.duration());
        let peak = buf.data.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.2 && peak < 0.3, "peak {peak}");
        // mono duplicated into both channels
        let mid = buf.frames() / 2;
        assert!((buf.data[mid * 2] - buf.data[mid * 2 + 1]).abs() < 1e-6);
    }

    #[test]
    fn decode_same_rate_stereo() {
        let p = temp_path("stereo48k.wav");
        let samples: Vec<i16> = (0..48_000).flat_map(|_| [1000i16, -1000]).collect();
        write_wav(&p, 48_000, 2, &samples);
        let buf = decode_file(&p, 48_000).unwrap();
        assert_eq!(buf.frames(), 48_000);
        assert!(buf.data[0] > 0.0 && buf.data[1] < 0.0);
    }

    #[test]
    fn decode_garbage_is_err() {
        let p = temp_path("garbage.mp3");
        std::fs::write(&p, b"definitely not audio data, just text").unwrap();
        assert!(decode_file(&p, 48_000).is_err());
        assert!(decode_file(Path::new("/nonexistent/file.wav"), 48_000).is_err());
    }
}
