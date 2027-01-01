//! Audio output of web builds (Emscripten has no cpal host): uses a Web Audio `AudioWorkletNode` whose
//! `AudioWorkletProcessor` runs on the browser's dedicated real-time audio rendering thread and reads from a
//! pre-allocated circular stereo buffer refilled in chunks over `MessagePort` via `zengine_audio_render`
//! (falling back to `ScriptProcessorNode` only in insecure contexts where `audioWorklet` is unavailable).
//! Browsers start an AudioContext suspended until the user interacts with the page: the first pointer, key or
//! touch event resumes it (rustc exports `#[no_mangle]` functions to the page's `Module`).

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int};

use crate::capture::MonoResampler;
use crate::graph::Renderer;
use crate::ring::Producer;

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

// ------------------------------------------------------------------ Web microphone capture

struct MicSink {
    tx: Producer<f32>,
    target_rate: u32,
    resampler: MonoResampler,
    staging: Vec<f32>,
}

thread_local! {
    static MIC: RefCell<Option<MicSink>> = const { RefCell::new(None) };
    static MIC_DEVICES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

const MIC_STOP: &CStr = cr#"(function () {
  var m = Module.zengineMic;
  if (!m) return;
  m.closed = true;
  if (m.node) {
    if (m.node.port) { try { m.node.port.postMessage({ stop: true }); } catch (_) {} }
    try { m.node.disconnect(); } catch (_) {}
  }
  if (m.source) { try { m.source.disconnect(); } catch (_) {} }
  if (m.stream) {
    try { m.stream.getTracks().forEach(function (t) { t.stop(); }); } catch (_) {}
  }
  if (m.blobUrl) { try { URL.revokeObjectURL(m.blobUrl); } catch (_) {} }
  if (m.ctx && m.ownCtx) { try { m.ctx.close(); } catch (_) {} }
  Module.zengineMic = null;
})()"#;

const MIC_ENUMERATE: &CStr = cr#"(function () {
  if (!navigator.mediaDevices || !navigator.mediaDevices.enumerateDevices) return;
  navigator.mediaDevices.enumerateDevices().then(function (list) {
    var names = [];
    for (var i = 0; i < list.length; i++) {
      if (list[i].kind === 'audioinput') {
        names.push(list[i].label || ('Microphone ' + (names.length + 1)));
      }
    }
    var joined = names.join('\n');
    if (!Module._zengine_mic_set_devices) return;
    var enc = new TextEncoder().encode(joined);
    var ptr = Module._zengine_mic_str_buffer(enc.length);
    if (ptr) {
      HEAPU8.set(enc, ptr);
      Module._zengine_mic_set_devices(enc.length);
    }
  }).catch(function () {});
})()"#;

/// Active Web Audio microphone capture handle; dropping it stops tracks and disconnects the worklet.
pub struct MicStream;

impl Drop for MicStream {
    fn drop(&mut self) {
        run(MIC_STOP);
        MIC.with(|m| m.borrow_mut().take());
    }
}

pub fn mic_devices() -> Vec<String> {
    run(MIC_ENUMERATE);
    MIC_DEVICES.with(|d| {
        let list = d.borrow();
        if list.is_empty() { vec!["Default Microphone".to_owned()] } else { list.clone() }
    })
}

pub fn mic_start(device_name: &str, target_rate: u32, tx: Producer<f32>) -> Result<MicStream, String> {
    MIC.with(|m| {
        *m.borrow_mut() = Some(MicSink {
            tx,
            target_rate,
            resampler: MonoResampler::new(target_rate, target_rate),
            staging: vec![0.0; 2048],
        });
    });
    let dev_json = serde_json::to_string(device_name).unwrap_or_else(|_| "\"\"".to_owned());
    let script = format!(
        r#"(function () {{
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) return 0;
  var wantLabel = {dev_json};
  var m = {{ closed: false, stream: null, ctx: null, ownCtx: false, source: null, node: null, blobUrl: null }};
  Module.zengineMic = m;
  var openWith = function (deviceId) {{
    var constraints = {{
      audio: {{
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
        channelCount: 1
      }},
      video: false
    }};
    if (deviceId) constraints.audio.deviceId = {{ exact: deviceId }};
    navigator.mediaDevices.getUserMedia(constraints).then(function (stream) {{
      if (m.closed) {{ stream.getTracks().forEach(function (t) {{ t.stop(); }}); return; }}
      m.stream = stream;
      var AC = window.AudioContext || window.webkitAudioContext;
      var ctx = (Module.zengineAudio && Module.zengineAudio.ctx) ? Module.zengineAudio.ctx : new AC();
      m.ctx = ctx;
      m.ownCtx = !(Module.zengineAudio && Module.zengineAudio.ctx);
      if (ctx.state !== 'running') ctx.resume();
      if (Module._zengine_mic_set_rate) Module._zengine_mic_set_rate(ctx.sampleRate | 0);
      var src = ctx.createMediaStreamSource(stream);
      m.source = src;
      var pushSamples = function (ch0) {{
        if (m.closed || !ch0 || !ch0.length) return;
        var p = Module._zengine_mic_buffer(ch0.length) >> 2;
        if (!p) return;
        HEAPF32.set(ch0, p);
        Module._zengine_mic_commit(ch0.length);
      }};
      var startFallback = function () {{
        if (m.closed || m.node) return;
        var sp = ctx.createScriptProcessor(1024, 1, 1);
        sp.onaudioprocess = function (ev) {{ pushSamples(ev.inputBuffer.getChannelData(0)); }};
        src.connect(sp);
        sp.connect(ctx.destination);
        m.node = sp;
      }};
      if (!ctx.audioWorklet || typeof AudioWorkletNode === 'undefined' || typeof Blob === 'undefined') {{
        startFallback();
        return;
      }}
      var workletSrc = [
        'class ZEngineMicProcessor extends AudioWorkletProcessor {{',
        '  constructor() {{',
        '    super();',
        '    this.stopped = false;',
        '    this.buf = new Float32Array(512);',
        '    this.pos = 0;',
        '    this.port.onmessage = (ev) => {{ if (ev.data && ev.data.stop) this.stopped = true; }};',
        '  }}',
        '  process(inputs) {{',
        '    if (this.stopped) return false;',
        '    var inp = inputs[0];',
        '    if (!inp || !inp[0]) return true;',
        '    var ch = inp[0];',
        '    for (var i = 0; i < ch.length; i++) {{',
        '      this.buf[this.pos++] = ch[i];',
        '      if (this.pos >= this.buf.length) {{',
        '        var out = this.buf.slice(0, this.pos);',
        '        this.port.postMessage(out, [out.buffer]);',
        '        this.pos = 0;',
        '      }}',
        '    }}',
        '    return true;',
        '  }}',
        '}}',
        'registerProcessor("zengine-mic-processor", ZEngineMicProcessor);'
      ].join('\n');
      var blob = new Blob([workletSrc], {{ type: 'application/javascript' }});
      var url = URL.createObjectURL(blob);
      m.blobUrl = url;
      ctx.audioWorklet.addModule(url).then(function () {{
        if (m.closed) return;
        var node = new AudioWorkletNode(ctx, 'zengine-mic-processor', {{ numberOfInputs: 1, numberOfOutputs: 0 }});
        node.port.onmessage = function (ev) {{ if (ev.data) pushSamples(ev.data); }};
        src.connect(node);
        m.node = node;
      }}).catch(startFallback);
    }}).catch(function () {{}});
  }};
  if (wantLabel && navigator.mediaDevices.enumerateDevices) {{
    navigator.mediaDevices.enumerateDevices().then(function (list) {{
      var found = null;
      for (var i = 0; i < list.length; i++) {{
        if (list[i].kind === 'audioinput' && list[i].label === wantLabel) {{ found = list[i].deviceId; break; }}
      }}
      openWith(found);
    }}).catch(function () {{ openWith(null); }});
  }} else {{
    openWith(null);
  }}
  return 1;
}})()"#
    );
    let cstr = CString::new(script).map_err(|e| format!("mic script: {e}"))?;
    let ok = unsafe { emscripten_run_script_int(cstr.as_ptr()) };
    if ok == 0 {
        MIC.with(|m| m.borrow_mut().take());
        return Err("Web microphone capture (getUserMedia) is unavailable".to_owned());
    }
    Ok(MicStream)
}

#[unsafe(no_mangle)]
pub extern "C" fn zengine_mic_set_rate(rate: u32) {
    if rate == 0 {
        return;
    }
    MIC.with(|m| {
        if let Some(sink) = m.borrow_mut().as_mut() {
            sink.resampler = MonoResampler::new(rate, sink.target_rate);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn zengine_mic_buffer(samples: u32) -> *mut f32 {
    MIC.with(|m| {
        let mut guard = m.borrow_mut();
        let Some(sink) = guard.as_mut() else { return std::ptr::null_mut() };
        let n = (samples as usize).min(65536);
        if sink.staging.len() < n {
            sink.staging.resize(n, 0.0);
        }
        sink.staging.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn zengine_mic_commit(samples: u32) {
    MIC.with(|m| {
        let mut guard = m.borrow_mut();
        let Some(sink) = guard.as_mut() else { return };
        let n = (samples as usize).min(sink.staging.len());
        let data = &sink.staging[..n];
        sink.resampler.push_interleaved(data, 1, &mut sink.tx);
    });
}

thread_local! {
    static MIC_STR_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn zengine_mic_str_buffer(len: u32) -> *mut u8 {
    MIC_STR_BUF.with(|b| {
        let mut buf = b.borrow_mut();
        buf.resize((len as usize).min(65536), 0);
        buf.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn zengine_mic_set_devices(len: u32) {
    MIC_STR_BUF.with(|b| {
        let buf = b.borrow();
        let n = (len as usize).min(buf.len());
        if let Ok(text) = std::str::from_utf8(&buf[..n]) {
            let names: Vec<String> = text.lines().filter(|s| !s.is_empty()).map(ToOwned::to_owned).collect();
            MIC_DEVICES.with(|d| *d.borrow_mut() = names);
        }
    });
}
