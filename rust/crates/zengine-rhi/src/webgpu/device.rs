//! WebGPU device initialization, resource creation, swapchain, and queue submission.

use super::*;

/// The GPU, as the page's loader opened it (`Module.preinitializedWebGPUDevice`).
pub struct Device {
    pub(super) inner: Arc<Inner>,
    /// The adapter's name, as far as the browser tells it.
    pub name: String,
}

impl Device {
    /// The device the page asked the browser for; an error when it got none (no WebGPU: the page renders with
    /// WebGL 2). `debug` is not used: browsers report validation errors in the console.
    pub fn new(_debug: bool) -> Result<Device, String> {
        // SAFETY: a constant script; the device is the page's, and the calls are plain getters.
        unsafe {
            if emscripten_run_script_int(c"Module['preinitializedWebGPUDevice'] ? 1 : 0".as_ptr()) == 0 {
                return Err("the browser gave the page no WebGPU device".into());
            }
            let device = emscripten_webgpu_get_device();
            if device.is_null() {
                return Err("the browser gave the page no WebGPU device".into());
            }
            let mut limits: WGPULimits = zeroed();
            wgpuDeviceGetLimits(device, &mut limits);
            let float32_filterable = wgpuDeviceHasFeature(device, WGPUFeatureName_Float32Filterable) != 0;
            // The compressed families the page got (it asks for each the adapter has): what Basis textures become.
            let has = |f| wgpuDeviceHasFeature(device, f) != 0;
            zengine_assets::import::set_gpu_compression(
                [
                    (WGPUFeatureName_TextureCompressionBC, zengine_assets::import::GPU_BC_ALL),
                    (WGPUFeatureName_TextureCompressionETC2, zengine_assets::import::GPU_ETC2),
                    (WGPUFeatureName_TextureCompressionASTC, zengine_assets::import::GPU_ASTC),
                ]
                .into_iter()
                .filter(|&(f, _)| has(f))
                .fold(0, |families, (_, bit)| families | bit),
            );
            let mut inner = Inner {
                device,
                queue: wgpuDeviceGetQueue(device),
                instance: wgpuCreateInstance(std::ptr::null()),
                storage_align: (limits.minStorageBufferOffsetAlignment as u64).max(4),
                ids: AtomicU64::new(0),
                submitted: AtomicU64::new(0),
                done: AtomicU64::new(0),
                timing: Mutex::new(FrameTiming::default()),
                mapping: Mutex::new(BTreeMap::new()),
                samplers: Mutex::new(SamplerState {
                    made: HashMap::new(),
                    samplers: Vec::new(),
                    groups: HashMap::new(),
                }),
                texture_groups: Mutex::default(),
                constant_groups: Mutex::default(),
                upload_pool: Mutex::default(),
                layouts: Mutex::new(HashMap::new()),
                empty_group: std::ptr::null_mut(),
                dummies: Mutex::new(HashMap::new()),
                zero_constants: std::ptr::null_mut(),
                float32_filterable,
                depth32_float_stencil8: has(WGPUFeatureName_Depth32FloatStencil8),
                stage_limits: [
                    limits.maxStorageBuffersPerShaderStage,
                    limits.maxStorageTexturesPerShaderStage,
                    limits.maxSampledTexturesPerShaderStage,
                ],
                timestamps: None,
                allocated_bytes: AtomicU64::new(0),
            };
            inner.zero_constants = inner.buffer(CHUNK_TAIL, WGPUBufferUsage_Uniform | WGPUBufferUsage_CopyDst);
            let empty_layout = inner.group_layout(&[]);
            inner.empty_group = inner.bind_group(&empty_layout, &[]);
            if has(WGPUFeatureName_TimestampQuery) {
                let query_bytes = (TS_MAX_PASSES as u64) * 2 * 8;
                let mut slots = Vec::with_capacity(TS_SLOTS);
                let mut ok = true;
                for _ in 0..TS_SLOTS {
                    let qd = WGPUQuerySetDescriptor {
                        r#type: WGPUQueryType_Timestamp,
                        count: TS_MAX_PASSES * 2,
                        ..zeroed()
                    };
                    let query_set = wgpuDeviceCreateQuerySet(device, &qd);
                    let resolve_buf = inner.buffer(query_bytes, WGPUBufferUsage_QueryResolve | WGPUBufferUsage_CopySrc);
                    let readback_buf = inner.buffer(query_bytes, WGPUBufferUsage_CopyDst | WGPUBufferUsage_MapRead);
                    if query_set.is_null() || resolve_buf.is_null() || readback_buf.is_null() {
                        if !query_set.is_null() {
                            wgpuQuerySetDestroy(query_set);
                            wgpuQuerySetRelease(query_set);
                        }
                        if !resolve_buf.is_null() {
                            wgpuBufferDestroy(resolve_buf);
                            wgpuBufferRelease(resolve_buf);
                        }
                        if !readback_buf.is_null() {
                            wgpuBufferDestroy(readback_buf);
                            wgpuBufferRelease(readback_buf);
                        }
                        ok = false;
                        break;
                    }
                    slots.push(TimestampSlot { query_set, resolve_buf, readback_buf, in_use: false, passes: 0 });
                }
                if ok {
                    inner.timestamps = Some(Mutex::new(TimestampPool { slots, active: None }));
                } else {
                    for s in slots {
                        wgpuQuerySetDestroy(s.query_set);
                        wgpuQuerySetRelease(s.query_set);
                        wgpuBufferDestroy(s.resolve_buf);
                        wgpuBufferRelease(s.resolve_buf);
                        wgpuBufferDestroy(s.readback_buf);
                        wgpuBufferRelease(s.readback_buf);
                    }
                }
            }
            let mut info: WGPUAdapterInfo = zeroed();
            let name = if wgpuDeviceGetAdapterInfo(device, &mut info) == WGPUStatus_Success {
                let text = |s: WGPUStringView| match s.data.is_null() {
                    true => String::new(),
                    false => {
                        String::from_utf8_lossy(std::slice::from_raw_parts(s.data as *const u8, s.length)).into_owned()
                    }
                };
                let parts = [text(info.vendor), text(info.architecture), text(info.description)];
                wgpuAdapterInfoFreeMembers(info);
                parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
            } else {
                String::new()
            };
            let name = if name.is_empty() { "the browser's GPU".to_owned() } else { name };
            Ok(Device { inner: Arc::new(inner), name })
        }
    }

    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let mut desc = desc.clone();
        desc.width = desc.width.max(1);
        desc.height = if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) };
        desc.layers = desc.layers.max(1);
        desc.mips = if desc.dimension == Dimension::D1 { 1 } else { desc.mips.max(1) };
        let f = desc.format;
        // Every texture can be uploaded to, copied and read back, but depth with stencil.
        let mut usage =
            if f.has_stencil() { WGPUTextureUsage_None } else { WGPUTextureUsage_CopySrc | WGPUTextureUsage_CopyDst };
        if desc.usage.contains(Usage::SAMPLED) {
            usage |= WGPUTextureUsage_TextureBinding;
        }
        if desc.usage.contains(Usage::RENDER_TARGET) || desc.usage.contains(Usage::DEPTH) {
            usage |= WGPUTextureUsage_RenderAttachment;
        }
        if desc.usage.contains(Usage::STORAGE) && storage_capable(f) {
            usage |= WGPUTextureUsage_StorageBinding;
        }
        let physical = self.inner.texture_format(f);
        let twin = [self.inner.texture_format(if f.is_srgb() { f.linear() } else { f.srgb() })];
        let d3 = desc.dimension == Dimension::D3;
        let raw = WGPUTextureDescriptor {
            usage,
            dimension: match desc.dimension {
                Dimension::D1 => WGPUTextureDimension_1D,
                Dimension::D2 => WGPUTextureDimension_2D,
                Dimension::D3 => WGPUTextureDimension_3D,
            },
            size: WGPUExtent3D { width: desc.width, height: desc.height, depthOrArrayLayers: desc.layers },
            format: physical,
            mipLevelCount: desc.mips,
            sampleCount: 1,
            viewFormatCount: (desc.other_format && twin[0] != physical) as usize,
            viewFormats: twin.as_ptr(),
            ..zeroed()
        };
        let _ = d3;
        // SAFETY: a plain creation call on a description alive for it.
        let texture = unsafe { wgpuDeviceCreateTexture(self.inner.device, &raw) };
        if texture.is_null() {
            return Err(format!("WebGPU: no texture of {}x{} {:?}", desc.width, desc.height, f));
        }
        let bytes = desc.format.texture_bytes(desc.width, desc.height, desc.layers, desc.mips, d3);
        self.inner.allocated_bytes.fetch_add(bytes, Ordering::Relaxed);
        let shared =
            Arc::new(TextureResource { _device: self.inner.clone(), texture, usage, desc, destroy: true, bytes });
        let d = &shared.desc;
        let full = ViewDesc { dimension: d.view_dimension(), format: None, mips: 0..d.mips, layers: 0..d.layers };
        Ok(Texture { view: self.view(&shared, &full)? })
    }

    /// Another view of `t` (other mips or layers, a cube, the sRGB or linear twin).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.inner.texture, desc)
    }

    pub(super) fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let d = &tex.desc;
        let f = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let d3 = d.dimension == Dimension::D3;
        assert!(d3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        let layers = if d3 { 0..1 } else { layers };
        // An sRGB view of a texture with storage is not storage.
        let mut usage = tex.usage;
        if f.is_srgb() || !storage_capable(f) {
            usage &= !WGPUTextureUsage_StorageBinding;
        }
        let make =
            |dim: WGPUTextureViewDimension, aspect: WGPUTextureAspect, mips: Range<u32>, layers: Range<u32>, usage| {
                // A view of the depth of a depth-stencil texture has the depth's format.
                let depth_of_stencil = aspect == WGPUTextureAspect_DepthOnly && f.has_stencil();
                let view_format = if depth_of_stencil {
                    if self.inner.texture_format(f) == WGPUTextureFormat_Depth32FloatStencil8 {
                        WGPUTextureFormat_Depth32Float
                    } else {
                        WGPUTextureFormat_Depth24Plus
                    }
                } else {
                    self.inner.texture_format(f)
                };
                let desc = WGPUTextureViewDescriptor {
                    format: view_format,
                    dimension: dim,
                    baseMipLevel: mips.start,
                    mipLevelCount: mips.len() as u32,
                    baseArrayLayer: layers.start,
                    arrayLayerCount: layers.len() as u32,
                    aspect,
                    usage,
                    ..zeroed()
                };
                // SAFETY: a view of a texture the view keeps; the description is a local alive for the call.
                unsafe { wgpuTextureCreateView(tex.texture, &desc) }
            };
        let (width, height) = d.mip_size(mips.start);
        let read_aspect = if f.is_depth() { WGPUTextureAspect_DepthOnly } else { WGPUTextureAspect_All };
        let mut owned = Vec::new();
        let sampled = if d.usage.contains(Usage::SAMPLED) {
            let view = make(
                view_dimension(v.dimension),
                read_aspect,
                mips.clone(),
                layers.clone(),
                WGPUTextureUsage_TextureBinding,
            );
            owned.push(view);
            view
        } else {
            std::ptr::null_mut()
        };
        let one_mip = mips.len() == 1;
        // Targets are one layer each (WebGPU has no layered rendering): a 2D view per layer, or one 3D view and a
        // slice per layer.
        let mut targets = Vec::new();
        if one_mip && usage & WGPUTextureUsage_RenderAttachment != 0 {
            if d3 {
                let slices = (d.layers >> mips.start).max(1);
                let view = make(
                    WGPUTextureViewDimension_3D,
                    WGPUTextureAspect_All,
                    mips.clone(),
                    0..1,
                    WGPUTextureUsage_RenderAttachment,
                );
                owned.push(view);
                targets.extend((0..slices).map(|s| (view, s)));
            } else {
                for layer in layers.clone() {
                    let view = make(
                        WGPUTextureViewDimension_2D,
                        WGPUTextureAspect_All,
                        mips.clone(),
                        layer..layer + 1,
                        WGPUTextureUsage_RenderAttachment,
                    );
                    owned.push(view);
                    targets.push((view, DEPTH_SLICE_UNDEFINED));
                }
            }
        }
        let storage = if one_mip && usage & WGPUTextureUsage_StorageBinding != 0 {
            let dim = match v.dimension {
                ViewDimension::Cube | ViewDimension::CubeArray => WGPUTextureViewDimension_2DArray,
                other => view_dimension(other),
            };
            let view = make(dim, WGPUTextureAspect_All, mips.clone(), layers.clone(), WGPUTextureUsage_StorageBinding);
            owned.push(view);
            view
        } else {
            std::ptr::null_mut()
        };
        Ok(View {
            inner: Arc::new(ViewInner {
                texture: tex.clone(),
                id: self.inner.id(),
                sampled,
                storage,
                targets,
                owned,
                mips,
                layers,
            }),
            width,
            height,
        })
    }

    /// An RGBA8 texture to draw into and sample.
    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let usage = Usage::RENDER_TARGET | Usage::SAMPLED;
        self.create_texture(&TextureDesc::d2(width, height, Format::Rgba8Unorm, usage))
    }

    /// The sampler of `desc` (made once).
    pub fn create_sampler(&self, desc: &SamplerDesc) -> Result<Sampler, String> {
        let mut state = self.inner.samplers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = state.made.get(desc) {
            return Ok(Sampler { id });
        }
        let linear = desc.min == Filter::Linear && desc.mag == Filter::Linear && desc.mip == Filter::Linear;
        let raw = WGPUSamplerDescriptor {
            addressModeU: address(desc.address[0]),
            addressModeV: address(desc.address[1]),
            addressModeW: address(desc.address[2]),
            magFilter: filter(desc.mag),
            minFilter: filter(desc.min),
            mipmapFilter: match desc.mip {
                Filter::Nearest => WGPUMipmapFilterMode_Nearest,
                Filter::Linear => WGPUMipmapFilterMode_Linear,
            },
            lodMinClamp: 0.0,
            lodMaxClamp: 32.0,
            compare: desc.compare.map_or(WGPUCompareFunction_Undefined, compare),
            // Anisotropy needs every filter linear.
            maxAnisotropy: if linear { desc.anisotropy.clamp(1, 16) as u16 } else { 1 },
            ..zeroed()
        };
        // SAFETY: a plain creation call; samplers live as long as the device.
        let sampler = unsafe { wgpuDeviceCreateSampler(self.inner.device, &raw) };
        let id = state.samplers.len() as u32;
        state.samplers.push(sampler);
        state.made.insert(*desc, id);
        Ok(Sampler { id })
    }

    /// The page's canvas (`#canvas`) as a swap chain, at the window's size.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let (w, h) = (window.width(), window.height());
        // emdawnwebgpu reads the selector up to its NUL, whatever the length says.
        let selector = c"#canvas";
        let source = WGPUEmscriptenSurfaceSourceCanvasHTMLSelector {
            chain: WGPUChainedStruct {
                next: std::ptr::null_mut(),
                sType: WGPUSType_EmscriptenSurfaceSourceCanvasHTMLSelector,
            },
            selector: WGPUStringView { data: selector.as_ptr(), length: selector.count_bytes() },
        };
        let desc = WGPUSurfaceDescriptor { nextInChain: (&raw const source.chain).cast_mut(), ..zeroed() };
        // SAFETY: the description chains a local alive for the call.
        let surface = unsafe { wgpuInstanceCreateSurface(self.inner.instance, &desc) };
        if surface.is_null() {
            return Err("WebGPU: no surface on the canvas".into());
        }
        let mut s = Swapchain {
            inner: self.inner.clone(),
            surface,
            size: (w.max(1), h.max(1)),
            configured: false,
            current: None,
            wanted: None,
        };
        self.build_swapchain(&mut s, w.max(1), h.max(1))?;
        Ok(s)
    }

    pub(super) fn build_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.configure(width, height);
        Ok(())
    }

    /// Submits the frame drawn directly into the acquired canvas texture, which the browser shows when the page's
    /// frame returns. The fence value is the list's.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, _vsync: bool) -> Result<u64, String> {
        list.end_passes();
        let mut ts_readback: Option<(usize, WGPUBuffer, u32)> = None;
        if list.error.is_none()
            && let Some(pool) = &self.inner.timestamps
        {
            let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(idx) = pool.active.take() {
                let slot = &mut pool.slots[idx];
                if slot.passes > 0 {
                    let count = slot.passes * 2;
                    let bytes = count as u64 * 8;
                    // SAFETY: `list.encoder` is open and has no active pass; slot buffers live for the device.
                    unsafe {
                        wgpuCommandEncoderResolveQuerySet(list.encoder, slot.query_set, 0, count, slot.resolve_buf, 0);
                        wgpuCommandEncoderCopyBufferToBuffer(
                            list.encoder,
                            slot.resolve_buf,
                            0,
                            slot.readback_buf,
                            0,
                            bytes,
                        );
                    }
                    ts_readback = Some((idx, slot.readback_buf, count));
                } else {
                    slot.in_use = false;
                }
            }
        }
        let value = self.submit(list);
        match (&value, ts_readback) {
            (Ok(_), Some((idx, readback_buf, count))) => {
                let info = WGPUBufferMapCallbackInfo {
                    nextInChain: std::ptr::null_mut(),
                    mode: WGPUCallbackMode_AllowSpontaneous,
                    callback: Some(timestamp_mapped),
                    userdata1: Box::into_raw(Box::new((self.inner.clone(), idx, count))) as *mut c_void,
                    userdata2: std::ptr::null_mut(),
                };
                // SAFETY: `readback_buf` is not mapped (`in_use` prevents reuse) and holds `count * 8` bytes.
                unsafe { wgpuBufferMapAsync(readback_buf, WGPUMapMode_Read, 0, (count as usize) * 8, info) };
            }
            (Err(_), Some((idx, _, _))) => {
                if let Some(pool) = &self.inner.timestamps {
                    let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
                    pool.slots[idx].in_use = false;
                    pool.slots[idx].passes = 0;
                }
            }
            (Ok(v), None) if self.inner.timestamps.is_none() => {
                let mut t = self.inner.timing.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(start) = t.open.take() {
                    t.presents.push_back((*v, start));
                }
            }
            _ => {}
        }
        // Release our reference to the canvas texture; WebGPU keeps it alive until presented.
        s.current = None;
        if let Some((w, h)) = s.wanted.take() {
            s.configure(w, h);
        }
        value
    }

    /// Gives the chain's buffers a new size at the end of the next [`Device::present`].
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        s.wanted = Some((width.max(1), height.max(1)));
        Ok(())
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader SPIR-V, without vertex
    /// buffers, depth, blending or culling.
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

    pub(super) fn module(&self, t: &Translated) -> WGPUShaderModule {
        let source = WGPUShaderSourceWGSL {
            chain: WGPUChainedStruct { next: std::ptr::null_mut(), sType: WGPUSType_ShaderSourceWGSL },
            code: label(&t.wgsl),
        };
        let desc =
            WGPUShaderModuleDescriptor { nextInChain: (&raw const source.chain).cast_mut(), label: label(&t.entry) };
        // SAFETY: the description chains a local alive for the call.
        unsafe { wgpuDeviceCreateShaderModule(self.inner.device, &desc) }
    }

    /// The pipeline layout of `entries` (four groups, empty ones too), with the groups' layouts.
    /// An error when a stage of `entry` binds more storage buffers, storage textures or sampled textures than the
    /// device allows (browsers give as few as 8 storage buffers, 4 storage textures and 16 sampled textures): WebGPU
    /// would make an invalid pipeline, and every command buffer that uses it would be rejected, the frame black.
    pub(super) fn check_limits(&self, entries: &[Vec<Entry>; 4], entry: &str) -> Result<(), String> {
        for stage in [WGPUShaderStage_Vertex, WGPUShaderStage_Fragment, WGPUShaderStage_Compute] {
            let mut counts = [0u32; 3];
            for e in entries.iter().flatten().filter(|e| e.visibility & stage != 0) {
                match e.kind {
                    EntryKind::Buffer { .. } => counts[0] += 1,
                    EntryKind::StorageTexture { .. } => counts[1] += 1,
                    EntryKind::Texture { .. } => counts[2] += 1,
                    EntryKind::Uniform { .. } | EntryKind::Sampler { .. } => {}
                }
            }
            let names = ["storage buffers", "storage textures", "sampled textures"];
            for ((count, limit), name) in counts.into_iter().zip(self.inner.stage_limits).zip(names) {
                if count > limit {
                    return Err(format!("WebGPU: {entry} binds {count} {name} in a stage, the GPU allows {limit}"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn layout(&self, entries: &[Vec<Entry>; 4]) -> (WGPUPipelineLayout, [Arc<GroupLayout>; 4]) {
        let groups = [0, 1, 2, 3].map(|g| self.inner.group_layout(&entries[g]));
        let raw: Vec<WGPUBindGroupLayout> = groups.iter().map(|g| g.layout).collect();
        let desc = WGPUPipelineLayoutDescriptor { bindGroupLayoutCount: 4, bindGroupLayouts: raw.as_ptr(), ..zeroed() };
        // SAFETY: the description points at a local alive for the call.
        (unsafe { wgpuDeviceCreatePipelineLayout(self.inner.device, &desc) }, groups)
    }

    /// A graphics pipeline of `d` (shaders in SPIR-V; vertex attributes by their locations).
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        let vs = load_stage(d.vs, WGPUShaderStage_Vertex)?;
        let ps = d.ps.map(|ps| load_stage(ps, WGPUShaderStage_Fragment)).transpose()?;
        let stages: Vec<&Translated> = std::iter::once(&vs).chain(&ps).collect();
        let entries = merge(&stages)?;
        self.check_limits(&entries, &vs.entry)?;
        let (layout, groups) = self.layout(&entries);
        let attributes: Vec<Vec<WGPUVertexAttribute>> = d
            .vertex
            .iter()
            .map(|l| {
                l.attributes
                    .iter()
                    .map(|a| WGPUVertexAttribute {
                        nextInChain: std::ptr::null_mut(),
                        format: vertex_format(a.format),
                        offset: a.offset as u64,
                        shaderLocation: a.location,
                    })
                    .collect()
            })
            .collect();
        let buffers: Vec<WGPUVertexBufferLayout> = d
            .vertex
            .iter()
            .zip(&attributes)
            .map(|(l, a)| WGPUVertexBufferLayout {
                nextInChain: std::ptr::null_mut(),
                stepMode: if l.instance { WGPUVertexStepMode_Instance } else { WGPUVertexStepMode_Vertex },
                arrayStride: l.stride as u64,
                attributeCount: a.len(),
                attributes: a.as_ptr(),
            })
            .collect();
        let blends: Vec<Option<WGPUBlendState>> = d
            .targets
            .iter()
            .map(|t| {
                t.blend.map(|b| WGPUBlendState {
                    color: WGPUBlendComponent {
                        operation: blend_op(b.color.op),
                        srcFactor: blend_factor(b.color.src),
                        dstFactor: blend_factor(b.color.dst),
                    },
                    alpha: WGPUBlendComponent {
                        operation: blend_op(b.alpha.op),
                        srcFactor: blend_factor(b.alpha.src),
                        dstFactor: blend_factor(b.alpha.dst),
                    },
                })
            })
            .collect();
        let targets: Vec<WGPUColorTargetState> = d
            .targets
            .iter()
            .zip(&blends)
            .map(|(t, b)| WGPUColorTargetState {
                nextInChain: std::ptr::null_mut(),
                format: format(t.format),
                blend: b.as_ref().map_or(std::ptr::null(), |b| b as *const _),
                writeMask: (t.write_mask & 15) as WGPUColorWriteMask,
            })
            .collect();
        let depth = d.depth.map(|z| {
            let face = match z.stencil {
                Some(s) => WGPUStencilFaceState {
                    compare: compare(s.compare),
                    failOp: stencil_op(s.fail),
                    depthFailOp: stencil_op(s.depth_fail),
                    passOp: stencil_op(s.pass),
                },
                None => WGPUStencilFaceState {
                    compare: WGPUCompareFunction_Always,
                    failOp: WGPUStencilOperation_Keep,
                    depthFailOp: WGPUStencilOperation_Keep,
                    passOp: WGPUStencilOperation_Keep,
                },
            };
            WGPUDepthStencilState {
                nextInChain: std::ptr::null_mut(),
                format: self.inner.texture_format(z.format),
                depthWriteEnabled: if z.write { WGPUOptionalBool_True } else { WGPUOptionalBool_False },
                depthCompare: compare(z.compare),
                stencilFront: face,
                stencilBack: face,
                stencilReadMask: z.stencil.map_or(0xFF, |s| s.read_mask as u32),
                stencilWriteMask: z.stencil.map_or(0, |s| s.write_mask as u32),
                depthBias: z.bias,
                depthBiasSlopeScale: z.slope_bias,
                depthBiasClamp: z.bias_clamp,
            }
        });
        let vs_module = self.module(&vs);
        let ps_module = ps.as_ref().map(|p| self.module(p));
        let fragment = ps.as_ref().zip(ps_module).map(|(p, m)| WGPUFragmentState {
            nextInChain: std::ptr::null_mut(),
            module: m,
            entryPoint: label(&p.entry),
            constantCount: 0,
            constants: std::ptr::null(),
            targetCount: targets.len(),
            targets: targets.as_ptr(),
        });
        let line = matches!(d.topology, Topology::LineList | Topology::LineStrip | Topology::PointList);
        let desc = WGPURenderPipelineDescriptor {
            nextInChain: std::ptr::null_mut(),
            label: label(&vs.entry),
            layout,
            vertex: WGPUVertexState {
                nextInChain: std::ptr::null_mut(),
                module: vs_module,
                entryPoint: label(&vs.entry),
                constantCount: 0,
                constants: std::ptr::null(),
                bufferCount: buffers.len(),
                buffers: buffers.as_ptr(),
            },
            primitive: WGPUPrimitiveState {
                nextInChain: std::ptr::null_mut(),
                topology: topology(d.topology),
                stripIndexFormat: WGPUIndexFormat_Undefined,
                // D3D's clip space: a clockwise triangle is a front face.
                frontFace: WGPUFrontFace_CW,
                cullMode: match d.cull {
                    Cull::None => WGPUCullMode_None,
                    Cull::Front => WGPUCullMode_Front,
                    Cull::Back => WGPUCullMode_Back,
                },
                unclippedDepth: 0,
            },
            depthStencil: depth.as_ref().map_or(std::ptr::null(), |z| z as *const _),
            multisample: WGPUMultisampleState {
                nextInChain: std::ptr::null_mut(),
                count: 1,
                mask: !0,
                alphaToCoverageEnabled: 0,
            },
            fragment: fragment.as_ref().map_or(std::ptr::null(), |f| f as *const _),
        };
        let _ = line;
        // SAFETY: the description points at locals alive for the call; the modules and layout are released after
        // (the pipeline keeps them).
        let pipeline = unsafe {
            let p = wgpuDeviceCreateRenderPipeline(self.inner.device, &desc);
            wgpuShaderModuleRelease(vs_module);
            if let Some(m) = ps_module {
                wgpuShaderModuleRelease(m);
            }
            wgpuPipelineLayoutRelease(layout);
            p
        };
        if pipeline.is_null() {
            return Err(format!("WebGPU: no render pipeline of {}", vs.entry));
        }
        Ok(Pipeline {
            inner: Arc::new(PipelineInner { inner: self.inner.clone(), raw: Raw::Render(pipeline), groups }),
        })
    }

    /// A compute pipeline of compute shader SPIR-V.
    pub fn create_compute_pipeline(&self, cs: &[u8]) -> Result<Pipeline, String> {
        let cs = load_stage(cs, WGPUShaderStage_Compute)?;
        self.check_limits(&cs.entries, &cs.entry)?;
        let (layout, groups) = self.layout(&cs.entries);
        let module = self.module(&cs);
        let desc = WGPUComputePipelineDescriptor {
            nextInChain: std::ptr::null_mut(),
            label: label(&cs.entry),
            layout,
            compute: WGPUComputeState {
                nextInChain: std::ptr::null_mut(),
                module,
                entryPoint: label(&cs.entry),
                constantCount: 0,
                constants: std::ptr::null(),
            },
        };
        // SAFETY: as for render pipelines.
        let pipeline = unsafe {
            let p = wgpuDeviceCreateComputePipeline(self.inner.device, &desc);
            wgpuShaderModuleRelease(module);
            wgpuPipelineLayoutRelease(layout);
            p
        };
        if pipeline.is_null() {
            return Err(format!("WebGPU: no compute pipeline of {}", cs.entry));
        }
        Ok(Pipeline {
            inner: Arc::new(PipelineInner { inner: self.inner.clone(), raw: Raw::Compute(pipeline), groups }),
        })
    }

    /// Live estimated bytes held by WebGPU buffers and textures created by this device.
    pub fn memory_used(&self) -> u64 {
        self.inner.allocated_bytes.load(Ordering::Relaxed)
    }

    /// Browsers do not expose adapter VRAM budgets.
    pub fn vram_budget(&self) -> u64 {
        0
    }

    /// Browsers have no timestamps between commands (only at the bounds of passes).
    pub fn create_timestamps(&self, _count: u32) -> Result<TimestampHeap, String> {
        Err("WebGPU: no timestamps between commands".into())
    }

    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        Err("WebGPU: no timestamps between commands".into())
    }

    /// A buffer of `size` bytes: in GPU memory, or for [`BufferUsage::MAP_READ`] one the GPU copies into and lists
    /// map for reading when they are done ([`Device::read_buffer_now`]).
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let map = usage.contains(BufferUsage::MAP_READ);
        let flags = if map {
            WGPUBufferUsage_MapRead | WGPUBufferUsage_CopyDst
        } else {
            WGPUBufferUsage_CopySrc
                | WGPUBufferUsage_CopyDst
                | WGPUBufferUsage_Uniform
                | WGPUBufferUsage_Storage
                | WGPUBufferUsage_Vertex
                | WGPUBufferUsage_Index
                | WGPUBufferUsage_Indirect
        };
        let buffer = self.inner.buffer(size, flags);
        if buffer.is_null() {
            return Err(format!("WebGPU: no buffer of {size} bytes"));
        }
        self.inner.allocated_bytes.fetch_add(size, Ordering::Relaxed);
        Ok(Buffer {
            inner: Arc::new(BufferInner {
                _device: self.inner.clone(),
                buffer,
                id: self.inner.id(),
                size,
                read: map.then(|| Mutex::new(vec![0; size as usize])),
            }),
            size,
            usage,
        })
    }

    /// Fails: a browser cannot wait for the GPU.
    pub fn read_buffer(&self, _b: &Buffer) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer as the last list that copied into it left them, once
    /// [`Device::reached`] its fence value.
    pub fn read_buffer_now(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        let read = b.inner.read.as_ref().expect("reading back a buffer without MAP_READ");
        Ok(read.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// Fails: a browser cannot wait for the GPU.
    pub fn read_buffer_start(&self, _b: &Buffer, _len: u64) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        let desc: WGPUCommandEncoderDescriptor = zeroed();
        // SAFETY: a plain creation call.
        let encoder = unsafe { wgpuDeviceCreateCommandEncoder(self.inner.device, &desc) };
        Ok(CommandList {
            inner: self.inner.clone(),
            encoder,
            render: std::ptr::null_mut(),
            compute_pass: std::ptr::null_mut(),
            bundle: None,
            uploads: Vec::new(),
            keep: Vec::new(),
            groups: Vec::new(),
            maps: Vec::new(),
            pipelines: [None, None],
            compute: false,
            targets: None,
            binds: [Binds::default(), Binds::default()],
            draw: DrawState::default(),
            storage: [false; 2],
            uav_written: false,
            error: None,
        })
    }

    /// Closes and submits `lists` in order (backlog G-12.2).
    pub fn submit_many(&self, lists: Vec<CommandList>) -> Result<u64, String> {
        let mut last = self.last_submitted_fence();
        for list in lists {
            last = self.submit(list)?;
        }
        Ok(last)
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it (and the
    /// read-back buffers it copied into are read). An error of the list's draws comes out here.
    pub fn submit(&self, mut list: CommandList) -> Result<u64, String> {
        let i = &self.inner;
        list.end_passes();
        if let Some(e) = list.error.take() {
            return Err(e);
        }
        let value = i.submitted.fetch_add(1, Ordering::SeqCst) + 1;
        i.timing.lock().unwrap_or_else(|e| e.into_inner()).open.get_or_insert_with(std::time::Instant::now);
        // Retire groups and idle upload chunks from old scenes even when caches never fill.
        if value.is_multiple_of(64) {
            i.texture_groups.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, g| value - g.last_submit <= 64);
            i.constant_groups.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, g| value - g.last_submit <= 64);
            i.retire_upload_chunks(value);
        }
        // SAFETY: each upload buffer belongs to this list; its word-aligned data is live for the write. Resources
        // stay alive until the commands are queued (WebGPU keeps them from there).
        unsafe {
            let desc: WGPUCommandBufferDescriptor = zeroed();
            let commands = wgpuCommandEncoderFinish(list.encoder, &desc);
            for chunk in &list.uploads {
                if !chunk.data.is_empty() {
                    wgpuQueueWriteBuffer(i.queue, chunk.buffer, 0, chunk.data.as_ptr().cast(), chunk.data.len());
                }
            }
            wgpuQueueSubmit(i.queue, 1, &commands);
            wgpuCommandBufferRelease(commands);
            let uploads = std::mem::take(&mut list.uploads);
            if !uploads.is_empty() {
                let mut pool = i.upload_pool.lock().unwrap_or_else(|e| e.into_inner());
                for chunk in uploads {
                    pool.in_flight.push_back((value, chunk));
                }
            }
            let done = WGPUQueueWorkDoneCallbackInfo {
                nextInChain: std::ptr::null_mut(),
                mode: WGPUCallbackMode_AllowSpontaneous,
                callback: Some(work_done),
                userdata1: Arc::into_raw(i.clone()) as *mut c_void,
                userdata2: value as usize as *mut c_void,
            };
            wgpuQueueOnSubmittedWorkDone(i.queue, done);
            let maps = std::mem::take(&mut list.maps);
            if !maps.is_empty() {
                *i.mapping.lock().unwrap_or_else(|e| e.into_inner()).entry(value).or_default() += maps.len() as u32;
            }
            for b in maps {
                let size = b.size as usize;
                let buffer = b.buffer;
                let info = WGPUBufferMapCallbackInfo {
                    nextInChain: std::ptr::null_mut(),
                    mode: WGPUCallbackMode_AllowSpontaneous,
                    callback: Some(mapped),
                    userdata1: Box::into_raw(Box::new((i.clone(), b, value))) as *mut c_void,
                    userdata2: std::ptr::null_mut(),
                };
                wgpuBufferMapAsync(buffer, WGPUMapMode_Read, 0, size, info);
            }
        }
        Ok(value)
    }

    /// WebGPU has a single queue: falls back to a normal command list.
    pub fn compute_command_list(&self) -> Result<CommandList, String> {
        self.command_list()
    }

    /// WebGPU has a single queue: submits on the main queue.
    pub fn submit_compute(&self, list: CommandList, _wait_direct: Option<u64>) -> Result<u64, String> {
        self.submit(list)
    }

    /// Returns at once: a browser cannot wait for the GPU.
    pub fn wait_compute(&self, _value: u64) -> Result<(), String> {
        Ok(())
    }

    /// WebGPU exposes a single device queue without a separate async compute queue.
    pub fn supports_async_compute(&self) -> bool {
        false
    }

    /// Returns at once: a browser cannot wait for the GPU ([`Device::reached`] says when it is done).
    pub fn wait(&self, _value: u64) -> Result<(), String> {
        Ok(())
    }

    /// How long the GPU worked on the presented frames it finished since the last call, in milliseconds, and their
    /// number (`None` when none did).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        let mut t = self.inner.timing.lock().unwrap_or_else(|e| e.into_inner());
        let frames = std::mem::take(&mut t.frames);
        (frames > 0).then(|| (std::mem::take(&mut t.busy_ms), frames))
    }

    /// Fence value of the most recently submitted command list (0 if none submitted yet).
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner.submitted.load(Ordering::SeqCst)
    }

    /// Whether the GPU has reached fence `value` (of [`Device::submit`]) and the read-back buffers of the lists up
    /// to it are read.
    pub fn reached(&self, value: u64) -> bool {
        let i = &self.inner;
        i.done.load(Ordering::SeqCst) >= value
            && i.mapping.lock().unwrap_or_else(|e| e.into_inner()).range(..=value).next().is_none()
    }

    /// Total upload chunks allocated so far across pooled lists.
    pub fn upload_chunks_made(&self) -> u64 {
        self.inner.upload_pool.lock().unwrap_or_else(|e| e.into_inner()).made
    }

    /// Returns at once, as [`Device::wait`].
    pub fn wait_idle(&self) -> Result<(), String> {
        Ok(())
    }

    /// Browsers have no ray queries.
    pub fn ray_queries(&self) -> bool {
        false
    }

    /// WebGPU uses per-material bindings rather than bindless descriptor arrays.
    pub fn bindless(&self) -> bool {
        false
    }

    /// Core WebGPU storage textures do not include `R8Unorm`/`R16Float`/`Rg16Float`/`R11G11B10Float`.
    pub fn compact_storage(&self) -> bool {
        false
    }

    /// Core WebGPU forbids non-zero `firstInstance` in `drawIndexedIndirect` without `indirect-first-instance`.
    pub fn supports_indirect_first_instance(&self) -> bool {
        false
    }

    pub fn bindless_index(&self, _v: &View) -> Option<u32> {
        None
    }

    /// Fails: a browser cannot wait for the GPU ([`Device::read_back_start`] does not).
    pub fn read_back(&self, _v: &View) -> Result<Vec<u8>, String> {
        Err(NO_WAIT.into())
    }

    /// Starts copying the view's first mip and layer (not block-compressed) to memory; [`Device::read_back_take`]
    /// has the pixels once the GPU is done.
    pub fn read_back_start(&self, v: &View) -> Result<PendingReadBack, String> {
        let (row, rows) = v.desc().format.rows(v.width, v.height);
        // Rows of a texture copy start at multiples of 256 bytes.
        let pitch = row.next_multiple_of(256);
        let buffer = self.create_buffer(pitch as u64 * rows as u64, BufferUsage::MAP_READ)?;
        let mut list = self.command_list()?;
        list.copy_view_to_buffer(v, &buffer, pitch, rows);
        let fence = self.submit(list)?;
        Ok(PendingReadBack { buffer, fence, row, pitch })
    }

    /// The pixels of a [`Device::read_back_start`] as tightly packed rows, top row first, once the GPU copied them.
    pub fn read_back_take(&self, r: &PendingReadBack) -> Option<Result<Vec<u8>, String>> {
        if !self.reached(r.fence) {
            return None;
        }
        Some(self.read_buffer_now(&r.buffer).map(|data| {
            let (row, pitch) = (r.row as usize, r.pitch as usize);
            data.chunks(pitch).flat_map(|line| &line[..row.min(line.len())]).copied().collect()
        }))
    }

    /// Browsers print validation errors in the console.
    pub fn debug_messages(&self) -> Vec<String> {
        Vec::new()
    }
}

pub(super) const NO_WAIT: &str = "WebGPU: a browser page cannot wait for the GPU";

/// A copy of a texture on its way to memory ([`Device::read_back_start`]).
pub struct PendingReadBack {
    pub(super) buffer: Buffer,
    pub(super) fence: u64,
    /// Bytes of a row of pixels, and between rows in `buffer`.
    pub(super) row: u32,
    pub(super) pitch: u32,
}

/// The queue's callback for a list the GPU is done with: `userdata1` holds a reference to the device's [`Inner`],
/// `userdata2` the fence value.
pub(super) unsafe extern "C" fn work_done(
    _status: WGPUQueueWorkDoneStatus,
    _m: WGPUStringView,
    inner: *mut c_void,
    value: *mut c_void,
) {
    // SAFETY: `submit` leaked one reference for this call.
    let inner = unsafe { Arc::from_raw(inner as *const Inner) };
    inner.finished(value as usize as u64);
}

/// Timestamp read-back callback: sums GPU pass durations (in ms), feeds `FrameTiming`, and frees the slot.
pub(super) unsafe extern "C" fn timestamp_mapped(
    status: WGPUMapAsyncStatus,
    _m: WGPUStringView,
    data: *mut c_void,
    _: *mut c_void,
) {
    // SAFETY: `present` leaked the box for this call.
    let (inner, idx, count) = *unsafe { Box::from_raw(data as *mut (Arc<Inner>, usize, u32)) };
    let mut gpu_ms: Option<f32> = None;
    if let Some(pool) = &inner.timestamps {
        let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
        let slot = &mut pool.slots[idx];
        if status == WGPUMapAsyncStatus_Success {
            let mut vals = [0u64; (TS_MAX_PASSES * 2) as usize];
            let n = (count as usize).min(vals.len());
            // SAFETY: `readback_buf` is mapped for reading over `n * 8` bytes.
            unsafe {
                wgpuBufferReadMappedRange(slot.readback_buf, 0, vals.as_mut_ptr() as *mut c_void, n * 8);
                wgpuBufferUnmap(slot.readback_buf);
            }
            let mut total_ns: u64 = 0;
            for &[start, end] in vals[..n].as_chunks::<2>().0 {
                total_ns = total_ns.saturating_add(end.saturating_sub(start));
            }
            gpu_ms = Some((total_ns as f64 * 1e-6) as f32);
        }
        slot.in_use = false;
        slot.passes = 0;
    }
    if let Some(ms) = gpu_ms {
        let mut t = inner.timing.lock().unwrap_or_else(|e| e.into_inner());
        t.busy_ms += ms;
        t.frames += 1;
    }
}

/// A read-back buffer's mapping callback: reads its contents, unmaps it, and counts it as read.
pub(super) unsafe extern "C" fn mapped(
    status: WGPUMapAsyncStatus,
    _m: WGPUStringView,
    data: *mut c_void,
    _: *mut c_void,
) {
    // SAFETY: `submit` leaked the box for this call.
    let (inner, b, value) = *unsafe { Box::from_raw(data as *mut (Arc<Inner>, Arc<BufferInner>, u64)) };
    if status == WGPUMapAsyncStatus_Success
        && let Some(read) = &b.read
    {
        let mut out = read.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the buffer is mapped for reading over its whole size, and `out` holds as many bytes.
        unsafe {
            wgpuBufferReadMappedRange(b.buffer, 0, out.as_mut_ptr() as *mut c_void, out.len());
            wgpuBufferUnmap(b.buffer);
        }
    }
    let mut mapping = inner.mapping.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(n) = mapping.get_mut(&value) {
        *n -= 1;
        if *n == 0 {
            mapping.remove(&value);
        }
    }
}
