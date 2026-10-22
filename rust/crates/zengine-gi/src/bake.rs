//! The bake job: probe grids traced on a background thread (and its worker threads) in passes. Each pass adds rays
//! to every probe and publishes the result so far (progressive preview); a job can be cancelled and resumed where
//! it stopped.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use zengine_math::{Aabb, Vec3};

use crate::data::{LightingData, ProbeCoeffs, ProbeGrid};
use crate::scene::{BakeScene, LightMode};
use crate::trace::{Rng, sphere};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeSettings {
    /// Rays per probe in all.
    pub probe_samples: u32,
    /// Bounces after the first hit.
    pub bounces: u32,
    /// The rays come in this many passes, each publishing a result.
    pub passes: u32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        BakeSettings { probe_samples: 512, bounces: 2, passes: 4 }
    }
}

/// A probe grid to bake: a box (world axes) and the distance between probes.
#[derive(Clone, Copy, Debug)]
pub struct VolumeSpec {
    pub bounds: Aabb,
    pub spacing: f32,
}

/// Probes along an axis of `extent` with at most `spacing` between them (2..=64).
fn count(extent: f32, spacing: f32) -> u32 {
    ((extent / spacing.max(0.05)).ceil() as u32 + 1).clamp(2, 64)
}

/// Sums of one probe: radiance and radiance times direction per channel, rays that hit the back of a surface,
/// rays in all, and the direct light of baked lights (already as coefficients).
#[derive(Clone, Copy)]
struct ProbeSum {
    sum: [f64; 12],
    back: u32,
    rays: u32,
    direct: ProbeCoeffs,
}

struct GridSums {
    grid: ProbeGrid,
    probes: Vec<ProbeSum>,
}

struct State {
    grids: Vec<GridSums>,
    /// Passes done.
    pass: u32,
    result: Option<(u32, Arc<LightingData>)>,
}

struct Shared {
    scene: BakeScene,
    settings: BakeSettings,
    state: Mutex<State>,
    cancel: AtomicBool,
    running: AtomicBool,
    /// Per mille of all the rays.
    progress: AtomicU32,
}

/// A bake in progress (or done, or cancelled).
pub struct BakeJob {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// The last pass `take_result` handed out.
    taken: u32,
}

impl BakeJob {
    /// Starts baking `volumes` of `scene` on a background thread.
    pub fn start(scene: BakeScene, volumes: &[VolumeSpec], settings: BakeSettings) -> BakeJob {
        let grids = volumes
            .iter()
            .map(|v| {
                let d = v.bounds.max - v.bounds.min;
                let counts = [count(d.x, v.spacing), count(d.y, v.spacing), count(d.z, v.spacing)];
                let n = (counts[0] * counts[1] * counts[2]) as usize;
                GridSums {
                    grid: ProbeGrid { bounds: v.bounds, counts, probes: vec![[0.0; 12]; n] },
                    probes: vec![ProbeSum { sum: [0.0; 12], back: 0, rays: 0, direct: [0.0; 12] }; n],
                }
            })
            .collect();
        let shared = Arc::new(Shared {
            scene,
            settings: BakeSettings {
                passes: settings.passes.max(1),
                probe_samples: settings.probe_samples.max(settings.passes.max(1)),
                ..settings
            },
            state: Mutex::new(State { grids, pass: 0, result: None }),
            cancel: AtomicBool::new(false),
            running: AtomicBool::new(false),
            progress: AtomicU32::new(0),
        });
        let mut job = BakeJob { shared, thread: None, taken: 0 };
        job.resume();
        job
    }

    /// Continues a cancelled job from the pass it stopped at (no-op while running or when done).
    pub fn resume(&mut self) {
        if self.is_running() || self.is_done() {
            return;
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.shared.cancel.store(false, Ordering::SeqCst);
        self.shared.running.store(true, Ordering::SeqCst);
        let shared = self.shared.clone();
        self.thread = Some(std::thread::spawn(move || run(&shared)));
    }

    /// Stops after the probes being traced (the passes done so far stay).
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::SeqCst)
    }

    pub fn is_done(&self) -> bool {
        self.lock().pass >= self.shared.settings.passes
    }

    /// 0..1 of all the rays.
    pub fn progress(&self) -> f32 {
        self.shared.progress.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Passes done / in all.
    pub fn passes(&self) -> (u32, u32) {
        (self.lock().pass, self.shared.settings.passes)
    }

    /// The result of the latest pass when it is newer than the last one taken.
    pub fn take_result(&mut self) -> Option<Arc<LightingData>> {
        let s = self.lock();
        let (pass, data) = s.result.as_ref()?;
        if *pass <= self.taken {
            return None;
        }
        let (pass, data) = (*pass, data.clone());
        drop(s);
        self.taken = pass;
        Some(data)
    }

    /// Waits for the background thread (tests, command line bakes).
    pub fn wait(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for BakeJob {
    fn drop(&mut self) {
        self.cancel();
        self.wait();
    }
}

fn run(shared: &Shared) {
    let settings = shared.settings;
    let per_pass = settings.probe_samples / settings.passes;
    loop {
        let (pass, mut grids) = {
            let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.pass >= settings.passes {
                break;
            }
            (s.pass, std::mem::take(&mut s.grids))
        };
        let total: usize = grids.iter().map(|g| g.probes.len()).sum::<usize>() * settings.passes as usize;
        let done_before = grids.iter().map(|g| g.probes.len()).sum::<usize>() * pass as usize;
        let finished = AtomicUsize::new(0);
        let mut complete = true;
        for (gi, g) in grids.iter_mut().enumerate() {
            if !trace_grid(shared, g, gi, pass, per_pass, &finished, done_before, total) {
                complete = false;
                break;
            }
        }
        let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if complete {
            s.pass = pass + 1;
            let data = LightingData { probe_grids: grids.iter().map(finish_grid).collect() };
            s.result = Some((s.pass, Arc::new(data)));
            s.grids = grids;
        } else {
            // Cancelled mid-pass: the partial pass is dropped (a resume traces it again).
            s.grids = grids;
            break;
        }
        if shared.cancel.load(Ordering::SeqCst) {
            break;
        }
    }
    shared.running.store(false, Ordering::SeqCst);
}

/// One pass over grid `g` on all cores. False when cancelled (the grid's sums of this pass are then undone).
#[allow(clippy::too_many_arguments)]
fn trace_grid(
    shared: &Shared,
    g: &mut GridSums,
    grid_index: usize,
    pass: u32,
    rays: u32,
    finished: &AtomicUsize,
    done_before: usize,
    total: usize,
) -> bool {
    let snapshot: Vec<ProbeSum> = g.probes.clone();
    let positions: Vec<Vec3> = {
        let c = g.grid.counts;
        (0..c[2])
            .flat_map(|k| (0..c[1]).flat_map(move |j| (0..c[0]).map(move |i| (i, j, k))))
            .map(|(i, j, k)| g.grid.position(i, j, k))
            .collect()
    };
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).max(1);
    let results: Vec<Vec<(usize, ProbeSum)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        if shared.cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= positions.len() {
                            break;
                        }
                        let mut p = g.probes[i];
                        let seed = ((grid_index as u64) << 40) ^ ((i as u64) << 16) ^ pass as u64;
                        trace_probe(&shared.scene, positions[i], &mut p, pass, rays, shared.settings, seed);
                        out.push((i, p));
                        let f = finished.fetch_add(1, Ordering::Relaxed) + 1;
                        let pm = ((done_before + f) * 1000 / total.max(1)) as u32;
                        shared.progress.store(pm.min(1000), Ordering::Relaxed);
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    if shared.cancel.load(Ordering::SeqCst) {
        let all: usize = results.iter().map(Vec::len).sum();
        if all < positions.len() {
            g.probes = snapshot;
            return false;
        }
    }
    for (i, p) in results.into_iter().flatten() {
        g.probes[i] = p;
    }
    true
}

/// `rays` more rays for the probe at `pos` (stratified over the sphere, jittered per pass).
fn trace_probe(scene: &BakeScene, pos: Vec3, p: &mut ProbeSum, pass: u32, rays: u32, s: BakeSettings, seed: u64) {
    let mut rng = Rng::new(seed);
    if pass == 0 {
        p.direct = baked_direct(scene, pos);
    }
    // Strata: a sqrt(n) x sqrt(n) grid over (u, v), one jittered ray per cell.
    let side = (rays as f32).sqrt().ceil().max(1.0) as u32;
    for r in 0..rays {
        let (cu, cv) = (r % side, (r / side) % side);
        let dir = sphere((cu as f32 + rng.float()) / side as f32, (cv as f32 + rng.float()) / side as f32);
        p.rays += 1;
        match scene.radiance(pos, dir, s.bounces, &mut rng) {
            Some(l) => {
                for (ch, &v) in l.iter().enumerate() {
                    let v = v as f64;
                    p.sum[ch * 4] += v;
                    p.sum[ch * 4 + 1] += v * dir.x as f64;
                    p.sum[ch * 4 + 2] += v * dir.y as f64;
                    p.sum[ch * 4 + 3] += v * dir.z as f64;
                }
            }
            None => p.back += 1,
        }
    }
}

/// Direct light of Baked lights at a probe, as coefficients: a light from direction l lights a normal n with
/// max(0, n . l). Its first two bands, 1/4 + (n . l) / 2, would light a surface facing the light with only 3/4;
/// 1/3 + 2/3 (n . l) keeps the full light there and none behind (a little too much sideways).
fn baked_direct(scene: &BakeScene, pos: Vec3) -> ProbeCoeffs {
    let mut c = [0.0f32; 12];
    for l in scene.lights.iter().filter(|l| l.mode == LightMode::Baked) {
        let to = if l.kind == 0 { -l.direction } else { (l.position - pos).normalize() };
        // The light as it falls on a surface facing it.
        let e = scene.light_at(l, pos, to);
        for ch in 0..3 {
            c[ch * 4] += e[ch] / 3.0;
            c[ch * 4 + 1] += e[ch] * (2.0 / 3.0) * to.x;
            c[ch * 4 + 2] += e[ch] * (2.0 / 3.0) * to.y;
            c[ch * 4 + 3] += e[ch] * (2.0 / 3.0) * to.z;
        }
    }
    c
}

/// Coefficients from the sums: c(n) = mean(L) + 2 mean(L dir) . n, plus baked direct light. Probes inside
/// geometry (a quarter of their rays hit the backs of surfaces) take the average of their valid neighbours.
fn finish_grid(g: &GridSums) -> ProbeGrid {
    let mut grid = g.grid.clone();
    let mut valid: Vec<bool> = Vec::with_capacity(g.probes.len());
    for (out, p) in grid.probes.iter_mut().zip(&g.probes) {
        let n = p.rays.max(1) as f64;
        for ch in 0..3 {
            out[ch * 4] = (p.sum[ch * 4] / n) as f32 + p.direct[ch * 4];
            for a in 1..4 {
                out[ch * 4 + a] = (2.0 * p.sum[ch * 4 + a] / n) as f32 + p.direct[ch * 4 + a];
            }
        }
        valid.push(p.rays > 0 && (p.back as f32) < 0.25 * p.rays as f32);
    }
    let c = grid.counts;
    for _ in 0..8 {
        let mut changed = false;
        for k in 0..c[2] {
            for j in 0..c[1] {
                for i in 0..c[0] {
                    let at = grid.index(i, j, k);
                    if valid[at] {
                        continue;
                    }
                    let mut acc = [0.0f32; 12];
                    let mut n = 0;
                    for (di, dj, dk) in [(-1i32, 0, 0), (1, 0, 0), (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1)] {
                        let (x, y, z) = (i as i32 + di, j as i32 + dj, k as i32 + dk);
                        if x < 0 || y < 0 || z < 0 || x >= c[0] as i32 || y >= c[1] as i32 || z >= c[2] as i32 {
                            continue;
                        }
                        let o = grid.index(x as u32, y as u32, z as u32);
                        if valid[o] {
                            for (a, v) in acc.iter_mut().zip(&grid.probes[o]) {
                                *a += v;
                            }
                            n += 1;
                        }
                    }
                    if n > 0 {
                        grid.probes[at] = acc.map(|v| v / n as f32);
                        valid[at] = true;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    grid
}
