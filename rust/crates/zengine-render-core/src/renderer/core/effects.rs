//! Visual effects on the engine's own backends (backlog G-1): the programs of `.vfx` graphs compiled for the backend, the
//! particle buffer of each VisualEffect component, the simulation (once per frame, on a list of its own) and what a
//! view sorts and draws. The spawn state and the constants are in [`crate::renderer::effects`].

use zengine_scene::components::VisualEffect;

use super::scene::OwnMesh;
use super::*;
use crate::dxc::Stage;
use crate::renderer::effects::{EffectSim, EffectStep, VfxCb, draw_cb, effect_asset, effect_capacity, effect_texture};
use crate::rhi::{BufferRange, BufferUsage};
use crate::vfx::{MAX_VFX_CAPACITY, VFX_DEFINES, VFX_PARTICLE_BYTES, VfxAsset};

/// Size of the per-effect indirect buffer: 5 u32 DrawIndexedIndirect + 3 reserved + 14 * 4 u32 DispatchIndirect slots.
const VFX_INDIRECT_BYTES: u64 = 64 * 4;

/// The compiled stages of an effect graph.
pub(super) struct Programs<B: RenderBackend> {
    pub asset: Arc<VfxAsset>,
    spawn: B::Pipeline,
    update: B::Pipeline,
    compact: B::Pipeline,
    prepare_indirect: B::Pipeline,
    sort_local: B::Pipeline,
    sort_step: B::Pipeline,
    sort_local_merge: B::Pipeline,
    pub draw: Program,
    /// Output as meshes.
    pub draw_mesh: Program,
}

/// One VisualEffect component's particles and spawn state.
struct Effect<B: RenderBackend> {
    programs: Arc<Programs<B>>,
    sim: EffectSim,
    buffer: Arc<B::Buffer>,
    /// Compacted (and optionally sorted) `(key, slot)` buffer plus 1 trailing metadata entry `(live, paddedN)`.
    sort: (Arc<B::Buffer>, u32),
    /// DrawIndexedIndirect + per-stage DispatchIndirect arguments buffer.
    indirect: Arc<B::Buffer>,
}

type CachedEffectPrograms<B> = (u64, Option<Arc<Programs<B>>>);

/// The visual effects of the renderer.
pub(super) struct Effects<B: RenderBackend> {
    /// By asset reference: `(file_stamp, compiled programs or None on error)` — zero per-frame allocations (G-15.1).
    programs: FastMap<String, CachedEffectPrograms<B>>,
    states: FastMap<ObjectId, Effect<B>>,
    /// Shared 6-index buffer `[0, 1, 2, 3, 4, 5]` so quad VFX draw via `draw_indexed_indirect`.
    quad_ib: Option<Arc<B::Buffer>>,
    /// The depth of the last view that drew particles (its depth view, view-projection, size): Collide with Depth
    /// Buffer reads it in the next simulation.
    pub depth: Option<(View, Mat4, u32, u32)>,
}

impl<B: RenderBackend> Default for Effects<B> {
    fn default() -> Self {
        Self { programs: FastMap::default(), states: FastMap::default(), quad_ib: None, depth: None }
    }
}

/// What a view draws of an effect.
pub(super) struct EffectRun<B: RenderBackend> {
    pub programs: Arc<Programs<B>>,
    pub cb: VfxCb,
    pub buffer: Arc<B::Buffer>,
    pub capacity: u32,
    pub sort: (Arc<B::Buffer>, u32),
    pub sorted: bool,
    pub indirect: Arc<B::Buffer>,
    pub quad_ib: Arc<B::Buffer>,
    pub mesh: Option<Arc<OwnMesh<B>>>,
    pub view: Option<View>,
    /// The frame debugger's event, while capturing.
    pub event: Option<FrameEvent>,
}

pub(super) fn particle_range(capacity: u32) -> BufferRange {
    BufferRange { offset: 0, size: capacity as u64 * VFX_PARTICLE_BYTES, stride: VFX_PARTICLE_BYTES as u32 }
}

pub(super) fn sort_range(entries: u32) -> BufferRange {
    BufferRange { offset: 0, size: (entries as u64 + 1) * 8, stride: 8 }
}

fn indirect_range() -> BufferRange {
    BufferRange { offset: 0, size: VFX_INDIRECT_BYTES, stride: 4 }
}

/// Generates, expands and compiles an effect graph's stages.
fn build<B: RenderBackend>(device: &B::Device, db: &AssetDatabase, path: &str) -> Result<Programs<B>, String> {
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
        compact: kernel("CSCompact")?,
        prepare_indirect: kernel("CSPrepareIndirect")?,
        sort_local: kernel("CSSortLocal")?,
        sort_step: kernel("CSSortStep")?,
        sort_local_merge: kernel("CSSortLocalMerge")?,
        draw: draw_program("VSVfx")?,
        draw_mesh: draw_program("VSVfxMesh")?,
        asset: Arc::new(asset),
    })
}

impl<B: RenderBackend> Effects<B> {
    /// Ensures the shared 6-index quad buffer is uploaded onto `list`.
    fn ensure_quad_ib(&mut self, device: &B::Device, list: &mut B::CommandList) -> Result<Arc<B::Buffer>, String> {
        if let Some(ib) = &self.quad_ib {
            return Ok(ib.clone());
        }
        let indices: [u32; 6] = [0, 1, 2, 3, 4, 5];
        let buf = Arc::new(device.create_buffer(24, BufferUsage::INDEX)?);
        list.write_buffer(&buf, 0, bytemuck::cast_slice(&indices))?;
        self.quad_ib = Some(buf.clone());
        Ok(buf)
    }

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
        if let Some((cached_stamp, p)) = self.programs.get(r)
            && *cached_stamp == stamp
        {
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
        self.programs.insert(r.to_owned(), (stamp, built.clone()));
        built
    }

    /// What a view draws (after the particle systems): its constants, compaction/sort/indirect buffers, meshes and
    /// textures.
    #[allow(clippy::too_many_arguments)]
    pub fn runs(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        db: &mut AssetDatabase,
        world: &crate::renderer::world::RenderWorld,
        vp: &ViewParams<'_>,
        capturing: bool,
        textures: &mut Textures<B>,
        mut gpu_mesh: impl FnMut(&mut B::CommandList, &Arc<Mesh>) -> Result<Option<Arc<OwnMesh<B>>>, String>,
        hidden: impl Fn(ObjectId, i32) -> bool,
    ) -> Result<Vec<EffectRun<B>>, String> {
        if self.states.is_empty() || world.effects.is_empty() {
            return Ok(Vec::new());
        }
        let quad_ib = self.ensure_quad_ib(device, list)?;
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
            let want_sort_cap = if asset.sort { capacity.next_power_of_two().max(512) } else { capacity.max(1) };
            if st.sort.1 != want_sort_cap {
                let buffer =
                    device.create_buffer((want_sort_cap as u64 + 1) * 8, BufferUsage::READ | BufferUsage::STORAGE)?;
                st.sort = (Arc::new(buffer), want_sort_cap);
            }
            cb.info[3] = if asset.sort { 1.0 } else { 0.0 };
            let mesh = match (!asset.mesh.is_empty()).then(|| db.load_mesh(&asset.mesh)).flatten() {
                Some(m) => gpu_mesh(list, &m)?,
                None => None,
            };
            let view = match db.load_texture(effect_texture(asset, mesh.is_some())) {
                Some(t) => upload::<B>(device, textures, &t)?.map(|(view, _)| view),
                None => None,
            };
            let sort = st.sort.clone();
            let indirect = st.indirect.clone();
            let event = capturing.then(|| {
                let name = world.name_of(entry.go);
                crate::capture::effect_event(name, &asset.texture, asset.blend == 1, (capacity * 6) as i32)
            });
            let buffer = st.buffer.clone();
            runs.push(EffectRun {
                programs: programs.clone(),
                cb,
                buffer,
                capacity,
                sort,
                sorted: asset.sort,
                indirect,
                quad_ib: quad_ib.clone(),
                mesh,
                view,
                event,
            });
        }
        Ok(runs)
    }
}

/// Compacts alive particles, builds GPU indirect draw/dispatch args, and sorts sorted effects using local
/// shared-memory bitonic blocks + indirect global merges sized to the live count (backlog G-15.1).
pub(super) fn sort_runs<B: RenderBackend>(list: &mut B::CommandList, runs: &[EffectRun<B>]) -> Result<(), String> {
    for run in runs {
        let (sort, sort_cap) = (&run.sort.0, run.sort.1);
        let index_count = run.mesh.as_ref().map_or(6u32, |m| m.indices);
        list.clear_buffer(&run.indirect, 0, VFX_INDIRECT_BYTES)?;
        let mut cb = run.cb;
        cb.sort_info = [0.0, 0.0, sort_cap as f32, index_count as f32];
        let compact_storage: [OwnBind<'_, B>; 3] = [
            Bind::Buffer(&run.buffer, particle_range(run.capacity)),
            Bind::Buffer(sort, sort_range(sort_cap)),
            Bind::Buffer(&run.indirect, indirect_range()),
        ];
        // 1. Compact alive particles into vfxSort[0..live] and count them atomically in vfxIndirect[1].
        list.set_pipeline(&run.programs.compact);
        list.set_constants(6, bytemuck::bytes_of(&cb))?;
        list.set_storage(&compact_storage)?;
        list.dispatch(run.capacity.div_ceil(256), 1, 1);

        // 2. Finalize DrawIndexedIndirect args and per-stage DispatchIndirect counts for live particles only.
        list.set_pipeline(&run.programs.prepare_indirect);
        list.set_constants(6, bytemuck::bytes_of(&cb))?;
        list.set_storage(&compact_storage)?;
        list.dispatch(1, 1, 1);

        if !run.sorted {
            continue;
        }
        // 3. Sort live particles using shared-memory 512-wide blocks + indirect global merges.
        // Note: vfxIndirect is NOT bound in storage here so D3D12/Vulkan/WebGPU transition it cleanly to INDIRECT.
        let sort_storage: [OwnBind<'_, B>; 2] = [Bind::None, Bind::Buffer(sort, sort_range(sort_cap))];
        list.set_pipeline(&run.programs.sort_local);
        list.set_constants(6, bytemuck::bytes_of(&cb))?;
        list.set_storage(&sort_storage)?;
        list.dispatch_indirect(&run.indirect, 32);

        let mut stage_idx: u64 = 1;
        let mut k: u32 = 1024;
        while k <= sort_cap && stage_idx < 14 {
            let indirect_off = 32 + stage_idx * 16;
            let mut j = k / 2;
            while j >= 512 {
                cb.sort_info = [j as f32, k as f32, sort_cap as f32, index_count as f32];
                list.set_pipeline(&run.programs.sort_step);
                list.set_constants(6, bytemuck::bytes_of(&cb))?;
                list.set_storage(&sort_storage)?;
                list.dispatch_indirect(&run.indirect, indirect_off);
                j /= 2;
            }
            cb.sort_info = [256.0, k as f32, sort_cap as f32, index_count as f32];
            list.set_pipeline(&run.programs.sort_local_merge);
            list.set_constants(6, bytemuck::bytes_of(&cb))?;
            list.set_storage(&sort_storage)?;
            list.dispatch_indirect(&run.indirect, indirect_off);
            k <<= 1;
            stage_idx += 1;
        }
    }
    Ok(())
}

impl<B: RenderBackend> State<B> {
    /// Advances every enabled VisualEffect and GPU ParticleSystem of `scene` to `time` (seconds): events, spawning
    /// and the update/compaction compute kernels. Called once per frame before views are drawn.
    pub fn update_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) {
        if let Err(e) = self.simulate_effects(db, scene, time) {
            self.failed("visual effects", &e);
        }
        let depth = self.effects.depth.clone();
        if let Err(e) = self.gpu_particles.simulate(
            &self.device,
            db,
            &mut self.textures,
            scene,
            time,
            depth.as_ref(),
            &mut self.pending_upload,
        ) {
            self.failed("gpu particles", &e);
        }
    }

    /// Alive particles of a GPU-simulated `ParticleSystem` component (4-byte GPU readback of `indirect[1]`).
    pub fn gpu_particle_alive_count(&mut self, component: ObjectId) -> Option<u32> {
        self.gpu_particles.alive_count(&self.device, &mut self.pending_upload, component)
    }

    fn simulate_effects(&mut self, db: &mut AssetDatabase, scene: &Scene, time: f32) -> Result<(), String> {
        // Effects run on compute kernels: none in the mode without compute.
        if crate::program::no_compute() {
            return Ok(());
        }
        let State { device, effects, shader_errors, pending_upload, .. } = self;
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
                let sort_cap = if asset.sort { capacity.next_power_of_two().max(512) } else { capacity.max(1) };
                let sort_buf = Arc::new(device.create_buffer((sort_cap as u64 + 1) * 8, usage)?);
                let indirect = Arc::new(device.create_buffer(VFX_INDIRECT_BYTES, usage | BufferUsage::INDIRECT)?);
                let sim = EffectSim::new(&asset, ve, capacity);
                effects.states.insert(cid, Effect { programs, sim, buffer, sort: (sort_buf, sort_cap), indirect });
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
        // Record simulation into `pending_upload` so it merges into the frame's command list with zero extra submit.
        let mut list = match pending_upload.take() {
            Some(l) => l,
            None => device.command_list()?,
        };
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
        *pending_upload = Some(list);
        Ok(())
    }

    /// The particles of a VisualEffect component (a GPU readback, for tests and tools): per slot position, age,
    /// velocity, lifetime, colour, size, rotation, seed and alive (1 / 0).
    pub fn effect_particles(&mut self, component: ObjectId) -> Option<Vec<[f32; 16]>> {
        let (buf, size) = {
            let st = self.effects.states.get(&component)?;
            (st.buffer.clone(), st.sim.capacity as u64 * VFX_PARTICLE_BYTES)
        };
        let mut list = self.pending_upload.take();
        let mut read = || -> Result<Vec<u8>, String> {
            let back = self.device.create_buffer(size, BufferUsage::MAP_READ)?;
            let mut l = match list.take() {
                Some(l) => l,
                None => self.device.command_list()?,
            };
            l.copy_buffer(&buf, 0, &back, 0, size);
            self.device.submit(l)?;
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
