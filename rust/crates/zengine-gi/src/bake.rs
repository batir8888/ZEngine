//! The bake job: probe grids and lightmap texels traced on a background thread (and its worker threads) in passes.
//! Each pass adds rays to every probe and texel and publishes the result so far (progressive preview); a job can be
//! cancelled and resumed where it stopped.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use zengine_core::{log_warn, panics};
use zengine_math::{Aabb, Vec3};

use crate::data::{LightingData, Lightmap, LightmapUvs, ProbeCoeffs, ProbeGrid};
use crate::lightmap::{LightmapLayout, LightmapTarget, Texel, dilate, layout, smooth};
use crate::scene::{BakeScene, LightMode};
use crate::trace::{Rng, cosine, sphere};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeSettings {
    /// Rays per probe in all.
    pub probe_samples: u32,
    /// Rays per lightmap texel in all.
    pub lightmap_samples: u32,
    /// Bounces after the first hit.
    pub bounces: u32,
    /// The rays come in this many passes, each publishing a result.
    pub passes: u32,
    /// Lightmap texels along a world unit, and the largest atlas side.
    pub texels_per_unit: f32,
    pub max_lightmap_size: u32,
    /// Most light a ray brings back from the surface it hits first, in its brightest channel (what the surface
    /// emits and the ambient light aside): bright specks a few rays hit (the ceiling right above a lamp) stay out of
    /// the probes, and so does their light. Infinity (the default) keeps all of it: a lamp a few centimetres under a
    /// ceiling puts half its light into a spot a hand wide, and that is most of the bounced light of its room.
    pub max_bounced: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        BakeSettings {
            probe_samples: 2048,
            lightmap_samples: 256,
            bounces: 2,
            passes: 4,
            texels_per_unit: 8.0,
            max_lightmap_size: 1024,
            max_bounced: f32::INFINITY,
        }
    }
}

/// A probe grid to bake: a box (world axes) and the distance between probes.
#[derive(Clone, Copy, Debug)]
pub struct VolumeSpec {
    /// The object of the volume (0: none).
    pub object: zengine_core::ObjectId,
    pub bounds: Aabb,
    pub spacing: f32,
}

impl VolumeSpec {
    /// The probe volumes of `scene` to bake (enabled, on active objects).
    pub fn of_scene(scene: &zengine_scene::Scene) -> Vec<VolumeSpec> {
        use zengine_scene::components::ProbeVolume;
        let mut out = Vec::new();
        for &cid in scene.view::<ProbeVolume>().iter() {
            let Some(go) = scene.component_owner(cid) else { continue };
            let Some(e) = scene.component(cid) else { continue };
            let Some(v) = e.data.downcast_ref::<ProbeVolume>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) {
                continue;
            }
            let c = scene.position(go) + v.center;
            let half = Vec3::new(v.size.x.abs(), v.size.y.abs(), v.size.z.abs()) * 0.5;
            out.push(VolumeSpec { object: go, bounds: Aabb { min: c - half, max: c + half }, spacing: v.spacing });
        }
        out
    }
}

/// Probes along an axis of `extent` with at most `spacing` between them (2..=64).
fn count(extent: f32, spacing: f32) -> u32 {
    ((extent / spacing.max(0.05)).ceil() as u32 + 1).clamp(2, 64)
}

/// Sums of one probe: radiance and radiance times direction per channel, rays that hit the back of a surface,
/// rays in all, and the direct light of baked lights (already as coefficients).
#[derive(Clone, Copy)]
pub struct ProbeSum {
    pub sum: [f64; 12],
    pub back: u32,
    pub rays: u32,
    pub direct: ProbeCoeffs,
}

struct GridSums {
    grid: ProbeGrid,
    probes: Vec<ProbeSum>,
}

/// Sums of one lightmap texel: light arriving over the cosine lobe, rays, rays that hit the back of a surface (the
/// texel is inside geometry), and the direct light of baked lights.
#[derive(Clone, Copy, Default)]
pub struct TexelSum {
    pub sum: [f64; 3],
    pub rays: u32,
    pub back: u32,
    pub direct: [f32; 3],
}

/// One pass of a [`RayTracer`].
pub struct TracePass<'a> {
    pub pass: u32,
    /// Rays per probe or texel.
    pub rays: u32,
    /// Bounces after the first hit.
    pub bounces: u32,
    /// [`BakeSettings::max_bounced`].
    pub max_bounced: f32,
    /// Told apart from other batches of the same pass for the random numbers (the grid's index).
    pub batch: u32,
    /// Stop as soon as it is set.
    pub cancel: &'a AtomicBool,
    /// Call with how many probes or texels' worth of rays have just been traced.
    pub advance: &'a dyn Fn(usize),
}

/// Traces passes somewhere other than this crate's threads, with the same light transport (`trace.rs`): the sums
/// come in as they stand and go out with the pass added, and with the direct light of baked lights in pass 0.
pub trait RayTracer: Send {
    /// Ok(false) when cancelled; an error makes the job finish on the CPU.
    fn trace_probes(&mut self, at: &[Vec3], pass: &TracePass<'_>, sums: &mut [ProbeSum]) -> Result<bool, String>;
    /// Ok(false) when cancelled; an error makes the job finish on the CPU.
    fn trace_texels(&mut self, at: &[Texel], pass: &TracePass<'_>, sums: &mut [TexelSum]) -> Result<bool, String>;
}

/// Makes the tracer of a job on its background thread (a device and shaders take time); an error leaves it to the CPU.
pub type TracerFactory = Box<dyn FnOnce(&BakeScene) -> Result<Box<dyn RayTracer>, String> + Send>;

/// The tracer of a job: not made yet, or made.
enum Tracer {
    Pending(TracerFactory),
    Ready(Box<dyn RayTracer>),
    Cpu,
}

struct LightmapSums {
    layout: LightmapLayout,
    texels: Vec<TexelSum>,
}

struct State {
    grids: Vec<GridSums>,
    lightmaps: Option<LightmapSums>,
    /// Passes done.
    pass: u32,
    result: Option<(u32, Arc<LightingData>)>,
}

struct Shared {
    scene: BakeScene,
    settings: BakeSettings,
    state: Mutex<State>,
    tracer: Mutex<Tracer>,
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
    /// Starts baking `volumes` of `scene` and lightmaps for `lightmapped` renderers on a background thread.
    pub fn start(
        scene: BakeScene,
        volumes: &[VolumeSpec],
        lightmapped: &[LightmapTarget],
        settings: BakeSettings,
    ) -> BakeJob {
        Self::start_on(scene, volumes, lightmapped, settings, None)
    }

    /// [`BakeJob::start`], tracing with what `tracer` makes (None: on the CPU).
    pub fn start_on(
        mut scene: BakeScene,
        volumes: &[VolumeSpec],
        lightmapped: &[LightmapTarget],
        settings: BakeSettings,
        tracer: Option<TracerFactory>,
    ) -> BakeJob {
        let grids: Vec<GridSums> = volumes
            .iter()
            .map(|v| {
                let d = v.bounds.max - v.bounds.min;
                let counts = [count(d.x, v.spacing), count(d.y, v.spacing), count(d.z, v.spacing)];
                let n = (counts[0] * counts[1] * counts[2]) as usize;
                GridSums {
                    grid: ProbeGrid { object: v.object, bounds: v.bounds, counts, probes: vec![[0.0; 12]; n] },
                    probes: vec![ProbeSum { sum: [0.0; 12], back: 0, rays: 0, direct: [0.0; 12] }; n],
                }
            })
            .collect();
        // The finest spacing of the grids as they come out (at most 64 probes along an axis).
        let spacing = grids
            .iter()
            .flat_map(|g| {
                let d = g.grid.bounds.max - g.grid.bounds.min;
                let c = g.grid.counts;
                [d.x / (c[0] - 1) as f32, d.y / (c[1] - 1) as f32, d.z / (c[2] - 1) as f32]
            })
            .fold(f32::INFINITY, f32::min);
        if spacing.is_finite() {
            let small = scene.keep_small_lights_direct(spacing);
            if !small.is_empty() {
                zengine_core::log_info!(
                    "{} light(s) reach less than the probe spacing ({spacing:.2}): their light is not bounced",
                    small.len()
                );
            }
        }
        let lightmaps = (!lightmapped.is_empty()).then(|| {
            let layout = layout(lightmapped, settings.texels_per_unit, settings.max_lightmap_size);
            let texels = vec![TexelSum::default(); layout.texels.len()];
            LightmapSums { layout, texels }
        });
        let passes = settings.passes.max(1);
        let shared = Arc::new(Shared {
            scene,
            settings: BakeSettings {
                passes,
                probe_samples: settings.probe_samples.max(passes),
                lightmap_samples: settings.lightmap_samples.max(passes),
                ..settings
            },
            state: Mutex::new(State { grids, lightmaps, pass: 0, result: None }),
            tracer: Mutex::new(tracer.map_or(Tracer::Cpu, Tracer::Pending)),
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
    loop {
        let (pass, mut grids, mut lightmaps) = {
            let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.pass >= settings.passes {
                break;
            }
            (s.pass, std::mem::take(&mut s.grids), s.lightmaps.take())
        };
        let probes: usize = grids.iter().map(|g| g.probes.len()).sum();
        let texels = lightmaps.as_ref().map_or(0, |l| l.texels.len());
        let per_pass = probes + texels;
        let progress =
            Progress { done: AtomicUsize::new(per_pass * pass as usize), total: per_pass * settings.passes as usize };
        let mut complete = true;
        for (gi, g) in grids.iter_mut().enumerate() {
            if !trace_grid(shared, g, gi, pass, &progress) {
                complete = false;
                break;
            }
        }
        if complete && let Some(l) = lightmaps.as_mut() {
            complete = trace_texels(shared, l, pass, &progress);
        }
        let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if complete {
            s.pass = pass + 1;
            let mut data = LightingData { probe_grids: grids.iter().map(finish_grid).collect(), ..Default::default() };
            if let Some(l) = &lightmaps {
                finish_lightmaps(l, &mut data);
            }
            s.result = Some((s.pass, Arc::new(data)));
        }
        // Cancelled mid-pass: the partial pass was dropped (a resume traces it again).
        s.grids = grids;
        s.lightmaps = lightmaps;
        if !complete || shared.cancel.load(Ordering::SeqCst) {
            break;
        }
    }
    shared.running.store(false, Ordering::SeqCst);
}

/// Units (probes, texels) done so far of all passes.
struct Progress {
    done: AtomicUsize,
    total: usize,
}

impl Progress {
    fn add(&self, shared: &Shared, n: usize) {
        let d = self.done.fetch_add(n, Ordering::Relaxed) + n;
        shared.progress.store((d * 1000 / self.total.max(1)).min(1000) as u32, Ordering::Relaxed);
    }
}

/// `trace` with the job's tracer: None to do it on the CPU (there is none, or it failed and is dropped), else whether
/// it was finished.
fn on_tracer(shared: &Shared, trace: impl FnOnce(&mut dyn RayTracer) -> Result<bool, String>) -> Option<bool> {
    let mut slot = shared.tracer.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(*slot, Tracer::Pending(_)) {
        let Tracer::Pending(make) = std::mem::replace(&mut *slot, Tracer::Cpu) else { unreachable!() };
        // wgpu panics when a device is lost, and that must not end the job's thread.
        match panics::catch(|| make(&shared.scene)).and_then(|r| r) {
            Ok(t) => *slot = Tracer::Ready(t),
            Err(e) => log_warn!("Baking on the CPU: {e}"),
        }
    }
    let Tracer::Ready(tracer) = &mut *slot else { return None };
    match panics::catch(|| trace(tracer.as_mut())).and_then(|r| r) {
        Ok(done) => Some(done),
        Err(e) => {
            log_warn!("Baking goes on on the CPU: {e}");
            *slot = Tracer::Cpu;
            None
        }
    }
}

/// `work(i)` for every i < n on all cores. None when cancelled before all were done.
fn parallel<T: Send>(
    shared: &Shared,
    n: usize,
    progress: &Progress,
    work: impl Fn(usize) -> T + Sync,
) -> Option<Vec<T>> {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).max(1);
    let results: Vec<Vec<(usize, T)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    while !shared.cancel.load(Ordering::Relaxed) {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= n {
                            break;
                        }
                        out.push((i, work(i)));
                        progress.add(shared, 1);
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    if results.iter().map(Vec::len).sum::<usize>() < n {
        return None;
    }
    let mut all: Vec<Option<T>> = (0..n).map(|_| None).collect();
    for (i, v) in results.into_iter().flatten() {
        all[i] = Some(v);
    }
    Some(all.into_iter().map(|v| v.expect("traced")).collect())
}

/// One pass over grid `g`. False when cancelled (its sums stay as before the pass).
fn trace_grid(shared: &Shared, g: &mut GridSums, grid_index: usize, pass: u32, progress: &Progress) -> bool {
    let rays = shared.settings.probe_samples / shared.settings.passes;
    let c = g.grid.counts;
    let positions: Vec<Vec3> = (0..c[2])
        .flat_map(|k| (0..c[1]).flat_map(move |j| (0..c[0]).map(move |i| (i, j, k))))
        .map(|(i, j, k)| g.grid.position(i, j, k))
        .collect();
    let mut sums = g.probes.clone();
    let on_gpu = on_tracer(shared, |t| {
        let advance = |n: usize| progress.add(shared, n);
        let bounces = shared.settings.bounces;
        let max_bounced = shared.settings.max_bounced;
        let batch = grid_index as u32;
        let p = TracePass { pass, rays, bounces, max_bounced, batch, cancel: &shared.cancel, advance: &advance };
        t.trace_probes(&positions, &p, &mut sums)
    });
    if let Some(done) = on_gpu {
        if done {
            g.probes = sums;
        }
        return done;
    }
    let probes = &g.probes;
    let traced = parallel(shared, positions.len(), progress, |i| {
        let mut p = probes[i];
        let seed = ((grid_index as u64) << 40) ^ ((i as u64) << 16) ^ pass as u64;
        trace_probe(&shared.scene, positions[i], &mut p, pass, rays, shared.settings, seed);
        p
    });
    match traced {
        Some(p) => {
            g.probes = p;
            true
        }
        None => false,
    }
}

/// One pass over the lightmap texels. False when cancelled (their sums stay as before the pass).
fn trace_texels(shared: &Shared, l: &mut LightmapSums, pass: u32, progress: &Progress) -> bool {
    let rays = shared.settings.lightmap_samples / shared.settings.passes;
    let mut sums = l.texels.clone();
    let on_gpu = on_tracer(shared, |t| {
        let advance = |n: usize| progress.add(shared, n);
        let bounces = shared.settings.bounces.saturating_sub(1);
        let max_bounced = shared.settings.max_bounced;
        let p =
            TracePass { pass, rays, bounces, max_bounced, batch: u32::MAX, cancel: &shared.cancel, advance: &advance };
        t.trace_texels(&l.layout.texels, &p, &mut sums)
    });
    if let Some(done) = on_gpu {
        if done {
            l.texels = sums;
        }
        return done;
    }
    let (points, sums) = (&l.layout.texels, &l.texels);
    let scene = &shared.scene;
    let traced = parallel(shared, points.len(), progress, |i| {
        let t = points[i];
        let mut s = sums[i];
        let mut rng = Rng::new(((i as u64) << 20) ^ pass as u64 ^ 0x5bd1_e995);
        // A little off the surface (rays from a texel at a wall must not start behind it).
        let origin = t.position + t.normal * (t.size * 0.25).clamp(1e-3, 0.05);
        if pass == 0 {
            s.direct = scene.direct(origin, t.normal, true, 64, &mut rng);
        }
        for _ in 0..rays {
            let d = cosine(t.normal, rng.float(), rng.float());
            s.rays += 1;
            let bounces = shared.settings.bounces.saturating_sub(1);
            match scene.radiance(origin, d, bounces, shared.settings.max_bounced, &mut rng) {
                Some(c) => {
                    for (k, v) in c.iter().enumerate() {
                        s.sum[k] += *v as f64;
                    }
                }
                None => s.back += 1,
            }
        }
        s
    });
    match traced {
        Some(t) => {
            l.texels = t;
            true
        }
        None => false,
    }
}

/// The lightmap atlases from the sums: bounced light smoothed, direct light added, texels inside geometry (a third
/// of their rays hit the backs of surfaces) and the empty texels around charts filled from their neighbours.
fn finish_lightmaps(l: &LightmapSums, data: &mut LightingData) {
    for (a, &size) in l.layout.sizes.iter().enumerate() {
        let n = (size[0] * size[1]) as usize;
        let mut light = vec![[0.0f32; 3]; n];
        let mut valid = vec![false; n];
        let mut points: Vec<Option<(Vec3, Vec3, f32)>> = vec![None; n];
        let mut direct = vec![[0.0f32; 3]; n];
        for (t, s) in l.layout.texels.iter().zip(&l.texels).filter(|(t, _)| t.atlas as usize == a) {
            let i = (t.y * size[0] + t.x) as usize;
            if s.rays == 0 || s.back as f32 > s.rays as f32 / 3.0 {
                continue;
            }
            light[i] = s.sum.map(|v| (v / s.rays as f64) as f32);
            direct[i] = s.direct;
            valid[i] = true;
            points[i] = Some((t.position, t.normal, t.size));
        }
        smooth(size, &mut light, &valid, &points);
        for ((l, d), v) in light.iter_mut().zip(&direct).zip(&valid) {
            if *v {
                for k in 0..3 {
                    l[k] += d[k];
                }
            }
        }
        dilate(size, &mut light, &mut valid);
        data.lightmaps.push(Lightmap { width: size[0], height: size[1], texels: light });
    }
    data.renderers = l.layout.entries.clone();
    data.mesh_uvs = l
        .layout
        .unwraps
        .iter()
        .map(|(mesh, u)| LightmapUvs {
            mesh: mesh.clone(),
            remap: u.remap.clone(),
            indices: u.indices.clone(),
            uv2: u.uv2.iter().map(|v| [v.x, v.y]).collect(),
        })
        .collect();
    data.mesh_uvs.sort_by(|a, b| a.mesh.cmp(&b.mesh));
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
        match scene.radiance(pos, dir, s.bounces, s.max_bounced, &mut rng) {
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
        let e = scene.light_at(l, pos, to, 64, &mut Rng::new(7));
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
