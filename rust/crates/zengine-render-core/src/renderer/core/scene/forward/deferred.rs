//! Deferred+ forward-fallback and transparent pass: renders materials ineligible for the G-Buffer and
//! all transparent objects over the lit scene.

use super::super::super::timers::Timers;
use super::super::super::*;
use super::super::items::{PooledLmRuns, PooledRuns};
use super::super::resources::{MESH_SRVS, OwnMesh, custom_binds};
use super::prep::PreparedPass;
use super::{ForwardCmds, ForwardCtx, ForwardMut, PassScratch, fire_forward_event, set_main_targets};
use crate::cb::InstanceData;
use crate::renderer::frame;
use crate::rhi;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_deferred_fallback<B: RenderBackend>(
    ctx: &ForwardCtx<'_, '_, B>,
    state: &mut ForwardMut<'_, B>,
    prep: &PreparedPass<'_, '_, '_, '_, '_, '_, B>,
    scratch: &mut PassScratch,
    list: &mut B::CommandList,
    pipelines: &mut B::PipelineCache,
    timers: &mut Timers<B>,
    capture: &mut Capture,
    cmds: &mut Option<ForwardCmds<'_, B>>,
) -> Result<(), String> {
    let ForwardCtx { device, draws, draw_list, materials, scene_views, targets, programs, .. } = *ctx;
    let PreparedPass { ref runs, ref lightmapped, ref gbuf_eligible, ref customs, .. } = *prep;
    let mut bound_mat: Option<(usize, bool, u8, bool)> = None;
    let mut bound_lm_atlas: Option<usize> = None;
    let mut bound_mesh: Option<u64> = None;
    let (mut section, mut started) = (timers.begin(list, "GPU.ForwardFallback"), std::time::Instant::now());
    let mut blending = false;
    let mut alpha_started = false;
    let mut waiting: Option<PooledRuns<'_, B>> = None;
    let mut waiting_lm: Option<PooledLmRuns<'_, B>> = None;
    for (k, &(run, transparent_pass)) in runs.iter().enumerate() {
        if !transparent_pass && gbuf_eligible[k] {
            continue;
        }
        if transparent_pass && !blending {
            if let Some(w) = waiting.take() {
                w.draw(list)?;
            }
            if let Some(w) = waiting_lm.take() {
                w.draw(list)?;
            }
            if !alpha_started {
                alpha_started = true;
                fire_forward_event(CameraEvent::AfterForwardOpaque, ctx, state, list, pipelines, capture, cmds)?;
                fire_forward_event(CameraEvent::BeforeForwardAlpha, ctx, state, list, pipelines, capture, cmds)?;
                (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
            }
            let mut copied_any = false;
            if let Some(snapshot) = targets.opaque_snapshot {
                list.copy_texture(targets.target, snapshot);
                copied_any = true;
            }
            if let Some(col_copy) = targets.opaque_color_copy {
                list.copy_texture(targets.target, col_copy);
                copied_any = true;
            }
            if let Some(dep_copy) = targets.opaque_depth_copy {
                list.copy_texture(targets.depth, dep_copy);
                copied_any = true;
            }
            if copied_any {
                set_main_targets::<B>(list, targets);
            }
            blending = true;
            timers.end(list, section);
            section = timers.begin(list, "GPU.Transparent");
            cpu_track("CPU.Opaque", started);
            started = std::time::Instant::now();
        }
        let it = &run[0];
        let d = &draws[it.rec];
        let r = d.r;
        let lightmap = lightmapped[k].as_ref();
        let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);
        let custom = customs.get(k).and_then(Option::as_ref);
        let tris = (r.index_count / 3) as i32;
        let n = run.len() as u32;
        let passes = custom.map_or(1, |c| c.material.passes.len() as i32);
        state.stats.draw_calls += passes;
        state.stats.objects += n as i32;
        state.stats.triangles += tris * n as i32 * passes;
        if let Some(c) = custom {
            list.set_constants(1, bytemuck::bytes_of(&c.object))?;
            let props = c.props.as_deref().unwrap_or(&c.material.props);
            list.set_constants(2, bytemuck::cast_slice(props))?;
            let textures = c.textures.as_ref().unwrap_or(&c.material.textures);
            let black = programs.custom_black.as_own::<B>().ok_or("a texture of another renderer")?;
            let (mut binds, mut samplers) = custom_binds::<B>(&programs.samplers, black, textures)?;
            scene_views.bind(&mut binds);
            for (i, grab) in c.material.grab_views.iter().enumerate() {
                let reg = crate::shader::GRAB_REGISTER as usize + i;
                binds[reg] = Bind::Texture(grab);
                samplers[reg] = programs.samplers.clamped;
            }
            if let Some(lm) = lightmap {
                binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
                list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
            }
            if transparent_pass {
                if let Some(dep) = targets.opaque_depth_copy {
                    binds[35] = Bind::Texture(dep);
                }
                if let Some(col) = targets.opaque_color_copy {
                    binds[36] = Bind::Texture(col);
                }
            }
            list.set_samplers(&samplers)?;
            list.set_resources(&binds)?;
            let pose = r.skin.as_ref();
            let (vb, offset) = if let Some(p) = pose {
                p.vertices(mesh)
            } else if let Some((b, _)) = &r.deformed_vertices {
                (b.as_ref(), 0)
            } else {
                (&*mesh.vb, mesh.vb_offset())
            };
            list.set_vertex_buffer(0, vb, offset);
            list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
            if let Some(pose) = pose {
                list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
            }
            if n > 1 && r.instances.is_none() {
                scratch.instances.clear();
                scratch.instances.extend(run.iter().map(|it| {
                    let rr = draws[it.rec].r;
                    InstanceData::new(&rr.world, Some(&rr.normal))
                }));
                list.set_vertex_data(1, bytemuck::cast_slice(&scratch.instances))?;
            }
            for (pass_idx, p) in c.material.passes.iter().enumerate() {
                let mut copied = false;
                for grab in c.material.grabs.iter().filter(|g| g.before == pass_idx) {
                    if grab.each || !scratch.grabbed.contains(&grab.name) {
                        scratch.grabbed.push(grab.name.clone());
                        list.copy_texture(targets.target, &grab.texture);
                        copied = true;
                    }
                }
                if copied {
                    set_main_targets::<B>(list, targets);
                    list.set_resources(&binds)?;
                }
                list.set_pipeline(pipelines.main_pipeline(device, &p.program.program, &p.key, targets.samples)?);
                list.set_stencil_reference(p.stencil);
                if r.instances.is_some() {
                    draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut scratch.chunk_runs);
                    for &(rec, first, count) in &scratch.chunk_runs {
                        let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                        list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                        list.draw_indexed(mesh.indices, count, 0, 0, 0);
                    }
                } else {
                    list.draw_indexed(r.index_count, n, r.first_index, 0, 0);
                }
            }
            (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
            continue;
        }
        let mat_key = Arc::as_ptr(it.mat) as usize;
        let lm_atlas_ptr = lightmap.and_then(|lm| lm.atlas.as_own::<B>().map(|v| v as *const _ as usize));
        let rebind = bound_mat.is_none_or(|(m, t, _, _)| (m, t) != (mat_key, transparent_pass))
            || bound_lm_atlas != lm_atlas_ptr;
        let pose = r.skin.as_ref().filter(|_| lightmap.is_none());
        let use_uv1 = lightmap.is_none()
            && pose.is_none()
            && mesh.uv1.is_some()
            && (it.mat.uv1_maps != 0 || it.mat.style.is_some_and(|s| s.flow_uv1));
        let instanced = n > 1 || r.instances.is_some();
        let kind = if lightmap.is_some() || use_uv1 {
            2
        } else if pose.is_some() {
            3
        } else {
            instanced as u8
        };
        if bound_mat != Some((mat_key, transparent_pass, kind, false)) {
            bound_mat = Some((mat_key, transparent_pass, kind, false));
            let (program, vertex) = match kind {
                3 => (programs.skinned, VertexKind::Skinned),
                2 => (programs.lit, VertexKind::MeshLightmapped),
                1 => (programs.inst, VertexKind::MeshInstanced),
                _ => (programs.single, VertexKind::Mesh),
            };
            let mut key = PipelineKey::with_id(program.id, vertex, Some(targets.main_format), Some(DEPTH_FORMAT));
            (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
            key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
            if transparent_pass {
                key.blend = Blend::Alpha;
                key.depth_mode = DepthMode::Test;
            }
            key.alpha_to_coverage = targets.samples > 1 && !transparent_pass;
            list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
        }
        if rebind {
            bound_lm_atlas = lm_atlas_ptr;
            let mb = &materials[&mat_key];
            list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
            let [clamped, compare, point] =
                [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
            list.set_samplers(&[mb.sampler, compare, point, clamped])?;
            let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
            let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
            for reg in [0, 16, 17, 19] {
                binds[reg] = Bind::Texture(white_view);
            }
            for (reg, v) in &mb.views {
                binds[*reg] = Bind::Texture(v.as_own::<B>().ok_or("a texture of another renderer")?);
            }
            scene_views.bind(&mut binds);
            if let Some(lm) = lightmap {
                binds[24] = Bind::Texture(lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?);
            }
            list.set_resources(&binds)?;
        }
        let st = lightmap.map(|lm| lm.scale_offset);
        let mut o = frame::object_cb(instanced, &r.world, &r.normal, r.tint, (1.0, false), r.receive_shadows, st);
        if use_uv1 {
            o.lightmap_st = [1.0, 1.0, 0.0, 0.0];
        }
        list.set_constants(1, bytemuck::bytes_of(&o))?;
        let morphed = pose.is_some_and(|p| p.vertices.is_some()) || r.deformed_vertices.is_some();
        if bound_mesh != Some(mesh.id) || morphed {
            bound_mesh = if morphed { None } else { Some(mesh.id) };
            let (vb, offset) = if let Some(p) = pose {
                p.vertices(mesh)
            } else if let Some((b, _)) = &r.deformed_vertices {
                (b.as_ref(), 0)
            } else {
                (&*mesh.vb, mesh.vb_offset())
            };
            list.set_vertex_buffer(0, vb, offset);
            list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
        }
        if let Some(lm) = lightmap {
            list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
        } else if use_uv1 {
            list.set_vertex_buffer(1, mesh.uv1.as_ref().expect("uv1 buffer"), 0);
        }
        if let Some(pose) = pose {
            list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
            list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
        }
        if r.instances.is_some() {
            draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut scratch.chunk_runs);
            for &(rec, first, count) in &scratch.chunk_runs {
                let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                list.draw_indexed(mesh.indices, count, 0, 0, 0);
            }
        } else {
            if instanced {
                scratch.instances.clear();
                scratch.instances.extend(run.iter().map(|it| {
                    let rr = draws[it.rec].r;
                    InstanceData::with_tint(&rr.world, Some(&rr.normal), rr.tint)
                }));
                list.set_vertex_data(1, bytemuck::cast_slice(&scratch.instances))?;
            }
            list.draw_indexed(lightmap.map_or(r.index_count, |_| mesh.indices), n, r.first_index, 0, 0);
        }
    }
    if !alpha_started {
        fire_forward_event(CameraEvent::AfterForwardOpaque, ctx, state, list, pipelines, capture, cmds)?;
        fire_forward_event(CameraEvent::BeforeForwardAlpha, ctx, state, list, pipelines, capture, cmds)?;
    }
    fire_forward_event(CameraEvent::AfterForwardAlpha, ctx, state, list, pipelines, capture, cmds)?;
    timers.end(list, section);
    cpu_track(if blending { "CPU.Transparent" } else { "CPU.Opaque" }, started);
    Ok(())
}
