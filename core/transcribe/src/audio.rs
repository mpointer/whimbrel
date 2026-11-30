//! Decodes a recording straight to mono f32 samples: one allocation, no intermediate
//! `Vec<i16>`. Reads a 16-bit PCM WAV or the 16-bit linear PCM CAF the Mac app records,
//! so the Mac no longer writes a temp WAV copy of every track before transcribing it.
//! Values are `i16 / 32768.0` and stereo is `(l + r) / 2`, the same as before.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::TranscribeError;

/// Mono f32 samples and the rate they were recorded at.
#[derive(Debug, Clone)]
pub struct Audio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// Reads `path` (WAV, or CAF by its `caff` magic) as mono f32.
pub fn read_audio(path: &Path) -> Result<Audio, TranscribeError> {
    let mut magic = [0u8; 4];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(|e| TranscribeError::Io(e.to_string()))?;
    if &magic == b"caff" { read_caf(path) } else { read_wav(path) }
}

/// Appends one i16 frame group to `out` as f32, downmixing stereo.
struct Sink {
    out: Vec<f32>,
    channels: usize,
    pending: Option<f32>,
}

impl Sink {
    fn new(channels: usize, capacity_samples: usize) -> Self {
        Self { out: Vec::with_capacity(capacity_samples / channels.max(1)), channels, pending: None }
    }
    fn push(&mut self, s: i16) {
        let f = s as f32 / 32768.0;
        if self.channels == 2 {
            match self.pending.take() {
                None => self.pending = Some(f),
                Some(l) => self.out.push((l + f) / 2.0),
            }
        } else {
            self.out.push(f);
        }
    }
}

fn read_wav(path: &Path) -> Result<Audio, TranscribeError> {
    let reader = hound::WavReader::open(path).map_err(|e| TranscribeError::Io(e.to_string()))?;
    let spec = reader.spec();
    if spec.channels != 1 && spec.channels != 2 {
        return Err(TranscribeError::Audio(format!("expected mono or stereo audio, got {} channels", spec.channels)));
    }
    let mut sink = Sink::new(spec.channels as usize, reader.len() as usize);
    for s in reader.into_samples::<i16>() {
        sink.push(s.map_err(|e| TranscribeError::Audio(e.to_string()))?);
    }
    Ok(Audio { samples: sink.out, sample_rate: spec.sample_rate })
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// A CAF of 16-bit integer linear PCM (either byte order), mono or stereo. Anything else
/// is an error, so the caller can convert it first.
fn read_caf(path: &Path) -> Result<Audio, TranscribeError> {
    let io = |e: std::io::Error| TranscribeError::Io(e.to_string());
    let bad = |m: &str| TranscribeError::Audio(format!("caf: {m}"));
    let mut r = BufReader::with_capacity(1 << 16, File::open(path).map_err(io)?);
    let mut head = [0u8; 8];
    r.read_exact(&mut head).map_err(io)?;
    if &head[..4] != b"caff" {
        return Err(bad("missing caff header"));
    }
    // (sample rate, channels, little endian)
    let mut desc: Option<(u32, usize, bool)> = None;
    loop {
        let mut ch = [0u8; 12];
        r.read_exact(&mut ch).map_err(|_| bad("no data chunk"))?;
        let size = i64::from_be_bytes(ch[4..12].try_into().unwrap());
        match &ch[..4] {
            b"desc" => {
                if size < 32 {
                    return Err(bad("short desc chunk"));
                }
                let mut d = [0u8; 32];
                r.read_exact(&mut d).map_err(io)?;
                let rate = f64::from_be_bytes(d[..8].try_into().unwrap());
                let flags = be_u32(&d[12..16]);
                let (bytes_per_packet, frames_per_packet, channels, bits) =
                    (be_u32(&d[16..20]), be_u32(&d[20..24]), be_u32(&d[24..28]) as usize, be_u32(&d[28..32]));
                if &d[8..12] != b"lpcm" || flags & 1 != 0 || bits != 16 || frames_per_packet != 1 {
                    return Err(bad("not 16-bit integer linear PCM"));
                }
                if !(1..=2).contains(&channels) || bytes_per_packet as usize != 2 * channels {
                    return Err(bad("expected mono or stereo packed 16-bit"));
                }
                desc = Some((rate.round() as u32, channels, flags & 2 != 0));
                std::io::copy(&mut r.by_ref().take((size - 32) as u64), &mut std::io::sink()).map_err(io)?;
            }
            b"data" => {
                let (rate, channels, little) = desc.ok_or_else(|| bad("data before desc"))?;
                let mut edit = [0u8; 4];
                r.read_exact(&mut edit).map_err(io)?;
                // A size of -1 (or one past the file, after an interrupted write) means "to the end".
                let file_len = std::fs::metadata(path).map_err(io)?.len();
                let body = if size < 4 { u64::MAX } else { (size - 4) as u64 };
                let body = body.min(file_len.saturating_sub(8 + 12 + 32 + 4));
                let mut sink = Sink::new(channels, (body / 2) as usize);
                let mut buf = vec![0u8; 1 << 16];
                let mut left = body;
                let mut carry: Option<u8> = None;
                while left > 0 {
                    let want = (buf.len() as u64).min(left) as usize;
                    let n = r.read(&mut buf[..want]).map_err(io)?;
                    if n == 0 {
                        break;
                    }
                    left -= n as u64;
                    let mut bytes = &buf[..n];
                    if let Some(lo) = carry.take() {
                        let pair = [lo, bytes[0]];
                        sink.push(if little { i16::from_le_bytes(pair) } else { i16::from_be_bytes(pair) });
                        bytes = &bytes[1..];
                    }
                    let chunks = bytes.chunks_exact(2);
                    if let [b] = chunks.remainder() {
                        carry = Some(*b);
                    }
                    for c in chunks {
                        let pair = [c[0], c[1]];
                        sink.push(if little { i16::from_le_bytes(pair) } else { i16::from_be_bytes(pair) });
                    }
                }
                return Ok(Audio { samples: sink.out, sample_rate: rate });
            }
            _ => {
                if size < 0 {
                    return Err(bad("unknown chunk of unknown size"));
                }
                std::io::copy(&mut r.by_ref().take(size as u64), &mut std::io::sink()).map_err(io)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caf_bytes(rate: f64, channels: u32, little: bool, samples: &[i16], data_size: i64, free: usize) -> Vec<u8> {
        let mut v = b"caff".to_vec();
        v.extend([0, 1, 0, 0]);
        v.extend(b"desc");
        v.extend(32i64.to_be_bytes());
        v.extend(rate.to_be_bytes());
        v.extend(b"lpcm");
        v.extend((if little { 2u32 } else { 0 }).to_be_bytes());
        v.extend((2 * channels).to_be_bytes());
        v.extend(1u32.to_be_bytes());
        v.extend(channels.to_be_bytes());
        v.extend(16u32.to_be_bytes());
        v.extend(b"free");
        v.extend((free as i64).to_be_bytes());
        v.extend(vec![0u8; free]);
        v.extend(b"data");
        v.extend(data_size.to_be_bytes());
        v.extend(0u32.to_be_bytes());
        for s in samples {
            v.extend(if little { s.to_le_bytes() } else { s.to_be_bytes() });
        }
        v
    }

    fn write_tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("transcribe-audio-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn wav(path: &Path, channels: u16, samples: &[i16]) {
        let spec = hound::WavSpec { channels, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in samples {
            w.write_sample(*s).unwrap();
        }
        w.finalize().unwrap();
    }

    fn pattern(n: usize) -> Vec<i16> {
        (0..n).map(|i| ((i as i32 * 7919) % 65536 - 32768) as i16).collect()
    }

    #[test]
    fn caf_matches_wav_sample_for_sample() {
        let s = pattern(100_003);
        let caf = write_tmp("a.caf", &caf_bytes(16000.0, 1, true, &s, (s.len() * 2 + 4) as i64, 4016));
        let w = write_tmp("a.wav", &[]);
        wav(&w, 1, &s);
        let (a, b) = (read_audio(&caf).unwrap(), read_audio(&w).unwrap());
        assert_eq!(a.sample_rate, 16_000);
        assert_eq!(a.samples, b.samples);
        assert_eq!(a.samples.len(), s.len());
        assert_eq!(a.samples[0], s[0] as f32 / 32768.0);
    }

    #[test]
    fn caf_with_unknown_or_overlong_size_reads_to_the_end() {
        let s = pattern(5001);
        for size in [-1i64, 1 << 40] {
            let p = write_tmp("b.caf", &caf_bytes(16000.0, 1, true, &s, size, 0));
            assert_eq!(read_audio(&p).unwrap().samples.len(), s.len());
        }
    }

    #[test]
    fn big_endian_and_stereo_caf_match_wav() {
        let s = pattern(20_000);
        let caf = write_tmp("c.caf", &caf_bytes(16000.0, 2, false, &s, (s.len() * 2 + 4) as i64, 0));
        let w = write_tmp("c.wav", &[]);
        wav(&w, 2, &s);
        assert_eq!(read_audio(&caf).unwrap().samples, read_audio(&w).unwrap().samples);
    }

    #[test]
    fn other_caf_formats_are_refused() {
        let mut b = caf_bytes(48000.0, 1, true, &[1, 2, 3], 10, 0);
        assert_eq!(read_audio(&write_tmp("d.caf", &b)).unwrap().sample_rate, 48_000);
        b[28..32].copy_from_slice(b"aac "); // not lpcm
        assert!(read_audio(&write_tmp("e.caf", &b)).is_err());
    }
}
