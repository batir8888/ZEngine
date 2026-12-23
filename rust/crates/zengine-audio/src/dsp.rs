//! Mixer effects on interleaved stereo blocks. The filters, the echo and the peaking EQ follow miniaudio's nodes
//! (`ma_lpf`, `ma_hpf`, `ma_delay`, `ma_peak2`) that the C++ graph used; the reverb and the distortion are ports of
//! the C++ custom nodes.

use std::f32::consts::PI;

/// Interleaved channel count of every buffer in the graph.
pub const CHANNELS: usize = 2;

// ---------------------------------------------------------------- biquads

#[derive(Clone, Copy, Default)]
struct Coefs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coefs {
    fn normalized(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        Self { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    /// Second-order low/high pass (RBJ cookbook), as `ma_lpf2` / `ma_hpf2`.
    fn pass2(high: bool, sample_rate: f32, cutoff: f32, q: f32) -> Self {
        let w = 2.0 * PI * cutoff / sample_rate;
        let (s, c) = w.sin_cos();
        let a = s / (2.0 * q);
        if high {
            Self::normalized((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + a, -2.0 * c, 1.0 - a)
        } else {
            Self::normalized((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + a, -2.0 * c, 1.0 - a)
        }
    }

    /// Peaking EQ (RBJ cookbook), as `ma_peak2`.
    fn peak(sample_rate: f32, gain_db: f32, q: f32, frequency: f32) -> Self {
        let w = 2.0 * PI * frequency / sample_rate;
        let (s, c) = w.sin_cos();
        let a = s / (2.0 * q);
        let big_a = 10f32.powf(gain_db / 40.0);
        Self::normalized(1.0 + a * big_a, -2.0 * c, 1.0 - a * big_a, 1.0 + a / big_a, -2.0 * c, 1.0 - a / big_a)
    }
}

/// Transposed direct form II, one state per channel.
#[derive(Clone, Default)]
struct Biquad {
    c: Coefs,
    z1: [f32; CHANNELS],
    z2: [f32; CHANNELS],
}

impl Biquad {
    #[inline]
    fn process(&mut self, ch: usize, x: f32) -> f32 {
        let c = &self.c;
        let y = c.b0 * x + self.z1[ch];
        self.z1[ch] = c.b1 * x - c.a1 * y + self.z2[ch];
        self.z2[ch] = c.b2 * x - c.a2 * y;
        y
    }
}

/// First-order section of an odd filter order.
#[derive(Clone, Default)]
struct OnePole {
    a: f32,
    y1: [f32; CHANNELS],
    x1: [f32; CHANNELS],
}

impl OnePole {
    #[inline]
    fn process(&mut self, high: bool, ch: usize, x: f32) -> f32 {
        let y = if high { self.a * (self.y1[ch] + x - self.x1[ch]) } else { (1.0 - self.a) * x + self.a * self.y1[ch] };
        self.x1[ch] = x;
        self.y1[ch] = y;
        y
    }
}

/// Butterworth-style low or high pass of order 1..8: order / 2 second-order sections (Q 0.707107) and one
/// first-order section for odd orders, like miniaudio's `ma_lpf` / `ma_hpf`. Fixed storage: reconfiguring (the
/// output callback does it) never allocates.
pub struct PassFilter {
    high: bool,
    sections: [Biquad; 4],
    count: usize,
    one: Option<OnePole>,
}

impl PassFilter {
    pub fn new(high: bool, sample_rate: f32, cutoff: f32, order: f32) -> Self {
        let mut f = Self { high, sections: Default::default(), count: 0, one: None };
        f.configure(sample_rate, cutoff, order);
        f
    }

    /// Cutoff clamped to 10 Hz .. 0.45 x the sample rate, order to 1..8 (as the C++ graph did). The filter state is
    /// kept when the order does not change.
    pub fn configure(&mut self, sample_rate: f32, cutoff: f32, order: f32) {
        let cutoff = cutoff.clamp(10.0, sample_rate * 0.45);
        let order = (order as i32).clamp(1, 8) as usize;
        if self.count != order / 2 || self.one.is_some() != (order % 2 == 1) {
            self.sections = Default::default();
            self.count = order / 2;
            self.one = (order % 2 == 1).then(OnePole::default);
        }
        let c = Coefs::pass2(self.high, sample_rate, cutoff, std::f32::consts::FRAC_1_SQRT_2);
        self.sections[..self.count].iter_mut().for_each(|s| s.c = c);
        if let Some(one) = &mut self.one {
            one.a = (-2.0 * PI * cutoff / sample_rate).exp();
        }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for frame in buf.as_chunks_mut::<CHANNELS>().0 {
            for (ch, s) in frame.iter_mut().enumerate() {
                let mut x = *s;
                if let Some(one) = &mut self.one {
                    x = one.process(self.high, ch, x);
                }
                *s = self.sections[..self.count].iter_mut().fold(x, |x, b| b.process(ch, x));
            }
        }
    }
}

pub struct PeakEq {
    b: Biquad,
}

impl PeakEq {
    pub fn new(sample_rate: f32, gain_db: f32, q: f32, frequency: f32) -> Self {
        let mut p = Self { b: Biquad::default() };
        p.configure(sample_rate, gain_db, q, frequency);
        p
    }

    /// Q at least 0.05, frequency clamped to 10 Hz .. 0.45 x the sample rate.
    pub fn configure(&mut self, sample_rate: f32, gain_db: f32, q: f32, frequency: f32) {
        self.b.c = Coefs::peak(sample_rate, gain_db, q.max(0.05), frequency.clamp(10.0, sample_rate * 0.45));
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for frame in buf.as_chunks_mut::<CHANNELS>().0 {
            for (ch, s) in frame.iter_mut().enumerate() {
                *s = self.b.process(ch, *s);
            }
        }
    }
}

// ---------------------------------------------------------------- echo

/// Feedback delay with miniaudio's `ma_delay` semantics: dry 1; with a decay the input is heard at once
/// (`wet * (in + decay * delayed)`), without one only the delayed signal is.
pub struct Delay {
    buffer: Vec<f32>,
    cursor: usize,
    pub decay: f32,
    pub wet: f32,
    delay_start: bool,
}

impl Delay {
    pub fn new(frames: usize, decay: f32) -> Self {
        Self { buffer: vec![0.0; frames.max(1) * CHANNELS], cursor: 0, decay, wet: 1.0, delay_start: decay == 0.0 }
    }

    pub fn frames(&self) -> usize {
        self.buffer.len() / CHANNELS
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        let frames = self.buffer.len() / CHANNELS;
        let decay = self.decay;
        let wet = self.wet;
        let delay_start = self.delay_start;
        let mut cur = self.cursor;
        let in_frames = buf.as_chunks_mut::<CHANNELS>().0;
        let mut idx = 0usize;
        while idx < in_frames.len() {
            let chunk = (in_frames.len() - idx).min(frames - cur);
            let dst = &mut in_frames[idx..idx + chunk];
            let line = &mut self.buffer[cur * CHANNELS..(cur + chunk) * CHANNELS];
            if delay_start {
                for (frame, d) in dst.iter_mut().zip(line.as_chunks_mut::<CHANNELS>().0) {
                    let x0 = frame[0];
                    let x1 = frame[1];
                    frame[0] = d[0] * wet;
                    frame[1] = d[1] * wet;
                    d[0] = d[0] * decay + x0;
                    d[1] = d[1] * decay + x1;
                }
            } else {
                for (frame, d) in dst.iter_mut().zip(line.as_chunks_mut::<CHANNELS>().0) {
                    d[0] = d[0] * decay + frame[0];
                    d[1] = d[1] * decay + frame[1];
                    frame[0] = d[0] * wet;
                    frame[1] = d[1] * wet;
                }
            }
            idx += chunk;
            cur += chunk;
            if cur >= frames {
                cur = 0;
            }
        }
        self.cursor = cur;
    }
}

// ---------------------------------------------------------------- reverb

const COMB_LEN: [usize; 4] = [1116, 1188, 1277, 1356];
const ALLPASS_LEN: [usize; 2] = [556, 441];

/// Damped feedback comb filter (a delay line with a one-pole low pass in the loop).
#[derive(Default)]
struct Comb {
    buf: Vec<f32>,
    pos: usize,
    store: f32,
}

impl Comb {
    /// The delayed sample; `input` goes into the line.
    #[inline]
    fn process(&mut self, input: f32, damp: f32, feedback: f32) -> f32 {
        let y = self.buf[self.pos];
        self.store = y * (1.0 - damp) + self.store * damp;
        self.buf[self.pos] = input * 0.015 + self.store * feedback;
        self.pos += 1;
        if self.pos >= self.buf.len() {
            self.pos = 0;
        }
        y
    }
}

#[derive(Default)]
struct Allpass {
    buf: Vec<f32>,
    pos: usize,
}

impl Allpass {
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.pos];
        self.buf[self.pos] = x + b * 0.5;
        self.pos += 1;
        if self.pos >= self.buf.len() {
            self.pos = 0;
        }
        -x + b
    }
}

#[derive(Default)]
struct ReverbChannel {
    comb: [Comb; 4],
    allpass: [Allpass; 2],
}

/// Freeverb-style reverb: 4 damped comb filters + 2 all-pass filters per channel.
pub struct Reverb {
    pub room_size: f32,
    pub damping: f32,
    pub wet: f32,
    pub dry: f32,
    ch: [ReverbChannel; CHANNELS],
}

impl Reverb {
    pub fn new(sample_rate: u32) -> Self {
        let scale = sample_rate as f32 / 44100.0;
        let mut r = Self { room_size: 0.6, damping: 0.5, wet: 0.35, dry: 1.0, ch: Default::default() };
        for (c, ch) in r.ch.iter_mut().enumerate() {
            let spread = if c == 0 { 0 } else { 23 };
            let line = |len: usize| vec![0.0; ((len + spread) as f32 * scale) as usize + 1];
            ch.comb = COMB_LEN.map(|len| Comb { buf: line(len), ..Default::default() });
            ch.allpass = ALLPASS_LEN.map(|len| Allpass { buf: line(len), pos: 0 });
        }
        r
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if self.wet <= 1e-6 {
            if (self.dry - 1.0).abs() > 1e-6 {
                for s in buf.iter_mut() {
                    *s *= self.dry;
                }
            }
            return;
        }
        let feedback = 0.7 + self.room_size.clamp(0.0, 1.0) * 0.28;
        let damp = self.damping.clamp(0.0, 1.0) * 0.4;
        for frame in buf.as_chunks_mut::<CHANNELS>().0 {
            for (sample, s) in frame.iter_mut().zip(&mut self.ch) {
                let input = *sample;
                let out = s.comb.iter_mut().fold(0.0, |out, c| out + c.process(input, damp, feedback));
                let out = s.allpass.iter_mut().fold(out, |x, a| a.process(x));
                *sample = input * self.dry + out * self.wet * 3.0;
            }
        }
    }
}

// ---------------------------------------------------------------- distortion

/// C1-smooth Padé [3/2] approximation of `tanh(x)` clamped to `[-3, 3]` (exact at 0, f(±3)=±1, f'(±3)=0,
/// purely arithmetic and auto-vectorizable with zero scalar `tanhf` calls).
#[inline]
fn fast_tanh(x: f32) -> f32 {
    let x = x.clamp(-3.0, 3.0);
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

/// tanh soft clipping normalized to full scale, blended with the dry signal by `mix`.
pub struct Distortion {
    pub drive: f32,
    pub mix: f32,
}

impl Distortion {
    pub fn process(&self, buf: &mut [f32]) {
        let mix = self.mix.clamp(0.0, 1.0);
        if mix <= 1e-6 {
            return;
        }
        let k = self.drive.max(0.01);
        let norm = 1.0 / fast_tanh(k);
        for x in buf {
            let v = *x;
            *x = v + (fast_tanh(k * v) * norm - v) * mix;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_rms(f: &mut dyn FnMut(&mut [f32]), hz: f32) -> f32 {
        let sr = 48000.0;
        let mut buf: Vec<f32> = (0..9600).flat_map(|i| [(2.0 * PI * hz * i as f32 / sr).sin(); 2]).collect();
        f(&mut buf);
        let tail = &buf[4800..];
        (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt()
    }

    #[test]
    fn filters_attenuate_the_stop_band() {
        let full = (0.5f32).sqrt();
        let mut lp = PassFilter::new(false, 48000.0, 300.0, 2.0);
        assert!(tone_rms(&mut |b| lp.process(b), 5000.0) < full * 0.01);
        let mut hp = PassFilter::new(true, 48000.0, 2000.0, 3.0);
        assert!(tone_rms(&mut |b| hp.process(b), 100.0) < full * 0.01);
        let mut hp = PassFilter::new(true, 48000.0, 200.0, 3.0);
        assert!((tone_rms(&mut |b| hp.process(b), 5000.0) - full).abs() < 0.02);
        let mut eq = PeakEq::new(48000.0, 6.0, 1.0, 1000.0);
        assert!((tone_rms(&mut |b| eq.process(b), 1000.0) / full - 2.0).abs() < 0.05);
    }

    #[test]
    fn delay_feeds_back() {
        let mut d = Delay::new(4, 0.5);
        let mut buf = vec![0.0; 24];
        buf[0] = 1.0;
        d.process(&mut buf);
        assert_eq!((buf[0], buf[8], buf[16]), (1.0, 0.5, 0.25));
    }
}
