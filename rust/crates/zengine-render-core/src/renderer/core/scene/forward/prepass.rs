//! Depth prepass (`GPU.ZPrepass`): solid opaque geometry first, then cutout foliage and dithered LOD fades,
//! enabling Equal-Z + `[earlydepthstencil]` shading in the main pass.

use super::super::super::occlusion::ViewCulling;
use super::super::super::timers::Timers;
use super::super::super::*;
use super::super::items::{Culling, Part, ZPoolKey, ZPrepassPool};
use super::super::resources::{MESH_SRVS, NO_PAGE, OwnMesh, custom_binds};
use super::prep::PreparedPass;
use super::{ForwardCtx, PassScratch, set_gbuf_targets, set_main_targets};
use crate::cb::{InstanceData, ObjectCb};
use crate::renderer::frame::{self, Item};
use crate::renderer::occlusion::RECORD;
use crate::rhi;

#[allow(clippy::too_many_arguments)]
pub(super) fn run_depth_prepass<B: RenderBackend>(
    ctx: &ForwardCtx<'_, '_, B>,
    prep: &PreparedPass<'_, '_, '_, '_, '_, '_, B>,
    scratch: &mut PassScratch,
    list: &mut B::CommandList,
    pipelines: &mut B::PipelineCache,
    timers: &mut Timers<B>,
    part: Part,
    view: Option<&ViewCulling<B>>,
    these: &[(&[Item<'_>], bool)],
    opaque_end: usize,
    start_k: usize,
    in_gbuf: bool,
) -> Result<(), String> {
    let ForwardCtx {
        device,
        view_proj,
        draws,
        draw_list,
        lod_fade,
        materials,
        scene_views,
        targets,
        programs,
        deferred_gbuf,
        adaptive_depth,
        dense_batch,
        ..
    } = *ctx;
    let PreparedPass {
        unculled,
        multi,
        ref lightmapped,
        ref gbuf_eligible,
        ref customs,
        ref zprepass_customs,
        ref pooled,
        cluster_pass,
        instance_pass,
        ref selected,
        dag_pass,
        ref selected_dag,
        dag_error_px,
        ref graph,
        ref plans,
        ref prepacked,
        prepacked_vb,
        ..
    } = *prep;
    let PassScratch { instances, chunk_runs, prepassed, .. } = scratch;
    let item_mat_id = |it: &Item| ctx.item_mat_id(it);
    let mat_id_of = |run: &[Item]| ctx.mat_id_of(run);
    let uses_uv1 = |it: &Item| ctx.uses_uv1(it);
    let batch_of = |run: &[Item]| prep.batch_of(draws, run);
    let z_span = timers.begin(list, "GPU.ZPrepass");
    if graph.active() && part != Part::Early {
        let pass = cluster_pass.expect("graph pass");
        let span = timers.begin(list, pass.track());
        let depth = if part == Part::Late { view.map(|v| v.pyramid()) } else { None };
        graph.dispatch(list, pass, prepacked_vb, prepacked, depth)?;
        timers.end(list, span);
    }
    let mut prepassed_batches: SmallVec<[(u32, u8); 4]> = SmallVec::new();
    let mut solid_fade_cb = crate::cb::MaterialCb::zeroed();
    solid_fade_cb.color = [1.0; 4];
    let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
    list.set_targets(&[], Some(targets.depth));
    // Even the depth-only instanced vertex program checks the billboard flag.
    list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
    for pass_cutout in [false, true] {
        let mut waiting_z: Option<ZPrepassPool<'_, B>> = None;
        for (k, &(run, _)) in these[..opaque_end].iter().enumerate().skip(start_k) {
            if in_gbuf && !gbuf_eligible[k] {
                continue;
            }
            let (it, r) = (&run[0], draws[run[0].rec].r);
            let is_custom = zprepass_customs.get(k).and_then(Option::as_ref).is_some();
            let fade_val = lod_fade.get(&r.go).copied();
            let is_fading = fade_val.is_some_and(|(f, _)| f < 0.999);
            let is_cutout = is_custom || it.mat.blend_mode == 1 || is_fading;
            if !is_cutout && let Some(c) = &r.instances {
                // Keep cutouts, custom depth, LODs and cluster passes on their original paths.
                if c.octa_grid != 0
                    || (adaptive_depth
                        && c.lod_count == 1
                        && it.shader.is_none()
                        && !graph.contains(k)
                        && u64::from(c.total) * u64::from(r.index_count / 3) >= dense_batch)
                {
                    continue;
                }
            }
            if is_cutout != pass_cutout {
                continue;
            }
            if fade_val.is_some_and(|(f, _)| f <= 0.0) {
                continue;
            }
            let late = part == Part::Late && k < unculled;
            let chunked = r.instances.is_some();
            let batch = batch_of(run);
            if batch.is_some()
                && let Some(c) = r.instances.as_ref()
            {
                let key = (c.batch, c.lod);
                if prepassed_batches.contains(&key) {
                    prepassed[k] = true;
                    continue;
                }
                prepassed_batches.push(key);
            }
            let plan = plans.get(k).filter(|_| !chunked || batch.is_some() || k < unculled);
            if graph.contains(k) {
                if part == Part::Early {
                    continue;
                }
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
                let mesh = &*r.gpu;
                let program = programs.shadow;
                let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                key.depth_mode = DepthMode::TestWrite;
                key.cull = rhi::Cull::Back;
                list.set_pipeline(pipelines.main_pipeline(device, program, &key, 1)?);
                list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
                list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                graph.draw(list, k, prepacked_vb);
                prepassed[k] = true;
                continue;
            }
            let drawn = match (plan, batch) {
                (_, Some((_, _, _, _, split))) => !late || split,
                (None, _) => true,
                (Some(Culling::Plain), _) => !late,
                (Some(Culling::Indirect(_, step, _)), _) => late || *step != Step::Late,
                (Some(Culling::Chunks(c)), _) => c.iter().any(|i| i.is_some() == late),
            };
            if !drawn {
                continue;
            }
            let lightmap = lightmapped[k].as_ref();
            if let Some(zc) = zprepass_customs.get(k).and_then(Option::as_ref) {
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
                list.set_constants(1, bytemuck::bytes_of(&zc.object))?;
                let props = zc.props.as_deref().unwrap_or(&zc.material.props);
                list.set_constants(2, bytemuck::cast_slice(props))?;
                let textures = zc.textures.as_ref().unwrap_or(&zc.material.textures);
                let black = programs.custom_black.as_own::<B>().ok_or("a texture of another renderer")?;
                let (binds, samplers) = custom_binds::<B>(&programs.samplers, black, textures)?;
                list.set_samplers(&samplers)?;
                list.set_resources(&binds)?;
                let mesh = &*r.gpu;
                list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                let n = run.len() as u32;
                let mut indirect = None;
                if batch.is_none()
                    && !chunked
                    && let Some(Culling::Indirect(offset, step, stream)) = plan
                {
                    let view = view.expect("culling on");
                    indirect = Some((view, if late && *step == Step::Both { offset + RECORD } else { *offset }));
                    if *stream {
                        list.set_vertex_buffer(1, view.output(), 0);
                    }
                }
                if batch.is_none() && !chunked && n > 1 && !matches!(plan, Some(Culling::Indirect(_, _, true))) {
                    if let (Some(vb), Some((first, _))) = (prepacked_vb, prepacked.get(k).copied().flatten()) {
                        list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                    } else {
                        instances.clear();
                        instances.extend(run.iter().map(|it| {
                            let rr = draws[it.rec].r;
                            InstanceData::new(&rr.world, Some(&rr.normal))
                        }));
                        list.set_vertex_data(1, bytemuck::cast_slice(instances))?;
                    }
                }
                for p in &zc.material.passes {
                    let mut pkey = p.key;
                    pkey.depth = Some(DEPTH_FORMAT);
                    pkey.reversed_z = true;
                    pkey.color = None;
                    pkey.depth_only_fragment = true;
                    pkey.depth_mode = DepthMode::TestWrite;
                    pkey.depth_bias = 0;
                    pkey.slope_bias_milli = 0;
                    list.set_pipeline(pipelines.main_pipeline(device, &p.program.program, &pkey, targets.samples)?);
                    if let Some((visible, args, vb_off, args_off, _)) = batch {
                        let args_off = args_off + if late { RECORD } else { 0 };
                        list.set_vertex_buffer(1, visible, vb_off);
                        list.draw_indexed_indirect(args, args_off);
                    } else {
                        match plan {
                            None if chunked => {
                                draw_list.chunk_runs(run.iter().map(|x| draws[x.rec].slot as usize), chunk_runs);
                                for &(rec, first, count) in chunk_runs.iter() {
                                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                                    list.set_vertex_buffer(
                                        1,
                                        buffer,
                                        first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                                }
                            }
                            Some(Culling::Chunks(chunks)) => {
                                for (x, ind) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                                    let c = draws[x.rec].r.instances.as_ref().expect("a chunk");
                                    list.set_vertex_buffer(
                                        1,
                                        &c.buffer,
                                        c.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                    );
                                    match (ind, view) {
                                        (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                                        _ => list.draw_indexed(mesh.indices, c.count, 0, 0, 0),
                                    }
                                }
                            }
                            _ => match indirect {
                                Some((view, offset)) => list.draw_indexed_indirect(view.args(), offset),
                                None => list.draw_indexed(r.index_count, n, r.first_index, 0, 0),
                            },
                        }
                    }
                }
                prepassed[k] = true;
                continue;
            }
            if customs.get(k).and_then(Option::as_ref).is_some() || it.mat.blend_mode == 2 {
                continue;
            }
            let cutout = it.mat.blend_mode == 1;
            let mat_key = Arc::as_ptr(it.mat) as usize;
            let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);

            // Skinned meshes: VSSkinned (solid or cutout/fading).
            if let Some(pose) = r.skin.as_ref().filter(|_| lightmap.is_none()) {
                if cutout && !programs.cutouts.contains_key(&mat_key) {
                    continue;
                }
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
                let need_ps = cutout || is_fading;
                let program = if need_ps { programs.shadow_cutout_skinned } else { programs.shadow_skinned };
                let mut key = PipelineKey::with_id(program.id, VertexKind::Skinned, None, Some(DEPTH_FORMAT));
                key.depth_only_fragment = need_ps;
                key.depth_mode = DepthMode::TestWrite;
                key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                if need_ps {
                    let mut o = ObjectCb::zeroed();
                    o.world = cb::mat(&Mat4::IDENTITY);
                    o.tint = if cutout { cb::color(r.tint) } else { [1.0; 4] };
                    if let Some((fade, inv)) = fade_val.filter(|&(f, _)| f < 0.999) {
                        o.lod_fade = [fade, if inv { 1.0 } else { 0.0 }, 0.0, 0.0];
                    }
                    list.set_constants(1, bytemuck::bytes_of(&o))?;
                    if cutout {
                        let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                        list.set_constants(2, bytemuck::bytes_of(cb))?;
                        let albedo =
                            albedo.as_ref().and_then(View::as_own::<B>).map_or(white_view.as_ref(), |v| v.as_ref());
                        list.set_resources(&[Bind::Texture(albedo)])?;
                        list.set_samplers(&[*sampler])?;
                    } else {
                        list.set_constants(2, bytemuck::bytes_of(&solid_fade_cb))?;
                        list.set_resources(&[Bind::Texture(white_view.as_ref())])?;
                        list.set_samplers(&[programs.samplers.linear])?;
                    }
                }
                let (vb, offset) = pose.vertices(mesh);
                list.set_vertex_buffer(0, vb, offset);
                list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
                match plan {
                    Some(Culling::Indirect(offset, step, _)) => {
                        let view = view.expect("culling on");
                        let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                        list.draw_indexed_indirect(view.args(), offset);
                    }
                    _ => list.draw_indexed(r.index_count, 1, r.first_index, 0, 0),
                }
                prepassed[k] = true;
                continue;
            }

            // Cutout material whose albedo samples UV1: draw with VSMeshLM + uv1 stream in slot 1.
            let albedo_on_uv1 = cutout && uses_uv1(it) && (it.mat.uv1_maps & 1) != 0;
            if albedo_on_uv1 {
                if !programs.cutouts.contains_key(&mat_key) {
                    continue;
                }
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
                let mut key = PipelineKey::with_id(
                    programs.shadow_cutout_lm.id,
                    VertexKind::MeshLightmapped,
                    None,
                    Some(DEPTH_FORMAT),
                );
                key.depth_only_fragment = true;
                key.depth_mode = DepthMode::TestWrite;
                key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                list.set_pipeline(pipelines.main_pipeline(device, programs.shadow_cutout_lm, &key, targets.samples)?);
                let mut o = frame::object_cb(
                    false,
                    &r.world,
                    &r.normal,
                    r.tint,
                    fade_val.unwrap_or((1.0, false)),
                    r.receive_shadows,
                    None,
                );
                o.lightmap_st = [1.0, 1.0, 0.0, 0.0];
                if !is_fading {
                    o.lod_fade[0] = 0.0;
                }
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                list.set_constants(2, bytemuck::bytes_of(cb))?;
                let albedo = albedo.as_ref().and_then(View::as_own::<B>).map_or(white_view.as_ref(), |v| v.as_ref());
                list.set_resources(&[Bind::Texture(albedo)])?;
                list.set_samplers(&[*sampler])?;
                let (vb, offset) = match &r.deformed_vertices {
                    Some((b, _)) => (b.as_ref(), 0),
                    None => (&*mesh.vb, mesh.vb_offset()),
                };
                list.set_vertex_buffer(0, vb, offset);
                if let Some(lm) = lightmap {
                    list.set_vertex_buffer(1, &lm.mesh.uv2, lm.mesh.uv2_offset());
                } else {
                    list.set_vertex_buffer(1, mesh.uv1.as_ref().ok_or("uv1 buffer")?, 0);
                }
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                match plan {
                    Some(Culling::Indirect(offset, step, _)) => {
                        let view = view.expect("culling on");
                        let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                        list.draw_indexed_indirect(view.args(), offset);
                    }
                    _ => list.draw_indexed(r.index_count, 1, r.first_index, 0, 0),
                }
                prepassed[k] = true;
                continue;
            }

            // Virtualized geometry (hierarchical cluster LOD DAG): GPU evaluates the screen-error cut once here and
            // the main/G-Buffer pass replays the exact same `dag.ib` + `dag.args` under Equal-Z.
            if let (Some(dp), Some(Some(dag))) = (dag_pass, selected_dag.get(k))
                && !is_cutout
                && matches!(plan, None | Some(Culling::Plain))
            {
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
                let span = timers.begin(list, "GPU.Meshlets.ClusterLod");
                let is_ortho = ctx.vp.proj.m[2][3] == 0.0;
                let vh = targets.target.desc().height;
                let count = dp.cull(
                    list,
                    dag,
                    &r.world,
                    view_proj,
                    ctx.vp.camera_pos,
                    ctx.vp.proj.m[1][1],
                    vh,
                    is_ortho,
                    dag_error_px,
                )?;
                let program = programs.shadow;
                let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                key.depth_mode = DepthMode::TestWrite;
                key.cull = rhi::Cull::Back;
                list.set_pipeline(pipelines.main_pipeline(device, program, &key, 1)?);
                list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
                list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                list.set_vertex_data(1, bytemuck::bytes_of(&InstanceData::new(&r.world, None)))?;
                list.set_index_buffer(&dag.ib, 0, true);
                list.draw_indexed_indirect_multi(&dag.args, 0, count, 20);
                timers.end(list, span);
                prepassed[k] = true;
                continue;
            }

            // Batch visibility is GPU-owned. Use the same indirect record as the colour draw,
            // including the late record when an occlusion pass splits this LOD.
            let pass = if chunked { instance_pass.filter(|_| batch.is_some()) } else { cluster_pass };
            if let (Some(pass), Some(Some(clusters))) = (pass, selected.get(k))
                && !pass.graph()
                && !is_cutout
                && matches!(plan, None | Some(Culling::Plain))
            {
                if let Some(w) = waiting_z.take() {
                    w.draw(list)?;
                }
                let span = timers.begin(list, pass.track());
                let input = match (batch, &r.instances) {
                    (Some((visible, args, _, offset, _)), Some(c)) => meshlets::Input::Batch {
                        visible: visible.as_ref(),
                        args: args.as_ref(),
                        offset: offset + if late { RECORD } else { 0 },
                        total: c.total,
                    },
                    _ => meshlets::Input::Single(&r.world),
                };
                if let Some(count) = pass.draw(list, clusters, &mesh.vb, mesh.first_vertex, input, view_proj)? {
                    let program = programs.shadow;
                    let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                    key.depth_mode = DepthMode::TestWrite;
                    key.cull = rhi::Cull::Back;
                    list.set_pipeline(pipelines.main_pipeline(device, program, &key, 1)?);
                    list.set_constants(1, bytemuck::bytes_of(&ObjectCb::zeroed()))?;
                    list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                    if let Some((visible, _, _, _, _)) = batch {
                        list.set_vertex_buffer(1, visible, 0);
                    } else {
                        list.set_vertex_data(1, bytemuck::bytes_of(&InstanceData::new(&r.world, None)))?;
                    }
                    list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                    list.draw_indexed_indirect_multi(&clusters.args, 0, count, 20);
                }
                timers.end(list, span);
                prepassed[k] = true;
                continue;
            }

            let pool_regular = pooled.get(k).copied().unwrap_or(false)
                && !is_fading
                && matches!(plan, None | Some(Culling::Plain | Culling::Indirect(_, Step::Both, true)));
            let pool_lm = lightmap.is_some()
                && !is_fading
                && multi
                && mesh.page != NO_PAGE
                && matches!(plan, None | Some(Culling::Plain));
            let z_pooled = pool_regular || pool_lm;
            let bindless_id = if pool_regular {
                mat_id_of(run)
            } else if pool_lm {
                item_mat_id(it)
            } else {
                None
            };
            let use_bindless_cutout = cutout
                && !is_fading
                && bindless_id.is_some()
                && programs.shadow_cutout_bindless.is_some()
                && scene_views.materials.is_some();
            if cutout && !use_bindless_cutout && !programs.cutouts.contains_key(&mat_key) {
                continue;
            }
            if cutout && !use_bindless_cutout && !run.iter().all(|x| Arc::ptr_eq(x.mat, it.mat)) {
                continue;
            }
            let need_ps = cutout || is_fading;
            let per_instance_tint = !chunked
                && !(!cutout && is_fading)
                && run.iter().all(|x| x.shader.is_none() && cb::tint_packable(draws[x.rec].r.tint));
            let z_args = if pool_regular {
                match plan {
                    Some(Culling::Indirect(offset, Step::Both, true)) => {
                        Some((view.expect("culling on"), if late { offset + RECORD } else { *offset }))
                    }
                    _ => None,
                }
            } else {
                None
            };
            let z_prepacked = prepacked.get(k).copied().flatten();
            if z_pooled && (z_args.is_some() || (prepacked_vb.is_some() && z_prepacked.is_some())) {
                let page_ptr = Arc::as_ptr(&mesh.vb) as usize;
                let z_key = if !need_ps {
                    ZPoolKey::Solid(it.mat.double_sided, page_ptr)
                } else if use_bindless_cutout {
                    ZPoolKey::BindlessCutout(
                        it.mat.double_sided,
                        materials[&mat_key].sampler,
                        lightmap.is_some(),
                        page_ptr,
                    )
                } else {
                    let tint_bits = if per_instance_tint { 0 } else { r.tint.a.to_bits() };
                    ZPoolKey::MaterialCutout(mat_key, tint_bits, lightmap.is_some(), page_ptr)
                };
                let z_vb = if z_args.is_some() { None } else { prepacked_vb };
                let (first_inst, count_inst) = z_prepacked.unwrap_or((0, 0));
                if let Some(w) = waiting_z.take() {
                    if w.joins(z_key, z_args, z_vb) {
                        waiting_z = Some(w);
                    } else {
                        w.draw(list)?;
                    }
                }
                if let Some(w) = waiting_z.as_mut() {
                    w.add(mesh, first_inst, count_inst, z_args.is_some());
                } else {
                    let program = if !need_ps {
                        programs.shadow
                    } else if use_bindless_cutout {
                        programs.shadow_cutout_bindless.expect("checked")
                    } else {
                        programs.shadow_cutout
                    };
                    let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
                    key.depth_only_fragment = need_ps;
                    key.depth_mode = DepthMode::TestWrite;
                    key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                    list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                    if need_ps {
                        let mut o = ObjectCb::zeroed();
                        o.world = cb::mat(&Mat4::IDENTITY);
                        o.tint = if per_instance_tint || use_bindless_cutout { [1.0; 4] } else { cb::color(r.tint) };
                        if lightmap.is_some() {
                            o.lod_fade[3] = 1.0;
                        }
                        list.set_constants(1, bytemuck::bytes_of(&o))?;
                        if use_bindless_cutout {
                            let (mat_buf, mat_range) = scene_views.materials.expect("checked");
                            let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                            binds[34] = Bind::Buffer(mat_buf, mat_range);
                            list.set_resources(&binds)?;
                            list.set_samplers(&[materials[&mat_key].sampler])?;
                        } else {
                            let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                            list.set_constants(2, bytemuck::bytes_of(cb))?;
                            let albedo =
                                albedo.as_ref().and_then(View::as_own::<B>).map_or(white_view.as_ref(), |v| v.as_ref());
                            list.set_resources(&[Bind::Texture(albedo)])?;
                            list.set_samplers(&[*sampler])?;
                        }
                    }
                    let mut w = ZPrepassPool::new(z_key, mesh, z_args, z_vb);
                    w.add(mesh, first_inst, count_inst, z_args.is_some());
                    waiting_z = Some(w);
                }
                prepassed[k] = true;
                continue;
            }

            if let Some(w) = waiting_z.take() {
                w.draw(list)?;
            }
            let program = if !need_ps {
                programs.shadow
            } else if use_bindless_cutout {
                programs.shadow_cutout_bindless.expect("checked")
            } else {
                programs.shadow_cutout
            };
            let mut key = PipelineKey::with_id(program.id, VertexKind::MeshInstanced, None, Some(DEPTH_FORMAT));
            key.depth_only_fragment = need_ps;
            key.depth_mode = DepthMode::TestWrite;
            key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
            list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
            if need_ps {
                let mut o = ObjectCb::zeroed();
                o.world = cb::mat(&Mat4::IDENTITY);
                o.tint = if !cutout || per_instance_tint || use_bindless_cutout { [1.0; 4] } else { cb::color(r.tint) };
                if let Some((fade, inv)) = fade_val.filter(|&(f, _)| f < 0.999) {
                    o.lod_fade[0] = fade;
                    o.lod_fade[1] = if inv { 1.0 } else { 0.0 };
                }
                if lightmap.is_some() {
                    o.lod_fade[3] = 1.0;
                }
                r.set_impostor(&mut o);
                list.set_constants(1, bytemuck::bytes_of(&o))?;
                if use_bindless_cutout {
                    let (mat_buf, mat_range) = scene_views.materials.expect("checked");
                    let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                    binds[34] = Bind::Buffer(mat_buf, mat_range);
                    list.set_resources(&binds)?;
                    list.set_samplers(&[materials[&mat_key].sampler])?;
                } else if cutout {
                    let (cb, albedo, sampler) = &programs.cutouts[&mat_key];
                    list.set_constants(2, bytemuck::bytes_of(cb))?;
                    let albedo =
                        albedo.as_ref().and_then(View::as_own::<B>).map_or(white_view.as_ref(), |v| v.as_ref());
                    list.set_resources(&[Bind::Texture(albedo)])?;
                    list.set_samplers(&[*sampler])?;
                } else {
                    list.set_constants(2, bytemuck::bytes_of(&solid_fade_cb))?;
                    list.set_resources(&[Bind::Texture(white_view.as_ref())])?;
                    list.set_samplers(&[programs.samplers.linear])?;
                }
            }
            let indirect_pooled = pool_regular && matches!(plan, Some(Culling::Indirect(_, _, _)));
            let (vb, vb_off) = match &r.deformed_vertices {
                Some((b, _)) => (b.as_ref(), 0),
                None => (&*mesh.vb, if indirect_pooled { 0 } else { mesh.vb_offset() }),
            };
            list.set_vertex_buffer(0, vb, vb_off);
            list.set_index_buffer(&mesh.ib, if indirect_pooled { 0 } else { mesh.ib_offset() }, true);
            let index_count = lightmap.map_or(r.index_count, |_| mesh.indices);
            let first_index = if lightmap.is_some() { 0 } else { r.first_index };
            if let Some((visible, args, vb_off, args_off, _)) = batch {
                let args_off = args_off + if late { RECORD } else { 0 };
                list.set_vertex_buffer(1, visible, vb_off);
                list.draw_indexed_indirect(args, args_off);
            } else {
                match plan {
                    None if chunked => {
                        draw_list.chunk_runs(run.iter().map(|x| draws[x.rec].slot as usize), chunk_runs);
                        for &(rec, first, count) in chunk_runs.iter() {
                            let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                            list.set_vertex_buffer(
                                1,
                                buffer,
                                first as u64 * std::mem::size_of::<InstanceData>() as u64,
                            );
                            list.draw_indexed(mesh.indices, count, 0, 0, 0);
                        }
                    }
                    Some(Culling::Chunks(chunks)) => {
                        for (x, indirect) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                            let c = draws[x.rec].r.instances.as_ref().expect("a chunk");
                            list.set_vertex_buffer(
                                1,
                                &c.buffer,
                                c.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                            );
                            match (indirect, view) {
                                (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                                _ => list.draw_indexed(mesh.indices, c.count, 0, 0, 0),
                            }
                        }
                    }
                    Some(Culling::Indirect(offset, step, stream)) => {
                        let view = view.expect("culling on");
                        if *stream {
                            list.set_vertex_buffer(1, view.output(), 0);
                        } else if let (Some(vb), Some((first, _))) = (prepacked_vb, z_prepacked) {
                            list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                        } else {
                            instances.clear();
                            instances.extend(run.iter().map(|x| {
                                let rr = draws[x.rec].r;
                                let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                                InstanceData::with_tint(&rr.world, None, tint)
                            }));
                            list.set_vertex_data(1, bytemuck::cast_slice(instances))?;
                        }
                        let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                        list.draw_indexed_indirect(view.args(), offset);
                    }
                    _ => {
                        if let (Some(vb), Some((first, _))) = (prepacked_vb, z_prepacked) {
                            list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                        } else {
                            instances.clear();
                            if use_bindless_cutout {
                                instances.extend(run.iter().map(|x| {
                                    let rr = draws[x.rec].r;
                                    let mid = item_mat_id(x).unwrap_or(0);
                                    let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                                    InstanceData::with_material_tint(&rr.world, None, mid, tint)
                                }));
                            } else {
                                instances.extend(run.iter().map(|x| {
                                    let rr = draws[x.rec].r;
                                    let tint = if per_instance_tint { rr.tint } else { Color::WHITE };
                                    InstanceData::with_tint(&rr.world, None, tint)
                                }));
                            }
                            list.set_vertex_data(1, bytemuck::cast_slice(instances))?;
                        }
                        list.draw_indexed(index_count, run.len() as u32, first_index, 0, 0);
                    }
                }
            }
            prepassed[k] = true;
        }
        if let Some(w) = waiting_z.take() {
            w.draw(list)?;
        }
    }
    timers.end(list, z_span);
    if in_gbuf {
        set_gbuf_targets::<B>(list, deferred_gbuf.expect("gbuf"), targets.depth);
    } else {
        set_main_targets::<B>(list, targets);
    }
    Ok(())
}
