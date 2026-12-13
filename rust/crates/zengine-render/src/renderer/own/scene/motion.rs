//! Motion vector pass for temporal anti-aliasing / FSR 3.1.

use super::super::*;
use super::items::Draw;
use crate::renderer::frame::Item;
use crate::renderer::world::RenderWorld;
use crate::rhi::Compare;

/// Depth supplies camera motion. Replay only meshes whose vertices moved against the final opaque depth,
/// including the original instances of GPU-culled chunks and the previous pose of each skinned mesh.
#[allow(clippy::too_many_arguments)]
pub(super) fn motion<B: OwnBackend>(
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
) -> Result<crate::cb::PostCb, String> {
    let mut cb = crate::cb::PostCb::zeroed();
    let jittered = Mat4 { m: bytemuck::cast(frame.view_proj) };
    cb.inv_view_proj = crate::cb::mat(&jittered.inverse());
    cb.view_proj = crate::cb::mat(&vp);
    cb.prev_view_proj = crate::cb::mat(&h.prev_vp);
    cb.v[36..38].copy_from_slice(&[h.size[0] as f32, h.size[1] as f32]);
    let mut fs = super::super::post::Fullscreen::<B> { device, pipelines, sampler };
    fs.pass(list, &shaders.camera, &h.motion, HDR_FORMAT, &cb, &[None, None, Some(sampled)])?;
    list.set_targets(&[&h.motion], Some(depth));
    list.set_constants(0, bytemuck::bytes_of(frame))?;
    let mut current = FastMap::with_capacity_and_hasher(h.objects.len(), Default::default());
    let mut data: Vec<[[f32; 4]; 6]> = Vec::new();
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
        data.clear();
        let mut deformed_prev: Option<(&B::Buffer, u64)> = None;
        let skin = if let Some(chunk) = &r.instances {
            let batch = &world.instances[chunk.source];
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
        let mut key = PipelineKey::with_id(program.id, vertex, Some(HDR_FORMAT), Some(DEPTH_FORMAT));
        key.depth_mode = DepthMode::Compare(Compare::Equal, false);
        if draw.mat.double_sided {
            key.cull = rhi::Cull::None;
        }
        list.set_pipeline(pipelines.get(device, program, &key)?);
        list.set_vertex_buffer(0, vertices.0, vertices.1);
        list.set_index_buffer(&mesh.ib, mesh.ib_offset(), true);
        list.draw_indexed(r.index_count, count, r.first_index, 0, 0);
    }
    h.objects = current;
    if h.batch_version != world.instances_version {
        h.batches = world.instances.iter().map(|b| (*b.matrices).clone()).collect();
        h.batch_version = world.instances_version;
    } else if h.batch_moved != world.instances_moved {
        // Only the moved chunks.
        const CHUNK: usize = zengine_scene::INSTANCE_CHUNK;
        for (b, last) in world.instances.iter().zip(&mut h.batches) {
            if last.len() == b.matrices.len() {
                for (c, _) in b.stamps.iter().enumerate().filter(|(_, s)| **s > h.batch_moved) {
                    let range = c * CHUNK..((c + 1) * CHUNK).min(last.len());
                    last[range.clone()].copy_from_slice(&b.matrices[range]);
                }
            }
        }
    }
    h.batch_moved = world.instances_moved;
    Ok(cb)
}
