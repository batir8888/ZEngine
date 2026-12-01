//! Motion vector pass for temporal anti-aliasing / FSR 3.1.

use super::super::*;
use super::items::Draw;
use crate::renderer::frame::Item;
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
    scene: &Scene,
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
    let mut current = FastMap::default();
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
        let skin = if let Some(chunk) = &r.instances {
            let batch = &scene.instances()[chunk.source].matrices;
            // New batches, or the same with this chunk moved since the last frame.
            let moved = h.batch_version != scene.instances_version()
                || (scene.instance_stamps(chunk.source).get(chunk.first as usize / zengine_scene::INSTANCE_CHUNK))
                    .is_some_and(|&s| s > h.batch_moved);
            if moved && let Some(last) = h.batches.get(chunk.source).filter(|b| b.len() == batch.len()) {
                let range = chunk.first as usize..(chunk.first + chunk.count) as usize;
                for (a, b) in batch[range.clone()].iter().zip(&last[range]) {
                    if a != b {
                        data.push(instance(a, b));
                    }
                }
            }
            None
        } else {
            current.insert(id, (mesh.id, r.world, r.skin.as_ref().map(|p| p.palette.clone())));
            if let Some(pose) = &r.skin {
                // Changed weights or deformer offsets alone leave no motion (backlog, debts).
                old.and_then(|v| v.2.as_ref())
                    .filter(|p| p.len() == pose.palette.len() && ***p != *pose.palette)
                    .map(|p| (pose, p))
            } else {
                if let Some((_, previous, _)) = old
                    && *previous != r.world
                {
                    data.push(instance(&r.world, previous));
                }
                None
            }
        };
        let mut vertices = (&*mesh.vb, mesh.vb_offset());
        let (program, vertex, count) = if let Some((now, old)) = skin {
            vertices = now.vertices(mesh);
            list.set_constants(4, bytemuck::cast_slice(&now.palette))?;
            list.set_constants(6, bytemuck::cast_slice(old))?;
            list.set_vertex_buffer(1, mesh.skin.as_ref().expect("skinned mesh"), 0);
            (&shaders.skin, VertexKind::MotionSkinned, 1)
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
        list.draw_indexed(mesh.indices, count, 0, 0, 0);
    }
    h.objects = current;
    if h.batch_version != scene.instances_version() {
        h.batches = scene.instances().iter().map(|b| b.matrices.clone()).collect();
        h.batch_version = scene.instances_version();
    } else if h.batch_moved != scene.instances_moved() {
        // Only the moved chunks.
        const CHUNK: usize = zengine_scene::INSTANCE_CHUNK;
        for (k, (b, last)) in scene.instances().iter().zip(&mut h.batches).enumerate() {
            if last.len() == b.matrices.len() {
                for (c, _) in scene.instance_stamps(k).iter().enumerate().filter(|(_, s)| **s > h.batch_moved) {
                    let range = c * CHUNK..((c + 1) * CHUNK).min(last.len());
                    last[range.clone()].copy_from_slice(&b.matrices[range]);
                }
            }
        }
    }
    h.batch_moved = scene.instances_moved();
    Ok(cb)
}
