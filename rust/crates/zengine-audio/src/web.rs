//! Audio output of web builds (Emscripten has no cpal host): uses a Web Audio `AudioWorkletNode` whose
//! `AudioWorkletProcessor` runs on the browser's dedicated real-time audio rendering thread and reads from a
//! pre-allocated circular stereo buffer refilled in chunks over `MessagePort` via `zengine_audio_render`
//! (falling back to `ScriptProcessorNode` only in insecure contexts where `audioWorklet` is unavailable).
//! Browsers start an AudioContext suspended until the user interacts with the page: the first pointer, key or
//! touch event resumes it (rustc exports `#[no_mangle]` functions to the page's `Module`).

use std::cell::RefCell;
use std::ffi::{CStr, c_char, c_int};

use crate::graph::Renderer;

/// Frames rendered per chunk pushed to the AudioWorklet ring (about 21 ms at 48 kHz).
const FRAMES: u32 = 1024;

unsafe extern "C" {
    fn emscripten_run_script(script: *const c_char);
    fn emscripten_run_script_int(script: *const c_char) -> c_int;
}

/// Creates the AudioContext (suspended until a user gesture resumes it); its sample rate, 0 without Web Audio.
const OPEN: &CStr = cr#"(function () {
  var AC = window.AudioContext || window.webkitAudioContext;
  if (!AC) return 0;
  var ctx = new AC();
  var resume = function () { if (ctx.state !== 'running') ctx.resume(); };
  ['pointerdown', 'keydown', 'touchend'].forEach(function (e) { window.addEventListener(e, resume, true); });
  Module.zengineAudio = { ctx: ctx, node: null, blobUrl: null, closed: false, resume: resume };
  return ctx.sampleRate | 0;
})()"#;

/// Connects an `AudioWorkletNode` (real-time audio thread circular buffer fed via transferable `Float32Array`
/// chunks from `Module._zengine_audio_render`), falling back to `ScriptProcessorNode` only when `audioWorklet`
/// is unavailable (e.g. non-secure HTTP origin).
const START: &CStr = cr#"(function () {
  var a = Module.zengineAudio;
  if (!a || a.closed) return;
  var startFallback = function () {
    if (a.closed || a.node) return;
    var node = a.ctx.createScriptProcessor(2048, 0, 2);
    node.onaudioprocess = function (e) {
      var l = e.outputBuffer.getChannelData(0), r = e.outputBuffer.getChannelData(1), n = l.length;
      var p = Module._zengine_audio_render(n) >> 2;
      if (!p) { l.fill(0); r.fill(0); return; }
      var s = HEAPF32;
      for (var i = 0; i < n; i++) { l[i] = s[p + 2 * i]; r[i] = s[p + 2 * i + 1]; }
    };
    node.connect(a.ctx.destination);
    a.node = node;
  };
  if (!a.ctx.audioWorklet || typeof AudioWorkletNode === 'undefined' || typeof Blob === 'undefined') {
    startFallback();
    return;
  }
  var workletSrc = [
    'class ZEngineAudioProcessor extends AudioWorkletProcessor {',
    '  constructor() {',
    '    super();',
    '    this.cap = 8192;',
    '    this.mask = this.cap - 1;',
    '    this.ringL = new Float32Array(this.cap);',
    '    this.ringR = new Float32Array(this.cap);',
    '    this.head = 0;',
    '    this.tail = 0;',
    '    this.pending = false;',
    '    this.stopped = false;',
    '    this.port.onmessage = (ev) => {',
    '      var msg = ev.data;',
    '      if (!msg) return;',
    '      if (msg.stop) { this.stopped = true; return; }',
    '      this.pending = false;',
    '      var pcm = msg;',
    '      var frames = pcm.length >> 1;',
    '      var free = this.cap - (this.tail - this.head);',
    '      if (frames > free) frames = free;',
    '      var mask = this.mask, t = this.tail;',
    '      for (var i = 0; i < frames; i++) {',
    '        var idx = (t + i) & mask;',
    '        this.ringL[idx] = pcm[i * 2];',
    '        this.ringR[idx] = pcm[i * 2 + 1];',
    '      }',
    '      this.tail = t + frames;',
    '      if (!this.pending && (this.tail - this.head) < 3072) {',
    '        this.pending = true;',
    '        this.port.postMessage(1024);',
    '      }',
    '    };',
    '  }',
    '  process(_inputs, outputs) {',
    '    if (this.stopped) return false;',
    '    var out = outputs[0];',
    '    if (!out || out.length < 2) return true;',
    '    var l = out[0], r = out[1], n = l.length;',
    '    var avail = this.tail - this.head;',
    '    var take = avail < n ? avail : n;',
    '    var mask = this.mask, h = this.head;',
    '    for (var i = 0; i < take; i++) {',
    '      var idx = (h + i) & mask;',
    '      l[i] = this.ringL[idx];',
    '      r[i] = this.ringR[idx];',
    '    }',
    '    for (var j = take; j < n; j++) { l[j] = 0; r[j] = 0; }',
    '    this.head = h + take;',
    '    if (!this.pending && (this.tail - this.head) < 3072) {',
    '      this.pending = true;',
    '      this.port.postMessage(1024);',
    '    }',
    '    return true;',
    '  }',
    '}',
    'registerProcessor("zengine-audio-processor", ZEngineAudioProcessor);'
  ].join('\n');
  var blob = new Blob([workletSrc], { type: 'application/javascript' });
  var url = URL.createObjectURL(blob);
  a.blobUrl = url;
  a.ctx.audioWorklet.addModule(url).then(function () {
    if (a.closed) return;
    var node = new AudioWorkletNode(a.ctx, 'zengine-audio-processor', {
      numberOfInputs: 0,
      numberOfOutputs: 1,
      outputChannelCount: [2]
    });
    var pushBlock = function (frames) {
      if (a.closed) return;
      var p = Module._zengine_audio_render(frames) >> 2;
      var copy = new Float32Array(frames * 2);
      if (p) copy.set(HEAPF32.subarray(p, p + frames * 2));
      node.port.postMessage(copy, [copy.buffer]);
    };
    node.port.onmessage = function (ev) { pushBlock(ev.data || 1024); };
    node.connect(a.ctx.destination);
    a.node = node;
    pushBlock(1024);
    pushBlock(1024);
  }).catch(function () {
    startFallback();
  });
})()"#;

/// Disconnects the node, stops the worklet processor, revokes its blob URL and closes the context.
const STOP: &CStr = cr#"(function () {
  var a = Module.zengineAudio;
  if (!a) return;
  a.closed = true;
  ['pointerdown', 'keydown', 'touchend'].forEach(function (e) { window.removeEventListener(e, a.resume, true); });
  if (a.node) {
    if (a.node.port) { try { a.node.port.postMessage({ stop: true }); } catch (_) {} }
    a.node.disconnect();
  }
  if (a.blobUrl) { try { URL.revokeObjectURL(a.blobUrl); } catch (_) {} }
  a.ctx.close();
  Module.zengineAudio = null;
})()"#;

fn run(script: &CStr) {
    // SAFETY: a NUL-terminated script.
    unsafe { emscripten_run_script(script.as_ptr()) }
}

/// The renderer the page pulls from and its output buffer.
struct Pull {
    renderer: Renderer,
    out: Vec<f32>,
}

thread_local! {
    static PULL: RefCell<Option<Pull>> = const { RefCell::new(None) };
}

/// The page's AudioContext (one per started audio engine).
pub struct Device;

/// Minimal stream config matching the native audio startup signature without pulling `cpal` into web builds.
pub struct StreamConfig {
    pub sample_rate: u32,
}

/// Web output is always stereo `f32`.
pub struct SampleFormat;

/// The running output: dropping it stops the sound and frees the renderer.
pub struct Stream;

impl Drop for Stream {
    fn drop(&mut self) {
        run(STOP);
        PULL.with(|p| p.borrow_mut().take());
    }
}

/// The output "device": the page's AudioContext at its sample rate, stereo f32.
pub fn open_device() -> Option<(Device, StreamConfig, SampleFormat)> {
    // SAFETY: a NUL-terminated script.
    let rate = unsafe { emscripten_run_script_int(OPEN.as_ptr()) };
    let rate = u32::try_from(rate).ok().filter(|r| *r > 0)?;
    Some((Device, StreamConfig { sample_rate: rate }, SampleFormat))
}

pub fn start_stream(_: &Device, _: StreamConfig, _: SampleFormat, renderer: Renderer) -> Option<Stream> {
    PULL.with(|p| *p.borrow_mut() = Some(Pull { renderer, out: vec![0.0; FRAMES as usize * 2] }));
    run(START);
    Some(Stream)
}

/// Renders `frames` interleaved stereo frames for the page; returns them (null when no audio engine runs). The
/// pointer stays valid until the next call.
#[unsafe(no_mangle)]
pub extern "C" fn zengine_audio_render(frames: u32) -> *const f32 {
    PULL.with(|p| {
        let mut p = p.borrow_mut();
        let Some(Pull { renderer, out }) = p.as_mut() else { return std::ptr::null() };
        out.resize(frames as usize * 2, 0.0);
        renderer.process(out);
        out.as_ptr()
    })
}
