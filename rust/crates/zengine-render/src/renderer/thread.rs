//! Dedicated render thread and per-frame job/result payloads (backlog A-1).
//!
//! Moves scene view preparation (`render_prepared_view`, `render_prepared_to_texture`), upscaling, UI
//! drawing, read-backs, and swapchain `present` onto a worker OS thread on desktop targets so the main
//! thread can advance simulation and extract the next [`super::RenderWorld`] concurrently. Falls back
//! cleanly to inline execution on WebAssembly (`wasm32-unknown-emscripten`) or when `ZENGINE_RENDER_THREAD=0`.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::ThreadId;

use zengine_assets::{AssetDatabase, Texture};
use zengine_core::ObjectId;

use super::{CameraEvent, CommandBuffer, PendingReadBack, Renderer, RendererStats, UiDrawData, ViewParams};
use crate::RenderTarget;

/// A single camera (offscreen render-texture or display) view queued for execution on [`RenderThread`].
pub struct RenderViewJob {
    pub vp: ViewParams<'static>,
    pub command_buffers: Vec<(CameraEvent, Arc<CommandBuffer>)>,
    pub target: Option<Arc<Texture>>,
}

/// Complete GPU work packet for one rendered frame submitted to [`RenderThread`].
pub struct RenderFrameJob {
    pub views: Vec<RenderViewJob>,
    pub fallback: Option<RenderViewJob>,
    /// `(use_fsr, scale, sharpness)` when scene views drew at a lower resolution than `target`.
    pub upscale: Option<(bool, f32, f32)>,
    pub ui: UiDrawData,
    /// Swap `renderer.backbuffer()` with `target` around drawing and presenting (windowed mode).
    pub use_backbuffer: bool,
    /// `Some(vsync)` calls `renderer.present(vsync)` at frame end; `None` skips presenting (headless).
    pub present_vsync: Option<bool>,
    /// Capture synchronous pixel read-back (recording, final `--screenshot`, or remote debugger request).
    pub readback_now: bool,
    /// Start an async non-blocking screenshot read-back into these output paths.
    pub async_shots: Vec<PathBuf>,
}

/// Pixel payload of a finished non-blocking screenshot read-back.
pub struct CompletedShot {
    pub paths: Vec<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub pixels: Option<Vec<u8>>,
}

/// Outputs returned to the main thread once [`RenderThread::join`] completes a frame.
pub struct RenderFrameResult {
    pub lod_feedback: Vec<(ObjectId, f32, i32)>,
    pub gpu_time: Option<(f32, u32)>,
    pub stats: RendererStats,
    pub gpu_memory_mb: f64,
    pub vram_budget_mb: f64,
    pub resolution: [u32; 2],
    pub readback: Option<Vec<u8>>,
    pub completed_shots: Vec<CompletedShot>,
    /// UI draw buffers returned for zero-allocation reuse on the next frame.
    pub ui: UiDrawData,
    /// Thread ID that executed GPU command recording for this frame.
    pub worker_thread_id: ThreadId,
}

pub(crate) struct RenderThreadState {
    renderer: Renderer,
    target: RenderTarget,
    db: AssetDatabase,
    pending_shots: Vec<(Vec<PathBuf>, PendingReadBack)>,
}

#[cfg(not(target_os = "emscripten"))]
enum WorkerMsg {
    Frame(Box<RenderThreadState>, Box<RenderFrameJob>),
    Shutdown,
}

#[cfg(not(target_os = "emscripten"))]
enum Slot {
    Idle(Box<RenderThreadState>),
    InFlight,
}

/// Owns the [`Renderer`], main [`RenderTarget`], and mirrored [`AssetDatabase`], driving GPU recording and
/// presentation either on a dedicated `"zengine-render"` OS thread or inline.
pub struct RenderThread {
    #[cfg(not(target_os = "emscripten"))]
    worker: Option<WorkerHandle>,
    #[cfg(not(target_os = "emscripten"))]
    slot: Slot,
    #[cfg(target_os = "emscripten")]
    inline_state: Option<Box<RenderThreadState>>,
    inline_result: Option<RenderFrameResult>,
}

#[cfg(not(target_os = "emscripten"))]
struct WorkerHandle {
    tx: std::sync::mpsc::Sender<WorkerMsg>,
    rx: std::sync::mpsc::Receiver<(Box<RenderThreadState>, RenderFrameResult)>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl RenderThread {
    /// Whether the dedicated render thread should be enabled by default on this platform and env.
    pub fn default_threaded() -> bool {
        !cfg!(target_os = "emscripten") && std::env::var_os("ZENGINE_RENDER_THREAD").is_none_or(|v| v != "0")
    }

    pub fn new(renderer: Renderer, target: RenderTarget, db: AssetDatabase, threaded: bool) -> Self {
        let state = Box::new(RenderThreadState { renderer, target, db, pending_shots: Vec::new() });
        #[cfg(not(target_os = "emscripten"))]
        {
            let worker = if threaded { Some(spawn_worker()) } else { None };
            Self { worker, slot: Slot::Idle(state), inline_result: None }
        }
        #[cfg(target_os = "emscripten")]
        {
            let _ = threaded;
            Self { inline_state: Some(state), inline_result: None }
        }
    }

    pub fn is_threaded(&self) -> bool {
        #[cfg(not(target_os = "emscripten"))]
        {
            self.worker.is_some()
        }
        #[cfg(target_os = "emscripten")]
        {
            false
        }
    }

    pub fn is_in_flight(&self) -> bool {
        #[cfg(not(target_os = "emscripten"))]
        {
            matches!(self.slot, Slot::InFlight)
        }
        #[cfg(target_os = "emscripten")]
        {
            false
        }
    }

    /// Submits a frame job to the render thread (or executes inline when single-threaded).
    /// Joins any still-running prior frame before dispatching.
    pub fn submit(&mut self, job: RenderFrameJob) {
        let _ = self.join();
        #[cfg(not(target_os = "emscripten"))]
        {
            if let Some(worker) = &self.worker {
                let Slot::Idle(state) = std::mem::replace(&mut self.slot, Slot::InFlight) else {
                    unreachable!("joined before submit");
                };
                if worker.tx.send(WorkerMsg::Frame(state, Box::new(job))).is_err() {
                    panic!("render worker exited unexpectedly");
                }
                return;
            }
            if let Slot::Idle(ref mut state) = self.slot {
                self.inline_result = Some(execute_frame(state, job));
            }
        }
        #[cfg(target_os = "emscripten")]
        {
            if let Some(ref mut state) = self.inline_state {
                self.inline_result = Some(execute_frame(state, job));
            }
        }
    }

    /// Waits for the in-flight frame (if any) and returns its [`RenderFrameResult`].
    pub fn join(&mut self) -> Option<RenderFrameResult> {
        #[cfg(not(target_os = "emscripten"))]
        {
            if matches!(self.slot, Slot::InFlight)
                && let Some(worker) = &self.worker
            {
                let (state, result) = worker.rx.recv().expect("render worker failed before replying");
                self.slot = Slot::Idle(state);
                return Some(result);
            }
        }
        self.inline_result.take()
    }

    /// Ensures the render thread is idle and yields exclusive main-thread access to the renderer, target,
    /// and mirrored asset database at the frame sync point (or lazily when scripts use compute/RT).
    pub fn sync_state(&mut self) -> (&mut Renderer, &mut RenderTarget, &mut AssetDatabase) {
        let pending = self.join();
        if let Some(res) = pending {
            // Preserve the recycled UI allocation for callers that use sync_state without separately storing join().
            self.inline_result = Some(res);
        }
        #[cfg(not(target_os = "emscripten"))]
        let state = match &mut self.slot {
            Slot::Idle(state) => state,
            Slot::InFlight => unreachable!("joined above"),
        };
        #[cfg(target_os = "emscripten")]
        let state = self.inline_state.as_mut().expect("render state alive");
        (&mut state.renderer, &mut state.target, &mut state.db)
    }

    /// Takes back any unconsumed inline result left over if `sync_state` joined a finished frame.
    pub fn take_joined(&mut self) -> Option<RenderFrameResult> {
        self.join()
    }

    /// Joins any in-flight frame, shuts down the worker thread, and returns ownership of internal state.
    pub fn into_inner(mut self) -> (Renderer, RenderTarget, AssetDatabase) {
        let _ = self.join();
        #[cfg(not(target_os = "emscripten"))]
        {
            if let Some(mut worker) = self.worker.take() {
                let _ = worker.tx.send(WorkerMsg::Shutdown);
                if let Some(handle) = worker.join.take() {
                    let _ = handle.join();
                }
            }
            let Slot::Idle(state) = std::mem::replace(&mut self.slot, Slot::InFlight) else {
                unreachable!("joined above");
            };
            (state.renderer, state.target, state.db)
        }
        #[cfg(target_os = "emscripten")]
        {
            let state = self.inline_state.take().expect("render state alive");
            (state.renderer, state.target, state.db)
        }
    }
}

impl Drop for RenderThread {
    fn drop(&mut self) {
        #[cfg(not(target_os = "emscripten"))]
        {
            if let Some(mut worker) = self.worker.take() {
                if matches!(self.slot, Slot::InFlight)
                    && let Ok((state, _)) = worker.rx.recv()
                {
                    self.slot = Slot::Idle(state);
                }
                let _ = worker.tx.send(WorkerMsg::Shutdown);
                if let Some(handle) = worker.join.take() {
                    let _ = handle.join();
                }
            }
        }
    }
}

#[cfg(not(target_os = "emscripten"))]
fn spawn_worker() -> WorkerHandle {
    let (tx, rx_in) = std::sync::mpsc::channel::<WorkerMsg>();
    let (tx_out, rx) = std::sync::mpsc::channel::<(Box<RenderThreadState>, RenderFrameResult)>();
    let handle = std::thread::Builder::new()
        .name("zengine-render".into())
        .spawn(move || {
            while let Ok(msg) = rx_in.recv() {
                match msg {
                    WorkerMsg::Frame(mut state, job) => {
                        let result = execute_frame(&mut state, *job);
                        if tx_out.send((state, result)).is_err() {
                            break;
                        }
                    }
                    WorkerMsg::Shutdown => break,
                }
            }
        })
        .expect("spawn zengine-render thread");
    WorkerHandle { tx, rx, join: Some(handle) }
}

fn execute_frame(state: &mut RenderThreadState, job: RenderFrameJob) -> RenderFrameResult {
    let renderer = &mut state.renderer;
    let target = &mut state.target;
    let db = &mut state.db;

    if job.use_backbuffer {
        std::mem::swap(renderer.backbuffer(), target);
    }

    let gpu_time = renderer.take_gpu_time();
    let mut low = job
        .upscale
        .and_then(|(_, scale, _)| (scale < 0.999).then(|| renderer.take_low_res(target.width, target.height, scale)));
    let scene_rt = low.as_mut().unwrap_or(target);

    let mut stats = RendererStats::default();
    let mut lod_feedback = Vec::new();
    let mut on_screen = false;
    for view in &job.views {
        let mut vp = view.vp.clone();
        vp.command_buffers = &view.command_buffers;
        let fb = match &view.target {
            Some(tex) => renderer.render_prepared_to_texture(db, &vp, tex),
            None => {
                on_screen = true;
                renderer.render_prepared_view(db, &vp, scene_rt)
            }
        };
        lod_feedback.extend(fb);
        stats += *renderer.stats();
    }
    if !on_screen && let Some(fallback) = &job.fallback {
        let mut vp = fallback.vp.clone();
        vp.command_buffers = &fallback.command_buffers;
        let fb = renderer.render_prepared_view(db, &vp, scene_rt);
        lod_feedback.extend(fb);
        stats += *renderer.stats();
    }
    renderer.restore_stats(stats);

    if let (Some(low), Some((fsr, _, sharpness))) = (low, job.upscale) {
        renderer.upscale(&low, target, fsr, (1.0 - sharpness.clamp(0.0, 1.0)) * 2.0);
        renderer.put_low_res(low);
    }

    let merged_ui_present =
        job.use_backbuffer && job.present_vsync.is_some() && !job.readback_now && job.async_shots.is_empty();
    if !merged_ui_present {
        renderer.draw_ui(&job.ui, target);
    }

    let readback = if job.readback_now {
        renderer.readback_rgba(target)
    } else {
        if !job.async_shots.is_empty() {
            state.pending_shots.push((job.async_shots, renderer.readback_rgba_start(target)));
        }
        None
    };

    let mut completed_shots = Vec::new();
    state.pending_shots.retain_mut(|(paths, pending)| match renderer.readback_rgba_take(pending) {
        None => true,
        Some(pixels) => {
            completed_shots.push(CompletedShot {
                paths: std::mem::take(paths),
                width: pending.width,
                height: pending.height,
                pixels,
            });
            false
        }
    });

    let resolution = [target.width, target.height];
    if job.use_backbuffer {
        std::mem::swap(renderer.backbuffer(), target);
    }
    if let Some(vsync) = job.present_vsync {
        if merged_ui_present {
            renderer.draw_ui_and_present(&job.ui, vsync);
        } else {
            renderer.present(vsync);
        }
    }
    let gpu_memory_mb = renderer.gpu_memory_mb();
    let vram_budget_mb = renderer.vram_budget_mb();
    zengine_platform::profiler::flush_current_thread();

    RenderFrameResult {
        lod_feedback,
        gpu_time,
        stats: *renderer.stats(),
        gpu_memory_mb,
        vram_budget_mb,
        resolution,
        readback,
        completed_shots,
        ui: job.ui,
        worker_thread_id: std::thread::current().id(),
    }
}
