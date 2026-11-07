//! The scene pass on the engine's own D3D12 backend (backlog G-1, meshes, shadows and the sky): the mesh renderers lit
//! by the scene's lights (the directional ones and, through the light grid, point and spot lights) with the directional
//! light's cascades and the local lights' shadow slices, over the sky (a gradient, the scene's panorama or the
//! atmosphere of automatic lighting), cleared and depth-tested into the target or, with post-processing, into an HDR
//! image (and the g-buffer of reflections) that [`super::post`] finishes, as on wgpu. What is not here yet logs once
//! and is left out: screen-space global illumination, real-time light probes, baked lighting,
//! reflection probes, skinned meshes, terrains, entities, custom shaders, wireframe and overdraw views, viewports.
//! Sprites, particles, tilemaps and lines are not drawn.

use super::*;
use crate::cb::InstanceData;
use crate::d3d12::Bind;
use crate::renderer::draw_list::mesh_bounds;
use crate::renderer::environment::{self, AutoSky};
use crate::renderer::frame::{self, Item};
use crate::renderer::light_clusters::{self, LightGrid};
use crate::rhi::{BufferRange, BufferUsage, Compare};
use zengine_gi::SkyImage;
use zengine_scene::components::ReflectionProbe;

/// A mesh on the GPU: 32-byte vertices (position, normal, UV) and 32-bit indices.
pub(super) struct D3d12Mesh {
    id: u64,
    vb: d3d12::Buffer,
    ib: d3d12::Buffer,
    indices: u32,
}

/// A depth array the shadow passes draw into a layer at a time and the main pass samples whole.
struct ShadowMap {
    layers: Vec<d3d12::View>,
    array: d3d12::View,
}

impl ShadowMap {
    fn new(device: &d3d12::Device, size: u32, layers: usize) -> Result<ShadowMap, String> {
        let mut desc = TextureDesc::d2(size, size, Format::Depth32Float, Usage::DEPTH | Usage::SAMPLED);
        desc.layers = layers as u32;
        let texture = device.create_texture(&desc)?;
        let layers = (0..desc.layers)
            .map(|l| device.create_view(&texture, &ViewDesc { layers: l..l + 1, ..whole(&desc) }))
            .collect::<Result<_, _>>()?;
        Ok(ShadowMap { layers, array: device.create_view(&texture, &whole(&desc))? })
    }
}

/// What the scene pass makes on first use and keeps.
pub(super) struct ScenePass {
    mesh: DxilProgram,
    /// Meshes writing the g-buffer too.
    mesh_g: DxilProgram,
    /// Shadow casters: depth only, and with clip() for cutout materials.
    shadow: DxilProgram,
    shadow_cutout: DxilProgram,
    sky: DxilProgram,
    /// s0 of materials without a texture and of the sky.
    linear: d3d12::Sampler,
    /// s1: shadow map comparisons, lit outside the map.
    compare: d3d12::Sampler,
    /// s3 (reflection probes) and the unused s2 and s4: linear, clamped.
    clamped: d3d12::Sampler,
    /// s5: shadow maps read as values.
    point: d3d12::Sampler,
    /// Samplers of textures by their import settings: filter, wrap, anisotropy.
    by_texture: FastMap<(i32, i32, i32), d3d12::Sampler>,
    white: View,
    grid: LightGrid,
    /// The light grid's cells (t33), grown as needed.
    cells: Option<d3d12::Buffer>,
    cascades: Option<ShadowMap>,
    local: Option<ShadowMap>,
    /// The lights that had local shadow slices, per GI view, and the light each slice held.
    holders: FastMap<u64, FastSet<ObjectId>>,
    slices: [Option<ObjectId>; LOCAL_SHADOW_SLICES],
    /// The sky of automatic lighting.
    auto_sky: Option<AutoSky>,
    /// The last view-projection of each camera (`ViewParams::history`): motion blur.
    history: FastMap<u64, Mat4>,
}

/// Registers of a mesh draw: t0..t33.
const MESH_SRVS: usize = 34;

/// A material's constants, textures and sampler, once per view.
struct MaterialBinds {
    cb: MaterialCb,
    /// Texture registers and views: albedo, normal map, metallic-roughness, occlusion, emission.
    views: Vec<(usize, View)>,
    sampler: d3d12::Sampler,
}

/// One mesh renderer of the view, in the camera's frustum or only casting shadows into it.
struct Draw {
    go: ObjectId,
    mesh: Arc<D3d12Mesh>,
    mat: Arc<Material>,
    world: Mat4,
    normal: Mat4,
    bounds: Aabb,
    tint: Color,
    cast: bool,
    receive: bool,
}

/// What a shadow pass draws with: programs, cutout materials, the time of the view.
struct ShadowContext<'a> {
    shadow: &'a DxilProgram,
    shadow_cutout: &'a DxilProgram,
    white: &'a d3d12::View,
    /// Constants, albedo and sampler of cutout materials by address.
    cutouts: &'a FastMap<usize, (MaterialCb, Option<View>, d3d12::Sampler)>,
    time: f32,
}

impl ScenePass {
    fn new(device: &d3d12::Device) -> Result<ScenePass, String> {
        let mut linear = SamplerDesc::new(Filter::Linear, Address::Repeat);
        linear.anisotropy = 8;
        let mut compare = SamplerDesc::new(Filter::Linear, Address::BorderWhite);
        compare.mip = Filter::Nearest;
        compare.compare = Some(Compare::LessEqual);
        Ok(ScenePass {
            mesh: builtin_program("VSMesh", Some("PSMesh"))?,
            mesh_g: DxilProgram { outputs: 2, ..builtin_program("VSMesh", Some("PSMeshG"))? },
            shadow: builtin_program("VSMeshInst", None)?,
            shadow_cutout: builtin_program("VSMeshInst", Some("PSShadowCutout"))?,
            sky: builtin_program("VSSky", Some("PSSky"))?,
            linear: device.create_sampler(&linear)?,
            compare: device.create_sampler(&compare)?,
            clamped: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            point: device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp))?,
            by_texture: FastMap::default(),
            white: white_texture(device)?,
            grid: LightGrid::default(),
            cells: None,
            cascades: None,
            local: None,
            holders: FastMap::default(),
            slices: [None; LOCAL_SHADOW_SLICES],
            auto_sky: None,
            history: FastMap::default(),
        })
    }

    /// The sampler for a texture's import settings, as on wgpu (`Samplers::for_texture`).
    fn sampler_for(&mut self, device: &d3d12::Device, tex: &Texture) -> Result<d3d12::Sampler, String> {
        let key = (tex.filter_mode.clamp(0, 2), tex.wrap_mode.clamp(0, 2), tex.aniso_level.clamp(1, 16));
        if let Some(s) = self.by_texture.get(&key) {
            return Ok(*s);
        }
        let (filter, wrap, aniso) = key;
        let address = match wrap {
            1 => Address::Clamp,
            2 => Address::Mirror,
            _ => Address::Repeat,
        };
        let mut desc = SamplerDesc::new(if filter > 0 { Filter::Linear } else { Filter::Nearest }, address);
        desc.mip = if filter == 2 { Filter::Linear } else { Filter::Nearest };
        desc.anisotropy = if filter == 2 { aniso as u8 } else { 1 };
        let s = device.create_sampler(&desc)?;
        self.by_texture.insert(key, s);
        Ok(s)
    }
}

impl D3d12State {
    /// Logs once what of this view the backend leaves out.
    fn report_unported(&self, scene: &Scene, vp: &ViewParams<'_>) {
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        let checks = [
            (vp.post.enabled && vp.post.ssrtgi && draw_mode == DrawMode::Shaded, "screen-space global illumination"),
            (vp.auto_lighting && vp.scene_lighting && vp.gi_view != 0, "real-time light probes"),
            (!scene.settings.lighting_data.is_empty(), "baked lighting"),
            (!scene.first_of_each::<ReflectionProbe>().is_empty(), "reflection probes"),
            (!scene.first_of_each::<SkinnedMeshRenderer>().is_empty(), "skinned meshes"),
            (!scene.first_of_each::<Terrain>().is_empty(), "terrains"),
            (!scene.instances().is_empty(), "entities"),
            (matches!(draw_mode, DrawMode::Wireframe | DrawMode::Overdraw), "wireframe and overdraw views"),
            (vp.viewport.is_some(), "viewports"),
        ];
        for (what, name) in checks {
            if what {
                self.unported(name);
            }
        }
    }

    /// The scene pass: see the module's documentation.
    pub(super) fn try_render_scene(
        &mut self,
        db: &mut AssetDatabase,
        scene: &mut Scene,
        vp: &ViewParams<'_>,
        rt: &mut RenderTarget,
    ) -> Result<(), String> {
        let (Some(color), Some(depth)) = (rt.srgb_view.as_d3d12().cloned(), rt.depth_target.as_d3d12().cloned()) else {
            return Err("a target of another renderer".into());
        };
        self.report_unported(scene, vp);
        if self.scene.is_none() {
            self.scene = Some(ScenePass::new(&self.device)?);
        }
        if (vp.post.enabled || vp.fxaa) && self.post.is_none() {
            self.post = Some(super::post::PostPass::new(&self.device)?);
        }
        self.stats = RendererStats::default();
        self.meshes.prune();

        let view_proj = vp.view * vp.proj;
        let frustum = Frustum::from_view_proj(&view_proj);
        let all_lights = frame::gather_lights(scene, vp, true);
        let mut lights =
            light_clusters::view_lights(&all_lights, &frustum, vp.camera_pos, Some(light_clusters::BUFFER_LIGHTS));
        self.stats.lights = lights.len() as i32;
        let lod = crate::sprites::compute_lods(db, scene, vp);
        let D3d12State { device, pipelines, textures, scene: pass, post, meshes, stats, .. } = self;
        let pass = pass.as_mut().expect("made");
        if vp.history != 0 {
            match pass.history.get(&vp.history) {
                Some(m) => (rt.prev_view_proj, rt.has_prev) = (*m, true),
                None => rt.has_prev = false,
            }
        }

        // ---- the view's mesh renderers, in the order of the wgpu draw list; those outside the frustum cast shadows
        let items_start = std::time::Instant::now();
        let mut list = device.command_list()?;
        let default_mat = db.load_material("builtin:Default").ok_or("no default material")?;
        scene.update_world_matrices();
        let mut objects: Vec<(u64, ObjectId)> = scene
            .first_of_each::<MeshRenderer>()
            .into_iter()
            .filter_map(|(go, _)| scene.get(go).map(|g| (g.creation_index(), go)))
            .collect();
        objects.sort_unstable();
        objects.dedup();
        let hidden = vp.hidden.filter(|h| !h.is_empty());
        let (mut draws, mut opaque, mut transparent) = (Vec::new(), Vec::new(), Vec::new());
        let mut scene_bounds = Aabb::default();
        let mut custom = false;
        for (_, go) in objects {
            let Some(src) = frame::draw_source(db, scene, go) else { continue };
            if !matches!(src.kind, DrawKind::Mesh)
                || ((vp.culling_mask >> (src.layer & 31)) & 1) == 0
                || hidden.is_some_and(|h| h.contains(&go))
                || (vp.static_flags != 0
                    && scene.get(go).is_none_or(|g| g.static_flags & vp.static_flags != vp.static_flags))
                || lod.hidden.contains(&go)
            {
                continue;
            }
            let world = scene.world_at_slot(src.slot);
            let bounds = mesh_bounds(&src.mesh, &world);
            if bounds.is_valid() {
                scene_bounds.encapsulate(&bounds);
            }
            let mat = src.mat.unwrap_or_else(|| default_mat.clone());
            if Material::is_custom_shader(&mat.shader) {
                custom = true;
                continue;
            }
            let visible = !bounds.is_valid() || frustum.intersects_aabb(&bounds);
            if !visible {
                stats.culled += 1;
                if !src.cast {
                    continue;
                }
            }
            let mesh = match meshes.get(&src.mesh) {
                Some(m) => m,
                None => match upload_mesh(device, &mut list, &src.mesh)? {
                    Some(m) => {
                        let m = Arc::new(m);
                        meshes.insert(&src.mesh, m.clone());
                        m
                    }
                    None => continue,
                },
            };
            if visible {
                let dist = (world.translation() - vp.camera_pos).length();
                let item = Item { rec: draws.len(), mesh: mesh.id, mat: mat.clone(), dist, shader: None };
                if item.mat.blend_mode == 2 { transparent.push(item) } else { opaque.push(item) }
            }
            draws.push(Draw {
                go,
                mesh,
                mat,
                world,
                normal: scene.normal_at_slot(src.slot),
                bounds,
                tint: src.tint,
                cast: src.cast,
                receive: src.receive,
            });
        }
        frame::sort_items(&mut opaque, &mut transparent);
        cpu_track("CPU.Items", items_start);

        // ---- shadows: the directional light's cascades, then the local lights' slices, as on wgpu
        let mut f = FrameCb::zeroed();
        let do_shadow =
            vp.shadows && lights.first().is_some_and(|l| l.light_type == 0 && l.shadows) && scene_bounds.is_valid();
        let cascades =
            if do_shadow { frame::cascades(vp, lights[0].dir.normalize(), &scene_bounds, &mut f) } else { Vec::new() };
        let mut local_vp = Vec::new();
        let mut slice_count = 0;
        if vp.shadows && scene_bounds.is_valid() {
            let holders = pass.holders.entry(vp.gi_view).or_default();
            let chosen = frame::local_shadow_lights(&lights, &frustum, vp.camera_pos, holders);
            slice_count = frame::place_local_shadows(&pass.slices, &mut lights, &chosen);
            local_vp = vec![(Mat4::IDENTITY, None); slice_count];
            for (i, l) in lights.iter_mut().enumerate().filter(|(_, l)| l.slice >= 0) {
                let s = l.slice as usize;
                for (face, m) in frame::local_faces(l).into_iter().enumerate() {
                    local_vp[s + face] = (m, Some(i));
                    pass.slices[s + face] = l.id;
                }
            }
        }
        if !cascades.is_empty() && pass.cascades.is_none() {
            pass.cascades = Some(ShadowMap::new(device, SHADOW_SIZE, SHADOW_CASCADES)?);
        }
        if slice_count > 0 && pass.local.as_ref().is_none_or(|s| s.layers.len() < slice_count) {
            // The map grows with what views ask for: 16 slices are 64 MB.
            let layers = slice_count.next_power_of_two().clamp(16, LOCAL_SHADOW_SLICES);
            pass.local = Some(ShadowMap::new(device, LOCAL_SHADOW_SIZE, layers)?);
            pass.slices = [None; LOCAL_SHADOW_SLICES];
            for l in lights.iter().filter(|l| l.slice >= 0) {
                let s = l.slice as usize;
                pass.slices[s..s + frame::local_slices_of(l)].fill(l.id);
            }
        }

        // ---- lights and frame constants, as on wgpu
        let st = &scene.settings;
        frame::view_constants(&mut f, vp, st);
        // The sky of automatic lighting, which also colours the sun.
        let mut sky_failed = None;
        let mut upload_sky = |image: &SkyImage| match sky_texture(device, image) {
            Ok(v) => v,
            Err(e) => {
                sky_failed = Some(e);
                None
            }
        };
        let atmosphere =
            environment::update_environment(&mut pass.auto_sky, &mut upload_sky, db, scene, vp, &mut lights, &mut f);
        if let Some(e) = sky_failed {
            return Err(e);
        }
        let mut light_rows = frame::light_rows(&lights, do_shadow, slice_count * 4, &mut f);
        let directional = lights.iter().filter(|l| l.light_type == 0).count();
        let grid = !lights.is_empty();
        if grid {
            let slices: Vec<Mat4> = local_vp.iter().map(|(m, _)| *m).collect();
            frame::light_grid(&lights, directional, &slices, &mut light_rows, &mut pass.grid, vp, &mut f);
        }
        f.fog_color = cb::color(st.fog_color);
        f.fog_params = [if vp.fog { st.fog_mode as f32 } else { 0.0 }, st.fog_density, st.fog_start, st.fog_end];
        for c in 0..3 {
            f.ambient[c] *= st.ambient_intensity;
        }
        let sky_tex = if st.sky_texture.is_empty() { None } else { db.load_texture(&st.sky_texture.clone()) };
        let sky = match &sky_tex {
            Some(t) => upload(device, textures, t)?.map(|(v, _)| v),
            None => None,
        }
        .or(atmosphere);
        f.sky_params = [if sky.is_some() { 1.0 } else { 0.0 }, st.sky_exposure, st.ambient_intensity, f.sky_params[3]];
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        f.debug_params[0] = draw_mode as i32 as f32;
        f.time_params = time_params(vp.time);

        // Material constants and textures, once per material per view.
        let mut materials: FastMap<usize, MaterialBinds> = FastMap::default();
        for it in opaque.iter().chain(&transparent) {
            let key = Arc::as_ptr(&it.mat) as usize;
            if materials.contains_key(&key) {
                continue;
            }
            let mat = &it.mat;
            let mut cb = frame::material_cb(mat);
            let mut views = Vec::new();
            let mut sampler = pass.linear;
            let mut tex = |r: &str| -> Result<Option<(View, View, Arc<Texture>)>, String> {
                if r.is_empty() {
                    return Ok(None);
                }
                let Some(t) = db.load_texture(r) else { return Ok(None) };
                Ok(upload(device, textures, &t)?.map(|(v, linear)| (v, linear, t)))
            };
            if let Some((v, _, t)) = tex(&mat.albedo_map)? {
                views.push((0, v));
                cb.misc[3] = 1.0;
                sampler = pass.sampler_for(device, &t)?;
            }
            if let Some((_, v, _)) = tex(&mat.metallic_roughness_map)? {
                views.push((16, v));
                cb.misc5[0] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.occlusion_map)? {
                views.push((17, v));
                cb.misc5[1] = 1.0;
            }
            if let Some((v, _, _)) = tex(&mat.emission_map)? {
                views.push((19, v));
                cb.misc5[2] = 1.0;
            }
            if let Some((_, v, _)) = tex(&mat.normal_map)? {
                views.push((2, v));
                cb.misc3 = [1.0, mat.normal_scale, 0.0, 0.0];
            }
            materials.insert(key, MaterialBinds { cb, views, sampler });
        }
        // Cutout casters drop the pixels their albedo's alpha drops.
        let mut cutouts = FastMap::default();
        if !cascades.is_empty() || slice_count > 0 {
            for d in draws.iter().filter(|d| d.cast && d.mat.blend_mode == 1) {
                let key = Arc::as_ptr(&d.mat) as usize;
                if cutouts.contains_key(&key) {
                    continue;
                }
                let mut cb = frame::material_cb(&d.mat);
                let (mut albedo, mut sampler) = (None, pass.linear);
                if !d.mat.albedo_map.is_empty()
                    && let Some(t) = db.load_texture(&d.mat.albedo_map)
                    && let Some((v, _)) = upload(device, textures, &t)?
                {
                    albedo = Some(v);
                    cb.misc[3] = 1.0;
                    sampler = pass.sampler_for(device, &t)?;
                }
                cutouts.insert(key, (cb, albedo, sampler));
            }
        }

        // ---- record
        let shadows_start = std::time::Instant::now();
        let white = pass.white.as_d3d12().expect("white");
        let shadows = ShadowContext {
            shadow: &pass.shadow,
            shadow_cutout: &pass.shadow_cutout,
            white,
            cutouts: &cutouts,
            time: vp.time,
        };
        for (c, m) in cascades.iter().enumerate() {
            let target = &pass.cascades.as_ref().expect("made").layers[c];
            shadow_pass(&mut list, device, pipelines, &shadows, &draws, m, target, None)?;
            stats.shadow_passes += 1;
        }
        for (s, (m, light)) in local_vp.iter().enumerate() {
            let Some(l) = light.map(|i| &lights[i]) else { continue };
            let target = &pass.local.as_ref().expect("made").layers[s];
            shadow_pass(&mut list, device, pipelines, &shadows, &draws, m, target, Some((l.pos, l.range)))?;
            stats.shadow_passes += 1;
        }
        cpu_track("CPU.Shadows", shadows_start);
        let cells = if grid {
            let words: &[u8] = bytemuck::cast_slice(&pass.grid.words);
            if pass.cells.as_ref().is_none_or(|c| c.size < words.len() as u64) {
                let size = (words.len() as u64).next_power_of_two().max(4096);
                pass.cells = Some(device.create_buffer(size, BufferUsage::READ)?);
            }
            let cells = pass.cells.as_ref().expect("made");
            list.write_buffer(cells, 0, words)?;
            Some((cells, BufferRange { offset: 0, size: words.len() as u64, stride: 4 }))
        } else {
            None
        };
        // With post-processing the scene is drawn into an HDR image (and the g-buffer of reflections).
        let post_on = vp.post.enabled;
        let (hdr, gbuffer) = match post.as_mut().filter(|_| post_on) {
            Some(p) => {
                let (hdr, g) = p.targets(device, rt, draw_mode == DrawMode::Shaded && vp.post.ssr)?;
                if vp.keep_color {
                    p.copy_in(&mut list, device, pipelines, rt, &hdr)?;
                }
                (Some(hdr), g)
            }
            None => (None, None),
        };
        let main_format = if post_on { HDR_FORMAT } else { COLOR_SRGB };
        let target = hdr.as_ref().unwrap_or(&color);
        // The target is sRGB, so the clear colour is linear: convert from authored sRGB.
        let lin = |c: f32| c.max(0.0).powf(2.2);
        let cc = vp.clear_color;
        if !vp.keep_color {
            list.clear(target, [lin(cc.r), lin(cc.g), lin(cc.b), 1.0]);
        }
        if let Some(g) = &gbuffer {
            list.clear(g, [0.0; 4]);
        }
        if !vp.keep_depth {
            list.clear_depth(&depth, 1.0, 0);
        }
        match &gbuffer {
            Some(g) => list.set_targets(&[target, g], Some(&depth)),
            None => list.set_targets(&[target], Some(&depth)),
        }
        // Every draw of a pass with the g-buffer has its second target, masked unless the draw writes it.
        let g_format = gbuffer.as_ref().map(|_| GBUFFER_FORMAT);
        list.set_constants(0, bytemuck::bytes_of(&f))?;
        debug_assert!(light_rows.len() <= light_clusters::LIGHT_ROWS_MAX);
        light_rows.resize(light_clusters::LIGHT_ROWS_MAX, [0.0; 4]);
        list.set_constants(7, bytemuck::cast_slice(&light_rows))?;
        let cascade_map = pass.cascades.as_ref().filter(|_| do_shadow).map(|m| &m.array);
        let local_map = pass.local.as_ref().filter(|_| slice_count > 0).map(|m| &m.array);
        let sky = sky.as_ref().map(|v| v.as_d3d12().ok_or("a texture of another renderer")).transpose()?;
        if vp.use_skybox && !vp.keep_color {
            // A fullscreen triangle at the far plane, under everything.
            let mut key = PipelineKey::with_id(pass.sky.id, VertexKind::None, Some(main_format), Some(DEPTH_FORMAT));
            key.gbuffer = g_format;
            key.depth_mode = DepthMode::Off;
            key.cull = None;
            list.set_pipeline(pipelines.get(device, &pass.sky, &key)?);
            let mut binds = [Bind::None; 4];
            if let Some(v) = sky {
                binds[3] = Bind::Texture(v);
            }
            list.set_resources(&binds)?;
            list.set_samplers(&[pass.linear])?;
            list.draw(3, 1);
        }
        let mesh = if gbuffer.is_some() { &pass.mesh_g } else { &pass.mesh };
        let opaque_start = std::time::Instant::now();
        // The draws come sorted by material: its state is bound when it changes, a mesh's buffers when that does.
        let (mut bound_mat, mut bound_mesh) = (None, None);
        for (it, transparent_pass) in opaque.iter().map(|i| (i, false)).chain(transparent.iter().map(|i| (i, true))) {
            let d = &draws[it.rec];
            let mat_key = Arc::as_ptr(&it.mat) as usize;
            if bound_mat != Some((mat_key, transparent_pass)) {
                bound_mat = Some((mat_key, transparent_pass));
                let mb = &materials[&mat_key];
                let mut key = PipelineKey::with_id(mesh.id, VertexKind::Mesh, Some(main_format), Some(DEPTH_FORMAT));
                key.gbuffer = g_format;
                key.cull = if it.mat.double_sided { None } else { Some(wgpu::Face::Back) };
                if transparent_pass {
                    key.blend = Blend::Alpha;
                    key.depth_mode = DepthMode::Test; // depth test, no depth write
                }
                list.set_pipeline(pipelines.get(device, mesh, &key)?);
                list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
                let [clamped, compare, point] = [pass.clamped, pass.compare, pass.point];
                list.set_samplers(&[mb.sampler, compare, clamped, clamped, clamped, point])?;
                let mut binds = [Bind::None; MESH_SRVS];
                for reg in [0, 16, 17, 19] {
                    binds[reg] = Bind::Texture(white);
                }
                for (reg, v) in &mb.views {
                    binds[*reg] = Bind::Texture(v.as_d3d12().ok_or("a texture of another renderer")?);
                }
                if let Some(v) = sky {
                    binds[3] = Bind::Texture(v);
                }
                if let Some(m) = cascade_map {
                    (binds[1], binds[25]) = (Bind::Texture(m), Bind::Texture(m));
                }
                if let Some(m) = local_map {
                    (binds[18], binds[26]) = (Bind::Texture(m), Bind::Texture(m));
                }
                if let Some((buffer, range)) = &cells {
                    binds[33] = Bind::Buffer(buffer, *range);
                }
                list.set_resources(&binds)?;
            }
            let (fade, invert) = lod.fade.get(&d.go).copied().unwrap_or((1.0, false));
            let o = frame::object_cb(false, &d.world, &d.normal, d.tint, (fade, invert), d.receive, None);
            list.set_constants(1, bytemuck::bytes_of(&o))?;
            if bound_mesh != Some(d.mesh.id) {
                bound_mesh = Some(d.mesh.id);
                list.set_vertex_buffer(0, &d.mesh.vb, 0);
                list.set_index_buffer(&d.mesh.ib, 0, true);
            }
            list.draw_indexed(d.mesh.indices, 1, 0, 0, 0);
            stats.draw_calls += 1;
            stats.objects += 1;
            stats.triangles += (d.mesh.indices / 3) as i32;
        }
        cpu_track("CPU.Opaque", opaque_start);
        if let (Some(p), Some(hdr)) = (post.as_mut(), &hdr) {
            p.run(&mut list, device, pipelines, vp, rt, hdr, gbuffer.as_deref())?;
        }
        if vp.fxaa {
            post.as_mut().expect("made").fxaa(&mut list, device, pipelines, rt)?;
        }
        let submit_start = std::time::Instant::now();
        device.submit(list)?;
        cpu_track("CPU.Submit", submit_start);
        rt.prev_view_proj = view_proj;
        rt.has_prev = true;
        if vp.history != 0 {
            if pass.history.len() > 256 {
                pass.history.clear(); // ids of cameras that are gone
            }
            pass.history.insert(vp.history, view_proj);
        }
        if custom {
            self.unported("custom shaders");
        }
        Ok(())
    }
}

/// The depth of the shadow casters among `draws` seen through `view_proj` into `target`, as on wgpu: one instanced
/// draw per mesh, cutout casters per material and alpha; with `reach`, only casters within that sphere.
#[allow(clippy::too_many_arguments)]
fn shadow_pass(
    list: &mut d3d12::CommandList,
    device: &d3d12::Device,
    pipelines: &mut d3d12::PipelineCache,
    cx: &ShadowContext<'_>,
    draws: &[Draw],
    view_proj: &Mat4,
    target: &d3d12::View,
    reach: Option<(Vec3, f32)>,
) -> Result<(), String> {
    list.clear_depth(target, 1.0, 0);
    list.set_targets(&[], Some(target));
    let mut frame = FrameCb::zeroed();
    frame.view_proj = cb::mat(view_proj);
    frame.time_params = time_params(cx.time);
    list.set_constants(0, bytemuck::bytes_of(&frame))?;
    let frustum = Frustum::from_view_proj(view_proj);
    let casts = |d: &Draw| {
        d.cast
            && (!d.bounds.is_valid()
                || (frustum.intersects_aabb(&d.bounds)
                    && reach.is_none_or(|(c, r)| (clamp_point(c, &d.bounds) - c).length() <= r)))
    };
    let cutout = |d: &Draw| d.mat.blend_mode == 1 && cx.cutouts.contains_key(&(Arc::as_ptr(&d.mat) as usize));
    let key_of = |program: &DxilProgram, two_sided: bool| {
        let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(SHADOW_FORMAT));
        key.depth_bias = SHADOW_BIAS;
        key.slope_bias_milli = SHADOW_SLOPE_BIAS_MILLI;
        key.depth_only_fragment = true;
        if two_sided {
            key.cull = None;
        }
        key
    };
    // Runs of one mesh (and sidedness) drawn instanced.
    let mut draw_runs = |list: &mut d3d12::CommandList, program: &DxilProgram, run: &[&Draw]| -> Result<(), String> {
        let mut i = 0;
        while i < run.len() {
            let (mesh, two_sided) = (&run[i].mesh, run[i].mat.double_sided);
            let n = run[i..].iter().take_while(|d| d.mesh.id == mesh.id && d.mat.double_sided == two_sided).count();
            let instances: Vec<InstanceData> =
                run[i..i + n].iter().map(|d| InstanceData::new(&d.world, None)).collect();
            list.set_pipeline(pipelines.get(device, program, &key_of(program, two_sided))?);
            list.set_vertex_buffer(0, &mesh.vb, 0);
            list.set_vertex_data(1, bytemuck::cast_slice(&instances))?;
            list.set_index_buffer(&mesh.ib, 0, true);
            list.draw_indexed(mesh.indices, n as u32, 0, 0, 0);
            i += n;
        }
        Ok(())
    };
    let mut plain: Vec<&Draw> = draws.iter().filter(|d| casts(d) && !cutout(d)).collect();
    plain.sort_by_key(|d| (d.mesh.id, d.mat.double_sided));
    draw_runs(list, cx.shadow, &plain)?;
    // Cutout casters per material and alpha of the tint (what the pixels are dropped by), by mesh within.
    let mut cut: Vec<&Draw> = draws.iter().filter(|d| casts(d) && cutout(d)).collect();
    let group_of = |d: &Draw| (Arc::as_ptr(&d.mat) as usize, d.tint.a.to_bits());
    cut.sort_by_key(|d| (group_of(d), d.mesh.id));
    for group in cut.chunk_by(|a, b| group_of(a) == group_of(b)) {
        let (cb, albedo, sampler) = &cx.cutouts[&group_of(group[0]).0];
        let mut o = ObjectCb::zeroed();
        o.world = cb::mat(&Mat4::IDENTITY);
        o.tint = cb::color(group[0].tint);
        list.set_constants(1, bytemuck::bytes_of(&o))?;
        list.set_constants(2, bytemuck::bytes_of(cb))?;
        let albedo = albedo.as_ref().and_then(View::as_d3d12).map_or(cx.white, |v| v.as_ref());
        list.set_resources(&[Bind::Texture(albedo)])?;
        list.set_samplers(&[*sampler])?;
        draw_runs(list, cx.shadow_cutout, group)?;
    }
    Ok(())
}

/// A sky image as a texture with its mips, as on wgpu; None for an empty one.
fn sky_texture(device: &d3d12::Device, image: &SkyImage) -> Result<Option<View>, String> {
    if image.mips.is_empty() {
        return Ok(None);
    }
    let mut desc = TextureDesc::d2(image.width, image.height, Format::Rgba16Float, Usage::SAMPLED);
    desc.mips = image.mips.len() as u32;
    let texture = device.create_texture(&desc)?;
    let mut list = device.command_list()?;
    for (level, bytes) in image.mips.iter().enumerate() {
        list.write_texture(&texture, level as u32, 0, bytes)?;
    }
    device.submit(list)?;
    Ok(Some(View::d3d12(Arc::new(device.create_view(&texture, &whole(&desc))?))))
}

/// `mesh` on the GPU, written by `list`; None without vertices or indices.
fn upload_mesh(
    device: &d3d12::Device,
    list: &mut d3d12::CommandList,
    mesh: &Mesh,
) -> Result<Option<D3d12Mesh>, String> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Ok(None);
    }
    let vertices = resources::mesh_vertex_bytes(mesh);
    let indices: &[u8] = bytemuck::cast_slice(&mesh.indices);
    let vb = device.create_buffer(vertices.len() as u64, BufferUsage::VERTEX)?;
    let ib = device.create_buffer(indices.len() as u64, BufferUsage::INDEX)?;
    list.write_buffer(&vb, 0, &vertices)?;
    list.write_buffer(&ib, 0, indices)?;
    Ok(Some(D3d12Mesh { id: resources::next_id(), vb, ib, indices: mesh.indices.len() as u32 }))
}
