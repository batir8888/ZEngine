//! The scene pass on the engine's own D3D12 backend (backlog G-1, meshes): the mesh renderers lit by the scene's
//! lights (the directional ones and, through the light grid, point and spot lights), cleared and depth-tested into
//! the target as on wgpu with post-processing off. What is not here yet logs once and is left out: shadows, the sky,
//! post-processing, automatic and baked lighting, reflection probes, skinned meshes, terrains, entities, custom
//! shaders, wireframe and overdraw views, viewports. Sprites, particles, tilemaps and lines are not drawn.

use super::*;
use crate::d3d12::Bind;
use crate::renderer::draw_list::mesh_bounds;
use crate::renderer::frame::{self, Item};
use crate::renderer::light_clusters::{self, LightGrid};
use crate::rhi::{BufferRange, BufferUsage, Compare};
use zengine_scene::components::ReflectionProbe;

/// A mesh on the GPU: 32-byte vertices (position, normal, UV) and 32-bit indices.
pub(super) struct D3d12Mesh {
    id: u64,
    vb: d3d12::Buffer,
    ib: d3d12::Buffer,
    indices: u32,
}

/// What the scene pass makes on first use and keeps.
pub(super) struct ScenePass {
    mesh: DxilProgram,
    /// s0 of materials without a texture.
    linear: d3d12::Sampler,
    /// s1: shadow map comparisons.
    shadow: d3d12::Sampler,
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

/// One mesh renderer of the view.
struct Draw {
    go: ObjectId,
    mesh: Arc<D3d12Mesh>,
    world: Mat4,
    normal: Mat4,
    tint: Color,
    receive: bool,
}

impl ScenePass {
    fn new(device: &d3d12::Device) -> Result<ScenePass, String> {
        let mut linear = SamplerDesc::new(Filter::Linear, Address::Repeat);
        linear.anisotropy = 8;
        // Clamped rather than to an opaque white border (wgpu): no shadow map is read yet.
        let mut shadow = SamplerDesc::new(Filter::Linear, Address::Clamp);
        shadow.mip = Filter::Nearest;
        shadow.compare = Some(Compare::LessEqual);
        Ok(ScenePass {
            mesh: builtin_program("VSMesh", "PSMesh")?,
            linear: device.create_sampler(&linear)?,
            shadow: device.create_sampler(&shadow)?,
            clamped: device.create_sampler(&SamplerDesc::new(Filter::Linear, Address::Clamp))?,
            point: device.create_sampler(&SamplerDesc::new(Filter::Nearest, Address::Clamp))?,
            by_texture: FastMap::default(),
            white: white_texture(device)?,
            grid: LightGrid::default(),
            cells: None,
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
            (vp.shadows && scene.iter::<Light>().any(|(_, l)| l.shadows), "shadows"),
            (vp.use_skybox && !vp.keep_color, "the sky"),
            (vp.post.enabled, "post-processing"),
            (vp.fxaa, "FXAA"),
            (vp.auto_lighting && vp.scene_lighting, "automatic lighting"),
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
        let (Some(color), Some(depth)) = (rt.srgb_view.as_d3d12(), rt.depth_target.as_d3d12()) else {
            return Err("a target of another renderer".into());
        };
        self.report_unported(scene, vp);
        if self.scene.is_none() {
            self.scene = Some(ScenePass::new(&self.device)?);
        }
        self.stats = RendererStats::default();
        self.meshes.prune();

        // ---- lights and frame constants, as on wgpu (without shadows)
        let view_proj = vp.view * vp.proj;
        let frustum = Frustum::from_view_proj(&view_proj);
        let all_lights = frame::gather_lights(scene, vp, true);
        let lights =
            light_clusters::view_lights(&all_lights, &frustum, vp.camera_pos, Some(light_clusters::BUFFER_LIGHTS));
        self.stats.lights = lights.len() as i32;
        let lod = crate::sprites::compute_lods(db, scene, vp);
        let st = &scene.settings;
        let mut f = FrameCb::zeroed();
        frame::view_constants(&mut f, vp, st);
        let mut light_rows = frame::light_rows(&lights, false, 0, &mut f);
        let directional = lights.iter().filter(|l| l.light_type == 0).count();
        let D3d12State { device, pipelines, textures, scene: pass, meshes, stats, .. } = self;
        let pass = pass.as_mut().expect("made");
        let grid = !lights.is_empty();
        if grid {
            frame::light_grid(&lights, directional, &[], &mut light_rows, &mut pass.grid, vp, &mut f);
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
        };
        f.sky_params = [if sky.is_some() { 1.0 } else { 0.0 }, st.sky_exposure, st.ambient_intensity, 0.0];
        let draw_mode = if vp.wireframe { DrawMode::Wireframe } else { vp.draw_mode };
        f.debug_params[0] = draw_mode as i32 as f32;
        f.time_params = time_params(vp.time);

        // ---- the view's mesh renderers, in the order of the wgpu draw list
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
            if bounds.is_valid() && !frustum.intersects_aabb(&bounds) {
                stats.culled += 1;
                continue;
            }
            let mat = src.mat.unwrap_or_else(|| default_mat.clone());
            if Material::is_custom_shader(&mat.shader) {
                custom = true;
                continue;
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
            let dist = (world.translation() - vp.camera_pos).length();
            let item = Item { rec: draws.len(), mesh: mesh.id, mat, dist, shader: None };
            draws.push(Draw {
                go,
                mesh,
                world,
                normal: scene.normal_at_slot(src.slot),
                tint: src.tint,
                receive: src.receive,
            });
            if item.mat.blend_mode == 2 { transparent.push(item) } else { opaque.push(item) }
        }
        frame::sort_items(&mut opaque, &mut transparent);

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

        // ---- record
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
        // The target is sRGB, so the clear colour is linear: convert from authored sRGB.
        let lin = |c: f32| c.max(0.0).powf(2.2);
        let cc = vp.clear_color;
        if !vp.keep_color {
            list.clear(color, [lin(cc.r), lin(cc.g), lin(cc.b), 1.0]);
        }
        if !vp.keep_depth {
            list.clear_depth(depth, 1.0, 0);
        }
        list.set_targets(&[color], Some(depth));
        list.set_constants(0, bytemuck::bytes_of(&f))?;
        debug_assert!(light_rows.len() <= light_clusters::LIGHT_ROWS_MAX);
        light_rows.resize(light_clusters::LIGHT_ROWS_MAX, [0.0; 4]);
        list.set_constants(7, bytemuck::cast_slice(&light_rows))?;
        let white = pass.white.as_d3d12().expect("white");
        for (it, transparent_pass) in opaque.iter().map(|i| (i, false)).chain(transparent.iter().map(|i| (i, true))) {
            let d = &draws[it.rec];
            let mb = &materials[&(Arc::as_ptr(&it.mat) as usize)];
            let (fade, invert) = lod.fade.get(&d.go).copied().unwrap_or((1.0, false));
            let o = frame::object_cb(false, &d.world, &d.normal, d.tint, (fade, invert), d.receive, None);
            let mut key = PipelineKey::with_id(pass.mesh.id, VertexKind::Mesh, Some(COLOR_SRGB), Some(DEPTH_FORMAT));
            key.cull = if it.mat.double_sided { None } else { Some(wgpu::Face::Back) };
            if transparent_pass {
                key.blend = Blend::Alpha;
                key.depth_mode = DepthMode::Test; // depth test, no depth write
            }
            list.set_pipeline(pipelines.get(device, &pass.mesh, &key)?);
            list.set_constants(1, bytemuck::bytes_of(&o))?;
            list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
            let [clamped, shadow, point] = [pass.clamped, pass.shadow, pass.point];
            list.set_samplers(&[mb.sampler, shadow, clamped, clamped, clamped, point])?;
            let mut binds = [Bind::None; MESH_SRVS];
            for reg in [0, 16, 17, 19] {
                binds[reg] = Bind::Texture(white);
            }
            for (reg, v) in &mb.views {
                binds[*reg] = Bind::Texture(v.as_d3d12().ok_or("a texture of another renderer")?);
            }
            if let Some(v) = sky.as_ref().and_then(View::as_d3d12) {
                binds[3] = Bind::Texture(v);
            }
            if let Some((buffer, range)) = &cells {
                binds[33] = Bind::Buffer(buffer, *range);
            }
            list.set_resources(&binds)?;
            list.set_vertex_buffer(0, &d.mesh.vb, 0);
            list.set_index_buffer(&d.mesh.ib, 0, true);
            list.draw_indexed(d.mesh.indices, 1, 0, 0, 0);
            stats.draw_calls += 1;
            stats.objects += 1;
            stats.triangles += (d.mesh.indices / 3) as i32;
        }
        device.submit(list)?;
        if custom {
            self.unported("custom shaders");
        }
        Ok(())
    }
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
