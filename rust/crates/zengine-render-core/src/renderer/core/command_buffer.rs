//! Execution of scriptable [`CommandBuffer`] instances on [`RenderBackend`] (backlog A-5): runs both at
//! [`CameraEvent`] injection points inside `render_view` and immediately via `execute_command_buffer`.

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::Zeroable;
use zengine_assets::{AssetDatabase, Material, Mesh, create_builtin_mesh};
use zengine_core::{FastMap, Json, log_error};
use zengine_math::{Color, Mat4, Vec3};

use super::super::backend::{OwnCommandList, OwnDevice, OwnPipelineCache};
use super::super::frame;
use super::compute::{self, OwnCompute};
use super::custom::{self, CustomMaterial, Customs, MainTargets};
use super::mesh_pool::MeshPool;
use super::post::Fullscreen;
use super::raytracing::OwnRtas;
use super::scene::{CustomSamplers, MESH_SRVS, OwnMesh, SceneViews, TextureSamplers, custom_binds, upload_mesh};
use super::virtual_textures::VirtualTextures;
use super::{OwnBind, OwnViews, RenderBackend, Textures, render_target, render_texture, time_params, upload, whole};
use crate::capture::{Capture, FrameEvent};
use crate::cb::{self, FrameCb, PostCb};
use crate::program::{Blend, DepthMode, PipelineKey, VertexKind};
use crate::renderer::RendererStats;
use crate::renderer::command_buffer::{CommandBuffer, RenderCommand, RenderTargetId};
use crate::resources::{Cache, View};
use crate::rhi::{self, Bind, Format, Program, TextureDesc, Usage};
use crate::shader;
use crate::shaders::ShaderLibrary;
use crate::target::{COLOR_SRGB, DEPTH_FORMAT, RenderTarget};

/// Active or resolved color/depth target inside [`execute_buffer`].
pub(super) struct CmdTarget<B: RenderBackend> {
    pub(super) color: Arc<B::View>,
    pub(super) depth: Option<Arc<B::View>>,
    pub(super) format: Format,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl<B: RenderBackend> Clone for CmdTarget<B> {
    fn clone(&self) -> Self {
        Self {
            color: self.color.clone(),
            depth: self.depth.clone(),
            format: self.format,
            width: self.width,
            height: self.height,
        }
    }
}

/// Maximum number of idle temporary render targets kept in [`CmdScratch::temp_pool`] across frames (G-16.2).
const MAX_TEMP_RT_POOL: usize = 16;

/// Reusable scratch resources for in-place `Blit(src == dst)` copies, fullscreen `Blit` quads, and pooled temporary
/// render targets for `GetTemporaryRT` / `ReleaseTemporaryRT` (G-16.2).
pub(super) struct CmdScratch<B: RenderBackend> {
    copy: Option<(Arc<B::View>, Format, u32, u32)>,
    quad: Option<Arc<Mesh>>,
    temp_pool: Vec<RenderTarget>,
}

impl<B: RenderBackend> Default for CmdScratch<B> {
    fn default() -> Self {
        Self { copy: None, quad: None, temp_pool: Vec::new() }
    }
}

impl<B: RenderBackend> CmdScratch<B> {
    fn ensure_copy(
        &mut self,
        device: &B::Device,
        format: Format,
        width: u32,
        height: u32,
    ) -> Result<Arc<B::View>, String> {
        let (w, h) = (width.max(1), height.max(1));
        if self.copy.as_ref().is_none_or(|(_, f, cw, ch)| *f != format || *cw != w || *ch != h) {
            let desc = TextureDesc::d2(w, h, format, Usage::RENDER_TARGET | Usage::SAMPLED);
            let tex = device.create_texture(&desc)?;
            let view = Arc::new(device.create_view(&tex, &whole(&desc))?);
            self.copy = Some((view, format, w, h));
        }
        Ok(self.copy.as_ref().expect("made").0.clone())
    }

    fn ensure_quad(&mut self) -> Arc<Mesh> {
        self.quad.get_or_insert_with(|| Arc::new(create_builtin_mesh("Quad").expect("builtin Quad"))).clone()
    }

    /// Borrows a pooled temporary render target of `(width, height)`, allocating a new one only on a miss (G-16.2).
    pub(super) fn acquire_temp(&mut self, device: &B::Device, width: u32, height: u32) -> Result<RenderTarget, String> {
        let (w, h) = (width.max(1), height.max(1));
        if let Some(idx) = self.temp_pool.iter().position(|rt| rt.width == w && rt.height == h) {
            return Ok(self.temp_pool.swap_remove(idx));
        }
        render_target::<B>(device, w, h)
    }

    /// Returns a released temporary render target to the pool for reuse on subsequent frames (G-16.2).
    pub(super) fn release_temp(&mut self, rt: RenderTarget) {
        if self.temp_pool.len() < MAX_TEMP_RT_POOL {
            self.temp_pool.push(rt);
        }
    }

    /// Returns any unreleased temporary render targets at the end of a view/execution back to the pool.
    pub(super) fn reclaim_temps(&mut self, temps: &mut FastMap<i32, RenderTarget>) {
        for (_, rt) in temps.drain() {
            self.release_temp(rt);
        }
    }
}

/// Mutable GPU/scene state lent to [`execute_buffer`].
pub(super) struct CmdContext<'a, B: RenderBackend> {
    pub(super) device: &'a B::Device,
    pub(super) pipelines: &'a mut B::PipelineCache,
    pub(super) list: &'a mut B::CommandList,
    pub(super) db: &'a mut AssetDatabase,
    pub(super) textures: &'a mut Textures<B>,
    pub(super) meshes: &'a mut Cache<Mesh, OwnMesh<B>>,
    pub(super) mesh_pool: &'a mut MeshPool<B>,
    pub(super) shaders: &'a mut ShaderLibrary,
    pub(super) shader_errors: &'a mut HashMap<String, String>,
    pub(super) custom: &'a mut Customs<B>,
    pub(super) by_texture: &'a mut TextureSamplers<B>,
    pub(super) copy_prog: &'a Program,
    pub(super) mesh_prog: &'a Program,
    pub(super) white: &'a View,
    pub(super) samplers: CustomSamplers<B>,
    pub(super) scratch: &'a mut CmdScratch<B>,
    pub(super) compute: &'a mut OwnCompute<B>,
    pub(super) rtas: &'a OwnRtas<B>,
    pub(super) virtual_textures: &'a mut VirtualTextures<B>,
    pub(super) capture: &'a mut Capture,
    pub(super) stats: &'a mut RendererStats,
    pub(super) frame_cb: &'a FrameCb,
    pub(super) scene_views: SceneViews<'a, B>,
    pub(super) time: f32,
    pub(super) camera_target: Option<CmdTarget<B>>,
    pub(super) temps: &'a mut FastMap<i32, RenderTarget>,
}

fn target_from_rt<B: RenderBackend>(rt: &RenderTarget) -> Option<CmdTarget<B>> {
    Some(CmdTarget {
        color: rt.srgb_view.as_own::<B>().cloned()?,
        depth: rt.depth_target.as_own::<B>().cloned(),
        format: COLOR_SRGB,
        width: rt.width,
        height: rt.height,
    })
}

fn resolve_target<B: RenderBackend>(
    cx: &mut CmdContext<'_, B>,
    active: &Option<CmdTarget<B>>,
    id: &RenderTargetId,
) -> Result<CmdTarget<B>, String> {
    match id {
        RenderTargetId::CurrentActive => {
            active.clone().or_else(|| cx.camera_target.clone()).ok_or_else(|| "no active render target".to_owned())
        }
        RenderTargetId::CameraTarget => cx.camera_target.clone().ok_or_else(|| "no camera render target".to_owned()),
        RenderTargetId::Temporary(name_id) => {
            let rt =
                cx.temps.get(name_id).ok_or_else(|| format!("temporary render target {name_id} is not allocated"))?;
            target_from_rt(rt).ok_or_else(|| "temporary target belongs to another backend".to_owned())
        }
        RenderTargetId::Texture(r) => {
            let tex = cx.db.load_texture(r).ok_or_else(|| format!("render target '{r}' not found"))?;
            if !tex.render_target {
                return Err(format!("texture '{r}' is not a render target"));
            }
            let key = Arc::as_ptr(&tex) as usize;
            if key == cx.textures.drawing_into
                && let Some(cam) = cx.camera_target.clone()
            {
                return Ok(cam);
            }
            render_texture::<B>(cx.device, cx.textures, &tex)?;
            let rt = cx
                .textures
                .targets
                .get(&key)
                .and_then(|t| t.1.as_ref())
                .ok_or_else(|| format!("render target '{r}' unavailable"))?;
            target_from_rt(rt).ok_or_else(|| "render target belongs to another backend".to_owned())
        }
    }
}

fn resolve_source_view<B: RenderBackend>(
    cx: &mut CmdContext<'_, B>,
    active: &Option<CmdTarget<B>>,
    id: &RenderTargetId,
) -> Result<Arc<B::View>, String> {
    match id {
        RenderTargetId::CurrentActive => active
            .as_ref()
            .or(cx.camera_target.as_ref())
            .map(|t| t.color.clone())
            .ok_or_else(|| "no active render target".to_owned()),
        RenderTargetId::CameraTarget => {
            cx.camera_target.as_ref().map(|t| t.color.clone()).ok_or_else(|| "no camera render target".to_owned())
        }
        RenderTargetId::Temporary(name_id) => cx
            .temps
            .get(name_id)
            .and_then(|rt| rt.srgb_view.as_own::<B>().cloned())
            .ok_or_else(|| format!("temporary render target {name_id} is not allocated")),
        RenderTargetId::Texture(r) => {
            let tex = cx.db.load_texture(r).ok_or_else(|| format!("source texture '{r}' not found"))?;
            let key = Arc::as_ptr(&tex) as usize;
            if key == cx.textures.drawing_into
                && let Some(cam) = &cx.camera_target
            {
                return Ok(cam.color.clone());
            }
            let (srgb, _) = upload::<B>(cx.device, cx.textures, &tex)?
                .ok_or_else(|| format!("source texture '{r}' has no GPU image"))?;
            srgb.as_own::<B>().cloned().ok_or_else(|| "texture belongs to another backend".to_owned())
        }
    }
}

fn ensure_gpu_mesh<B: RenderBackend>(
    cx: &mut CmdContext<'_, B>,
    m: &Arc<Mesh>,
) -> Result<Option<Arc<OwnMesh<B>>>, String> {
    if let Some(g) = cx.meshes.get(m) {
        return Ok(Some(g));
    }
    let Some(g) = upload_mesh::<B>(cx.device, cx.mesh_pool, cx.list, m)? else {
        return Ok(None);
    };
    let g = Arc::new(g);
    cx.meshes.insert(m, g.clone());
    Ok(Some(g))
}

#[allow(clippy::too_many_arguments)]
fn draw_custom_quad_or_mesh<B: RenderBackend>(
    cx: &mut CmdContext<'_, B>,
    dst: &CmdTarget<B>,
    mesh: &OwnMesh<B>,
    mat: &Arc<Material>,
    frame_cb: &FrameCb,
    object_cb: &cb::ObjectCb,
    override_main_tex: Option<&Arc<B::View>>,
    props_block: Option<&Json>,
    pass_filter: i32,
    is_blit: bool,
) -> Result<(), String> {
    let Some(shader_asset) = cx.shaders.load(cx.db, &mat.shader) else {
        return Ok(());
    };
    let depth_format = if is_blit { None } else { dst.depth.as_ref().map(|_| DEPTH_FORMAT) };
    let custom_mat: Arc<CustomMaterial<B>> = {
        let mut custom_cx = custom::Context {
            device: cx.device,
            db: cx.db,
            shaders: cx.shaders,
            errors: cx.shader_errors,
            textures: cx.textures,
            customs: cx.custom,
            samplers: cx.by_texture,
            linear: cx.samplers.linear,
            list: cx.list,
            virtual_textures: cx.virtual_textures,
        };
        let targets = MainTargets {
            color: dst.format,
            gbuffer: None,
            gi: false,
            grab: (dst.format, dst.width.max(1), dst.height.max(1)),
        };
        let Some(cm) = custom_cx.material(&shader_asset, mat, &[], Some(&targets), false, false, false)? else {
            return Ok(());
        };
        cm
    };
    // Reuse the cached `CustomMaterial` properties and textures directly when no per-draw `props_block` overrides
    // them (G-16.2), avoiding redundant JSON/property parsing and texture lookups.
    let override_props;
    let override_textures;
    let (props, custom_textures): (&[f32], &custom::CustomTextures<B>) = if props_block.is_some() {
        let (mut p, names) = crate::custom::property_values(&shader_asset, mat, props_block);
        let mut texs = {
            let mut custom_cx = custom::Context {
                device: cx.device,
                db: cx.db,
                shaders: cx.shaders,
                errors: cx.shader_errors,
                textures: cx.textures,
                customs: cx.custom,
                samplers: cx.by_texture,
                linear: cx.samplers.linear,
                list: cx.list,
                virtual_textures: cx.virtual_textures,
            };
            custom_cx.property_textures(&shader_asset, &names, &mut p)?
        };
        if override_main_tex.is_some()
            && let Some(ti) = shader_asset.texture_index("_MainTex")
        {
            let reg = 4 + ti as u32;
            texs.retain(|(r, ..)| *r != reg);
        }
        override_props = p;
        override_textures = texs;
        (&override_props, &override_textures)
    } else {
        (&custom_mat.props, &custom_mat.textures)
    };
    let black_view = cx.custom.black(cx.device)?;
    let black = black_view.as_own::<B>().ok_or("a texture of another renderer")?;
    let (mut binds, mut samplers) = custom_binds::<B>(&cx.samplers, black, custom_textures)?;
    cx.scene_views.bind(&mut binds);
    if let Some(src) = override_main_tex {
        if let Some(ti) = shader_asset.texture_index("_MainTex") {
            let reg = 4 + ti;
            if reg < MESH_SRVS {
                binds[reg] = Bind::Texture(src.as_ref());
            }
            if reg < samplers.len() {
                samplers[reg] = cx.samplers.clamped;
            }
        }
        binds[0] = Bind::Texture(src.as_ref());
        samplers[0] = cx.samplers.clamped;
    }

    cx.list.set_targets(&[&dst.color], if is_blit { None } else { dst.depth.as_deref() });
    cx.list.set_constants(0, bytemuck::bytes_of(frame_cb))?;
    cx.list.set_constants(1, bytemuck::bytes_of(object_cb))?;
    cx.list.set_constants(2, bytemuck::cast_slice(props))?;
    cx.list.set_samplers(&samplers)?;
    cx.list.set_resources(&binds)?;
    cx.list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
    cx.list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);

    for (idx, p) in custom_mat.passes.iter().enumerate() {
        if pass_filter >= 0 && idx != pass_filter as usize {
            continue;
        }
        let mut key = p.key;
        key.color = Some(dst.format);
        key.depth = depth_format;
        key.gbuffer = None;
        key.gbuffer_gi = false;
        if is_blit {
            key.depth_mode = DepthMode::Off;
            key.cull = rhi::Cull::None;
        } else if dst.depth.is_none() {
            key.depth_mode = DepthMode::Off;
        }
        cx.list.set_pipeline(cx.pipelines.get(cx.device, &p.program.program, &key)?);
        cx.list.set_stencil_reference(p.stencil);
        cx.list.draw_indexed(mesh.indices, 1, 0, 0, 0);
        cx.stats.draw_calls += 1;
        cx.stats.triangles += (mesh.indices / 3) as i32;
        cx.stats.objects += 1;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_builtin_quad_or_mesh<B: RenderBackend>(
    cx: &mut CmdContext<'_, B>,
    dst: &CmdTarget<B>,
    mesh: &OwnMesh<B>,
    mat: &Material,
    frame_cb: &FrameCb,
    object_cb: &cb::ObjectCb,
    override_main_tex: Option<&Arc<B::View>>,
    is_blit: bool,
) -> Result<(), String> {
    let mut mcb = frame::material_cb(mat);
    let mut mat_sampler = cx.samplers.linear;
    let white = cx.white.as_own::<B>().ok_or("invalid white texture")?;
    let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
    for reg in [0, 16, 17, 19] {
        binds[reg] = Bind::Texture(white.as_ref());
    }
    cx.scene_views.bind(&mut binds);
    let mut extra_views: Vec<View> = Vec::new();
    if let Some(src) = override_main_tex {
        mcb.misc[3] = 1.0;
        binds[0] = Bind::Texture(src.as_ref());
        mat_sampler = cx.samplers.clamped;
    } else if !mat.albedo_map.is_empty()
        && let Some(tex) = cx.db.load_texture(&mat.albedo_map)
        && let Some((v, _)) = upload::<B>(cx.device, cx.textures, &tex)?
    {
        mcb.misc[3] = 1.0;
        mat_sampler = cx.by_texture.get(cx.device, &tex)?;
        extra_views.push(v);
        binds[0] = Bind::Texture(extra_views.last().and_then(|v| v.as_own::<B>()).ok_or("other backend")?);
    }

    let depth_format = if is_blit { None } else { dst.depth.as_ref().map(|_| DEPTH_FORMAT) };
    let mut key = PipelineKey::with_id(cx.mesh_prog.id, VertexKind::Mesh, Some(dst.format), depth_format);
    if is_blit {
        key.depth_mode = DepthMode::Off;
        key.cull = rhi::Cull::None;
    } else {
        key.cull = if mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
        if mat.blend_mode == 2 {
            key.blend = Blend::Alpha;
            key.depth_mode = DepthMode::Test;
        }
        if dst.depth.is_none() {
            key.depth_mode = DepthMode::Off;
        }
    }

    cx.list.set_targets(&[&dst.color], if is_blit { None } else { dst.depth.as_deref() });
    cx.list.set_pipeline(cx.pipelines.get(cx.device, cx.mesh_prog, &key)?);
    cx.list.set_constants(0, bytemuck::bytes_of(frame_cb))?;
    cx.list.set_constants(1, bytemuck::bytes_of(object_cb))?;
    cx.list.set_constants(2, bytemuck::bytes_of(&mcb))?;
    cx.list.set_samplers(&[mat_sampler, cx.samplers.compare, cx.samplers.point, cx.samplers.clamped])?;
    cx.list.set_resources(&binds)?;
    cx.list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
    cx.list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
    cx.list.draw_indexed(mesh.indices, 1, 0, 0, 0);
    cx.stats.draw_calls += 1;
    cx.stats.triangles += (mesh.indices / 3) as i32;
    cx.stats.objects += 1;
    Ok(())
}

/// Executes every command in `cb`. Returns `true` if render target bindings or global shader constants were touched
/// (so callers inside a scene pass can restore the camera's active target and `FrameCb`).
pub(super) fn execute_buffer<B: RenderBackend>(
    cx: &mut CmdContext<'_, B>,
    event_label: &str,
    cb: &CommandBuffer,
) -> Result<bool, String> {
    if cb.is_empty() {
        return Ok(false);
    }
    if cx.capture.capturing {
        let label = if cb.name.is_empty() { event_label.to_owned() } else { format!("{event_label}: {}", cb.name) };
        let ev = FrameEvent::new("CommandBuffer", &label, "", "", "", "", "", "", 0, 0);
        if !cx.capture.record(|| ev) {
            return Ok(false);
        }
    }
    let mut active: Option<CmdTarget<B>> = cx.camera_target.clone();
    let mut dirty_state = false;

    for cmd in &cb.commands {
        match cmd {
            RenderCommand::SetGlobalFloat { name, value } => {
                let mut g = shader::shader_globals();
                g.values.insert(name.clone(), zengine_math::Vec4::new(*value, 0.0, 0.0, 0.0));
                g.version += 1;
                cx.custom.invalidate_globals();
            }
            RenderCommand::SetGlobalVector { name, value } => {
                let mut g = shader::shader_globals();
                g.values.insert(name.clone(), zengine_math::Vec4::new(value[0], value[1], value[2], value[3]));
                g.version += 1;
                cx.custom.invalidate_globals();
            }
            RenderCommand::SetGlobalColor { name, value } => {
                let mut g = shader::shader_globals();
                g.values.insert(name.clone(), zengine_math::Vec4::new(value.r, value.g, value.b, value.a));
                g.version += 1;
                cx.custom.invalidate_globals();
            }
            RenderCommand::EnableShaderKeyword { keyword } => {
                let mut g = shader::shader_globals();
                if g.keywords.insert(keyword.clone()) {
                    g.version += 1;
                }
                cx.custom.invalidate_globals();
            }
            RenderCommand::DisableShaderKeyword { keyword } => {
                let mut g = shader::shader_globals();
                if g.keywords.remove(keyword) {
                    g.version += 1;
                }
                cx.custom.invalidate_globals();
            }
            RenderCommand::GetTemporaryRT { name_id, width, height } => {
                let (dw, dh) = cx.camera_target.as_ref().map_or((256, 256), |t| (t.width, t.height));
                let w = if *width > 0 { *width as u32 } else { dw.max(1) };
                let h = if *height > 0 { *height as u32 } else { dh.max(1) };
                if let Some(old) = cx.temps.remove(name_id) {
                    cx.scratch.release_temp(old);
                }
                let rt = cx.scratch.acquire_temp(cx.device, w, h)?;
                cx.temps.insert(*name_id, rt);
            }
            RenderCommand::ReleaseTemporaryRT { name_id } => {
                if let Some(rt) = cx.temps.remove(name_id) {
                    cx.scratch.release_temp(rt);
                }
            }
            RenderCommand::SetRenderTarget { color } => {
                let t = resolve_target(cx, &active, color)?;
                cx.list.set_targets(&[&t.color], t.depth.as_deref());
                active = Some(t);
                dirty_state = true;
            }
            RenderCommand::ClearRenderTarget { clear_depth, clear_color, color, depth } => {
                let t = active
                    .as_ref()
                    .or(cx.camera_target.as_ref())
                    .ok_or_else(|| "ClearRenderTarget: no active render target".to_owned())?;
                if *clear_color {
                    let linear = matches!(t.format, Format::Rgba16Float | Format::Rgba8UnormSrgb);
                    let rgba = if linear {
                        let lin = |x: f32| x.max(0.0).powf(2.2);
                        [lin(color.r), lin(color.g), lin(color.b), color.a]
                    } else {
                        [color.r, color.g, color.b, color.a]
                    };
                    cx.list.clear(&t.color, rgba);
                }
                if *clear_depth && let Some(d) = &t.depth {
                    cx.list.clear_depth(d, *depth, 0);
                }
            }
            RenderCommand::Blit { src, dst, material, pass } => {
                let src_view = resolve_source_view(cx, &active, src)?;
                let dst_target = resolve_target(cx, &active, dst)?;
                let effective_src = if Arc::ptr_eq(&src_view, &dst_target.color) {
                    let scratch =
                        cx.scratch.ensure_copy(cx.device, dst_target.format, dst_target.width, dst_target.height)?;
                    cx.list.copy_texture(&src_view, &scratch);
                    scratch
                } else {
                    src_view
                };
                match material {
                    None => {
                        let mut fs = Fullscreen::<B> {
                            device: cx.device,
                            pipelines: cx.pipelines,
                            sampler: cx.samplers.clamped,
                        };
                        let pcb = PostCb::zeroed();
                        fs.pass(
                            cx.list,
                            cx.copy_prog,
                            &dst_target.color,
                            dst_target.format,
                            &pcb,
                            &[Some(effective_src.as_ref())],
                        )?;
                        cx.stats.draw_calls += 1;
                        cx.stats.triangles += 1;
                    }
                    Some(mat_ref) => {
                        let mat = cx.db.load_material(mat_ref).or_else(|| cx.db.load_material("builtin:Default"));
                        let Some(mat) = mat else {
                            return Err(format!("Blit material '{mat_ref}' not found"));
                        };
                        let quad = cx.scratch.ensure_quad();
                        let Some(gpu_quad) = ensure_gpu_mesh(cx, &quad)? else { continue };
                        let mut f = FrameCb::zeroed();
                        f.view_proj = cb::mat(&Mat4::IDENTITY);
                        f.inv_view_proj = cb::mat(&Mat4::IDENTITY);
                        f.time_params = time_params(cx.time);
                        let quad_matrix = Mat4::from_scale(Vec3::new(2.0, 2.0, 1.0));
                        let obj = frame::object_cb(
                            false,
                            &quad_matrix,
                            &Mat4::IDENTITY,
                            Color::WHITE,
                            (1.0, false),
                            false,
                            None,
                        );
                        if Material::is_custom_shader(&mat.shader) {
                            draw_custom_quad_or_mesh(
                                cx,
                                &dst_target,
                                &gpu_quad,
                                &mat,
                                &f,
                                &obj,
                                Some(&effective_src),
                                None,
                                *pass,
                                true,
                            )?;
                        } else {
                            draw_builtin_quad_or_mesh(
                                cx,
                                &dst_target,
                                &gpu_quad,
                                &mat,
                                &f,
                                &obj,
                                Some(&effective_src),
                                true,
                            )?;
                        }
                    }
                }
                active = Some(dst_target);
                dirty_state = true;
            }
            RenderCommand::DrawMesh { mesh, matrix, material, pass, properties, .. } => {
                let t = active
                    .clone()
                    .or_else(|| cx.camera_target.clone())
                    .ok_or_else(|| "DrawMesh: no active render target".to_owned())?;
                let Some(mesh_asset) = cx.db.load_mesh(mesh) else {
                    log_error!("CommandBuffer::DrawMesh: mesh '{mesh}' not found");
                    continue;
                };
                let Some(gpu_mesh) = ensure_gpu_mesh(cx, &mesh_asset)? else { continue };
                let Some(mat) = cx.db.load_material(material).or_else(|| cx.db.load_material("builtin:Default")) else {
                    return Err(format!("DrawMesh material '{material}' not found"));
                };
                let normal = matrix.inverse().transposed();
                let obj = frame::object_cb(false, matrix, &normal, Color::WHITE, (1.0, false), false, None);
                if Material::is_custom_shader(&mat.shader) {
                    draw_custom_quad_or_mesh(
                        cx,
                        &t,
                        &gpu_mesh,
                        &mat,
                        cx.frame_cb,
                        &obj,
                        None,
                        properties.as_ref(),
                        *pass,
                        false,
                    )?;
                } else {
                    draw_builtin_quad_or_mesh(cx, &t, &gpu_mesh, &mat, cx.frame_cb, &obj, None, false)?;
                }
                dirty_state = true;
            }
            RenderCommand::DispatchCompute { shader: shader_ref, kernel, groups } => {
                let Some((d, tlas, tex_views)) = compute::prepare_dispatch(
                    cx.device,
                    cx.shaders,
                    cx.shader_errors,
                    cx.db,
                    cx.textures,
                    cx.compute,
                    cx.rtas,
                    shader_ref,
                    *kernel,
                ) else {
                    continue;
                };
                compute::record_dispatch::<B>(cx.list, &d, &tlas, &tex_views, Some(cx.samplers.clamped), *groups)?;
            }
        }
    }
    Ok(dirty_state)
}
