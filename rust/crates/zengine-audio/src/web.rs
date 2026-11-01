//! Audio output of web builds (Emscripten has no cpal host): a Web Audio ScriptProcessorNode whose callback runs on
//! the page's main thread, between frames, and pulls interleaved stereo from the graph's [`Renderer`] through the
//! exported `zengine_audio_render`. Browsers start an AudioContext suspended until the user interacts with the page:
//! the first pointer, key or touch event resumes it (rustc exports `#[no_mangle]` functions to the page's `Module`).

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_int};

use cpal::SampleFormat;

use crate::graph::Renderer;

/// Frames per callback of the ScriptProcessorNode (about 43 ms at 48 kHz).
const FRAMES: u32 = 2048;

unsafe extern "C" {
    fn emscripten_run_script(script: *const c_char);
    fn emscripten_run_script_int(script: *const c_char) -> c_int;
}

/// Creates the AudioContext (suspended until a user gesture resumes it); its sample rate, 0 without Web Audio.
const OPEN: &str = r#"(function () {
  var AC = window.AudioContext || window.webkitAudioContext;
  if (!AC) return 0;
  var ctx = new AC();
  var resume = function () { if (ctx.state !== 'running') ctx.resume(); };
  ['pointerdown', 'keydown', 'touchend'].forEach(function (e) { window.addEventListener(e, resume, true); });
  Module.zengineAudio = { ctx: ctx, node: null, resume: resume };
  return ctx.sampleRate | 0;
})()"#;

/// Connects the node that pulls the graph's output.
const START: &str = r#"(function () {
  var a = Module.zengineAudio;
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
})()"#;

/// Disconnects the node and closes the context.
const STOP: &str = r#"(function () {
  var a = Module.zengineAudio;
  if (!a) return;
  ['pointerdown', 'keydown', 'touchend'].forEach(function (e) { window.removeEventListener(e, a.resume, true); });
  if (a.node) a.node.disconnect();
  a.ctx.close();
  Module.zengineAudio = null;
})()"#;

fn run(script: &str) {
    let script = CString::new(script).expect("no NUL in the script");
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

/// The running output: dropping it stops the sound and frees the renderer.
pub struct Stream;

impl Drop for Stream {
    fn drop(&mut self) {
        run(STOP);
        PULL.with(|p| p.borrow_mut().take());
    }
}

/// The output "device": the page's AudioContext at its sample rate, stereo f32.
pub fn open_device() -> Option<(Device, cpal::StreamConfig, SampleFormat)> {
    let script = CString::new(OPEN).expect("no NUL in the script");
    // SAFETY: a NUL-terminated script.
    let rate = unsafe { emscripten_run_script_int(script.as_ptr()) };
    let rate = u32::try_from(rate).ok().filter(|r| *r > 0)?;
    let config = cpal::StreamConfig { channels: 2, sample_rate: rate, buffer_size: cpal::BufferSize::Fixed(FRAMES) };
    Some((Device, config, SampleFormat::F32))
}

pub fn start_stream(_: &Device, _: cpal::StreamConfig, _: SampleFormat, renderer: Renderer) -> Option<Stream> {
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
