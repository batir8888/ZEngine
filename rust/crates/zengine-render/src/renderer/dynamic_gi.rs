//! The light probes of the out-of-the-box lighting (`ViewParams::auto_lighting`) on their way to the shaders: a thread
//! per view keeps a [`RealtimeGi`] around its camera and hands over whole grids, which end up in the same three 3D
//! textures and constants as baked probes. Baked probes of a scene take precedence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_core::{FastMap, log_error, log_warn};
use zengine_gi::SkyImage;
use zengine_gi::realtime::{CASCADES, COUNTS, ProbeStats, RealtimeGi, RtLight, RtObject, SPACINGS};
use zengine_gi::scene::{Rgb, linear};
use zengine_math::{Color, Vec3, f16_bits};
use zengine_scene::Scene;

#[cfg(target_os = "emscripten")]
use super::WgpuState;
use super::draw_list::{DrawGpu, DrawKind, List};
use super::environment::AutoSky;
use super::gi::ProbeGpu;
#[cfg(target_os = "emscripten")]
use super::gi::WgpuProbes;
use super::{LightInfo, ViewParams};
use crate::cb::FrameCb;
#[cfg(target_os = "emscripten")]
use crate::resources::View;

/// Views with probes of their own at most; others read those of the view used last.
const MAX_VIEWS: usize = 3;
/// Frames a view keeps its probes unused.
const UNUSED_FRAMES: u64 = 300;
/// Frames between two looks at a scene whose objects change, at least (per thousand objects as well).
const OBJECTS_EVERY: u32 = 16;
/// Probes the thread traces before it looks for news.
const BATCH: usize = 16;
/// How far off a surface the grids are sampled, in spacings; what is behind a wall is out of reach anyway.
const GI_BIAS: f32 = 0.5;
/// How often grids in the making are handed over: while light comes in, and while it only gets smoother.
const HAND_OVER_EVERY: Duration = Duration::from_millis(66);
const HAND_OVER_REFINING: Duration = Duration::from_millis(500);
/// From this many probes waiting for light on (a new scene, a teleport, another sun) more threads help out: a scene that
/// keeps moving a little stays below it, and gets by on one thread at half of the time.
const BURST_BACKLOG: usize = 2000;
/// Threads at most for that, leaving room for the game's and the renderer's own.
const BURST_THREADS: usize = 3;
const BURST_BATCH: usize = 128;
/// The camera has turned for what goes first when its direction differs by this cosine.
const TURNED: f32 = 0.9;
/// Instances that go into rays at most, the largest ones: grass by the million would only take the room of what casts
/// light's way.
const MOST_INSTANCES: usize = 20_000;
/// Instances' object ids have this bit, the rest are the batch and the instance in it.
const INSTANCE_ID: u64 = 1 << 63;

#[derive(Default)]
struct Inputs {
    camera: Vec3,
    forward: Vec3,
    objects: Option<Vec<RtObject>>,
    lights: Option<Vec<RtLight>>,
    sky: Option<Arc<SkyImage>>,
    stop: bool,
}

/// A grid handed over.
#[derive(Default)]
struct Grid {
    origin: Vec3,
    texels: [Vec<u8>; 3],
    walls: Vec<u8>,
    fresh: bool,
}

struct Shared {
    inputs: Mutex<Inputs>,
    wake: Condvar,
    grids: Mutex<[Grid; CASCADES]>,
    /// All the light is there and handed over; what the thread does now only makes it smoother.
    settled: AtomicBool,
    /// The thread has nothing left to do.
    idle: AtomicBool,
    stats: Mutex<ProbeStats>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn hand_over(shared: &Shared, gi: &mut RealtimeGi, spare: &mut [Vec<u8>; 3], spare_walls: &mut Vec<u8>) {
    let changes = gi.take_changes();
    for (k, _) in changes.iter().enumerate().filter(|c| *c.1) {
        gi.texels(k, spare);
        gi.cell_walls(k, spare_walls);
        let mut grids = locked(&shared.grids);
        let g = &mut grids[k];
        std::mem::swap(&mut g.texels, spare);
        std::mem::swap(&mut g.walls, spare_walls);
        g.origin = gi.cascade(k).origin();
        g.fresh = true;
    }
}

fn run_worker(shared: &Shared, camera: Vec3, sky: Arc<SkyImage>) {
    zengine_platform::lower_thread_priority();
    let mut gi = RealtimeGi::new(camera, sky);
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let burst = cores.saturating_sub(2).clamp(1, BURST_THREADS);
    let mut spare = [Vec::new(), Vec::new(), Vec::new()];
    let mut spare_walls = Vec::new();
    let mut handed = Instant::now();
    // Until the first picture stands the thread runs flat out, later for half of the time: changes may never end.
    let mut first = true;
    loop {
        let (objects, lights, sky, camera, forward) = {
            let mut i = locked(&shared.inputs);
            while !i.stop
                && i.objects.is_none()
                && i.lights.is_none()
                && i.sky.is_none()
                && gi.converged()
                && !gi.camera_left(i.camera)
            {
                shared.idle.store(true, Ordering::Release);
                i = shared.wake.wait(i).unwrap_or_else(|e| e.into_inner());
            }
            shared.idle.store(false, Ordering::Release);
            if i.stop {
                return;
            }
            (i.objects.take(), i.lights.take(), i.sky.take(), i.camera, i.forward)
        };
        if let Some(o) = objects {
            gi.set_objects(o);
        }
        if let Some(l) = lights {
            gi.set_lights(l);
        }
        if let Some(s) = sky {
            gi.set_sky(s);
        }
        gi.set_camera(camera);
        gi.set_forward(forward);
        let threads = if first || gi.backlog() >= BURST_BACKLOG { burst } else { 1 };
        let start = Instant::now();
        if threads > 1 {
            gi.step_on_threads(BURST_BATCH * threads, threads, zengine_platform::lower_thread_priority);
        } else {
            gi.step(BATCH);
        }
        let spent = start.elapsed();
        let settled = gi.settled();
        let was = shared.settled.load(Ordering::Acquire);
        let every = if settled && was { HAND_OVER_REFINING } else { HAND_OVER_EVERY };
        if gi.converged() || settled != was || handed.elapsed() >= every {
            hand_over(shared, &mut gi, &mut spare, &mut spare_walls);
            handed = Instant::now();
            *locked(&shared.stats) = gi.stats();
        }
        {
            // Under the lock: news that came in the meantime take it back.
            let i = locked(&shared.inputs);
            let news = i.objects.is_some() || i.lights.is_some() || i.sky.is_some();
            shared.settled.store(settled && !news, Ordering::Release);
        }
        if settled {
            first = false;
        }
        if threads == 1 && !first && !gi.converged() {
            std::thread::sleep(spent);
        }
    }
}

/// The probes of a view, in textures `T` of a backend ([`ProbeGpu`]).
struct ViewProbes<T> {
    scene: u64,
    shared: Arc<Shared>,
    textures: T,
    origins: [Vec3; CASCADES],
    /// Buffers on their way back to the thread.
    spare: [Vec<u8>; 3],
    spare_walls: Vec<u8>,
    next_grid: usize,
    objects_version: u64,
    objects_age: u32,
    lights: Vec<RtLight>,
    sky: Arc<SkyImage>,
    camera: Vec3,
    forward: Vec3,
    last_used: u64,
}

impl<T> Drop for ViewProbes<T> {
    fn drop(&mut self) {
        locked(&self.shared.inputs).stop = true;
        self.shared.wake.notify_all();
    }
}

/// A material with its albedo and emission maps.
type MaterialMaps = (Arc<Material>, Option<Arc<Texture>>, Option<Arc<Texture>>);

/// What the real-time probes of a renderer keep, in textures `T` of its backend.
pub(super) struct DynamicGi<T> {
    views: FastMap<u64, ViewProbes<T>>,
    frame: u64,
    /// Maps of a material, by its address, for as long as the assets stay.
    maps: FastMap<usize, MaterialMaps>,
    assets: u64,
    /// The sky of scenes on their colours, and these colours.
    colours: Option<(Rgb, Arc<SkyImage>)>,
    /// It has been said that some instances are left out.
    told_instances: bool,
}

impl<T> Default for DynamicGi<T> {
    fn default() -> Self {
        DynamicGi {
            views: FastMap::default(),
            frame: 0,
            maps: FastMap::default(),
            assets: 0,
            colours: None,
            told_instances: false,
        }
    }
}

fn rt_lights(lights: &[LightInfo]) -> Vec<RtLight> {
    lights
        .iter()
        .map(|l| RtLight {
            kind: l.light_type,
            position: l.pos,
            direction: l.dir.normalize(),
            color: [l.color.r, l.color.g, l.color.b],
            range: l.range,
            cos_half: l.cos_half,
            cos_inner: l.cos_inner,
            inverse_square: l.inverse_square,
            shadows: l.shadows,
        })
        .collect()
}

impl<T: Clone> DynamicGi<T> {
    /// The maps of a material, kept for as long as the assets stay.
    fn maps_of(&mut self, db: &mut AssetDatabase, m: &Arc<Material>) -> (Option<Arc<Texture>>, Option<Arc<Texture>>) {
        let (_, a, e) = self.maps.entry(Arc::as_ptr(m) as usize).or_insert_with(|| {
            let mut load = |name: &str| if name.is_empty() { None } else { db.load_texture(name) };
            (m.clone(), load(&m.albedo_map), load(&m.emission_map))
        });
        (a.clone(), e.clone())
    }

    /// The rigid opaque objects of the draw list, and the scene's instance batches drawn in chunks.
    fn rt_objects<G: DrawGpu>(&mut self, draws: &List<G>, db: &mut AssetDatabase, scene: &Scene) -> Vec<RtObject> {
        if self.assets != db.resolve_epoch() {
            self.assets = db.resolve_epoch();
            self.maps.clear();
        }
        let mut out = Vec::new();
        for (i, r) in draws.live_records() {
            if !matches!(r.kind, DrawKind::Mesh | DrawKind::Terrain(_))
                || r.instances.is_some()
                || r.mesh.is_skinned()
                || r.mat.as_ref().is_some_and(|m| m.blend_mode == 2)
            {
                continue;
            }
            let (albedo_map, emission_map) = r.mat.as_ref().map_or((None, None), |m| self.maps_of(db, m));
            out.push(RtObject {
                id: i as u64,
                mesh: r.mesh.clone(),
                material: r.mat.clone(),
                albedo_map,
                emission_map,
                tint: r.tint,
                world: r.world,
            });
        }
        self.add_instances(db, scene, &mut out);
        out
    }

    /// Those of the batches that have no record of their own per instance.
    fn add_instances(&mut self, db: &mut AssetDatabase, scene: &Scene, out: &mut Vec<RtObject>) {
        let mut batches = Vec::new();
        // Size, batch and instance.
        let mut all: Vec<(f32, u32, u32)> = Vec::new();
        for (at, b) in scene.instances().iter().enumerate() {
            let Some(mesh) = db.load_mesh(&b.mesh) else { continue };
            let mat = db.load_material(&b.material);
            if mesh.is_skinned()
                || mat.as_ref().is_some_and(|m| m.blend_mode == 2 || Material::is_custom_shader(&m.shader))
            {
                continue;
            }
            let size = (mesh.bounds.max - mesh.bounds.min).length();
            for (i, w) in b.matrices.iter().enumerate() {
                let scale = (0..3).fold(0.0f32, |s, a| s.max(Vec3::new(w.m[a][0], w.m[a][1], w.m[a][2]).length()));
                all.push((size * scale, at as u32, i as u32));
            }
            let (albedo_map, emission_map) = mat.as_ref().map_or((None, None), |m| self.maps_of(db, m));
            batches.push((at as u32, mesh, mat, albedo_map, emission_map));
        }
        if all.len() > MOST_INSTANCES {
            if !self.told_instances {
                self.told_instances = true;
                log_warn!(
                    "Real-time light probes take the largest {MOST_INSTANCES} of {} instances into their rays",
                    all.len()
                );
            }
            all.select_nth_unstable_by(MOST_INSTANCES, |a, b| b.0.total_cmp(&a.0));
            all.truncate(MOST_INSTANCES);
        }
        out.reserve(all.len());
        for (_, at, i) in all {
            let Some((_, mesh, mat, albedo, emission)) = batches.iter().find(|b| b.0 == at) else { continue };
            out.push(RtObject {
                id: INSTANCE_ID | (at as u64) << 32 | i as u64,
                mesh: mesh.clone(),
                material: mat.clone(),
                albedo_map: albedo.clone(),
                emission_map: emission.clone(),
                tint: Color::WHITE,
                world: scene.instances()[at as usize].matrices[i as usize],
            });
        }
    }

    /// The sky rays of `scene` end in: the one of `update_environment`, else the scene's colours.
    fn probe_sky(&mut self, auto_sky: Option<&AutoSky>, scene: &Scene, f: &FrameCb) -> Arc<SkyImage> {
        if f.sky_params[3] > 0.0
            && let Some(sky) = auto_sky
        {
            return sky.image.clone();
        }
        let st = &scene.settings;
        let c = linear(st.ambient).map(|v| v * st.ambient_intensity);
        match &self.colours {
            Some((key, sky)) if *key == c => sky.clone(),
            _ => {
                let sky = Arc::new(SkyImage::colours(c));
                self.colours = Some((c, sky.clone()));
                sky
            }
        }
    }

    /// Keeps the probes of this view going and fills the frame constants; the textures, None where there are none
    /// (see [`ViewParams::gi_view`]). `auto_sky` is the backend's sky of `update_environment`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn update<G: DrawGpu, P: ProbeGpu<Textures = T>>(
        &mut self,
        gpu: &mut P,
        draws: &List<G>,
        auto_sky: Option<&AutoSky>,
        db: &mut AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        lights: &[LightInfo],
        f: &mut FrameCb,
    ) -> Option<T> {
        if cfg!(target_os = "emscripten") || !vp.auto_lighting || !vp.scene_lighting {
            return None;
        }
        self.frame += 1;
        let frame = self.frame;
        let uid = scene.uid();
        let forward = Vec3::new(vp.view.m[0][2], vp.view.m[1][2], vp.view.m[2][2]);
        self.views.retain(|k, p| *k == vp.gi_view || frame - p.last_used < UNUSED_FRAMES);
        let mut key = vp.gi_view;
        if key != 0 {
            if self.views.get(&key).is_some_and(|p| p.scene != uid) {
                self.views.remove(&key);
            }
            if !self.views.contains_key(&key) {
                if self.views.len() < MAX_VIEWS {
                    let sky = self.probe_sky(auto_sky, scene, f);
                    let objects = self.rt_objects(draws, db, scene);
                    let start = (uid, vp.camera_pos, forward, draws.version());
                    if let Some(p) = start_probes(gpu, start, objects, rt_lights(lights), sky) {
                        self.views.insert(key, p);
                    }
                } else {
                    key = 0;
                }
            }
        }
        if key != 0 && self.views.contains_key(&key) {
            let sky = self.probe_sky(auto_sky, scene, f);
            self.sync_probes(gpu, draws, db, key, rt_lights(lights), sky, (scene, vp.camera_pos, forward));
        }
        let probes = match self.views.get(&key) {
            Some(p) => Some(p),
            None => self.views.values().filter(|p| p.scene == uid).max_by_key(|p| p.last_used),
        };
        probes.map(|p| {
            let [nx, ny, nz] = COUNTS.map(|n| n as f32);
            let width = nx * CASCADES as f32 * 2.0;
            for (k, (&o, &s)) in p.origins.iter().zip(&SPACINGS).enumerate() {
                let top = o + Vec3::new(nx - 1.0, ny - 1.0, nz - 1.0) * s;
                f.gi_min[k] = [o.x, o.y, o.z, s];
                f.gi_max[k] = [top.x, top.y, top.z, 0.0];
                f.gi_bias[k] = [s * GI_BIAS, s * GI_BIAS, s * GI_BIAS, 0.0];
                f.gi_first[k] = [(k as f32 * nx + 0.5) / width, 0.5 / ny, 0.5 / nz, (k + CASCADES) as f32 * nx];
                f.gi_extent[k] = [(nx - 1.0) / width, (ny - 1.0) / ny, (nz - 1.0) / nz, 0.0];
            }
            f.gi_count = [CASCADES as f32, 0.0, 0.0, 0.0];
            p.textures.clone()
        })
    }

    /// Hands the view's news to its thread, and takes one grid from it if there is one.
    #[allow(clippy::too_many_arguments)]
    fn sync_probes<G: DrawGpu, P: ProbeGpu<Textures = T>>(
        &mut self,
        gpu: &mut P,
        draws: &List<G>,
        db: &mut AssetDatabase,
        key: u64,
        lights: Vec<RtLight>,
        sky: Arc<SkyImage>,
        (scene, camera, forward): (&Scene, Vec3, Vec3),
    ) {
        let version = draws.version();
        let count = draws.len() as u32;
        let frame = self.frame;
        let wants_objects = self.views.get_mut(&key).is_some_and(|p| {
            p.objects_age += 1;
            p.objects_version != version
                && p.objects_age >= OBJECTS_EVERY.max(count / 1000)
                && locked(&p.shared.inputs).objects.is_none()
        });
        let objects = wants_objects.then(|| self.rt_objects(draws, db, scene));
        let Some(p) = self.views.get_mut(&key) else { return };
        p.last_used = frame;
        let new_lights = p.lights != lights;
        let new_sky = !Arc::ptr_eq(&p.sky, &sky);
        // A move below the spacing of the finest grid cannot make it move.
        let moved = (camera - p.camera).length() > SPACINGS[0] * 0.5;
        let turned = forward.dot(p.forward) < TURNED;
        if objects.is_some() || new_lights || new_sky || moved || turned {
            if objects.is_some() {
                p.objects_version = version;
                p.objects_age = 0;
            }
            let objects_or_light = objects.is_some() || new_lights || new_sky;
            let mut i = locked(&p.shared.inputs);
            i.camera = camera;
            i.forward = forward;
            if let Some(o) = objects {
                i.objects = Some(o);
            }
            if new_lights {
                i.lights = Some(lights.clone());
            }
            if new_sky {
                i.sky = Some(sky.clone());
            }
            if objects_or_light {
                p.shared.settled.store(false, Ordering::Release);
            }
            drop(i);
            p.shared.idle.store(false, Ordering::Release);
            p.shared.wake.notify_one();
            p.camera = camera;
            p.forward = forward;
            p.lights = lights;
            p.sky = sky;
        }

        // One grid per frame: never a hitch of three uploads. The lock is free but for the moment of a swap.
        let Ok(mut grids) = p.shared.grids.try_lock() else { return };
        let Some(k) = (0..CASCADES).map(|o| (p.next_grid + o) % CASCADES).find(|&k| grids[k].fresh) else { return };
        let g = &mut grids[k];
        g.fresh = false;
        std::mem::swap(&mut g.texels, &mut p.spare);
        std::mem::swap(&mut g.walls, &mut p.spare_walls);
        p.origins[k] = g.origin;
        drop(grids);
        p.next_grid = (k + 1) % CASCADES;
        let [nx, ny, nz] = COUNTS.map(|n| n as u32);
        let walls_at = (k + CASCADES) as u32 * nx;
        let parts = [
            (0, k as u32 * nx, &p.spare[0]),
            (1, k as u32 * nx, &p.spare[1]),
            (2, k as u32 * nx, &p.spare[2]),
            (0, walls_at, &p.spare_walls),
        ];
        for (ch, x, bytes) in parts {
            gpu.write(&p.textures, ch, x, [nx, ny, nz], bytes);
        }
    }

    /// What the light probes of all views have done, as of their last hand-over.
    pub(super) fn stats(&self) -> ProbeStats {
        let mut all = ProbeStats::default();
        for p in self.views.values() {
            all.add(&locked(&p.shared.stats));
        }
        all
    }

    /// The light probes of every view have all their light and have handed it over (tools and tests that want a
    /// finished picture; a game just sees light settle within a moment); `version` is the draw list's. They may still
    /// be making it smoother.
    pub(super) fn settled(&self, version: u64) -> bool {
        self.views.values().all(|p| {
            // Objects reach the thread some frames after they changed.
            p.objects_version == version
                && p.shared.settled.load(Ordering::Acquire)
                && !locked(&p.shared.grids).iter().any(|g| g.fresh)
        })
    }

    /// The light probes of every view have nothing left to trace at all and have handed everything over.
    pub(super) fn refined(&self, version: u64) -> bool {
        self.views.values().all(|p| {
            p.objects_version == version
                && p.shared.idle.load(Ordering::Acquire)
                && !locked(&p.shared.grids).iter().any(|g| g.fresh)
        })
    }
}

/// Starts the probes of a view of `scene` (its uid) at `camera` looking along `forward`, the draw list at `version`.
fn start_probes<P: ProbeGpu>(
    gpu: &mut P,
    (scene, camera, forward, version): (u64, Vec3, Vec3, u64),
    objects: Vec<RtObject>,
    lights: Vec<RtLight>,
    sky: Arc<SkyImage>,
) -> Option<ViewProbes<P::Textures>> {
    let [nx, ny, nz] = COUNTS.map(|n| n as u32);
    // The grids side by side, then (in the first texture: the others have the room to stay alike) what
    // `RealtimeGi::cell_walls` makes.
    let width = nx * CASCADES as u32 * 2;
    // Until the thread has something to say, the light of the sky everywhere and no walls.
    let texels = [0, 1, 2].map(|ch| {
        let mut bytes = Vec::with_capacity((width * ny * nz) as usize * 8);
        for _ in 0..ny * nz {
            for x in 0..width {
                let texel = if x < width / 2 { sky.ambient[ch] } else { [2.0; 4] };
                for v in texel {
                    bytes.extend_from_slice(&f16_bits(v).to_le_bytes());
                }
            }
        }
        bytes
    });
    let textures = gpu.make("real-time light probes", [width, ny, nz], texels)?;
    let shared = Arc::new(Shared {
        inputs: Mutex::new(Inputs {
            camera,
            forward,
            objects: Some(objects),
            lights: Some(lights.clone()),
            sky: None,
            stop: false,
        }),
        wake: Condvar::new(),
        grids: Mutex::default(),
        settled: AtomicBool::new(false),
        idle: AtomicBool::new(false),
        stats: Mutex::default(),
    });
    let (worker, first_sky) = (shared.clone(), sky.clone());
    let thread = std::thread::Builder::new().name("Light probes".into()).spawn(move || {
        if let Err(e) = zengine_core::panics::catch(|| run_worker(&worker, camera, first_sky)) {
            log_error!("Real-time light probes stopped: {e}");
        }
    });
    if let Err(e) = thread {
        log_error!("Real-time light probes: no thread: {e}");
        return None;
    }
    Some(ViewProbes {
        scene,
        shared,
        textures,
        origins: [0, 1, 2].map(|k| {
            // Nothing in the textures depends on the place yet.
            let half = COUNTS.map(|n| (n / 2) as f32 * SPACINGS[k]);
            camera - Vec3::new(half[0], half[1], half[2])
        }),
        spare: [Vec::new(), Vec::new(), Vec::new()],
        spare_walls: Vec::new(),
        next_grid: 0,
        objects_version: version,
        objects_age: 0,
        lights,
        sky,
        camera,
        forward,
        last_used: 0,
    })
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// [`DynamicGi::update`] on wgpu: the views of the textures.
    pub(super) fn update_dynamic_gi(
        &mut self,
        db: &mut AssetDatabase,
        scene: &Scene,
        vp: &ViewParams<'_>,
        lights: &[LightInfo],
        f: &mut FrameCb,
    ) -> Option<[View; 3]> {
        let gpu = &mut WgpuProbes(&self.gpu);
        let probes = self.dynamic_gi.update(gpu, &self.draws, self.auto_sky.as_ref(), db, scene, vp, lights, f);
        probes.map(|t| t.views.clone())
    }

    /// What the light probes of all views have done, as of their last hand-over.
    pub fn lighting_stats(&self) -> ProbeStats {
        self.dynamic_gi.stats()
    }

    /// See [`DynamicGi::settled`].
    pub fn lighting_settled(&self) -> bool {
        self.dynamic_gi.settled(self.draws.version())
    }

    /// See [`DynamicGi::refined`].
    pub fn lighting_refined(&self) -> bool {
        self.dynamic_gi.refined(self.draws.version())
    }
}
