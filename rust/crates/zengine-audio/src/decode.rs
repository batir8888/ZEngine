//! Clip decoding with symphonia (WAV, Ogg Vorbis, MP3; Ogg Opus through opus-decoder): whole files to PCM
//! (decompress on load) and incremental decoders for the compressed-in-memory and streaming load types.
//! Force-to-mono averages the channels, as miniaudio's decoder did when asked for one output channel.
//!
//! Decoders run on the main thread (opening, prefill) and the streaming worker, never in the output callback.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use zengine_core::files::{self, FileReader};

struct VfsMediaSource(FileReader);

impl Read for VfsMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for VfsMediaSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

impl MediaSource for VfsMediaSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.0.byte_len()
    }
}

use opus_decoder::OpusDecoder;
use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_OPUS, CODEC_ID_PCM_MULAW, CODEC_ID_PCM_S32LE, CODEC_ID_VORBIS,
};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Time;

/// Decoded clip: interleaved float samples at the file's own rate.
#[derive(Debug, Default)]
pub struct Pcm {
    pub samples: Vec<f32>,
    pub channels: usize,
    pub sample_rate: u32,
}

impl Pcm {
    pub fn frames(&self) -> usize {
        self.samples.len().checked_div(self.channels).unwrap_or(0)
    }

    /// Peak-normalizes the clip so its loudest sample hits 1.0 (no-op for silence).
    pub fn normalize(&mut self) {
        let peak = self.samples.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        if peak > 1e-6 && (peak - 1.0).abs() > 1e-4 {
            let inv = 1.0 / peak;
            for s in &mut self.samples {
                *s *= inv;
            }
        }
    }

    /// Resamples interleaved PCM linearly to `target_rate` Hz (no-op if unchanged or invalid).
    pub fn resample(&mut self, target_rate: u32) {
        let target_rate = target_rate.clamp(8000, 192_000);
        if self.channels == 0 || self.sample_rate == 0 || self.sample_rate == target_rate {
            return;
        }
        let in_frames = self.frames();
        if in_frames <= 1 {
            self.sample_rate = target_rate;
            return;
        }
        let ratio = target_rate as f64 / self.sample_rate as f64;
        let out_frames = ((in_frames as f64) * ratio).round().max(1.0) as usize;
        let mut out = Vec::with_capacity(out_frames * self.channels);
        let ch = self.channels;
        for f in 0..out_frames {
            let pos = f as f64 / ratio;
            let i0 = (pos.floor() as usize).min(in_frames - 1);
            let i1 = (i0 + 1).min(in_frames - 1);
            let t = (pos - i0 as f64) as f32;
            for c in 0..ch {
                let a = self.samples[i0 * ch + c];
                let b = self.samples[i1 * ch + c];
                out.push(a + (b - a) * t);
            }
        }
        self.samples = out;
        self.sample_rate = target_rate;
    }

    /// Quantizes samples when `quality < 0.999` (16-bit near `1.0` down to 6-bit at `0.0`).
    pub fn quantize(&mut self, quality: f32) {
        let q = quality.clamp(0.0, 1.0);
        if q >= 0.999 {
            return;
        }
        let bits = 6.0 + q * 10.0;
        let half_levels = 2.0f32.powf(bits - 1.0).max(1.0);
        for s in &mut self.samples {
            *s = ((*s * half_levels).round() / half_levels).clamp(-1.0, 1.0);
        }
    }
}

/// Compact 16-bit signed PCM stored in the runtime clip cache (half the RAM footprint of `Vec<f32>`).
#[derive(Debug, Default)]
pub(crate) struct Pcm16 {
    pub samples: Vec<i16>,
    pub channels: usize,
    pub sample_rate: u32,
}

pub(crate) const INV_I16_SCALE: f32 = 1.0 / 32767.0;

impl Pcm16 {
    pub fn from_pcm(pcm: &Pcm) -> Self {
        let samples = pcm.samples.iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16).collect();
        Self { samples, channels: pcm.channels, sample_rate: pcm.sample_rate }
    }

    pub fn frames(&self) -> usize {
        self.samples.len().checked_div(self.channels).unwrap_or(0)
    }

    pub fn bytes(&self) -> usize {
        self.samples.len() * std::mem::size_of::<i16>()
    }
}

#[cfg(test)]
mod pcm_tests {
    use super::*;

    #[test]
    fn normalize_and_resample_work() {
        let mut p = Pcm { samples: vec![0.0, 0.25, -0.5, 0.25], channels: 1, sample_rate: 48_000 };
        p.normalize();
        assert!((p.samples[2] - -1.0).abs() < 1e-5);
        assert!((p.samples[1] - 0.5).abs() < 1e-5);
        p.resample(24_000);
        assert_eq!(p.sample_rate, 24_000);
        assert_eq!(p.frames(), 2);

        let mut lossless = Pcm { samples: vec![0.123456, -0.654321], channels: 1, sample_rate: 48_000 };
        let orig = lossless.samples.clone();
        lossless.quantize(1.0);
        assert_eq!(lossless.samples, orig);

        let mut low = Pcm { samples: vec![0.123456, -0.654321], channels: 1, sample_rate: 48_000 };
        low.quantize(0.0);
        assert!((low.samples[0] - orig[0]).abs() > 1e-3);
        assert!((low.samples[1] - orig[1]).abs() > 1e-3);
        // 6-bit signed => 32 steps per half-range.
        assert!((low.samples[0] * 32.0 - (low.samples[0] * 32.0).round()).abs() < 1e-5);
    }
}

/// Where an incremental decoder reads from (reopened to loop when the format cannot seek).
#[derive(Clone)]
pub enum Origin {
    Memory(Arc<[u8]>, String),
    File(PathBuf),
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The track's codec: one of symphonia's, or Opus (which symphonia demuxes from Ogg but does not decode).
enum Codec {
    Symphonia(Box<dyn AudioDecoder>),
    /// Mono or stereo (channel mapping family 0) at 48 kHz. The Ogg reader states the encoder's pre-skip as the
    /// track delay instead of trimming it from the first packets: `skip` frames are still to be dropped.
    Opus {
        decoder: Box<OpusDecoder>,
        channels: usize,
        pre_skip: usize,
        skip: usize,
    },
}

impl Codec {
    fn reset(&mut self) {
        match self {
            Codec::Symphonia(d) => d.reset(),
            Codec::Opus { decoder, pre_skip, skip, .. } => {
                decoder.reset();
                *skip = *pre_skip;
            }
        }
    }
}

/// Packet-by-packet decoder of one audio track.
pub struct StreamDecoder {
    origin: Origin,
    mono: bool,
    reader: Box<dyn FormatReader>,
    decoder: Codec,
    track: u32,
    /// Channels and rate of the decoded output (after force-to-mono).
    pub channels: usize,
    pub sample_rate: u32,
    buf: Vec<f32>,
    pos: usize,
    scratch: Vec<f32>,
}

impl StreamDecoder {
    pub fn open(origin: Origin, mono: bool) -> Option<Self> {
        let (source, ext): (Box<dyn MediaSource>, String) = match &origin {
            Origin::Memory(bytes, ext) => (Box::new(Cursor::new(bytes.clone())), ext.clone()),
            Origin::File(path) => (Box::new(VfsMediaSource(files::open_reader(path).ok()?)), extension(path)),
        };
        let mut hint = Hint::new();
        if !ext.is_empty() {
            hint.with_extension(&ext);
        }
        let mss = MediaSourceStream::new(source, Default::default());
        let reader = symphonia::default::get_probe()
            .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
            .ok()?;
        let track = reader.default_track(TrackType::Audio)?;
        let params = track.codec_params.as_ref()?.audio()?;
        let file_channels = params.channels.as_ref().map_or(0, |c| c.count());
        let decoder = if params.codec == CODEC_ID_OPUS {
            let pre_skip = track.delay.unwrap_or(0) as usize;
            let decoder = Box::new(OpusDecoder::new(48_000, file_channels).ok()?);
            Codec::Opus { decoder, channels: file_channels, pre_skip, skip: pre_skip }
        } else {
            Codec::Symphonia(
                symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).ok()?,
            )
        };
        let channels = if mono { 1 } else { file_channels };
        let sample_rate = params.sample_rate.unwrap_or(0);
        let track = track.id;
        let mut d = Self {
            origin,
            mono,
            reader,
            decoder,
            track,
            channels,
            sample_rate,
            buf: Vec::new(),
            pos: 0,
            scratch: Vec::new(),
        };
        // The first packet settles the layout when the container does not state it.
        if (d.channels == 0 || d.sample_rate == 0) && !d.refill() {
            return None;
        }
        (d.channels > 0 && d.sample_rate > 0).then_some(d)
    }

    /// Decodes the next packet into `buf`; false at the end of the track (or on an unrecoverable error).
    pub(crate) fn refill(&mut self) -> bool {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) | Err(_) => return false,
            };
            if packet.track_id != self.track {
                continue;
            }
            let decoder = match &mut self.decoder {
                Codec::Symphonia(d) => d,
                Codec::Opus { decoder, channels, skip, .. } => {
                    let ch = *channels;
                    self.scratch.resize(OpusDecoder::MAX_FRAME_SIZE_48K * ch, 0.0);
                    let Ok(frames) = decoder.decode_float(&packet.data, &mut self.scratch, false) else { continue };
                    // Pre-skip at the start and padding at the end (frames at 48 kHz) are not part of the clip.
                    let consumed = (*skip).min(frames);
                    *skip -= consumed;
                    let start = (packet.trim_start.get() as usize + consumed).min(frames);
                    let end = frames.saturating_sub(packet.trim_end.get() as usize).max(start);
                    if end == start {
                        continue;
                    }
                    let pcm = &self.scratch[start * ch..end * ch];
                    self.buf.clear();
                    if self.mono && ch > 1 {
                        let inv = 1.0 / ch as f32;
                        self.buf.extend(pcm.chunks_exact(ch).map(|f| f.iter().sum::<f32>() * inv));
                        self.channels = 1;
                    } else {
                        self.buf.extend_from_slice(pcm);
                        self.channels = ch;
                    }
                    self.sample_rate = 48_000;
                    self.pos = 0;
                    return true;
                }
            };
            let decoded = match decoder.decode(&packet) {
                Ok(b) => b,
                Err(Error::DecodeError(_)) | Err(Error::IoError(_)) => continue,
                Err(_) => return false,
            };
            let channels = decoded.spec().channels().count().max(1);
            self.sample_rate = decoded.spec().rate();
            if decoded.frames() == 0 {
                continue;
            }
            if self.mono && channels > 1 {
                decoded.copy_to_vec_interleaved(&mut self.scratch);
                self.buf.clear();
                let inv = 1.0 / channels as f32;
                self.buf.extend(self.scratch.chunks_exact(channels).map(|f| f.iter().sum::<f32>() * inv));
                self.channels = 1;
            } else {
                decoded.copy_to_vec_interleaved(&mut self.buf);
                self.channels = channels;
            }
            self.pos = 0;
            return true;
        }
    }

    /// Decoded samples not consumed yet (interleaved, `channels` per frame); empty when a refill is due.
    pub(crate) fn pending(&self) -> &[f32] {
        &self.buf[self.pos.min(self.buf.len())..]
    }

    pub(crate) fn consume(&mut self, samples: usize) {
        self.pos += samples;
    }

    /// Back to the start: a seek, or (formats that cannot seek) the source opened again.
    pub fn rewind(&mut self) -> bool {
        let to = SeekTo::Time { time: Time::ZERO, track_id: Some(self.track) };
        if self.reader.seek(SeekMode::Accurate, to).is_ok() {
            self.decoder.reset();
            self.buf.clear();
            self.pos = 0;
            return true;
        }
        match Self::open(self.origin.clone(), self.mono) {
            Some(d) => {
                *self = d;
                true
            }
            None => false,
        }
    }
}

/// What the inspector shows about a clip, read from the container (nothing is decoded).
#[derive(Clone, Debug, PartialEq)]
pub struct ClipInfo {
    pub codec: &'static str,
    pub channels: usize,
    pub sample_rate: u32,
    /// Seconds, when the container states the length.
    pub duration: Option<f64>,
}

/// Codec, layout and length of an audio file; None when it is not a readable audio file.
pub fn clip_info(path: &Path) -> Option<ClipInfo> {
    let mut hint = Hint::new();
    let ext = extension(path);
    if !ext.is_empty() {
        hint.with_extension(&ext);
    }
    let mss = MediaSourceStream::new(Box::new(VfsMediaSource(files::open_reader(path).ok()?)), Default::default());
    let reader =
        symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).ok()?;
    let track = reader.default_track(TrackType::Audio)?;
    let params = track.codec_params.as_ref()?.audio()?;
    let codec = match params.codec {
        CODEC_ID_OPUS => "Opus",
        CODEC_ID_VORBIS => "Vorbis",
        CODEC_ID_MP3 => "MP3",
        CODEC_ID_FLAC => "FLAC",
        id if (CODEC_ID_PCM_S32LE..=CODEC_ID_PCM_MULAW).contains(&id) => "PCM",
        _ => "Unknown codec",
    };
    let sample_rate = params.sample_rate.unwrap_or(0);
    // Ogg Opus states the last granule position, which counts the encoder's pre-skip (the track delay).
    let skip = if params.codec == CODEC_ID_OPUS { track.delay.unwrap_or(0) as u64 } else { 0 };
    let duration =
        track.num_frames.filter(|_| sample_rate > 0).map(|n| n.saturating_sub(skip) as f64 / sample_rate as f64);
    Some(ClipInfo { codec, channels: params.channels.as_ref().map_or(0, |c| c.count()), sample_rate, duration })
}

/// The whole file as float PCM (no shared state: safe on worker threads).
pub fn decode_file(path: &Path, mono: bool) -> Option<Pcm> {
    let mut d = StreamDecoder::open(Origin::File(path.to_owned()), mono)?;
    let mut samples = Vec::new();
    loop {
        if d.pos < d.buf.len() {
            samples.extend_from_slice(&d.buf[d.pos..]);
            d.pos = d.buf.len();
        }
        if !d.refill() {
            break;
        }
    }
    Some(Pcm { samples, channels: d.channels, sample_rate: d.sample_rate })
}
