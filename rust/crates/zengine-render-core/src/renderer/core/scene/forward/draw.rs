//! Main forward / G-Buffer draw loop, WebGPU render-bundle fast-path, pooled multi-draw batching,
//! custom-shader passes, and camera-event dispatch.

use super::super::super::occlusion::ViewCulling;
use super::super::super::timers::Timers;
use super::super::super::*;
use super::super::items::{Culling, Part, PoolKey, PooledLmRuns, PooledRuns};
use super::super::resources::{MESH_SRVS, NO_PAGE, OwnMesh, custom_binds};
use super::prep::PreparedPass;
use super::prepass::run_depth_prepass;
use super::{ForwardCmds, ForwardCtx, ForwardMut, PassMode, PassScratch, fire_forward_event, set_main_targets};
use crate::cb::InstanceData;
use crate::renderer::frame::{self, Item};
use crate::renderer::occlusion::RECORD;
use crate::rhi;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_runs<B: RenderBackend>(
    ctx: &ForwardCtx<'_, '_, B>,
    state: &mut ForwardMut<'_, B>,
    prep: &PreparedPass<'_, '_, '_, '_, '_, '_, B>,
    scratch: &mut PassScratch,
    list: &mut B::CommandList,
    pipelines: &mut B::PipelineCache,
    timers: &mut Timers<B>,
    capture: &mut Capture,
    cmds: &mut Option<ForwardCmds<'_, B>>,
    part: Part,
    view: Option<&ViewCulling<B>>,
    these: &[(&[Item<'_>], bool)],
    overlay: bool,
    mode: PassMode,
) -> Result<(), String> {
    let ForwardCtx {
        device,
        world,
        draws,
        draw_list,
        lod_fade,
        materials,
        scene_views,
        targets,
        programs,
        deferred_progs,
        overdraw,
        capturing,
        ..
    } = *ctx;
    let PreparedPass {
        unculled,
        multi,
        ref lightmapped,
        ref gbuffer_customs,
        ref gbuf_eligible,
        ref customs,
        ref pooled,
        ref graph,
        ref plans,
        prepass_allowed,
        ref prepacked,
        prepacked_vb,
        ..
    } = *prep;
    let item_mat_id = |it: &Item| ctx.item_mat_id(it);
    let mat_id_of = |run: &[Item]| ctx.mat_id_of(run);
    let batch_of = |run: &[Item]| prep.batch_of(draws, run);
    let in_gbuf = mode == PassMode::GBufferOnly;
    let in_fallback = mode == PassMode::FallbackAndAlpha;
    let counted = *state.stats;
    // The draws come sorted by material: its state is bound when it changes, a mesh's buffers when that does.
    let mut bound_mat: Option<(usize, bool, u8, bool)> = None;
    let mut bound_lm_atlas: Option<usize> = None;
    let mut bound_mesh: Option<u64> = None;
    let opaque_track = if in_gbuf {
        "GPU.GBuffer"
    } else if in_fallback {
        "GPU.ForwardFallback"
    } else {
        "GPU.Opaque"
    };
    let opaque_span = in_gbuf.then(|| timers.begin(list, "GPU.Opaque")).flatten();
    let (mut section, mut started) = (timers.begin(list, opaque_track), std::time::Instant::now());
    let mut blending = false;
    let mut alpha_started = false;
    let mut waiting: Option<PooledRuns<'_, B>> = None;
    let mut waiting_eq = false;
    let mut waiting_lm: Option<PooledLmRuns<'_, B>> = None;
    let mut waiting_lm_eq = false;

    // WebGPU render bundle fast-path for the static opaque slice of `these`.
    let opaque_end =
        these.iter().enumerate().take_while(|&(k, &(_, t))| !t && (part != Part::Early || k < unculled)).count();
    let bundle_eligible = B::SUPPORTS_BUNDLES
        && !overlay
        && !capturing
        && !overdraw
        && !in_gbuf
        && !in_fallback
        && matches!(part, Part::All | Part::Early)
        && opaque_end >= 4
        && these[..opaque_end].iter().enumerate().all(|(k, &(run, _))| {
            let r = draws[run[0].rec].r;
            if r.skin.is_some() || r.deformed_vertices.is_some() || r.instances.is_some() {
                return false;
            }
            if run.iter().any(|it| lod_fade.contains_key(&draws[it.rec].r.go)) {
                return false;
            }
            if let Some(c) = &customs[k]
                && (!c.material.grabs.is_empty() || c.material.feedback.is_some())
            {
                return false;
            }
            true
        });
    let mut recording_bundle: Option<(u64, RendererStats)> = None;
    let mut start_k = 0usize;
    if bundle_eligible {
        use std::hash::{Hash, Hasher};
        let mut h = rustc_hash::FxHasher::default();
        (part as u8).hash(&mut h);
        (targets.main_format as u8).hash(&mut h);
        targets.g_format.map(|f| f as u8).hash(&mut h);
        targets.gi_on.hash(&mut h);
        (targets.draw_mode as u8).hash(&mut h);
        draw_list.structure().hash(&mut h);
        state.db.resolve_epoch().hash(&mut h);
        (state.bundles.frame_cb.as_ref().map(|b| b as *const _ as usize)).hash(&mut h);
        (state.bundles.light_rows.as_ref().map(|b| b as *const _ as usize)).hash(&mut h);
        scene_views.sky.map(|v| v as *const _ as usize).hash(&mut h);
        scene_views.reflections.map(|v| v as *const _ as usize).hash(&mut h);
        scene_views.probes.map(|v| v as *const _ as usize).hash(&mut h);
        scene_views.cascades.map(|v| v as *const _ as usize).hash(&mut h);
        scene_views.local.map(|v| v as *const _ as usize).hash(&mut h);
        scene_views.cells.map(|(b, r)| (b as *const _ as usize, r.offset, r.size)).hash(&mut h);
        if let Some(v) = view {
            (v.args() as *const _ as usize).hash(&mut h);
            (v.output() as *const _ as usize).hash(&mut h);
        }
        opaque_end.hash(&mut h);
        for (k, &(run, _)) in these[..opaque_end].iter().enumerate() {
            run.len().hash(&mut h);
            for it in run {
                let r = draws[it.rec].r;
                it.rec.hash(&mut h);
                (Arc::as_ptr(it.mat) as usize).hash(&mut h);
                r.gpu.id.hash(&mut h);
                bytemuck::bytes_of(&r.world.m).hash(&mut h);
                bytemuck::bytes_of(&[r.tint.r, r.tint.g, r.tint.b, r.tint.a]).hash(&mut h);
                r.receive_shadows.hash(&mut h);
            }
            if let Some(lm) = &lightmapped[k] {
                (lm.atlas.as_own::<B>().map(|v| v as *const _ as usize)).hash(&mut h);
                lm.mesh.mesh.id.hash(&mut h);
                bytemuck::bytes_of(&lm.scale_offset).hash(&mut h);
            }
        }
        let key = h.finish();
        if let Some((bundle, dc, objs, tris)) = state.bundles.get(key) {
            list.execute_bundle(bundle);
            state.stats.draw_calls += dc;
            state.stats.objects += objs;
            state.stats.triangles += tris;
            start_k = opaque_end;
            if opaque_end < these.len()
                && let (Some(fb), Some(lb)) = (&state.bundles.frame_cb, &state.bundles.light_rows)
            {
                list.set_constant_buffer(0, fb, 0);
                list.set_constant_buffer(7, lb, 0);
            }
        } else if state.bundles.last_miss_key == key {
            state.bundles.last_miss_key = 0;
            let mut color_formats: SmallVec<[Format; 4]> = SmallVec::new();
            color_formats.push(targets.main_format);
            if let Some(g) = targets.gbuffer {
                color_formats.push(g.desc().format);
                if let Some([indirect, diffuse]) = targets.gi_targets {
                    color_formats.push(indirect.desc().format);
                    color_formats.push(diffuse.desc().format);
                }
            }
            list.begin_bundle(&color_formats, Some(DEPTH_FORMAT))?;
            if let (Some(fb), Some(lb)) = (&state.bundles.frame_cb, &state.bundles.light_rows) {
                list.set_constant_buffer(0, fb, 0);
                list.set_constant_buffer(7, lb, 0);
            }
            recording_bundle = Some((key, *state.stats));
        } else {
            state.bundles.last_miss_key = key;
        }
    }

    // Depth prepass: solid opaque geometry first (PS=None) to Early-Z cull alpha-cutout foliage and dithered LOD
    // fades drawn second, so overlapping surfaces shade each visible pixel once with Equal-Z + [earlydepthstencil].

    // Depth prepass: solid opaque geometry first (PS=None) to Early-Z cull alpha-cutout foliage and dithered LOD
    // fades drawn second, so overlapping surfaces shade each visible pixel once with Equal-Z + [earlydepthstencil].
    if prepass_allowed && !overlay && !in_fallback && opaque_end > start_k {
        run_depth_prepass(
            ctx, prep, scratch, list, pipelines, timers, part, view, these, opaque_end, start_k, in_gbuf,
        )?;
    }

    let mut drawn_batches: SmallVec<[(u32, u8); 4]> = SmallVec::new();
    for (k, &(run, transparent_pass)) in these.iter().enumerate().skip(start_k) {
        if in_gbuf && (transparent_pass || !gbuf_eligible[k]) {
            if transparent_pass {
                break;
            }
            continue;
        }
        if in_fallback && !transparent_pass && gbuf_eligible[k] {
            continue;
        }
        let eq = if in_fallback && !transparent_pass { false } else { scratch.prepassed[k] };
        if (transparent_pass || k >= unculled) && part == Part::Early {
            break;
        }
        if transparent_pass {
            if let Some(w) = waiting.take() {
                w.draw(list)?;
            }
            if let Some(w) = waiting_lm.take() {
                w.draw(list)?;
            }
            if let Some((key, before)) = recording_bundle.take() {
                let bundle = list.finish_bundle()?;
                list.execute_bundle(&bundle);
                state.bundles.insert(
                    key,
                    bundle,
                    state.stats.draw_calls - before.draw_calls,
                    state.stats.objects - before.objects,
                    state.stats.triangles - before.triangles,
                );
                (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
                if let (Some(fb), Some(lb)) = (&state.bundles.frame_cb, &state.bundles.light_rows) {
                    list.set_constant_buffer(0, fb, 0);
                    list.set_constant_buffer(7, lb, 0);
                }
            }
        }
        if transparent_pass && !blending {
            if !overlay && !alpha_started {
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
        if capture.capturing {
            // Frame debugger only: every object is a run of its own while capturing.
            let r = draws[run[0].rec].r;
            let name = world.name_of(r.go);
            let fading = lod_fade.get(&r.go).is_some_and(|f| f.0 < 0.999);
            let shader = run[0].shader.as_deref();
            let skinned = r.skin.is_some();
            let mat_ptr = Arc::as_ptr(run[0].mat) as usize;
            let mesh_ptr = Arc::as_ptr(&r.gpu.vb) as usize;
            let break_reason = if k == 0 {
                "First draw"
            } else if transparent_pass && !blending {
                "Transparent pass"
            } else if skinned {
                "Skinned mesh"
            } else if shader.is_some() {
                "Custom shader"
            } else if bound_mat.is_some_and(|(m, _, _, _)| m != mat_ptr) {
                "Material changed"
            } else if bound_mesh.is_some_and(|m| m != mesh_ptr as u64) {
                "Mesh changed"
            } else {
                "Batch break"
            };
            let mut texs = Vec::new();
            if !run[0].mat.albedo_map.is_empty() {
                texs.push(format!("Albedo: {}", run[0].mat.albedo_map));
            }
            if !run[0].mat.normal_map.is_empty() {
                texs.push(format!("Normal: {}", run[0].mat.normal_map));
            }
            let kw = if skinned {
                "SKINNED"
            } else if lightmapped[k].is_some() {
                "LIGHTMAP_ON"
            } else {
                ""
            };
            let ev = frame::object_event(
                name,
                &r.mesh,
                r.index_count,
                run[0].mat,
                shader,
                skinned,
                fading,
                transparent_pass,
                overlay,
                overdraw,
                targets.draw_mode,
            )
            .with_details(
                run.len() as i32,
                kw.to_owned(),
                break_reason.to_owned(),
                texs,
                format!("{:?}", targets.main_format),
            );
            if !capture.record(|| ev) {
                continue;
            }
        }
        // The second part of a split pass: what the culling lets through, then what it does not touch.
        let late = if in_fallback && !transparent_pass {
            false
        } else {
            part == Part::Late && !transparent_pass && k < unculled
        };
        let chunked = draws[run[0].rec].r.instances.is_some();
        let batch = batch_of(run).filter(|_| !overlay);
        // Chunks after a shader that ends the culling are drawn as without it.
        let plan = if in_fallback && !transparent_pass {
            None
        } else {
            plans.get(k).filter(|_| !overlay && (!chunked || batch.is_some() || k < unculled))
        };
        let custom = if in_gbuf {
            gbuffer_customs.get(k).and_then(Option::as_ref).filter(|_| !overlay)
        } else {
            customs.get(k).and_then(Option::as_ref).filter(|_| !overlay)
        };
        let graphed = graph.contains(k);
        let (it, instanced) = (&run[0], run.len() > 1 || chunked || graphed);
        let d = &draws[it.rec];
        let lightmap = if overlay { None } else { lightmapped[k].as_ref() };
        let r = d.r;
        let tris = (r.index_count / 3) as i32;
        let mesh: &OwnMesh<B> = lightmap.map_or(&*r.gpu, |lm| &lm.mesh.mesh);
        // A custom shader's passes are draws of their own.
        let passes = custom.map_or(1, |c| c.material.passes.len() as i32);
        // The statistics count a run once (opaque ones before the culling decides).
        if !late && plan.is_some() {
            let counts = run.iter().map(|it| draws[it.rec].r.instances.as_ref().map_or(1, |c| c.count as i32));
            let (calls, objects) = if batch.is_some() {
                (1, counts.sum())
            } else if chunked {
                (run.len() as i32, counts.sum())
            } else {
                (1, run.len() as i32)
            };
            state.stats.draw_calls += calls * passes;
            state.stats.objects += objects;
            state.stats.triangles += tris * objects * passes;
            state.stats.vertices += r.index_count as i32 * objects * passes;
            let mat_ptr = Arc::as_ptr(it.mat) as usize;
            if bound_mat.is_none_or(|(m, _, _, _)| m != mat_ptr) {
                state.stats.set_pass_calls += passes;
            }
            if r.skin.is_some() {
                state.stats.skinned_draws += calls;
            } else if instanced || objects > 1 {
                state.stats.instanced_draws += calls;
            } else {
                state.stats.static_draws += calls;
            }
        }
        let drawn = match (plan, batch) {
            (_, Some((_, _, _, _, split))) => !late || split,
            (None, _) => true,
            (Some(Culling::Plain), _) => !late,
            (Some(Culling::Indirect(_, step, _)), _) => late || *step != Step::Late,
            (Some(Culling::Chunks(c)), _) => c.iter().any(|i| i.is_some() == late),
        };
        let drawn = if graphed { part != Part::Early } else { drawn };
        if !drawn {
            continue;
        }
        // A pooled run joins the ones waiting when it shares their state; else they are drawn first.
        let pool = !overlay
            && !graphed
            && pooled.get(k).copied().unwrap_or(false)
            && matches!(plan, None | Some(Culling::Plain | Culling::Indirect(_, Step::Both, true)));
        // Built-in instanced runs carry packable per-instance tint in `InstanceData` so distinct tints merge.
        let per_instance_tint = (instanced || pool)
            && custom.is_none()
            && lightmap.is_none()
            && !chunked
            && run.iter().all(|it| it.shader.is_none() && cb::tint_packable(draws[it.rec].r.tint));
        let pool_tint = if (pool || graphed) && per_instance_tint { Color::WHITE } else { r.tint };
        let pool_object = frame::object_cb(true, &r.world, &r.normal, pool_tint, (1.0, false), r.receive_shadows, None);
        let pool_args = match plan {
            Some(Culling::Indirect(offset, Step::Both, true)) => {
                Some((view.expect("culling on"), if late { offset + RECORD } else { *offset }))
            }
            _ => None,
        };
        let mat_key = Arc::as_ptr(it.mat) as usize;
        let bindless_id = if pool || (graphed && pooled[k]) { mat_id_of(run) } else { None };
        let pool_key = match bindless_id {
            Some(_) => PoolKey::Bindless(
                it.mat.double_sided,
                it.mat.blend_mode == 1,
                materials[&mat_key].sampler,
                Arc::as_ptr(&mesh.vb) as usize,
            ),
            None => PoolKey::Material(mat_key, Arc::as_ptr(&mesh.vb) as usize),
        };
        // Lightmapped instanced MDI: neighbouring lightmapped opaque built-in draws on the same lightmap pool page
        // share one `VSMeshLMInst` multi-draw (bindless on D3D12/Vulkan, per-material + atlas on WebGPU/WebGL 2).
        let lm_pooled = lightmap
            .filter(|lm| {
                multi
                    && !overlay
                    && !transparent_pass
                    && custom.is_none()
                    && !lod_fade.contains_key(&r.go)
                    && matches!(plan, None | Some(Culling::Plain))
                    && lm.mesh.mesh.page != NO_PAGE
            })
            .and_then(|lm| {
                if let (Some(prog), Some(mid), Some(aid)) = (
                    if in_gbuf {
                        deferred_progs.and_then(|dp| {
                            if eq {
                                dp.lm_bindless_eq.as_ref().or(dp.lm_bindless.as_ref())
                            } else {
                                dp.lm_bindless.as_ref()
                            }
                        })
                    } else if eq {
                        programs.lm_bindless_eq
                    } else {
                        programs.lm_bindless
                    },
                    item_mat_id(it),
                    lm.atlas.as_own::<B>().and_then(|v| device.bindless_index(v)),
                ) {
                    Some((lm, prog, true, mid, aid))
                } else if B::SUPPORTS_BUNDLES {
                    (if in_gbuf {
                        deferred_progs.and_then(|dp| {
                            if eq { dp.lm_inst_eq.as_ref().or(dp.lm_inst.as_ref()) } else { dp.lm_inst.as_ref() }
                        })
                    } else if eq {
                        programs.lm_inst_eq
                    } else {
                        programs.lm_inst
                    })
                    .map(|prog| (lm, prog, false, 0, 0))
                } else {
                    None
                }
            });
        if let Some((lm, program, is_bindless, mid, aid)) = lm_pooled {
            if let Some(w) = waiting.take() {
                w.draw(list)?;
                bound_mesh = None;
            }
            let lm_object = frame::object_cb(
                true,
                &r.world,
                &r.normal,
                r.tint,
                (1.0, false),
                r.receive_shadows,
                Some([1.0, 1.0, 0.0, 0.0]),
            );
            let atlas_view = lm.atlas.as_own::<B>().ok_or("a texture of another renderer")?;
            let lm_key = if is_bindless {
                PoolKey::Bindless(
                    it.mat.double_sided,
                    it.mat.blend_mode == 1,
                    materials[&mat_key].sampler,
                    Arc::as_ptr(&lm.mesh.mesh.vb) as usize,
                )
            } else {
                PoolKey::MaterialLm(mat_key, atlas_view as *const _ as usize, Arc::as_ptr(&lm.mesh.mesh.vb) as usize)
            };
            if let Some(w) = waiting_lm.take() {
                if waiting_lm_eq == eq && w.joins(lm_key, &lm_object) {
                    waiting_lm = Some(w);
                } else {
                    w.draw(list)?;
                    bound_mesh = None;
                }
            }
            if let Some(w) = waiting_lm.as_mut() {
                w.add(&lm.mesh, r, mid, aid, lm.scale_offset);
            } else {
                let mut key = PipelineKey::with_id(
                    program.id,
                    VertexKind::MeshLightmappedInstanced,
                    if in_gbuf { None } else { Some(targets.main_format) },
                    Some(DEPTH_FORMAT),
                );
                if in_gbuf {
                    key.deferred_gbuffer = true;
                    key.reversed_z = true;
                } else {
                    (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
                }
                key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
                if eq {
                    key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                }
                key.wireframe = targets.draw_mode == DrawMode::Wireframe;
                key.alpha_to_coverage = targets.samples > 1;
                list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
                let mb = &materials[&mat_key];
                let [clamped, compare, point] =
                    [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
                list.set_samplers(&[mb.sampler, compare, point, clamped])?;
                let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
                if !is_bindless {
                    list.set_constants(2, bytemuck::bytes_of(&mb.cb))?;
                    let white_view = programs.white.as_own::<B>().ok_or("a texture of another renderer")?;
                    for reg in [0, 16, 17, 19] {
                        binds[reg] = Bind::Texture(white_view);
                    }
                    for (reg, v) in &mb.views {
                        binds[*reg] = Bind::Texture(v.as_own::<B>().ok_or("a texture of another renderer")?);
                    }
                    binds[24] = Bind::Texture(atlas_view);
                }
                scene_views.bind(&mut binds);
                list.set_resources(&binds)?;
                list.set_constants(1, bytemuck::bytes_of(&lm_object))?;
                (bound_mat, bound_lm_atlas) = (None, None);
                let mut w = PooledLmRuns::new(lm_key, lm_object, &lm.mesh);
                w.add(&lm.mesh, r, mid, aid, lm.scale_offset);
                waiting_lm = Some(w);
                waiting_lm_eq = eq;
                bound_mesh = None;
            }
            if plan.is_none() {
                state.stats.draw_calls += 1;
                state.stats.objects += 1;
                state.stats.triangles += tris;
            }
            continue;
        }
        if let Some(w) = waiting_lm.take() {
            w.draw(list)?;
            bound_mesh = None;
        }
        let run_prepacked =
            if !overlay && !in_fallback && pool_args.is_none() { prepacked.get(k).copied().flatten() } else { None };
        let pool_prepacked_vb = if run_prepacked.is_some() { prepacked_vb } else { None };
        if let Some(w) = waiting.take() {
            if pool && waiting_eq == eq && w.joins(pool_key, &pool_object, pool_args, pool_prepacked_vb) {
                waiting = Some(w);
            } else {
                w.draw(list)?;
                bound_mesh = None;
            }
        }
        if let Some(w) = waiting.as_mut() {
            let is_bindless = bindless_id.is_some();
            if let Some((first, count)) = run_prepacked.filter(|_| pool_prepacked_vb.is_some()) {
                w.add_prepacked(mesh, first, count, is_bindless);
            } else {
                w.add(
                    mesh,
                    run.iter().map(|it| (draws[it.rec].r, if is_bindless { item_mat_id(it) } else { None })),
                    is_bindless,
                    pool_args.is_some(),
                    per_instance_tint,
                );
            }
            if plan.is_none() {
                state.stats.draw_calls += 1;
                state.stats.objects += run.len() as i32;
                state.stats.triangles += tris * run.len() as i32;
            }
            continue;
        }
        if let Some(c) = custom {
            if batch.is_some()
                && let Some(ir) = r.instances.as_ref()
            {
                let key = (ir.batch, ir.lod);
                if drawn_batches.contains(&key) {
                    continue;
                }
                drawn_batches.push(key);
            }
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
            if let Some(feedback) = &c.material.feedback {
                super::super::super::virtual_textures::bind_feedback::<B>(list, feedback)?;
            }
            // A skinned renderer's own vertices (blend shapes, deformer), joints and weights, bone palette.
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
            if batch.is_none() && !chunked && instanced && !matches!(plan, Some(Culling::Indirect(_, _, true))) {
                if let (Some(vb), Some((first, _))) = (prepacked_vb, run_prepacked) {
                    list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                } else {
                    scratch.instances.clear();
                    scratch.instances.extend(run.iter().map(|it| {
                        let r = draws[it.rec].r;
                        InstanceData::new(&r.world, Some(&r.normal))
                    }));
                    list.set_vertex_data(1, bytemuck::cast_slice(&scratch.instances))?;
                }
            }
            for (pass_idx, p) in c.material.passes.iter().enumerate() {
                // The view so far is copied before this pass (named grabs: for the first object only).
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
                if eq {
                    let mut pkey = p.key;
                    pkey.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                    list.set_pipeline(pipelines.main_pipeline(device, &p.program.program, &pkey, targets.samples)?);
                } else {
                    list.set_pipeline(pipelines.main_pipeline(device, &p.program.program, &p.key, targets.samples)?);
                }
                list.set_stencil_reference(p.stencil);
                if let Some((visible, args, vb_off, args_off, _)) = batch {
                    let args_off = args_off + if late { RECORD } else { 0 };
                    list.set_vertex_buffer(1, visible, vb_off);
                    list.draw_indexed_indirect(args, args_off);
                } else {
                    match plan {
                        None if chunked => {
                            draw_list
                                .chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut scratch.chunk_runs);
                            for &(rec, first, count) in &scratch.chunk_runs {
                                let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                                list.set_vertex_buffer(
                                    1,
                                    buffer,
                                    first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                );
                                list.draw_indexed(mesh.indices, count, 0, 0, 0);
                                if pass_idx == 0 {
                                    state.stats.draw_calls += passes;
                                    state.stats.objects += count as i32;
                                    state.stats.triangles += tris * count as i32 * passes;
                                }
                            }
                        }
                        Some(Culling::Chunks(chunks)) => {
                            for (it, ind) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                                let ir = draws[it.rec].r.instances.as_ref().expect("a chunk");
                                list.set_vertex_buffer(
                                    1,
                                    &ir.buffer,
                                    ir.first as u64 * std::mem::size_of::<InstanceData>() as u64,
                                );
                                match (ind, view) {
                                    (Some(offset), Some(view)) => list.draw_indexed_indirect(view.args(), *offset),
                                    _ => list.draw_indexed(mesh.indices, ir.count, 0, 0, 0),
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
            if plan.is_none() {
                if batch.is_some() {
                    let ir = r.instances.as_ref().expect("chunk");
                    let count: i32 = if ir.lod == 0 {
                        run.iter().filter_map(|it| draws[it.rec].r.instances.as_ref()).map(|c| c.count as i32).sum()
                    } else {
                        0
                    };
                    state.stats.draw_calls += passes;
                    state.stats.objects += count;
                    state.stats.triangles += tris * count * passes;
                } else if !chunked {
                    state.stats.draw_calls += passes;
                    state.stats.objects += n as i32;
                    state.stats.triangles += tris * n as i32 * passes;
                }
            }
            (bound_mat, bound_lm_atlas, bound_mesh) = (None, None, None);
            continue;
        }
        if bindless_id.is_some() {
            let program = if in_gbuf {
                deferred_progs
                    .and_then(|dp| {
                        if eq {
                            dp.inst_bindless_eq.as_ref().or(dp.inst_bindless.as_ref())
                        } else {
                            dp.inst_bindless.as_ref()
                        }
                    })
                    .expect("deferred bindless program")
            } else if eq {
                programs.inst_bindless_eq.expect("bindless eq program")
            } else {
                programs.inst_bindless.expect("bindless program")
            };
            let mut key = PipelineKey::with_id(
                program.id,
                VertexKind::MeshInstanced,
                if in_gbuf { None } else { Some(targets.main_format) },
                Some(DEPTH_FORMAT),
            );
            if in_gbuf {
                key.deferred_gbuffer = true;
                key.reversed_z = true;
            } else {
                (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
            }
            key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
            if eq {
                key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
            }
            key.alpha_to_coverage = !in_gbuf && targets.samples > 1;
            key.wireframe = targets.draw_mode == DrawMode::Wireframe;
            list.set_pipeline(pipelines.main_pipeline(device, program, &key, targets.samples)?);
            let mb = &materials[&mat_key];
            let [clamped, compare, point] =
                [programs.samplers.clamped, programs.samplers.compare, programs.samplers.point];
            list.set_samplers(&[mb.sampler, compare, point, clamped])?;
            let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
            scene_views.bind(&mut binds);
            list.set_resources(&binds)?;
            list.set_constants(1, bytemuck::bytes_of(&pool_object))?;
            (bound_mat, bound_lm_atlas) = (None, None);
            if graphed {
                list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                graph.draw(list, k, prepacked_vb);
                bound_mesh = None;
                if plan.is_none() {
                    state.stats.draw_calls += 1;
                    state.stats.objects += run.len() as i32;
                    state.stats.triangles += tris * run.len() as i32;
                }
                continue;
            }
            let mut w = PooledRuns::new(pool_key, pool_object, mesh, pool_args, pool_prepacked_vb);
            if let Some((first, count)) = run_prepacked.filter(|_| pool_prepacked_vb.is_some()) {
                w.add_prepacked(mesh, first, count, true);
            } else {
                w.add(
                    mesh,
                    run.iter().map(|it| (draws[it.rec].r, item_mat_id(it))),
                    true,
                    pool_args.is_some(),
                    per_instance_tint,
                );
            }
            waiting = Some(w);
            waiting_eq = eq;
            bound_mesh = None;
            if plan.is_none() {
                state.stats.draw_calls += 1;
                state.stats.objects += run.len() as i32;
                state.stats.triangles += tris * run.len() as i32;
            }
            continue;
        }
        // Between single and instanced draws of one material only the pipeline changes; a lightmapped draw
        // rebinds only when its material or lightmap atlas changes.
        let lm_atlas_ptr = lightmap.and_then(|lm| lm.atlas.as_own::<B>().map(|v| v as *const _ as usize));
        let rebind = bound_mat.is_none_or(|(m, t, _, _)| (m, t) != (mat_key, transparent_pass))
            || bound_lm_atlas != lm_atlas_ptr;
        let pose = r.skin.as_ref().filter(|_| lightmap.is_none());
        let use_uv1 = lightmap.is_none()
            && pose.is_none()
            && mesh.uv1.is_some()
            && (it.mat.uv1_maps != 0 || it.mat.style.is_some_and(|s| s.flow_uv1));
        let kind = if lightmap.is_some() || use_uv1 {
            2
        } else if pose.is_some() {
            3
        } else {
            instanced as u8
        };
        if bound_mat != Some((mat_key, transparent_pass, kind, eq)) {
            bound_mat = Some((mat_key, transparent_pass, kind, eq));
            let (program, vertex) = if in_gbuf {
                let dp = deferred_progs.expect("deferred progs");
                match kind {
                    3 => (
                        if eq { dp.skinned_eq.as_ref().unwrap_or(&dp.skinned) } else { &dp.skinned },
                        VertexKind::Skinned,
                    ),
                    2 => (if eq { dp.lm_eq.as_ref().unwrap_or(&dp.lm) } else { &dp.lm }, VertexKind::MeshLightmapped),
                    1 => {
                        (if eq { dp.inst_eq.as_ref().unwrap_or(&dp.inst) } else { &dp.inst }, VertexKind::MeshInstanced)
                    }
                    _ => (if eq { dp.single_eq.as_ref().unwrap_or(&dp.single) } else { &dp.single }, VertexKind::Mesh),
                }
            } else {
                match kind {
                    3 => (if eq { programs.skinned_eq } else { programs.skinned }, VertexKind::Skinned),
                    2 => (if eq { programs.lit_eq } else { programs.lit }, VertexKind::MeshLightmapped),
                    1 => (if eq { programs.inst_eq } else { programs.inst }, VertexKind::MeshInstanced),
                    _ => (if eq { programs.single_eq } else { programs.single }, VertexKind::Mesh),
                }
            };
            let mut key = PipelineKey::with_id(
                program.id,
                vertex,
                if in_gbuf { None } else { Some(targets.main_format) },
                Some(DEPTH_FORMAT),
            );
            if in_gbuf {
                key.deferred_gbuffer = true;
                key.reversed_z = true;
            } else {
                (key.gbuffer, key.gbuffer_gi) = (targets.g_format, targets.gi_on);
            }
            key.cull = if it.mat.double_sided { rhi::Cull::None } else { rhi::Cull::Back };
            if overdraw {
                key.blend = Blend::Additive;
                key.depth_mode = DepthMode::Off;
                key.cull = rhi::Cull::None;
            } else if overlay {
                key.wireframe = true;
                key.depth_mode = DepthMode::Test;
                key.depth_bias = -200;
                key.slope_bias_milli = -1000;
            } else {
                if transparent_pass {
                    key.blend = Blend::Alpha;
                    key.depth_mode = DepthMode::Test; // depth test, no depth write
                } else if eq {
                    key.depth_mode = DepthMode::Compare(rhi::Compare::Equal, false);
                }
                key.alpha_to_coverage = !in_gbuf && !transparent_pass && targets.samples > 1;
                key.wireframe = targets.draw_mode == DrawMode::Wireframe;
            }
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
        let (fade, invert) =
            if instanced { (1.0, false) } else { lod_fade.get(&r.go).copied().unwrap_or((1.0, false)) };
        let st = lightmap.map(|lm| lm.scale_offset);
        let obj_tint = if per_instance_tint { Color::WHITE } else { r.tint };
        let mut o = frame::object_cb(instanced, &r.world, &r.normal, obj_tint, (fade, invert), r.receive_shadows, st);
        if use_uv1 {
            o.lightmap_st = [1.0, 1.0, 0.0, 0.0];
        }
        r.set_impostor(&mut o);
        list.set_constants(1, bytemuck::bytes_of(&o))?;
        if pool {
            // The first of pooled runs: its state is bound, its draw waits for the next runs.
            let mut w = PooledRuns::new(pool_key, pool_object, mesh, pool_args, pool_prepacked_vb);
            if let Some((first, count)) = run_prepacked.filter(|_| pool_prepacked_vb.is_some()) {
                w.add_prepacked(mesh, first, count, false);
            } else {
                w.add(
                    mesh,
                    run.iter().map(|it| (draws[it.rec].r, None)),
                    false,
                    pool_args.is_some(),
                    per_instance_tint,
                );
            }
            waiting = Some(w);
            waiting_eq = eq;
            bound_mesh = None;
            if plan.is_none() {
                state.stats.draw_calls += 1;
                state.stats.objects += run.len() as i32;
                state.stats.triangles += tris * run.len() as i32;
            }
            continue;
        }
        // Morphed vertices are the renderer's own: the next draw binds the mesh's again.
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
            // Vertices skinned into world space: the bone palette and the joints and weights.
            list.set_vertex_buffer(1, mesh.skin.as_ref().ok_or("a skinned mesh without skin data")?, 0);
            list.set_constants(4, bytemuck::cast_slice(&pose.palette))?;
        }
        if graphed {
            graph.draw(list, k, prepacked_vb);
            if plan.is_none() {
                let count =
                    r.instances.as_ref().map_or(run.len() as i32, |c| if c.lod == 0 { c.total as i32 } else { 0 });
                state.stats.draw_calls += 1;
                state.stats.objects += count;
                state.stats.triangles += tris * count;
            }
            continue;
        }
        if let Some(Some(dag)) = prep.selected_dag.get(k)
            && !overlay
            && !transparent_pass
        {
            list.set_index_buffer(&dag.ib, 0, true);
            bound_mesh = None;
            list.draw_indexed_indirect_multi(&dag.args, 0, dag.count, 20);
            if plan.is_none() {
                state.stats.draw_calls += 1;
                state.stats.objects += 1;
                state.stats.triangles += dag.lod0_triangles as i32;
            }
            continue;
        }
        if let Some((visible, args, vb_off, args_off, _)) = batch {
            let args_off = args_off + if late { RECORD } else { 0 };
            list.set_vertex_buffer(1, visible, vb_off);
            list.draw_indexed_indirect(args, args_off);
            if plan.is_none() {
                let c = r.instances.as_ref().expect("chunk");
                let count: i32 = if c.lod == 0 {
                    run.iter().filter_map(|it| draws[it.rec].r.instances.as_ref()).map(|c| c.count as i32).sum()
                } else {
                    0
                };
                state.stats.draw_calls += 1;
                state.stats.objects += count;
                state.stats.triangles += tris * count;
            }
            continue;
        }
        match plan {
            None if chunked => {
                // Instance chunks: the runs of their batch's buffer.
                draw_list.chunk_runs(run.iter().map(|it| draws[it.rec].slot as usize), &mut scratch.chunk_runs);
                for &(rec, first, count) in &scratch.chunk_runs {
                    let buffer = &draw_list[rec].instances.as_ref().expect("chunk").buffer;
                    list.set_vertex_buffer(1, buffer, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                    list.draw_indexed(mesh.indices, count, 0, 0, 0);
                    state.stats.draw_calls += 1;
                    state.stats.objects += count as i32;
                    state.stats.triangles += tris * count as i32;
                }
            }
            Some(Culling::Chunks(chunks)) => {
                // Each chunk on its own: plainly when seen lately, else as the culling decides.
                for (it, indirect) in run.iter().zip(chunks).filter(|c| c.1.is_some() == late) {
                    let c = draws[it.rec].r.instances.as_ref().expect("a chunk");
                    list.set_vertex_buffer(1, &c.buffer, c.first as u64 * std::mem::size_of::<InstanceData>() as u64);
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
                }
                let offset = if late && *step == Step::Both { offset + RECORD } else { *offset };
                list.draw_indexed_indirect(view.args(), offset);
            }
            _ => {
                if instanced {
                    if let (Some(vb), Some((first, _))) = (prepacked_vb, run_prepacked) {
                        list.set_vertex_buffer(1, vb, first as u64 * std::mem::size_of::<InstanceData>() as u64);
                    } else {
                        scratch.instances.clear();
                        scratch.instances.extend(run.iter().map(|it| {
                            let r = draws[it.rec].r;
                            let tint = if per_instance_tint { r.tint } else { Color::WHITE };
                            InstanceData::with_tint(&r.world, Some(&r.normal), tint)
                        }));
                        list.set_vertex_data(1, bytemuck::cast_slice(&scratch.instances))?;
                    }
                }
                let n = run.len() as i32;
                list.draw_indexed(lightmap.map_or(r.index_count, |_| mesh.indices), n as u32, r.first_index, 0, 0);
                if plan.is_none() {
                    state.stats.draw_calls += 1;
                    state.stats.objects += n;
                    state.stats.triangles += tris * n;
                }
            }
        }
    }
    if let Some(w) = waiting.take() {
        w.draw(list)?;
    }
    if let Some(w) = waiting_lm.take() {
        w.draw(list)?;
    }
    if let Some((key, before)) = recording_bundle.take() {
        let bundle = list.finish_bundle()?;
        list.execute_bundle(&bundle);
        state.bundles.insert(
            key,
            bundle,
            state.stats.draw_calls - before.draw_calls,
            state.stats.objects - before.objects,
            state.stats.triangles - before.triangles,
        );
        if let (Some(fb), Some(lb)) = (&state.bundles.frame_cb, &state.bundles.light_rows) {
            list.set_constant_buffer(0, fb, 0);
            list.set_constant_buffer(7, lb, 0);
        }
    }
    if !overlay && !in_gbuf && part != Part::Early && !alpha_started {
        fire_forward_event(CameraEvent::AfterForwardOpaque, ctx, state, list, pipelines, capture, cmds)?;
        fire_forward_event(CameraEvent::BeforeForwardAlpha, ctx, state, list, pipelines, capture, cmds)?;
    }
    if !overlay && !in_gbuf && part != Part::Early {
        fire_forward_event(CameraEvent::AfterForwardAlpha, ctx, state, list, pipelines, capture, cmds)?;
    }
    timers.end(list, section);
    timers.end(list, opaque_span);
    cpu_track(if blending { "CPU.Transparent" } else { "CPU.Opaque" }, started);
    if overlay {
        *state.stats = counted;
    }
    Ok(())
}
