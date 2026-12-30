//! Motion vector pass for temporal anti-aliasing / FSR 3.1.

use std::collections::HashMap;

use super::super::custom::{Context as CustomContext, Customs};
use super::super::virtual_textures::VirtualTextures;
use super::super::*;
use super::items::Draw;
use crate::renderer::frame::{self, Item};
use crate::renderer::world::{RenderWorld, World2dKind};
use crate::rhi::Compare;

/// Resources for custom `LightMode = MotionVectors` passes and 2D sprite motion vectors.
pub(super) struct MotionExtras<'a, B: RenderBackend> {
    pub(super) db: &'a mut AssetDatabase,
    pub(super) textures: &'a mut Textures<B>,
    pub(super) shaders: &'a mut ShaderLibrary,
    pub(super) shader_errors: &'a mut HashMap<String, String>,
    pub(super) customs: &'a mut Customs<B>,
    pub(super) samplers: &'a mut super::resources::TextureSamplers<B>,
    pub(super) virtual_textures: &'a mut VirtualTextures<B>,
    pub(super) white: &'a View,
    pub(super) linear: B::Sampler,
    pub(super) point: B::Sampler,
    pub(super) clamped: B::Sampler,
    pub(super) culling_mask: i32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CustomMotionCb {
    vp: [f32; 16],
    prev_vp: [f32; 16],
    prev_world: [f32; 16],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SpriteMotionVertex {
    pos: [f32; 3],
    prev_pos: [f32; 3],
    uv: [f32; 2],
}

type MotionInstance = [[f32; 4]; 6];
type RigidMotionBatches = FastMap<(u64, u32, u32, bool), (usize, Vec<MotionInstance>)>;
type SpriteMotionGroups<B> = FastMap<(usize, bool), (View, <B as RenderBackend>::Sampler, Vec<SpriteMotionVertex>)>;

/// Depth supplies camera motion. Replay meshes whose vertices moved against the final opaque depth,
/// including GPU-culled instance chunks, skinned/morphed/deformed meshes, custom `LightMode = MotionVectors`
/// shaders (for procedural vertex displacement), and moving 2D sprites.
#[allow(clippy::too_many_arguments)]
pub(super) fn motion<B: RenderBackend>(
    list: &mut B::CommandList,
    device: &B::Device,
    pipelines: &mut B::PipelineCache,
    shaders: &super::super::temporal::Programs<B>,
    h: &mut super::super::temporal::History<B>,
    world: &RenderWorld,
    draws: &[Draw<'_, B>],
    opaque: &[Item],
    frame: &FrameCb,
    vp: Mat4,
    depth: &B::View,
    sampled: &B::View,
    sampler: B::Sampler,
    extras: &mut MotionExtras<'_, B>,
) -> Result<crate::cb::PostCb, String> {
    let mut cb = crate::cb::PostCb::zeroed();
    let jittered = Mat4 { m: bytemuck::cast(frame.view_proj) };
    cb.inv_view_proj = crate::cb::mat(&jittered.inverse());
    cb.view_proj = crate::cb::mat(&vp);
    cb.prev_view_proj = crate::cb::mat(&h.prev_vp);
    cb.v[36..38].copy_from_slice(&[h.size[0] as f32, h.size[1] as f32]);
    let mut fs = super::super::post::Fullscreen::<B> { device, pipelines, sampler };
    fs.pass(list, &shaders.camera, &h.motion, Format::Rg16Float, &cb, &[None, None, Some(sampled)])?;
    list.set_targets(&[&h.motion], Some(depth));
    list.set_constants(0, bytemuck::bytes_of(frame))?;
    let mut current = FastMap::with_capacity_and_hasher(h.objects.len(), Default::default());
    let mut data: Vec<[[f32; 4]; 6]> = Vec::new();
    // Batch rigid moving meshes by `(mesh_id, first_index, index_count, double_sided)` into one instanced draw each (G-14.4).
    let mut rigid_batches: RigidMotionBatches = FastMap::default();
    let now_time = frame.time_params[1];
    let prev_time = if h.frame == 0 { now_time } else { h.prev_time };
    let dt = (now_time - prev_time).max(0.0);
    let mut custom_cb_bound = false;
    let instance = |now: &Mat4, last: &Mat4| {
        let a = now.transposed().m;
        let b = last.transposed().m;
        [a[0], a[1], a[2], b[0], b[1], b[2]]
    };
    for item in opaque {
        let draw = &draws[item.rec];
        let r = draw.r;
        let mesh = &r.gpu;
        let id = (r.go, if r.go == 0 { draw.slot } else { 0 });
        let old = h.objects.get(&id).filter(|entry| entry.0 == mesh.id);
        // Custom shaders with an explicit `Tags { "LightMode" = "MotionVectors" }` pass handle their own procedural
        // vertex displacement (wind, waves, etc.) directly.
        if r.instances.is_none()
            && let Some(shader_asset) = item.shader.as_ref().filter(|s| s.motion_vectors().is_some())
        {
            let prev_world = old.map_or(r.world, |(_, w, _, _)| *w);
            current.insert(
                id,
                (
                    mesh.id,
                    r.world,
                    r.skin.as_ref().map(|p| p.palette.clone()),
                    r.skin.as_ref().and_then(|p| p.vertices.clone()).or_else(|| r.deformed_vertices.clone()),
                ),
            );
            let mut cx = CustomContext {
                device,
                db: extras.db,
                shaders: extras.shaders,
                errors: extras.shader_errors,
                textures: extras.textures,
                customs: extras.customs,
                samplers: extras.samplers,
                linear: extras.linear,
                list,
                virtual_textures: extras.virtual_textures,
            };
            if let Some((cp, pkey)) = cx.motion_pass(shader_asset, draw.mat, &r.keywords, r.skin.is_some()) {
                let (mut props, names) = crate::custom::property_values(shader_asset, draw.mat, r.block.as_ref());
                let tex_binds = cx.property_textures(shader_asset, &names, &mut props)?;
                let obj = frame::object_cb(false, &r.world, &r.normal, r.tint, (1.0, false), r.receive_shadows, None);
                let mcb = CustomMotionCb {
                    vp: crate::cb::mat(&vp),
                    prev_vp: crate::cb::mat(&h.prev_vp),
                    prev_world: crate::cb::mat(&prev_world),
                    params: [prev_time, dt, 0.0, 0.0],
                };
                list.set_pipeline(pipelines.get(device, &cp.program, &pkey)?);
                list.set_constants(1, bytemuck::bytes_of(&obj))?;
                if !props.is_empty() {
                    list.set_constants(2, bytemuck::cast_slice(&props))?;
                }
                list.set_constants(3, bytemuck::bytes_of(&mcb))?;
                custom_cb_bound = true;
                if !tex_binds.is_empty() {
                    let mut binds: [OwnBind<'_, B>; super::resources::MESH_SRVS] =
                        [Bind::None; super::resources::MESH_SRVS];
                    let mut samplers = [extras.linear; super::resources::CUSTOM_SAMPLERS];
                    for (reg, view, samp) in &tex_binds {
                        if let Some(v) = view.as_own::<B>()
                            && (*reg as usize) < binds.len()
                        {
                            binds[*reg as usize] = Bind::Texture(v);
                        }
                        if (*reg as usize) < samplers.len() {
                            samplers[*reg as usize] = *samp;
                        }
                    }
                    list.set_samplers(&samplers)?;
                    list.set_resources(&binds)?;
                }
                let vertices = if let Some(p) = &r.skin {
                    p.vertices(mesh)
                } else if let Some((b, _)) = &r.deformed_vertices {
                    (b.as_ref(), 0)
                } else {
                    (&*mesh.vb, mesh.vb_offset())
                };
                list.set_vertex_buffer(0, vertices.0, vertices.1);
                if let Some(p) = &r.skin {
                    list.set_constants(4, bytemuck::cast_slice(&p.palette))?;
                    if let Some(skin_buf) = &mesh.skin {
                        list.set_vertex_buffer(1, skin_buf, 0);
                    }
                }
                list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
                list.draw_indexed(r.index_count, 1, r.first_index, 0, 0);
                continue;
            }
        }
        data.clear();
        let mut deformed_prev: Option<(&B::Buffer, u64)> = None;
        let skin = if let Some(chunk) = &r.instances {
            if let Some(batch) = world.instances.get(chunk.source) {
                // New batches, or the same with this chunk moved since the last frame.
                let moved = h.batch_version != world.instances_version
                    || (batch.stamps.get(chunk.first as usize / zengine_scene::INSTANCE_CHUNK))
                        .is_some_and(|&s| s > h.batch_moved);
                if moved && let Some(last) = h.batches.get(chunk.source).filter(|b| b.len() == batch.matrices.len()) {
                    let range = chunk.first as usize..(chunk.first + chunk.count) as usize;
                    for (a, b) in batch.matrices[range.clone()].iter().zip(&last[range]) {
                        if a != b {
                            data.push(instance(a, b));
                        }
                    }
                }
            }
            None
        } else {
            current.insert(
                id,
                (
                    mesh.id,
                    r.world,
                    r.skin.as_ref().map(|p| p.palette.clone()),
                    r.skin.as_ref().and_then(|p| p.vertices.clone()).or_else(|| r.deformed_vertices.clone()),
                ),
            );
            if let Some(pose) = &r.skin {
                old.and_then(|(_, _, prev_pal, prev_verts)| {
                    let prev_pal = prev_pal.as_ref()?;
                    let same_len = prev_pal.len() == pose.palette.len();
                    let pal_changed = same_len && **prev_pal != *pose.palette;
                    let verts_changed =
                        same_len && prev_verts.as_ref().map_or(0, |d| d.1) != pose.vertices.as_ref().map_or(0, |d| d.1);
                    (pal_changed || verts_changed).then_some((pose, prev_pal, prev_verts.as_ref()))
                })
            } else {
                if let Some((_, previous, _, prev_verts)) = old {
                    let curr_ver = r.deformed_vertices.as_ref().map_or(0, |d| d.1);
                    let prev_ver = prev_verts.as_ref().map_or(0, |d| d.1);
                    let verts_changed = curr_ver != prev_ver;
                    if verts_changed {
                        data.push(instance(&r.world, previous));
                        deformed_prev = Some(match prev_verts {
                            Some((b, _)) => (b.as_ref(), 0),
                            None => (&*mesh.vb, mesh.vb_offset()),
                        });
                    } else if *previous != r.world {
                        if r.deformed_vertices.is_none() {
                            let batch_key = (mesh.id, r.first_index, r.index_count, draw.mat.double_sided);
                            rigid_batches
                                .entry(batch_key)
                                .or_insert_with(|| (item.rec, Vec::new()))
                                .1
                                .push(instance(&r.world, previous));
                            continue;
                        }
                        data.push(instance(&r.world, previous));
                    }
                }
                None
            }
        };
        let mut vertices =
            if let Some((b, _)) = &r.deformed_vertices { (b.as_ref(), 0) } else { (&*mesh.vb, mesh.vb_offset()) };
        let (program, vertex, count) = if let Some((now, old, prev_verts)) = skin {
            vertices = now.vertices(mesh);
            let prev = match prev_verts {
                Some((b, _)) => (b.as_ref(), 0),
                None => (&*mesh.vb, mesh.vb_offset()),
            };
            list.set_constants(4, bytemuck::cast_slice(&now.palette))?;
            list.set_constants(6, bytemuck::cast_slice(old))?;
            list.set_vertex_buffer(1, mesh.skin.as_ref().expect("skinned mesh"), 0);
            list.set_vertex_buffer(2, prev.0, prev.1);
            (&shaders.skin, VertexKind::MotionSkinned, 1)
        } else if let Some((prev_buf, prev_off)) = deformed_prev {
            list.set_vertex_data(1, bytemuck::cast_slice(&data))?;
            list.set_vertex_buffer(2, prev_buf, prev_off);
            (&shaders.deformed, VertexKind::MotionDeformed, 1)
        } else if !data.is_empty() {
            list.set_vertex_data(1, bytemuck::cast_slice(&data))?;
            (&shaders.rigid, VertexKind::MotionInstanced, data.len() as u32)
        } else {
            continue;
        };
        if custom_cb_bound {
            list.set_constants(3, bytemuck::bytes_of(&cb))?;
            custom_cb_bound = false;
        }
        let mut key = PipelineKey::with_id(program.id, vertex, Some(Format::Rg16Float), Some(DEPTH_FORMAT));
        key.depth_mode = DepthMode::Compare(Compare::Equal, false);
        if draw.mat.double_sided {
            key.cull = rhi::Cull::None;
        }
        list.set_pipeline(pipelines.get(device, program, &key)?);
        list.set_vertex_buffer(0, vertices.0, vertices.1);
        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
        list.draw_indexed(r.index_count, count, r.first_index, 0, 0);
    }

    // Flush batched rigid moving meshes: one instanced draw per `(mesh, submesh, cull)` group (backlog G-14.4).
    if !rigid_batches.is_empty() {
        if custom_cb_bound {
            list.set_constants(3, bytemuck::bytes_of(&cb))?;
            custom_cb_bound = false;
        }
        let mut last_ds: Option<bool> = None;
        for ((_, first_index, index_count, double_sided), (sample_rec, insts)) in rigid_batches {
            if last_ds != Some(double_sided) {
                let mut key = PipelineKey::with_id(
                    shaders.rigid.id,
                    VertexKind::MotionInstanced,
                    Some(Format::Rg16Float),
                    Some(DEPTH_FORMAT),
                );
                key.depth_mode = DepthMode::Compare(Compare::Equal, false);
                if double_sided {
                    key.cull = rhi::Cull::None;
                }
                list.set_pipeline(pipelines.get(device, &shaders.rigid, &key)?);
                last_ds = Some(double_sided);
            }
            let mesh = &draws[sample_rec].r.gpu;
            list.set_vertex_buffer(0, &mesh.vb, mesh.vb_offset());
            list.set_vertex_data(1, bytemuck::cast_slice(&insts))?;
            list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
            list.draw_indexed(index_count, insts.len() as u32, first_index, 0, 0);
        }
    }

    // Moving 2D sprites: batch all quads into one vertex upload, grouped by `(texture, sampler)` (backlog G-14.4).
    let mut curr_sprites = FastMap::with_capacity_and_hasher(h.sprites.len(), Default::default());
    let mut sprite_groups: SpriteMotionGroups<B> = FastMap::default();
    for item in &world.items_2d {
        let World2dKind::Sprite(sp) = &item.kind else { continue };
        if ((extras.culling_mask >> (item.layer & 31)) & 1) == 0 {
            continue;
        }
        curr_sprites.insert(item.go, item.world);
        let Some(&prev_world) = h.sprites.get(&item.go) else { continue };
        if prev_world == item.world {
            continue;
        }
        let mut tex = if sp.sprite.is_empty() { None } else { extras.db.load_texture(&sp.sprite) };
        if tex.is_none()
            && !sp.material.is_empty()
            && let Some(mat) = extras.db.load_material(&sp.material)
            && !mat.albedo_map.is_empty()
        {
            tex = extras.db.load_texture(&mat.albedo_map);
        }
        let metrics = zengine_assets::resolve_sprite_metrics(tex.as_deref(), sp);
        let [x0, y0, x1, y1] = metrics.local_rect;
        let [mut u0, mut v0, mut u1, mut v1] = metrics.uv;
        if sp.flip_x {
            std::mem::swap(&mut u0, &mut u1);
        }
        if sp.flip_y {
            std::mem::swap(&mut v0, &mut v1);
        }
        let local = [
            (Vec3::new(x0, y1, 0.0), [u0, v0]),
            (Vec3::new(x1, y1, 0.0), [u1, v0]),
            (Vec3::new(x1, y0, 0.0), [u1, v1]),
            (Vec3::new(x0, y0, 0.0), [u0, v1]),
        ];
        let vtx = |idx: usize| {
            let (p, uv) = local[idx];
            let now = item.world.transform_point(p);
            let prev = prev_world.transform_point(p);
            SpriteMotionVertex { pos: [now.x, now.y, now.z], prev_pos: [prev.x, prev.y, prev.z], uv }
        };
        let quad = [vtx(0), vtx(1), vtx(2), vtx(0), vtx(2), vtx(3)];
        let view = match &tex {
            Some(t) => upload::<B>(device, extras.textures, t)?.map(|(v, _)| v),
            None => None,
        };
        let owned_view = view.unwrap_or_else(|| extras.white.clone());
        let ptr = owned_view.as_own::<B>().ok_or("a texture of another renderer")? as *const _ as usize;
        let is_point = sp.point_filter || tex.as_ref().is_some_and(|t| t.filter_mode == 0);
        let samp = if is_point { extras.point } else { extras.clamped };
        sprite_groups
            .entry((ptr, is_point))
            .or_insert_with(|| (owned_view, samp, Vec::new()))
            .2
            .extend_from_slice(&quad);
    }
    if !sprite_groups.is_empty() {
        if custom_cb_bound {
            list.set_constants(3, bytemuck::bytes_of(&cb))?;
        }
        let mut key = PipelineKey::with_id(
            shaders.sprite.id,
            VertexKind::SpriteMotion,
            Some(Format::Rg16Float),
            Some(DEPTH_FORMAT),
        );
        key.depth_mode = DepthMode::Test;
        key.cull = rhi::Cull::None;
        list.set_pipeline(pipelines.get(device, &shaders.sprite, &key)?);
        let mut all_verts: Vec<SpriteMotionVertex> =
            Vec::with_capacity(sprite_groups.values().map(|(_, _, v)| v.len()).sum());
        let mut runs: Vec<(View, B::Sampler, u32, u32)> = Vec::with_capacity(sprite_groups.len());
        for (_, (v, samp, verts)) in sprite_groups {
            let first = all_verts.len() as u32;
            let count = verts.len() as u32;
            all_verts.extend_from_slice(&verts);
            runs.push((v, samp, first, count));
        }
        list.set_vertex_data(0, bytemuck::cast_slice(&all_verts))?;
        for (v, samp, first, count) in runs {
            let tex_view = v.as_own::<B>().ok_or("a texture of another renderer")?;
            list.set_samplers(&[samp, samp, samp])?;
            list.set_resources(&[Bind::Texture(tex_view)])?;
            list.draw_from(count, 1, first, 0);
        }
    }

    h.objects = current;
    h.sprites = curr_sprites;
    h.prev_time = now_time;
    if h.batch_version != world.instances_version {
        h.batches.clear();
        h.batches.extend(world.instances.iter().map(|b| Arc::clone(&b.matrices)));
        h.batch_version = world.instances_version;
    } else if h.batch_moved != world.instances_moved {
        // Share CoW-updated `Arc<Vec<Mat4>>` snapshots directly without deep-cloning static batches (`G-14.4`).
        if h.batches.len() != world.instances.len() {
            h.batches.clear();
            h.batches.extend(world.instances.iter().map(|b| Arc::clone(&b.matrices)));
        } else {
            for (b, last) in world.instances.iter().zip(&mut h.batches) {
                if !Arc::ptr_eq(last, &b.matrices) {
                    *last = Arc::clone(&b.matrices);
                }
            }
        }
    }
    h.batch_moved = world.instances_moved;
    Ok(cb)
}
