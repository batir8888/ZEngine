//! Optional VK_NV_device_generated_commands execution of the GPU-written indexed draw stream.
//! Commands retain the current pipeline, descriptors and ordering. Any unsupported layout falls back to MDI.
use super::*;

pub(super) struct Generated {
    api: ash::nv::device_generated_commands::Device,
    layouts: Vec<(u32, vk::IndirectCommandsLayoutNV)>,
    max_sequences: u32,
    alignment: u64,
}

impl Generated {
    pub(super) fn new(instance: &ash::Instance, device: &ash::Device, physical: vk::PhysicalDevice) -> Option<Self> {
        let api = ash::nv::device_generated_commands::Device::new(instance, device);
        let mut props = vk::PhysicalDeviceDeviceGeneratedCommandsPropertiesNV::default();
        // SAFETY: the extension and feature were enabled at device creation. The layouts own no
        // shader groups or descriptors. Their device destroys them after the last submission retires.
        unsafe {
            instance.get_physical_device_properties2(
                physical,
                &mut vk::PhysicalDeviceProperties2::default().push_next(&mut props),
            );
            let tokens =
                [vk::IndirectCommandsLayoutTokenNV::default()
                    .token_type(vk::IndirectCommandsTokenTypeNV::DRAW_INDEXED)];
            let mut layouts = Vec::new();
            for stride in crate::rhi::DRAW_INDEXED_STRIDES {
                if stride > props.max_indirect_commands_stream_stride {
                    continue;
                }
                let strides = [stride];
                let info = vk::IndirectCommandsLayoutCreateInfoNV::default()
                    .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
                    .tokens(&tokens)
                    .stream_strides(&strides);
                let mut layout = vk::IndirectCommandsLayoutNV::null();
                if (api.fp().create_indirect_commands_layout_nv)(device.handle(), &info, std::ptr::null(), &mut layout)
                    == vk::Result::SUCCESS
                {
                    layouts.push((stride, layout));
                }
            }
            if layouts.is_empty() {
                return None;
            }
            Some(Self {
                api,
                layouts,
                max_sequences: props.max_indirect_sequence_count,
                alignment: props.min_indirect_commands_buffer_offset_alignment.max(1) as u64,
            })
        }
    }

    pub(super) fn destroy(self) {
        for (_, layout) in self.layouts {
            // SAFETY: called by Inner::drop while the device is idle.
            unsafe { (self.api.fp().destroy_indirect_commands_layout_nv)(self.api.device(), layout, std::ptr::null()) };
        }
    }
}

impl CommandList {
    pub(super) fn execute_generated(&mut self, args: &Buffer, offset: u64, count: u32, stride: u32) -> bool {
        let Some(dgc) = self.inner.dgc.as_ref() else { return false };
        if count < 2 || count > dgc.max_sequences || !offset.is_multiple_of(dgc.alignment) {
            return false;
        }
        let Some(&(_, layout)) = dgc.layouts.iter().find(|(s, _)| *s == stride) else { return false };
        let Some(p) = self.pipelines[0].as_ref() else { return false };
        let pipeline = p.pipeline;
        let info = vk::GeneratedCommandsMemoryRequirementsInfoNV::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .pipeline(pipeline)
            .indirect_commands_layout(layout)
            .max_sequences_count(count);
        let mut req = vk::MemoryRequirements2::default();
        let fp = dgc.api.fp();
        let execute = fp.cmd_execute_generated_commands_nv;
        // SAFETY: the current pipeline and layout belong to this device and outlive the query.
        unsafe { (fp.get_generated_commands_memory_requirements_nv)(self.inner.device.handle(), &info, &mut req) };
        let req = req.memory_requirements;
        // Distinct scratch per invocation avoids overlap between implicit preprocess and graphics work.
        let Ok((buffer, allocation)) = self.inner.buffer_matching(
            req.size.max(4),
            vk::BufferUsageFlags::INDIRECT_BUFFER,
            false,
            req.memory_type_bits,
        ) else {
            return false;
        };
        self.keep.push(Arc::new(BufferInner {
            kept: AtomicU64::new(0),
            inner: self.inner.clone(),
            buffer,
            allocation,
            id: self.inner.id(),
            state: AtomicU8::new(BufferState::Fresh as u8),
        }));
        let streams = [vk::IndirectCommandsStreamNV { buffer: args.inner.buffer, offset }];
        let generated = vk::GeneratedCommandsInfoNV::default()
            .pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
            .pipeline(pipeline)
            .indirect_commands_layout(layout)
            .streams(&streams)
            .sequences_count(count)
            .preprocess_buffer(buffer)
            .preprocess_size(req.size);
        if self.before_draw() {
            // SAFETY: inside dynamic rendering, with implicit preprocessing and the same bound pipeline.
            unsafe { execute(self.buffer, vk::FALSE, &generated) };
            static FIRST: std::sync::Once = std::sync::Once::new();
            FIRST.call_once(|| {
                zengine_core::log_info!("Vulkan DGC: executed {count} indexed sequences (stride {stride})")
            });
        }
        true
    }
}
