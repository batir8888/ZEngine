//! Real-time microphone capture for voice chat (cpal on Windows/Linux, Web Audio `getUserMedia` on Emscripten,
//! plus deterministic sample injection for headless/automated tests).
//!
//! The capture callback downmixes to mono `f32`, resamples linearly to the requested target rate when the hardware
//! runs at a different rate, and pushes samples into a lock-free ring buffer with zero allocations.

use crate::ring::{Consumer, Producer, ring};

#[cfg(not(target_os = "emscripten"))]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(not(target_os = "emscripten"))]
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

#[cfg(target_os = "emscripten")]
use crate::web;

/// Minimum capture ring capacity (~0.68 s at 24 kHz mono).
const MIN_CAPTURE_SAMPLES: usize = 16384;
/// Scratch batch size for pushing resampled samples on the capture callback (stack-allocated, zero heap allocs).
const CALLBACK_BATCH: usize = 256;

/// Streaming linear resampler from `src_rate` to `dst_rate` (mono `f32`, zero allocations).
pub(crate) struct MonoResampler {
    step: f64,
    phase: f64,
    prev: f32,
    primed: bool,
}

impl MonoResampler {
    pub(crate) fn new(src_rate: u32, dst_rate: u32) -> Self {
        let step = src_rate.max(1) as f64 / dst_rate.max(1) as f64;
        Self { step, phase: 0.0, prev: 0.0, primed: false }
    }

    pub(crate) fn is_identity(&self) -> bool {
        (self.step - 1.0).abs() < 1e-6
    }

    /// Feeds interleaved input frames (downmixed to mono) and writes resampled mono samples to `tx`.
    pub(crate) fn push_interleaved(&mut self, data: &[f32], channels: usize, tx: &mut Producer<f32>) {
        let ch = channels.max(1);
        if self.is_identity() && ch == 1 {
            let _ = tx.push_slice(data);
            return;
        }
        let inv_ch = 1.0 / ch as f32;
        let mut batch = [0.0f32; CALLBACK_BATCH];
        let mut batch_len = 0usize;
        let frames = data.len() / ch;
        for f in 0..frames {
            let base = f * ch;
            let mut mono = 0.0f32;
            for c in 0..ch {
                mono += data[base + c];
            }
            mono *= inv_ch;
            if self.is_identity() {
                batch[batch_len] = mono;
                batch_len += 1;
                if batch_len == CALLBACK_BATCH {
                    let _ = tx.push_slice(&batch[..batch_len]);
                    batch_len = 0;
                }
                continue;
            }
            if !self.primed {
                self.prev = mono;
                self.primed = true;
                batch[batch_len] = mono;
                batch_len += 1;
                self.phase = self.step;
                continue;
            }
            while self.phase < 1.0 {
                let t = self.phase as f32;
                batch[batch_len] = self.prev + (mono - self.prev) * t;
                batch_len += 1;
                if batch_len == CALLBACK_BATCH {
                    let _ = tx.push_slice(&batch[..batch_len]);
                    batch_len = 0;
                }
                self.phase += self.step;
            }
            self.phase -= 1.0;
            self.prev = mono;
        }
        if batch_len > 0 {
            let _ = tx.push_slice(&batch[..batch_len]);
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
type InputStream = cpal::Stream;
#[cfg(target_os = "emscripten")]
type InputStream = web::MicStream;

/// Active microphone recording session.
struct ActiveCapture {
    _stream: Option<InputStream>,
    consumer: Consumer<f32>,
    /// Optional main-thread injection producer (present in headless mode for deterministic testing).
    inject_tx: Option<Producer<f32>>,
    sample_rate: u32,
}

/// Cross-platform microphone capture manager owned by [`crate::AudioSystem`].
pub struct AudioCapture {
    active: Option<ActiveCapture>,
}

impl AudioCapture {
    pub fn new() -> Self {
        Self { active: None }
    }

    /// Lists available audio input device names (empty when none are available or in headless mode).
    pub fn devices(&self, headless: bool) -> Vec<String> {
        if headless {
            return vec!["Headless Microphone".to_owned()];
        }
        #[cfg(not(target_os = "emscripten"))]
        {
            let host = cpal::default_host();
            let Ok(iter) = host.input_devices() else { return Vec::new() };
            let mut out = Vec::new();
            for dev in iter {
                if let Ok(desc) = dev.description() {
                    let name = desc.name().to_owned();
                    if !name.is_empty() {
                        out.push(name);
                    }
                }
            }
            out
        }
        #[cfg(target_os = "emscripten")]
        {
            web::mic_devices()
        }
    }

    /// Starts microphone capture at `target_sample_rate` (clamped to `8000..=48000`).
    /// Returns the actual mono sample rate delivered by [`Self::read`].
    pub fn start(&mut self, device_name: Option<&str>, target_sample_rate: u32, headless: bool) -> Result<u32, String> {
        self.stop();
        let target_sr = target_sample_rate.clamp(8000, 48_000);
        let cap = (target_sr as usize).max(MIN_CAPTURE_SAMPLES);
        let (tx, rx) = ring::<f32>(cap);

        if headless {
            self.active =
                Some(ActiveCapture { _stream: None, consumer: rx, inject_tx: Some(tx), sample_rate: target_sr });
            return Ok(target_sr);
        }

        #[cfg(not(target_os = "emscripten"))]
        {
            let host = cpal::default_host();
            let device = match device_name.filter(|s| !s.is_empty()) {
                Some(want) => {
                    let iter = host.input_devices().map_err(|e| format!("enumerate input devices: {e}"))?;
                    let mut found = None;
                    for d in iter {
                        if let Ok(desc) = d.description()
                            && desc.name() == want
                        {
                            found = Some(d);
                            break;
                        }
                    }
                    found.ok_or_else(|| format!("microphone '{want}' not found"))?
                }
                None => host.default_input_device().ok_or_else(|| "no default input device".to_owned())?,
            };
            let supported = device.default_input_config().map_err(|e| format!("default input config: {e}"))?;
            let dev_sr = supported.sample_rate();
            let channels = supported.channels() as usize;
            let format = supported.sample_format();
            let cfg: cpal::StreamConfig = supported.into();
            let stream = build_cpal_input(&device, &cfg, format, dev_sr, target_sr, channels, tx)?;
            stream.play().map_err(|e| format!("start input stream: {e}"))?;
            self.active =
                Some(ActiveCapture { _stream: Some(stream), consumer: rx, inject_tx: None, sample_rate: target_sr });
            Ok(target_sr)
        }

        #[cfg(target_os = "emscripten")]
        {
            let stream = web::mic_start(device_name.unwrap_or(""), target_sr, tx)?;
            self.active =
                Some(ActiveCapture { _stream: Some(stream), consumer: rx, inject_tx: None, sample_rate: target_sr });
            Ok(target_sr)
        }
    }

    pub fn stop(&mut self) {
        self.active = None;
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    pub fn sample_rate(&self) -> u32 {
        self.active.as_ref().map_or(0, |a| a.sample_rate)
    }

    /// Reads available mono `f32` samples from the microphone ring buffer into `out`.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        let Some(a) = &mut self.active else { return 0 };
        a.consumer.pop_slice(out)
    }

    /// Injects mono `f32` samples into an active headless microphone capture (for tests and virtual mic).
    pub fn inject(&mut self, samples: &[f32]) -> usize {
        let Some(a) = &mut self.active else { return 0 };
        let Some(tx) = &mut a.inject_tx else { return 0 };
        tx.push_slice(samples)
    }
}

impl Default for AudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_os = "emscripten"))]
fn build_cpal_input(
    device: &cpal::Device,
    cfg: &cpal::StreamConfig,
    format: SampleFormat,
    dev_sr: u32,
    target_sr: u32,
    channels: usize,
    tx: Producer<f32>,
) -> Result<cpal::Stream, String> {
    let err = |e: cpal::Error| zengine_core::log_warn!("Microphone stream error: {e}");
    match format {
        SampleFormat::F32 => build_typed_input::<f32>(device, *cfg, dev_sr, target_sr, channels, tx, err),
        SampleFormat::I16 => build_typed_input::<i16>(device, *cfg, dev_sr, target_sr, channels, tx, err),
        SampleFormat::U16 => build_typed_input::<u16>(device, *cfg, dev_sr, target_sr, channels, tx, err),
        SampleFormat::I32 => build_typed_input::<i32>(device, *cfg, dev_sr, target_sr, channels, tx, err),
        other => Err(format!("unsupported microphone sample format: {other:?}")),
    }
}

#[cfg(not(target_os = "emscripten"))]
fn build_typed_input<T>(
    device: &cpal::Device,
    cfg: cpal::StreamConfig,
    dev_sr: u32,
    target_sr: u32,
    channels: usize,
    mut tx: Producer<f32>,
    err: impl FnMut(cpal::Error) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let mut resampler = MonoResampler::new(dev_sr, target_sr);
    let mut f32_buf = [0.0f32; CALLBACK_BATCH * 2];
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                let ch = channels.max(1);
                let chunk_samples = (f32_buf.len() / ch).max(1) * ch;
                for chunk in data.chunks(chunk_samples) {
                    for (dst, &src) in f32_buf.iter_mut().zip(chunk.iter()) {
                        *dst = f32::from_sample(src);
                    }
                    resampler.push_interleaved(&f32_buf[..chunk.len()], ch, &mut tx);
                }
            },
            err,
            None,
        )
        .map_err(|e| format!("build input stream: {e}"))
}
