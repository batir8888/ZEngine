//! Instances of big batches culled one by one on the GPU: a compute pass copies those inside the view's frustum to a
//! buffer of their own, and the main pass or a shadow map draws them with one indirect draw. A batch has one such
//! buffer, whatever the number of views: each view's compute pass runs right before the view's draws. Smaller batches
//! stay with the chunks the CPU culls ([`super::draw_list`]), and so do shadow maps that see few of a batch's instances;
//! web builds have no compute shaders. The main pass of a camera with occlusion culling goes through
//! [`super::occlusion`] instead, with these buffers.

use bytemuck::Pod;
#[cfg(target_os = "emscripten")]
use zengine_math::{Frustum, Mat4};

use super::*;

/// Batches below this many instances are drawn as chunks: a pass over them would cost more than it saves.
pub(super) const MIN_INSTANCES: u32 = 4096;

pub(super) const WORKGROUP: u32 = 64;

/// The buffers of a batch's culling (kept across frames, made again when its instance buffer changes).
#[cfg(target_os = "emscripten")]
pub(super) struct CullBatch {
    input: wgpu::Buffer,
    visible: wgpu::Buffer,
    /// Two records: the only one a shadow map uses, and the late draw of occlusion culling.
    args: wgpu::Buffer,
    /// By the chunk of the uniform arena that holds the parameters.
    groups: SmallVec<[(u32, wgpu::BindGroup); 2]>,
}

/// A dispatch of this view.
#[cfg(target_os = "emscripten")]
struct Queued {
    group: wgpu::BindGroup,
    params: u32,
    args: wgpu::Buffer,
    count: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct CullParams {
    pub planes: [[f32; 4]; 6],
    pub sphere: [f32; 4],
    pub count: u32,
    pub _pad: [u32; 3],
}

#[derive(Default)]
#[cfg(target_os = "emscripten")]
pub(super) struct InstanceCull {
    pipeline: Option<(wgpu::ComputePipeline, wgpu::BindGroupLayout)>,
    queue: Vec<Queued>,
}

#[cfg(target_os = "emscripten")]
fn create_pipeline(device: &wgpu::Device) -> (wgpu::ComputePipeline, wgpu::BindGroupLayout) {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: binding == 0, min_binding_size: None },
        count: None,
    };
    let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("instance cull"),
        entries: &[
            entry(0, wgpu::BufferBindingType::Uniform),
            entry(1, storage(true)),
            entry(2, storage(false)),
            entry(3, storage(false)),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("instance cull"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let shader = culling_kernel(device, "CSInstanceCull");
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("instance cull"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("CSInstanceCull"),
        compilation_options: Default::default(),
        cache: None,
    });
    (pipeline, layout)
}

#[cfg(target_os = "emscripten")]
impl WgpuState {
    /// The batch of chunk record `rec` when the GPU culls its instances: its index, its instances and the mesh's
    /// indices. None when the batch is drawn as chunks.
    pub(super) fn instance_batch(&self, rec: usize) -> Option<(usize, u32, u32)> {
        let r = &self.draws[rec];
        let range = r.instances.as_ref()?;
        if self.opengl || self.capture.capturing || range.total < MIN_INSTANCES || !r.mesh.bounds.is_valid() {
            return None;
        }
        Some((range.batch as usize, range.total, r.gpu.index_count))
    }

    /// The buffers of `batch`, whose instances are in `input`: the visible instances and the indirect arguments.
    #[cfg(target_os = "emscripten")]
    pub(super) fn cull_batch_buffers(&mut self, batch: usize, input: &wgpu::Buffer) -> (wgpu::Buffer, wgpu::Buffer) {
        let device = &self.gpu.device;
        let culls = &mut self.draws.culls;
        if culls.len() <= batch {
            culls.resize_with(batch + 1, || None);
        }
        if culls[batch].as_ref().is_none_or(|c| c.input != *input) {
            let buffer = |label, size, usage| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let visible =
                buffer("visible instances", input.size(), wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE);
            let args = buffer(
                "instance draw",
                40,
                wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
            );
            culls[batch] = Some(CullBatch { input: input.clone(), visible, args, groups: SmallVec::new() });
        }
        let c = culls[batch].as_ref().expect("just made");
        (c.visible.clone(), c.args.clone())
    }

    /// Queues the culling of the batch of chunk record `rec` for this view: the buffers its draw reads, the instances
    /// and the indirect arguments. None when the batch is drawn as chunks.
    #[cfg(target_os = "emscripten")]
    pub(super) fn cull_instances(&mut self, rec: usize, view_proj: &Mat4) -> Option<(wgpu::Buffer, wgpu::Buffer)> {
        let (batch, total, index_count) = self.instance_batch(rec)?;
        let r = &self.draws[rec];
        let (center, radius) = (r.mesh.bounds.center(), r.mesh.bounds.extents().length());
        let input = r.instances.as_ref()?.buffer.clone();
        let planes = Frustum::from_view_proj(view_proj).planes.map(|p| [p.x, p.y, p.z, p.w]);
        let values = CullParams { planes, sphere: [center.x, center.y, center.z, radius], count: total, _pad: [0; 3] };
        // In the frame's constants: the views of a frame share the batch's buffers.
        let params = self.push_cb(&values);
        self.cull_batch_buffers(batch, &input);
        let device = self.gpu.device.clone();
        let layout = &self.instance_cull.pipeline.get_or_insert_with(|| create_pipeline(&device)).1;
        let c = self.draws.culls[batch].as_mut().expect("just made");
        if !c.groups.iter().any(|g| g.0 == params.chunk) {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("instance cull"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: self.uniforms.buffer(params.chunk),
                            offset: 0,
                            size: wgpu::BufferSize::new(std::mem::size_of::<CullParams>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry { binding: 1, resource: c.input.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: c.visible.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: c.args.as_entire_binding() },
                ],
            });
            c.groups.push((params.chunk, group));
        }
        let group = c.groups.iter().find(|g| g.0 == params.chunk).expect("just made").1.clone();
        // The instance count starts from zero in the encoder (run_instance_culls), view after view.
        self.gpu.queue.write_buffer(&c.args, 0, bytemuck::cast_slice(&[index_count, 0, 0, 0, 0]));
        self.instance_cull.queue.push(Queued { group, params: params.offset, args: c.args.clone(), count: total });
        Some((c.visible.clone(), c.args.clone()))
    }

    /// Queues the culling for a shadow map of the big batches that `chunks` (visible chunk records) show enough of.
    /// Their chunks leave the list; returned: a record of each such batch, the buffers its draw reads.
    #[cfg(target_os = "emscripten")]
    pub(super) fn cull_shadow_chunks(
        &mut self,
        chunks: &mut Vec<usize>,
        view_proj: &Mat4,
    ) -> Vec<(usize, wgpu::Buffer, wgpu::Buffer)> {
        let mut culled = Vec::new();
        // Batch, a record, instances in the chunks.
        let mut big: SmallVec<[(u32, usize, u32); 8]> = SmallVec::new();
        for &rec in chunks.iter() {
            let range = self.draws[rec].instances.as_ref().expect("chunk");
            if range.total >= MIN_INSTANCES {
                match big.iter_mut().find(|b| b.0 == range.batch) {
                    Some(b) => b.2 += range.count,
                    None => big.push((range.batch, rec, range.count)),
                }
            }
        }
        big.retain(|&mut (_, rec, count)| {
            if count < MIN_INSTANCES {
                return false;
            }
            let buffers = self.cull_instances(rec, view_proj);
            let kept = buffers.is_some();
            culled.extend(buffers.map(|(visible, args)| (rec, visible, args)));
            kept
        });
        if !big.is_empty() {
            chunks.retain(|&rec| {
                let batch = self.draws[rec].instances.as_ref().expect("chunk").batch;
                !big.iter().any(|b| b.0 == batch)
            });
        }
        culled
    }

    /// The view's culling passes, before the draws that read them.
    #[cfg(target_os = "emscripten")]
    pub(super) fn run_instance_culls(&mut self, enc: &mut wgpu::CommandEncoder) {
        if self.instance_cull.queue.is_empty() {
            return;
        }
        for q in &self.instance_cull.queue {
            enc.clear_buffer(&q.args, 4, Some(4));
        }
        let timing = self.timers.pass("GPU.Instance cull");
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("instance cull"),
            timestamp_writes: timing.as_ref().map(|(q, b, e)| wgpu::ComputePassTimestampWrites {
                query_set: q,
                beginning_of_pass_write_index: Some(*b),
                end_of_pass_write_index: Some(*e),
            }),
        });
        let pipeline = &self.instance_cull.pipeline.as_ref().expect("queued").0;
        pass.set_pipeline(pipeline);
        for q in self.instance_cull.queue.drain(..) {
            pass.set_bind_group(0, &q.group, &[q.params]);
            pass.dispatch_workgroups(q.count.div_ceil(WORKGROUP), 1, 1);
        }
    }
}
