//! Visual effects on the engine's own backends (backlog G-1): the programs of `.vfx` graphs compiled for the backend, the
//! particle buffer of each VisualEffect component, the simulation (once per frame, on a list of its own) and what a
//! view sorts and draws. The spawn state and the constants are in [`crate::renderer::effects`].

use zengine_scene::components::VisualEffect;

use super::scene::OwnMesh;
use super::*;
use crate::dxc::Stage;
use crate::renderer::effects::{
    EffectSim, EffectStep, VfxCb, draw_cb, effect_asset, effect_capacity, effect_texture, sort_steps,
};
use crate::rhi::{BufferRange, BufferUsage};
use crate::vfx::{MAX_VFX_CAPACITY, VFX_DEFINES, VFX_PARTICLE_BYTES, VfxAsset};

/// The compiled stages of an effect graph.
pub(super) struct Programs<B: OwnBackend> {
    pub asset: Arc<VfxAsset>,
    spawn: B::Pipeline,
    update: B::Pipeline,
    sort_keys: B::Pipeline,
    sort_step: B::Pipeline,
    pub draw: Program,
    /// Output as meshes.
    pub draw_mesh: Program,
}

/// One VisualEffect component's particles and spawn state.
struct Effect<B: OwnBackend> {
    programs: Arc<Programs<B>>,
    sim: EffectSim,
    buffer: Arc<B::Buffer>,
    /// Sorted outputs: the (key, slot) buffer and its entries (a power of two).
    sort: Option<(Arc<B::Buffer>, u32)>,
}

/// The visual effects of the renderer.
pub(super) struct Effects<B: OwnBackend> {
    /// By reference and file version; None when the graph cannot be used.
    programs: HashMap<String, Option<Arc<Programs<B>>>>,
    states: FastMap<ObjectId, Effect<B>>,
    /// The depth of the last view that drew particles (its depth view, view-projection, size): Collide with Depth
    /// Buffer reads it in the next simulation.
    pub depth: Option<(View, Mat4, u32, u32)>,
}

impl<B: OwnBackend> Default for Effects<B> {
    fn default() -> Self {
        Self { programs: HashMap::new(), states: FastMap::default(), depth: None }
    }
}

/// What a view draws of an effect.
pub(super) struct EffectRun<B: OwnBackend> {
    pub programs: Arc<Programs<B>>,
    pub cb: VfxCb,
    pub buffer: Arc<B::Buffer>,
    pub capacity: u32,
    pub sort: Option<(Arc<B::Buffer>, u32)>,
    pub mesh: Option<Arc<OwnMesh<B>>>,
    pub view: Option<View>,
    /// The frame debugger's event, while capturing.
    pub event: Option<FrameEvent>,
}

pub(super) fn particle_range(capacity: u32) -> BufferRange {
    BufferRange { offset: 0, size: capacity as u64 * VFX_PARTICLE_BYTES, stride: VFX_PARTICLE_BYTES as u32 }
}

pub(super) fn sort_range(entries: u32) -> BufferRange {
    BufferRange { offset: 0, size: entries as u64 * 8, stride: 8 }
}

/// Generates, expands and compiles an effect graph's stages.
fn build<B: OwnBackend>(device: &B::Device, db: &AssetDatabase, path: &str) -> Result<Programs<B>, String> {
    let (asset, source) = effect_asset(db, path)?;
    let defines: Vec<String> = VFX_DEFINES.map(str::to_owned).to_vec();
    let kernel = |entry: &str| -> Result<B::Pipeline, String> {
        let (dxil, _) =
            B::compile_stage(&source, entry, Stage::Compute, &defines).map_err(|e| format!("{path}: {e}"))?;
        device.create_compute_pipeline(&dxil).map_err(|e| format!("{path}: {entry}: {e}"))
    };
    let draw_program = |vs_entry: &str| -> Result<Program, String> {
        let stage = |entry: &str, stage: Stage| {
            B::compile_stage(&source, entry, stage, &defines).map_err(|e| format!("{path}: {e}"))
        };
        let (vs, listing) = stage(vs_entry, Stage::Vertex)?;
        let (ps, _) = stage("PSVfx", Stage::Fragment)?;
        let semantics = crate::dxil_reflect::input_semantics(&listing)?;
        Ok(Program { id: resources::next_id(), vs, ps: Some(ps), semantics, outputs: 1 })
    };
    Ok(Programs {
        spawn: kernel("CSSpawn")?,
        update: kernel("CSUpdate")?,
        sort_keys: kernel("CSSortKeys")?,
        sort_step: kernel("CSSortStep")?,
        draw: draw_program("VSVfx")?,
        draw_mesh: draw_program("VSVfxMesh")?,
        asset: Arc::new(asset),
    })
}

impl<B: OwnBackend> Effects<B> {
    /// The programs of the effect graph `r`, built when its file changes; None when it cannot be used (the error is
    /// logged and kept as the asset's shader error).
    fn programs(
        &mut self,
        device: &B::Device,
        db: &mut AssetDatabase,
        r: &str,
        errors: &mut HashMap<String, String>,
    ) -> Option<Arc<Programs<B>>> {
        let stamp = db.cached_file_stamp(r);
        if stamp == 0 {
            return None;
        }
        let key = format!("{r}|{stamp}");
        if let Some(p) = self.programs.get(&key) {
            return p.clone();
        }
        let path = db.path_from_ref(r);
        let built = match build::<B>(device, db, &path) {
            Ok(p) => {
                errors.remove(&path);
                Some(Arc::new(p))
            }
            Err(e) => {
                log_error!("Visual effect '{path}' cannot be used:\n{e}");
                errors.insert(path, e);
                None
            }
        };
        self.programs.retain(|k, _| !k.starts_with(&format!("{r}|")));
        self.programs.insert(key, built.clone());
        built
    }

    /// What a view draws (after the particle systems): its constants, the sort buffers, meshes and textures.
    #[allow(clippy::too_many_arguments)]
    pub fn runs(
        &mut self,
        device: &B::Device,
        db: &mut AssetDatabase,
        world: &crate::renderer::world::RenderWorld,
        vp: &ViewParams<'_>,
        capturing: bool,
        textures: &mut Textures,
        mut gpu_mesh: impl FnMut(&Arc<Mesh>) -> Result<Option<Arc<OwnMesh<B>>>, String>,
        hidden: impl Fn(ObjectId, i32) -> bool,
    ) -> Result<Vec<EffectRun<B>>, String> {
        let mut by_cid: FastMap<ObjectId, usize> = FastMap::default();
        for (i, e) in world.effects.iter().enumerate() {
            by_cid.insert(e.cid, i);
        }
        let mut ids: Vec<ObjectId> = self.states.keys().copied().collect();
        ids.sort_unstable();
        let mut runs = Vec::with_capacity(ids.len());
        for cid in ids {
            let Some(&idx) = by_cid.get(&cid) else { continue };
            let entry = &world.effects[idx];
            if hidden(entry.go, entry.layer) {
                continue;
            }
            let ve = &entry.effect;
            let st = self.states.get_mut(&cid).expect("listed");
            let (programs, capacity) = (st.programs.clone(), st.sim.capacity);
            let asset = &programs.asset;
            let mut cb = draw_cb(vp, &entry.world, capacity, asset, ve);
            if asset.sort {
                let n = capacity.next_power_of_two().max(2);
                if st.sort.as_ref().is_none_or(|s| s.1 != n) {
                    let buffer = device.create_buffer(n as u64 * 8, BufferUsage::READ | BufferUsage::STORAGE)?;
                    st.sort = Some((Arc::new(buffer), n));
                }
                cb.info[3] = 1.0;
            }
            let mesh = match (!asset.mesh.is_empty()).then(|| db.load_mesh(&asset.mesh)).flatten() {
                Some(m) => gpu_mesh(&m)?,
                None => None,
            };
            let view = match db.load_texture(effect_texture(asset, mesh.is_some())) {
                Some(t) => upload::<B>(device, textures, &t)?.map(|(view, _)| view),
                None => None,
            };
            let sort = if asset.sort { st.sort.clone() } else { None };
            let event = capturing.then(|| {
                let name = world.name_of(entry.go);
                crate::capture::effect_event(name, &asset.texture, asset.blend == 1, (capacity * 6) as i32)
            });
            let buffer = st.buffer.clone();
            runs.push(EffectRun { programs: programs.clone(), cb, buffer, capacity, sort, mesh, view, event });
        }
        Ok(runs)
    }
}

/// Sorts the particles of sorted effects by distance to the view's camera, before its main pass.
pub(super) fn sort_runs<B: OwnBackend>(list: &mut B::CommandList, runs: &[EffectRun<B>]) -> Result<(), String> {
    for run in runs {
        let Some((sort, n)) = &run.sort else { continue };
        let n = *n;
        let mut steps = vec![(&run.programs.sort_keys, 0, 0)];
        sort_steps(n, |j, k| steps.push((&run.programs.sort_step, j, k)));
        let storage: [OwnBind<'_, B>; 2] =
            [Bind::Buffer(&run.buffer, particle_range(run.capacity)), Bind::Buffer(sort, sort_range(n))];
        let mut cb = run.cb;
        cb.info[3] = 0.0;
        for (kernel, j, k) in steps {
            list.set_pipeline(kernel);
            cb.sort_info = [j as f32, k as f32, n as f32, 0.0];
            list.set_constants(6, bytemuck::bytes_of(&cb))?;
            list.set_storage(&storage)?;
            list.dispatch(n.div_ceil(256), 1, 1);
        }
    }
    Ok(())
}

impl<B: OwnBackend> State<B> {
    /// Advances every enabled VisualEffect of `scene` to `time` (seconds): events, spawning and the update kernel.
    /// Called once per frame before the views are drawn (each view only draws the particles).
    pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
        if let Err(e) = self.simulate_effects(db, scene, time) {
            self.failed("visual effects", &e);
        }
    }

    fn simulate_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) -> Result<(), String> {
        // Effects run on compute kernels: none in the mode without compute.
        if crate::program::no_compute() {
            return Ok(());
        }
        let State { device, effects, shader_errors, .. } = self;
        let depth = effects.depth.clone();
        let mut live = FastSet::default();
        let mut work: Vec<(ObjectId, EffectStep)> = Vec::new();
        for &cid in scene.view::<VisualEffect>().iter() {
            let (Some(go), Some(e)) = (scene.component_owner(cid), scene.component(cid)) else { continue };
            let Some(ve) = e.data.downcast_ref::<VisualEffect>() else { continue };
            if !e.enabled || !scene.active_in_hierarchy(go) || ve.visual_effect_asset.is_empty() {
                continue;
            }
            live.insert(cid);
            let Some(programs) = effects.programs(device, db, &ve.visual_effect_asset, shader_errors) else { continue };
            let asset = programs.asset.clone();
            if effects.states.get(&cid).is_none_or(|s| !Arc::ptr_eq(&s.programs, &programs)) {
                let capacity = effect_capacity(&asset, MAX_VFX_CAPACITY);
                // Zeroed, as every committed resource: no particle is alive.
                let usage = BufferUsage::READ | BufferUsage::STORAGE;
                let buffer = Arc::new(device.create_buffer(capacity as u64 * VFX_PARTICLE_BYTES, usage)?);
                let sim = EffectSim::new(&asset, ve, capacity);
                effects.states.insert(cid, Effect { programs, sim, buffer, sort: None });
            }
            let st = effects.states.get_mut(&cid).expect("made above");
            let seen = depth.as_ref().map(|d| (&d.1, d.2, d.3));
            let Some(step) = st.sim.step(&asset, ve, time, || scene.local_to_world(go), seen) else { continue };
            work.push((cid, step));
        }
        effects.states.retain(|k, _| live.contains(k));
        if work.is_empty() {
            return Ok(());
        }
        let mut srvs: [OwnBind<'_, B>; 9] = [Bind::None; 9];
        if let Some((view, ..)) = &depth {
            srvs[8] = Bind::Texture(view.as_own::<B>().ok_or("a target of another renderer")?);
        }
        let mut list = device.command_list()?;
        for (cid, step) in work {
            let st = &effects.states[&cid];
            let capacity = st.sim.capacity;
            if step.clear {
                list.clear_buffer(&st.buffer, 0, capacity as u64 * VFX_PARTICLE_BYTES)?;
            }
            let storage: [OwnBind<'_, B>; 1] = [Bind::Buffer(&st.buffer, particle_range(capacity))];
            let mut run = |kernel: &B::Pipeline, x: u32, y: u32| -> Result<(), String> {
                list.set_pipeline(kernel);
                list.set_constants(6, bytemuck::bytes_of(&step.cb))?;
                list.set_resources(&srvs)?;
                list.set_storage(&storage)?;
                list.dispatch(x, y, 1);
                Ok(())
            };
            if step.spawn > 0 {
                run(&st.programs.spawn, step.spawn.div_ceil(64), 1)?;
            }
            if step.update {
                let groups = capacity.div_ceil(256);
                run(&st.programs.update, groups.min(65535), groups.div_ceil(65535))?;
            }
        }
        device.submit(list).map(|_| ())
    }

    /// The particles of a VisualEffect component (a GPU readback, for tests and tools): per slot position, age,
    /// velocity, lifetime, colour, size, rotation, seed and alive (1 / 0).
    pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
        let st = self.effects.states.get(&component)?;
        let size = st.sim.capacity as u64 * VFX_PARTICLE_BYTES;
        let read = || -> Result<Vec<u8>, String> {
            let back = self.device.create_buffer(size, BufferUsage::MAP_READ)?;
            let mut list = self.device.command_list()?;
            list.copy_buffer(&st.buffer, 0, &back, 0, size);
            self.device.submit(list)?;
            self.device.read_buffer(&back)
        };
        match read() {
            Ok(data) => Some(bytemuck::pod_collect_to_vec(&data)),
            Err(e) => {
                self.failed("visual effect read-backs", &e);
                None
            }
        }
    }

    /// Alive particles of a VisualEffect component (a GPU readback).
    pub fn effect_alive_count(&mut self, component: ObjectId) -> Option<u32> {
        Some(self.effect_particles(component)?.iter().filter(|p| p[15] > 0.5).count() as u32)
    }
}
