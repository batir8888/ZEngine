//! Clip decoding with symphonia (WAV, Ogg Vorbis, MP3): whole files to PCM (decompress on load) and incremental
//! decoders for the compressed-in-memory and streaming load types. Force-to-mono averages the channels, as
//! miniaudio's decoder did when asked for one output channel.
//!
//! Decoders run on the main thread (opening, prefill) and the streaming worker, never in the output callback.

use std::fs::File;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

/// Packet-by-packet decoder of one audio track.
pub struct StreamDecoder {
    origin: Origin,
    mono: bool,
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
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
            Origin::File(path) => (Box::new(File::open(path).ok()?), extension(path)),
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
        let decoder =
            symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).ok()?;
        let channels = if mono { 1 } else { params.channels.as_ref().map_or(0, |c| c.count()) };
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
            let decoded = match self.decoder.decode(&packet) {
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
