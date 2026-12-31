//! Vulkan graphics/compute pipeline creation and null-descriptor fallback resources.

use super::*;

impl Device {
    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader SPIR-V (see
    /// [`crate::dxc::compile`] and [`spirv_bytes`]), without vertex buffers, depth, blending or culling.
    pub fn create_pipeline(&self, vs: &[u8], ps: &[u8]) -> Result<Pipeline, String> {
        let target = ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 };
        self.create_render_pipeline(&PipelineDesc {
            vs,
            ps: Some(ps),
            vertex: &[],
            semantics: &[],
            targets: &[target],
            depth: None,
            topology: Topology::TriangleList,
            cull: Cull::None,
            wireframe: false,
            msaa4: false,
            alpha_to_coverage: false,
        })
    }

    /// The layouts of a pipeline whose stages use `bindings` (and bindless set 4 if `bindless`).
    pub(super) fn layouts(
        &self,
        bindings: Vec<Binding>,
        bindless: bool,
    ) -> Result<(vk::PipelineLayout, Arc<SetLayout>, Arc<SetLayout>), String> {
        let of = |set| bindings.iter().filter(|b| b.set == set).copied().collect::<Vec<_>>();
        let textures = self.inner.set_layout(of(SET_TEXTURES))?;
        let storage = self.inner.set_layout(of(SET_STORAGE))?;
        Ok((self.inner.pipeline_layout(&textures, &storage, bindless)?, textures, storage))
    }

    /// A graphics pipeline of `d` (shaders in SPIR-V; vertex attributes by their locations, the semantics are not
    /// used).
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        let i = &self.inner;
        let vs = spirv::place(d.vs)?;
        let ps = d.ps.map(spirv::place).transpose()?;
        let bindless = vs.bindless || ps.as_ref().is_some_and(|p| p.bindless);
        let stages: Vec<&[Binding]> = std::iter::once(&vs).chain(&ps).map(|s| s.bindings.as_slice()).collect();
        let (layout, textures, storage) = self.layouts(spirv::merge(&stages)?, bindless)?;
        assert!(d.targets.len() <= 8, "{} colour targets", d.targets.len());

        let bindings: Vec<_> = d
            .vertex
            .iter()
            .enumerate()
            .map(|(slot, l)| vk::VertexInputBindingDescription {
                binding: slot as u32,
                stride: l.stride,
                input_rate: if l.instance { vk::VertexInputRate::INSTANCE } else { vk::VertexInputRate::VERTEX },
            })
            .collect();
        let attributes: Vec<_> = d
            .vertex
            .iter()
            .enumerate()
            .flat_map(|(slot, l)| {
                l.attributes.iter().map(move |a| vk::VertexInputAttributeDescription {
                    location: a.location,
                    binding: slot as u32,
                    format: vertex_format(a.format),
                    offset: a.offset,
                })
            })
            .collect();
        let input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(topology(d.topology));
        let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
        let bias = d.depth.filter(|z| z.bias != 0 || z.slope_bias != 0.0);
        // Viewports are flipped, so a clockwise triangle of D3D's clip space is clockwise in the target too.
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(if d.wireframe { vk::PolygonMode::LINE } else { vk::PolygonMode::FILL })
            .cull_mode(match d.cull {
                Cull::None => vk::CullModeFlags::NONE,
                Cull::Front => vk::CullModeFlags::FRONT,
                Cull::Back => vk::CullModeFlags::BACK,
            })
            .front_face(vk::FrontFace::CLOCKWISE)
            .depth_bias_enable(bias.is_some())
            .depth_bias_constant_factor(bias.map_or(0.0, |z| z.bias as f32))
            .depth_bias_clamp(bias.map_or(0.0, |z| z.bias_clamp))
            .depth_bias_slope_factor(bias.map_or(0.0, |z| z.slope_bias))
            .line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(if d.msaa4 { vk::SampleCountFlags::TYPE_4 } else { vk::SampleCountFlags::TYPE_1 })
            .alpha_to_coverage_enable(d.alpha_to_coverage);
        let stencil = d.depth.and_then(|z| z.stencil);
        let face = match stencil {
            Some(s) => vk::StencilOpState {
                fail_op: stencil_op(s.fail),
                pass_op: stencil_op(s.pass),
                depth_fail_op: stencil_op(s.depth_fail),
                compare_op: compare(s.compare),
                compare_mask: s.read_mask as u32,
                write_mask: s.write_mask as u32,
                reference: 0,
            },
            None => vk::StencilOpState::default(),
        };
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(d.depth.is_some())
            .depth_write_enable(d.depth.is_some_and(|z| z.write))
            .depth_compare_op(compare(d.depth.map_or(Compare::Always, |z| z.compare)))
            .stencil_test_enable(stencil.is_some())
            .front(face)
            .back(face);
        let blends: Vec<_> = d.targets.iter().map(target_blend).collect();
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blends);
        let dynamics = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR, vk::DynamicState::STENCIL_REFERENCE];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamics);
        let formats: Vec<_> = d.targets.iter().map(|t| i.format(t.format)).collect();
        let depth_format = d.depth.map_or(vk::Format::UNDEFINED, |z| i.format(z.format));
        let stencil_format =
            if d.depth.is_some_and(|z| z.format.has_stencil()) { depth_format } else { vk::Format::UNDEFINED };
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&formats)
            .depth_attachment_format(depth_format)
            .stencil_attachment_format(stencil_format);

        // SAFETY: the descriptions point at locals alive for the calls; the modules are destroyed after the pipeline
        // is made (it keeps the code).
        unsafe {
            let module = |code: &spirv::Placed| {
                let info = vk::ShaderModuleCreateInfo::default().code(&code.words);
                check("shader module", i.device.create_shader_module(&info, None))
            };
            let vs_module = module(&vs)?;
            let ps_module = match ps.as_ref().map(module).transpose() {
                Ok(m) => m,
                Err(e) => {
                    i.device.destroy_shader_module(vs_module, None);
                    return Err(e);
                }
            };
            let names = (
                std::ffi::CString::new(vs.entry.as_str()).unwrap_or_default(),
                std::ffi::CString::new(ps.as_ref().map_or("", |p| p.entry.as_str())).unwrap_or_default(),
            );
            let mut stage_infos = vec![
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::VERTEX)
                    .module(vs_module)
                    .name(&names.0),
            ];
            if let Some(m) = ps_module {
                stage_infos.push(
                    vk::PipelineShaderStageCreateInfo::default()
                        .stage(vk::ShaderStageFlags::FRAGMENT)
                        .module(m)
                        .name(&names.1),
                );
            }
            let info = vk::GraphicsPipelineCreateInfo::default()
                .stages(&stage_infos)
                .vertex_input_state(&input)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .rasterization_state(&raster)
                .multisample_state(&samples)
                .depth_stencil_state(&depth_stencil)
                .color_blend_state(&blend)
                .dynamic_state(&dynamic)
                .layout(layout)
                .push_next(&mut rendering);
            let made = i.device.create_graphics_pipelines(i.pipeline_cache, &[info], None);
            i.device.destroy_shader_module(vs_module, None);
            if let Some(m) = ps_module {
                i.device.destroy_shader_module(m, None);
            }
            let pipeline = made.map_err(|(_, e)| format!("Vulkan graphics pipeline: {e}"))?[0];
            Ok(Pipeline {
                inner: Arc::new(PipelineInner {
                    kept: AtomicU64::new(0),
                    inner: i.clone(),
                    pipeline,
                    layout,
                    textures,
                    storage,
                    bindless,
                    compute: false,
                }),
            })
        }
    }

    /// A compute pipeline of compute shader SPIR-V.
    pub fn create_compute_pipeline(&self, cs: &[u8]) -> Result<Pipeline, String> {
        let i = &self.inner;
        let cs = spirv::place(cs)?;
        let (layout, textures, storage) = self.layouts(cs.bindings.clone(), cs.bindless)?;
        // SAFETY: the descriptions point at locals alive for the calls; the module is destroyed after the pipeline is
        // made.
        unsafe {
            let info = vk::ShaderModuleCreateInfo::default().code(&cs.words);
            let module = check("shader module", i.device.create_shader_module(&info, None))?;
            let name = std::ffi::CString::new(cs.entry.as_str()).unwrap_or_default();
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::COMPUTE)
                .module(module)
                .name(&name);
            let info = vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout);
            let made = i.device.create_compute_pipelines(i.pipeline_cache, &[info], None);
            i.device.destroy_shader_module(module, None);
            let pipeline = made.map_err(|(_, e)| format!("Vulkan compute pipeline: {e}"))?[0];
            Ok(Pipeline {
                inner: Arc::new(PipelineInner {
                    kept: AtomicU64::new(0),
                    inner: i.clone(),
                    pipeline,
                    layout,
                    textures,
                    storage,
                    bindless: cs.bindless,
                    compute: true,
                }),
            })
        }
    }
}

/// Dummy resources bound to empty shader slots when `VK_EXT_robustness2::nullDescriptor` is unavailable.
pub(super) struct Fallbacks {
    pub(super) buffer: vk::Buffer,
    pub(super) images: [vk::Image; 3],
    pub(super) views: [vk::ImageView; 7],
    pub(super) allocs: Vec<Allocation>,
}

impl Fallbacks {
    pub(super) unsafe fn new(
        device: &ash::Device,
        allocator: &Allocator,
        queue: vk::Queue,
        family: u32,
        compute_family: Option<u32>,
    ) -> Result<Fallbacks, String> {
        unsafe {
            let mut allocs = Vec::new();
            let shared_fams = compute_family.map(|cf| [family, cf]);
            let mut buf_info = vk::BufferCreateInfo::default()
                .size(256)
                .usage(vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::UNIFORM_BUFFER);
            if let Some(fams) = &shared_fams {
                buf_info = buf_info.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(fams);
            }
            let buffer = check("fallback buffer", device.create_buffer(&buf_info, None))?;
            let req = device.get_buffer_memory_requirements(buffer);
            let alloc = allocator.alloc(device, req, vk::MemoryPropertyFlags::DEVICE_LOCAL, true)?;
            check("bind fallback buffer", device.bind_buffer_memory(buffer, alloc.memory, alloc.offset))?;
            allocs.push(alloc);

            let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::STORAGE;
            let make_image = |ty, layers, flags| -> Result<(vk::Image, Allocation), String> {
                let mut info = vk::ImageCreateInfo::default()
                    .flags(flags)
                    .image_type(ty)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .extent(vk::Extent3D { width: 1, height: 1, depth: 1 })
                    .mip_levels(1)
                    .array_layers(layers)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(usage)
                    .initial_layout(vk::ImageLayout::UNDEFINED);
                if let Some(fams) = &shared_fams {
                    info = info.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(fams);
                }
                let img = check("fallback image", device.create_image(&info, None))?;
                let req = device.get_image_memory_requirements(img);
                let a = allocator.alloc(device, req, vk::MemoryPropertyFlags::DEVICE_LOCAL, false)?;
                check("bind fallback image", device.bind_image_memory(img, a.memory, a.offset))?;
                Ok((img, a))
            };
            let (img1d, a1) = make_image(vk::ImageType::TYPE_1D, 1, vk::ImageCreateFlags::empty())?;
            allocs.push(a1);
            let (img2d, a2) = make_image(vk::ImageType::TYPE_2D, 6, vk::ImageCreateFlags::CUBE_COMPATIBLE)?;
            allocs.push(a2);
            let (img3d, a3) = make_image(vk::ImageType::TYPE_3D, 1, vk::ImageCreateFlags::empty())?;
            allocs.push(a3);
            let images = [img1d, img2d, img3d];

            let make_view = |image, view_type, layers| -> Result<vk::ImageView, String> {
                let info = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(view_type)
                    .format(vk::Format::R8G8B8A8_UNORM)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: layers,
                    });
                check("fallback image view", device.create_image_view(&info, None))
            };
            let views = [
                make_view(img1d, vk::ImageViewType::TYPE_1D, 1)?,
                make_view(img2d, vk::ImageViewType::TYPE_2D, 1)?,
                make_view(img3d, vk::ImageViewType::TYPE_3D, 1)?,
                make_view(img2d, vk::ImageViewType::CUBE, 6)?,
                make_view(img1d, vk::ImageViewType::TYPE_1D_ARRAY, 1)?,
                make_view(img2d, vk::ImageViewType::TYPE_2D_ARRAY, 6)?,
                make_view(img2d, vk::ImageViewType::CUBE_ARRAY, 6)?,
            ];

            // Transition all 3 dummy images to GENERAL once at device creation.
            let pool_info = vk::CommandPoolCreateInfo::default()
                .queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::TRANSIENT);
            let pool = check("fallback pool", device.create_command_pool(&pool_info, None))?;
            let alloc_info = vk::CommandBufferAllocateInfo::default()
                .command_pool(pool)
                .level(vk::CommandBufferLevel::PRIMARY)
                .command_buffer_count(1);
            let cmd = check("fallback cmd", device.allocate_command_buffers(&alloc_info))?[0];
            check(
                "fallback begin",
                device.begin_command_buffer(
                    cmd,
                    &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                ),
            )?;
            let barriers: Vec<vk::ImageMemoryBarrier> = [(img1d, 1u32), (img2d, 6u32), (img3d, 1u32)]
                .into_iter()
                .map(|(image, layer_count)| {
                    vk::ImageMemoryBarrier::default()
                        .old_layout(vk::ImageLayout::UNDEFINED)
                        .new_layout(vk::ImageLayout::GENERAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            base_mip_level: 0,
                            level_count: 1,
                            base_array_layer: 0,
                            layer_count,
                        })
                        .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                })
                .collect();
            device.cmd_pipeline_barrier(
                cmd,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
            check("fallback end", device.end_command_buffer(cmd))?;
            let cmds = [cmd];
            let submit = [vk::SubmitInfo::default().command_buffers(&cmds)];
            check("fallback submit", device.queue_submit(queue, &submit, vk::Fence::null()))?;
            check("fallback wait", device.queue_wait_idle(queue))?;
            device.destroy_command_pool(pool, None);

            Ok(Fallbacks { buffer, images, views, allocs })
        }
    }

    pub(super) fn view(&self, dim: ImageDim) -> vk::ImageView {
        let i = match dim {
            ImageDim::D1 => 0,
            ImageDim::D2 => 1,
            ImageDim::D3 => 2,
            ImageDim::Cube => 3,
            ImageDim::D1Array => 4,
            ImageDim::D2Array => 5,
            ImageDim::CubeArray => 6,
        };
        self.views[i]
    }

    pub(super) unsafe fn destroy(self, device: &ash::Device, allocator: &Allocator) {
        unsafe {
            for v in self.views {
                device.destroy_image_view(v, None);
            }
            for img in self.images {
                device.destroy_image(img, None);
            }
            device.destroy_buffer(self.buffer, None);
            for a in self.allocs {
                allocator.free(device, &a);
            }
        }
    }
}
