//! Instances of big batches culled one by one on the GPU: a compute pass copies those inside the view's frustum to a
//! buffer of their own, and the main pass draws them with one indirect draw. Smaller batches and the shadow maps stay
//! with the chunks the CPU culls ([`super::draw_list`]); web builds have no compute shaders.

use std::borrow::Cow;

use bytemuck::Pod;
use zengine_math::{Frustum, Mat4};

use super::*;

const SOURCE: &str = include_str!("../../shaders/instance_cull.wgsl");

/// Batches below this many instances are drawn as chunks: a pass over them would cost more than it saves.
const MIN_INSTANCES: u32 = 4096;

const WORKGROUP: u32 = 64;

/// The buffers of a batch's culling (kept across frames, made again when its instance buffer changes).
pub(super) struct CullBatch {
    input: wgpu::Buffer,
    visible: wgpu::Buffer,
    args: wgpu::Buffer,
    params: wgpu::Buffer,
    group: wgpu::BindGroup,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct CullParams {
    planes: [[f32; 4]; 6],
    sphere: [f32; 4],
    count: u32,
    _pad: [u32; 3],
}

#[derive(Default)]
pub(super) struct InstanceCull {
    pipeline: Option<(wgpu::ComputePipeline, wgpu::BindGroupLayout)>,
    /// This view's dispatches: bind group, instances.
    queue: Vec<(wgpu::BindGroup, u32)>,
}

fn create_pipeline(device: &wgpu::Device) -> (wgpu::ComputePipeline, wgpu::BindGroupLayout) {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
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
    let module = naga::front::wgsl::parse_str(SOURCE).expect("instance_cull.wgsl");
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("instance cull"),
        source: wgpu::ShaderSource::Naga(Cow::Owned(module)),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("instance cull"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (pipeline, layout)
}

impl Renderer {
    /// Queues the culling of the batch of chunk record `rec` for this view: the buffers its draw reads, the instances
    /// and the indirect arguments. None when the batch is drawn as chunks.
    pub(super) fn cull_instances(&mut self, rec: usize, view_proj: &Mat4) -> Option<(wgpu::Buffer, wgpu::Buffer)> {
        let r = &self.draws[rec];
        let range = r.instances.as_ref()?;
        if self.opengl || self.capture.capturing || range.total < MIN_INSTANCES || !r.mesh.bounds.is_valid() {
            return None;
        }
        let (center, radius) = (r.mesh.bounds.center(), r.mesh.bounds.extents().length());
        let (input, batch, total, index_count) =
            (range.buffer.clone(), range.batch as usize, range.total, r.gpu.index_count);
        let device = self.gpu.device.clone();
        let layout = &self.instance_cull.pipeline.get_or_insert_with(|| create_pipeline(&device)).1;
        let culls = &mut self.draws.culls;
        if culls.len() <= batch {
            culls.resize_with(batch + 1, || None);
        }
        if culls[batch].as_ref().is_none_or(|c| c.input != input) {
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
                20,
                wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            );
            let params = buffer(
                "instance cull",
                std::mem::size_of::<CullParams>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("instance cull"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: input.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 2, resource: visible.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: args.as_entire_binding() },
                ],
            });
            culls[batch] = Some(CullBatch { input, visible, args, params, group });
        }
        let c = culls[batch].as_ref().expect("just made");
        let planes = Frustum::from_view_proj(view_proj).planes.map(|p| [p.x, p.y, p.z, p.w]);
        let values = CullParams { planes, sphere: [center.x, center.y, center.z, radius], count: total, _pad: [0; 3] };
        let queue = &self.gpu.queue;
        queue.write_buffer(&c.params, 0, bytemuck::bytes_of(&values));
        queue.write_buffer(&c.args, 0, bytemuck::cast_slice(&[index_count, 0, 0, 0, 0]));
        self.instance_cull.queue.push((c.group.clone(), total));
        Some((c.visible.clone(), c.args.clone()))
    }

    /// The view's culling passes, before the draws that read them.
    pub(super) fn run_instance_culls(&mut self, enc: &mut wgpu::CommandEncoder) {
        if self.instance_cull.queue.is_empty() {
            return;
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
        for (group, count) in self.instance_cull.queue.drain(..) {
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(count.div_ceil(WORKGROUP), 1, 1);
        }
    }
}
