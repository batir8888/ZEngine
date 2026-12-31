//! D3D12 device initialization, resource creation, swapchain, and queue submission.

use super::*;

/// A D3D12 device on the high-performance adapter, with one direct queue.
pub struct Device {
    pub(super) factory: IDXGIFactory6,
    /// The debug layer's messages (with `debug`).
    pub(super) info: Option<ID3D12InfoQueue>,
    /// DXGI's (swap chains), with `debug`.
    pub(super) dxgi_info: Option<IDXGIInfoQueue>,
    /// The device's adapter, asked how much memory the process uses.
    pub(super) memory: Option<IDXGIAdapter3>,
    /// The adapter's name.
    pub name: String,
    /// Last, see [`Inner::teardown`].
    pub(super) inner: Arc<Inner>,
}

// Both are accessed under the shared driver initialization/teardown lock. The
// debug layer is process-wide. Enabling it with a live device removes that device.
pub(super) static LIVE_DEVICES: AtomicU32 = AtomicU32::new(0);
static DEBUG_ENABLED: AtomicBool = AtomicBool::new(false);

impl Device {
    /// The first hardware adapter that makes a feature level 11.0 device of resource binding tier 2 or more, by GPU
    /// preference: the fastest GPU, or with `ZENGINE_GPU_PREFERENCE=low-power` the most frugal one (the integrated GPU of
    /// a laptop, to measure what a game costs there). `debug` turns on the D3D12 debug layer for the whole process
    /// (from then on every device has it). Request it before creating any devices. A late request
    /// while a non-debug device is live fails without invalidating it. See [`Device::debug_messages`].
    pub fn new(debug: bool) -> Result<Device, String> {
        let _driver = crate::driver::lock();
        // SAFETY: plain D3D12/DXGI calls; every out pointer is a local that outlives the call.
        unsafe {
            let mut flags = DXGI_CREATE_FACTORY_FLAGS(0);
            if debug {
                if !DEBUG_ENABLED.load(Ordering::Relaxed) {
                    if LIVE_DEVICES.load(Ordering::Relaxed) != 0 {
                        return Err("D3D12: enable the debug layer before creating the first live device".into());
                    }
                    let mut layer: Option<ID3D12Debug> = None;
                    check("debug layer (Graphics Tools not installed?)", D3D12GetDebugInterface(&mut layer))?;
                    layer.ok_or("D3D12 debug layer unavailable")?.EnableDebugLayer();
                    DEBUG_ENABLED.store(true, Ordering::Relaxed);
                }
                flags = DXGI_CREATE_FACTORY_DEBUG;
            }
            let factory: IDXGIFactory6 = check("DXGI factory", CreateDXGIFactory2(flags))?;
            let preference = match std::env::var("ZENGINE_GPU_PREFERENCE").as_deref() {
                Ok("low-power") => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
                _ => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            };
            let mut found = None;
            for i in 0.. {
                let Ok(adapter) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, preference) else {
                    break;
                };
                let desc = check("adapter description", adapter.GetDesc1())?;
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                    continue;
                }
                let mut device: Option<ID3D12Device> = None;
                if D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).is_ok()
                    && let Some(device) = device
                {
                    let name = desc.Description.as_slice();
                    let name = name.split_once(|&c| c == 0).map_or(name, |(name, _)| name);
                    found = Some((device, String::from_utf16_lossy(name), desc.VendorId, desc.DeviceId));
                    break;
                }
            }
            let (device, name, vendor_id, device_id) = found.ok_or("D3D12: no hardware adapter makes a device")?;
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
            check(
                "feature query",
                device.CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS,
                    (&raw mut options).cast(),
                    size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
                ),
            )?;
            // Tier 1 reads 16 samplers per stage at most.
            if options.ResourceBindingTier.0 < D3D12_RESOURCE_BINDING_TIER_2.0 {
                return Err(format!("D3D12: {name} has resource binding tier 1"));
            }
            // All shaders are DXIL of shader model 6.0 at least; SM 6.6 + Tier 3 enables bindless.
            let mut model = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_6 };
            let has_model = device.CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut model).cast(),
                size_of::<D3D12_FEATURE_DATA_SHADER_MODEL>() as u32,
            );
            if has_model.is_err() || model.HighestShaderModel.0 < D3D_SHADER_MODEL_6_0.0 {
                return Err(format!("D3D12: {name} has no shader model 6"));
            }
            let mut bindless_on = model.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0
                && options.ResourceBindingTier.0 >= D3D12_RESOURCE_BINDING_TIER_3.0;
            let mut options5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
            let ray_queries = device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS5,
                    (&raw mut options5).cast(),
                    size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS5>() as u32,
                )
                .is_ok()
                && options5.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0;
            let queue: ID3D12CommandQueue = check(
                "command queue",
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                }),
            )?;
            let fence: ID3D12Fence = check("fence", device.CreateFence(0, D3D12_FENCE_FLAG_NONE))?;
            let event = check("fence event", CreateEventW(None, false, false, PCWSTR::null()))?;
            let compute = (|| -> Option<ComputeQueue> {
                let cq: ID3D12CommandQueue = device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                        ..Default::default()
                    })
                    .ok()?;
                let cf: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
                let ce = CreateEventW(None, false, false, PCWSTR::null()).ok()?;
                Some(ComputeQueue {
                    queue: cq,
                    fence: cf,
                    signalled: AtomicU64::new(0),
                    event: ce,
                    in_flight: Mutex::new(Vec::new()),
                    recycled: Mutex::new(Vec::new()),
                })
            })();
            let info = if debug { device.cast::<ID3D12InfoQueue>().ok() } else { None };
            if let Some(q) = &info {
                // Targets are cleared to any colour (camera backgrounds), so a clear value fixed at creation would
                // rarely match: the debug layer's remarks about it are noise (wgpu silences them too).
                let mut ids = [
                    D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE,
                    D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE,
                    // ShadowCaster passes of users' shaders return a colour no shadow map has.
                    D3D12_MESSAGE_ID_CREATEGRAPHICSPIPELINESTATE_RENDERTARGETVIEW_NOT_SET,
                ];
                let filter = D3D12_INFO_QUEUE_FILTER {
                    DenyList: D3D12_INFO_QUEUE_FILTER_DESC {
                        NumIDs: ids.len() as u32,
                        pIDList: ids.as_mut_ptr(),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                check("debug message filter", q.PushStorageFilter(&filter))?;
                // Windows 11 and newer debug layers.
                if let Ok(q1) = q.cast::<ID3D12InfoQueue1>() {
                    let mut cookie = 0;
                    let flags = D3D12_MESSAGE_CALLBACK_FLAG_NONE;
                    check(
                        "debug message callback",
                        q1.RegisterMessageCallback(Some(print_debug_error), flags, std::ptr::null_mut(), &mut cookie),
                    )?;
                }
            }
            let dxgi_info = if debug { DXGIGetDebugInterface1::<IDXGIInfoQueue>(0).ok() } else { None };
            let root = if bindless_on {
                match root_signature(&device, true) {
                    Ok(r) => r,
                    Err(_) => {
                        bindless_on = false;
                        root_signature(&device, false)?
                    }
                }
            } else {
                root_signature(&device, false)?
            };

            let bindless_limit = if bindless_on { BINDLESS_SLOTS } else { 0 };
            let increment = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let ring_heap = descriptor_heap(
                &device,
                D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                bindless_limit + RING_DESCRIPTORS,
                true,
            )?;
            let heap_cpu = ring_heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let heap_gpu = ring_heap.GetGPUDescriptorHandleForHeapStart().ptr;
            let ring = Ring {
                cpu: heap_cpu + bindless_limit as usize * increment,
                gpu: heap_gpu + bindless_limit as u64 * increment as u64,
                increment,
                heap: ring_heap,
                pos: Mutex::new((0, 0)),
            };
            let bindless = BindlessHeap { cpu: heap_cpu, increment, limit: bindless_limit, state: Arc::default() };
            let samplers = Samplers {
                cpu: descriptor_heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, GPU_SAMPLERS, false)?,
                gpu: descriptor_heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, GPU_SAMPLERS, true)?,
                increment: device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) as usize,
                state: Mutex::default(),
            };
            let srv_heap = CpuHeap::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let null_srv = srv_heap.alloc()?;
            let null_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&null_desc), null_srv.handle);
            let null_uav = srv_heap.alloc()?;
            let null_desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
            };
            device.CreateUnorderedAccessView(
                None::<&ID3D12Resource>,
                None::<&ID3D12Resource>,
                Some(&null_desc),
                null_uav.handle,
            );
            let draw_indexed_signature = command_signature(
                &device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                size_of::<D3D12_DRAW_INDEXED_ARGUMENTS>() as u32,
            )?;
            let draw_indexed_pairs_signature = command_signature(
                &device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                2 * size_of::<D3D12_DRAW_INDEXED_ARGUMENTS>() as u32,
            )?;
            let dispatch_signature = command_signature(
                &device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                size_of::<D3D12_DISPATCH_ARGUMENTS>() as u32,
            )?;
            // D3D12 guarantees newly committed DEFAULT-heap buffers start zero-initialized; stays read-only.
            let zero_buffer = buffer_with_flags(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                ZERO_BUFFER_SIZE,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_FLAG_NONE,
            )?;
            let pso_cache_path = crate::program::cache_dir().join(format!(
                "d3d12_pipelines_{:04x}_{:04x}_b{}.bin",
                vendor_id,
                device_id,
                u8::from(bindless_on)
            ));
            let pipeline_lib = Mutex::new(open_pipeline_cache(&device, pso_cache_path));
            let inner = Inner {
                rtv_heap: CpuHeap::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
                dsv_heap: CpuHeap::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV),
                srv_heap,
                null_srv,
                null_uav,
                zero_buffer,
                pipeline_lib,
                draw_indexed_signature,
                draw_indexed_pairs_signature,
                dispatch_signature,
                full_tables: options.ResourceBindingTier.0 < D3D12_RESOURCE_BINDING_TIER_3.0,
                ray_queries,
                device,
                queue,
                fence,
                signalled: AtomicU64::new(0),
                event,
                in_flight: Mutex::new(Vec::new()),
                compute,
                retired_ring_max: AtomicU64::new(0),
                recycled: Mutex::new(Recycled::default()),
                upload_chunks: AtomicU64::new(0),
                accel_pool: Arc::default(),
                root,
                ring,
                bindless,
                samplers,
                teardown: Default::default(),
            };
            LIVE_DEVICES.fetch_add(1, Ordering::Relaxed);
            let memory = factory.EnumAdapterByLuid::<IDXGIAdapter3>(inner.device.GetAdapterLuid()).ok();
            Ok(Device { factory, inner: Arc::new(inner), info, dxgi_info, memory, name })
        }
    }

    /// A texture of `desc`, in the common state, with the default view ([`TextureDesc::view_dimension`]).
    pub fn create_texture(&self, desc: &TextureDesc) -> Result<Texture, String> {
        let mut flags = D3D12_RESOURCE_FLAG_NONE;
        if desc.usage.contains(Usage::RENDER_TARGET) {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        }
        if desc.usage.contains(Usage::DEPTH) {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
            if !desc.usage.contains(Usage::SAMPLED) {
                flags |= D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
            }
        }
        if desc.usage.contains(Usage::STORAGE) {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let rdesc = D3D12_RESOURCE_DESC {
            Dimension: match desc.dimension {
                Dimension::D1 => D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                Dimension::D2 => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Dimension::D3 => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            },
            Alignment: 0,
            Width: desc.width.max(1) as u64,
            Height: if desc.dimension == Dimension::D1 { 1 } else { desc.height.max(1) },
            DepthOrArraySize: desc.layers.max(1) as u16,
            MipLevels: desc.mips.max(1) as u16,
            Format: resource_format(desc),
            SampleDesc: DXGI_SAMPLE_DESC { Count: if desc.usage.contains(Usage::MSAA4) { 4 } else { 1 }, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
        };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: descriptors and out pointers are locals that outlive the call.
        unsafe {
            check(
                "texture",
                self.inner.device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &rdesc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                ),
            )?;
        }
        let resource = resource.ok_or("D3D12: texture not created")?;
        self.wrap_texture(resource, desc.clone(), D3D12_RESOURCE_STATE_COMMON)
    }

    pub(super) fn wrap_texture(
        &self,
        resource: ID3D12Resource,
        mut desc: TextureDesc,
        state: D3D12_RESOURCE_STATES,
    ) -> Result<Texture, String> {
        desc.width = desc.width.max(1);
        desc.height = desc.height.max(1);
        desc.layers = desc.layers.max(1);
        desc.mips = desc.mips.max(1);
        let subresources = desc.mips * if desc.dimension == Dimension::D3 { 1 } else { desc.layers };
        let shared = Arc::new(TextureResource {
            resource,
            states: Mutex::new(vec![state; subresources as usize]),
            all_shader_read: AtomicBool::new(state == SHADER_READ),
            planes: if desc.format.has_stencil() { 2 } else { 1 },
            desc,
            _device: self.inner.clone(),
        });
        let d = &shared.desc;
        let full = ViewDesc { dimension: d.view_dimension(), format: None, mips: 0..d.mips, layers: 0..d.layers };
        let view = self.view(&shared, &full)?;
        Ok(Texture { view })
    }

    /// Another view of `t` (other mips or layers, a cube, the sRGB or linear twin).
    pub fn create_view(&self, t: &Texture, desc: &ViewDesc) -> Result<View, String> {
        self.view(&t.view.texture, desc)
    }

    pub(super) fn view(&self, tex: &Arc<TextureResource>, v: &ViewDesc) -> Result<View, String> {
        let d = &tex.desc;
        let format = v.format.unwrap_or(d.format);
        let (mips, layers) = (v.mips.clone(), v.layers.clone());
        assert!(mips.end <= d.mips && !mips.is_empty(), "view mips {mips:?} of {}", d.mips);
        let depth3 = d.dimension == Dimension::D3;
        assert!(depth3 || layers.end <= d.layers && !layers.is_empty(), "view layers {layers:?} of {}", d.layers);
        let i = &self.inner;
        // SAFETY: views of a resource the view keeps, written into descriptors it owns.
        unsafe {
            let srv = if d.usage.contains(Usage::SAMPLED) {
                let (mip0, nmips, l0, nl) = (mips.start, mips.len() as u32, layers.start, layers.len() as u32);
                let (dimension, anon) = match v.dimension {
                    ViewDimension::D1 => (
                        D3D12_SRV_DIMENSION_TEXTURE1D,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture1D: D3D12_TEX1D_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::D2 if d.usage.contains(Usage::MSAA4) => {
                        (D3D12_SRV_DIMENSION_TEXTURE2DMS, Default::default())
                    }
                    ViewDimension::D2 => (
                        D3D12_SRV_DIMENSION_TEXTURE2D,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::D2Array => (
                        D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                FirstArraySlice: l0,
                                ArraySize: nl,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::Cube => (
                        D3D12_SRV_DIMENSION_TEXTURECUBE,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            TextureCube: D3D12_TEXCUBE_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::CubeArray => (
                        D3D12_SRV_DIMENSION_TEXTURECUBEARRAY,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            TextureCubeArray: D3D12_TEXCUBE_ARRAY_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                First2DArrayFace: l0,
                                NumCubes: nl / 6,
                                ..Default::default()
                            },
                        },
                    ),
                    ViewDimension::D3 => (
                        D3D12_SRV_DIMENSION_TEXTURE3D,
                        D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_SRV {
                                MostDetailedMip: mip0,
                                MipLevels: nmips,
                                ..Default::default()
                            },
                        },
                    ),
                };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: srv_format(format),
                    ViewDimension: dimension,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: anon,
                };
                let srv = i.srv_heap.alloc()?;
                i.device.CreateShaderResourceView(&tex.resource, Some(&desc), srv.handle);
                Some(srv)
            } else {
                None
            };
            // Targets: one mip.
            let target = if mips.len() != 1 {
                None
            } else if d.usage.contains(Usage::RENDER_TARGET) {
                let (dimension, anon) = match d.dimension {
                    Dimension::D2 if d.usage.contains(Usage::MSAA4) => {
                        (D3D12_RTV_DIMENSION_TEXTURE2DMS, Default::default())
                    }
                    Dimension::D3 => (
                        D3D12_RTV_DIMENSION_TEXTURE3D,
                        D3D12_RENDER_TARGET_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_RTV { MipSlice: mips.start, FirstWSlice: 0, WSize: u32::MAX },
                        },
                    ),
                    _ => (
                        D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
                        D3D12_RENDER_TARGET_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_RTV {
                                MipSlice: mips.start,
                                FirstArraySlice: layers.start,
                                ArraySize: layers.len() as u32,
                                PlaneSlice: 0,
                            },
                        },
                    ),
                };
                let desc =
                    D3D12_RENDER_TARGET_VIEW_DESC { Format: dxgi(format), ViewDimension: dimension, Anonymous: anon };
                let rtv = i.rtv_heap.alloc()?;
                i.device.CreateRenderTargetView(&tex.resource, Some(&desc), rtv.handle);
                Some(rtv)
            } else if d.usage.contains(Usage::DEPTH) {
                let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: dxgi(format),
                    ViewDimension: if d.usage.contains(Usage::MSAA4) {
                        D3D12_DSV_DIMENSION_TEXTURE2DMS
                    } else {
                        D3D12_DSV_DIMENSION_TEXTURE2DARRAY
                    },
                    Flags: D3D12_DSV_FLAG_NONE,
                    Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                        Texture2DArray: D3D12_TEX2D_ARRAY_DSV {
                            MipSlice: mips.start,
                            FirstArraySlice: layers.start,
                            ArraySize: layers.len() as u32,
                        },
                    },
                };
                let dsv = i.dsv_heap.alloc()?;
                i.device.CreateDepthStencilView(&tex.resource, Some(&desc), dsv.handle);
                Some(dsv)
            } else {
                None
            };
            let uav = if d.usage.contains(Usage::STORAGE) && mips.len() == 1 {
                let (dimension, anon) = match (d.dimension, v.dimension) {
                    (Dimension::D3, _) => (
                        D3D12_UAV_DIMENSION_TEXTURE3D,
                        D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture3D: D3D12_TEX3D_UAV { MipSlice: mips.start, FirstWSlice: 0, WSize: u32::MAX },
                        },
                    ),
                    (_, ViewDimension::D2) => (
                        D3D12_UAV_DIMENSION_TEXTURE2D,
                        D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_UAV { MipSlice: mips.start, PlaneSlice: 0 },
                        },
                    ),
                    _ => (
                        D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
                        D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                                MipSlice: mips.start,
                                FirstArraySlice: layers.start,
                                ArraySize: layers.len() as u32,
                                PlaneSlice: 0,
                            },
                        },
                    ),
                };
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: dxgi(format),
                    ViewDimension: dimension,
                    Anonymous: anon,
                };
                let uav = i.srv_heap.alloc()?;
                i.device.CreateUnorderedAccessView(&tex.resource, None::<&ID3D12Resource>, Some(&desc), uav.handle);
                Some(uav)
            } else {
                None
            };
            let (width, height) = d.mip_size(mips.start);
            Ok(View {
                texture: tex.clone(),
                srv,
                uav,
                target,
                mips,
                layers: if depth3 { 0..1 } else { layers },
                width,
                height,
                bindless_slot: AtomicU32::new(u32::MAX),
                bindless_guard: Mutex::new(None),
            })
        }
    }

    /// An RGBA8 texture to draw into and sample, in the common state.
    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let usage = Usage::RENDER_TARGET | Usage::SAMPLED;
        self.create_texture(&TextureDesc::d2(width, height, Format::Rgba8Unorm, usage))
    }

    /// The sampler of `desc` (made once).
    pub fn create_sampler(&self, desc: &SamplerDesc) -> Result<Sampler, String> {
        let s = &self.inner.samplers;
        let mut state = s.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = state.made.get(desc) {
            return Ok(Sampler { id });
        }
        let id = state.made.len() as u32;
        if id >= GPU_SAMPLERS {
            return Err(format!("D3D12: more than {GPU_SAMPLERS} samplers"));
        }
        // SAFETY: the entry exists in the heap.
        unsafe {
            let at = s.cpu.GetCPUDescriptorHandleForHeapStart().ptr + id as usize * s.increment;
            self.inner.device.CreateSampler(&sampler_desc(desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at });
        }
        state.made.insert(*desc, id);
        Ok(Sampler { id })
    }

    /// A swap chain showing frames in `window`, at the window's size.
    pub fn create_swapchain(&self, window: &zengine_platform::Window) -> Result<Swapchain, String> {
        let hwnd = hwnd(window)?;
        // Without tearing a windowed flip-model chain waits for DWM even at sync interval 0: frames stop at the refresh
        // rate and queue up (input lag). With it, `present` without VSync really is unlimited.
        let mut tearing = windows::core::BOOL(0);
        // SAFETY: the BOOL is a local of the size passed.
        let tearing = unsafe {
            self.factory.CheckFeatureSupport(
                DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                (&raw mut tearing).cast(),
                size_of_val(&tearing) as u32,
            )
        }
        .is_ok()
            && tearing.as_bool();
        let flags = if tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32 } else { 0 };
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: window.width().max(1),
            Height: window.height().max(1),
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BACK_BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: flags,
            ..Default::default()
        };
        // SAFETY: the description is a local; the window outlives the call (and the caller keeps it for the chain).
        let chain = unsafe {
            let chain = check(
                "swap chain",
                self.factory.CreateSwapChainForHwnd(&self.inner.queue, hwnd, &desc, None, None::<&IDXGIOutput>),
            )?;
            // Alt+Enter is the engine's to handle (Screen.fullScreen), not DXGI's.
            check("window association", self.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER))?;
            check("swap chain", chain.cast::<IDXGISwapChain3>())?
        };
        let mut s = Swapchain { chain, buffers: Vec::new(), flags };
        self.take_back_buffers(&mut s)?;
        Ok(s)
    }

    pub(super) fn take_back_buffers(&self, s: &mut Swapchain) -> Result<(), String> {
        s.buffers = (0..BACK_BUFFERS)
            .map(|i| {
                // SAFETY: asking the chain for one of its buffers.
                let r = unsafe { check("back buffer", s.chain.GetBuffer::<ID3D12Resource>(i))? };
                // SAFETY: reading the description.
                let d = unsafe { r.GetDesc() };
                let desc = TextureDesc::d2(d.Width as u32, d.Height, Format::Rgba8Unorm, Usage::RENDER_TARGET);
                self.wrap_texture(r, desc, D3D12_RESOURCE_STATE_PRESENT)
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    /// Ends a frame: `list` (usually empty by now) moves the back buffer to the present state and is submitted, then
    /// the chain shows the buffer, at the next vertical blank with `vsync`. The fence value ends the presentation too.
    pub fn present(&self, s: &mut Swapchain, mut list: CommandList, vsync: bool) -> Result<u64, String> {
        list.transition(s.back_buffer(), D3D12_RESOURCE_STATE_PRESENT);
        self.submit(list)?;
        let tearing = !vsync && s.flags & DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32 != 0;
        let flags = if tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) };
        // SAFETY: the queue has the commands that leave the buffer in the present state.
        unsafe { check("present", s.chain.Present(vsync as u32, flags).ok())? };
        // The queue reads the buffer for the presentation: waits (a resize) must cover it.
        self.inner.signal()
    }

    /// Gives the chain's buffers a new size (the window's, after it was resized). Waits for the GPU.
    pub fn resize_swapchain(&self, s: &mut Swapchain, width: u32, height: u32) -> Result<(), String> {
        // DXGI needs every reference to the old buffers gone, the submitted lists' too.
        self.wait_idle()?;
        s.buffers.clear();
        // SAFETY: nothing refers to the buffers any more.
        unsafe {
            check(
                "resizing the swap chain",
                s.chain.ResizeBuffers(
                    0,
                    width.max(1),
                    height.max(1),
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(s.flags as i32),
                ),
            )?
        };
        self.take_back_buffers(s)
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader DXIL (see
    /// [`crate::dxc::compile_dxil_stage`]), without vertex buffers, depth, blending or culling.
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

    /// A graphics pipeline of `d` (shaders in DXIL).
    pub fn create_render_pipeline(&self, d: &PipelineDesc) -> Result<Pipeline, String> {
        // Input elements by the semantics of their locations; the names stay alive for the call.
        let mut names = Vec::new();
        let mut elements = Vec::new();
        for (slot, layout) in d.vertex.iter().enumerate() {
            for a in &layout.attributes {
                let (name, index) = d
                    .semantics
                    .iter()
                    .find(|(_, l)| *l == a.location)
                    .map_or_else(|| ("TEXCOORD".to_string(), a.location), |(s, _)| split_semantic(s));
                names.push(std::ffi::CString::new(name).map_err(|e| format!("D3D12: semantic {e}"))?);
                elements.push(D3D12_INPUT_ELEMENT_DESC {
                    SemanticName: PCSTR::null(),
                    SemanticIndex: index,
                    Format: vertex_format(a.format),
                    InputSlot: slot as u32,
                    AlignedByteOffset: a.offset,
                    InputSlotClass: if layout.instance {
                        D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA
                    } else {
                        D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA
                    },
                    InstanceDataStepRate: layout.instance as u32,
                });
            }
        }
        for (e, n) in elements.iter_mut().zip(&names) {
            e.SemanticName = PCSTR(n.as_ptr().cast());
        }
        assert!(d.targets.len() <= 8, "{} colour targets", d.targets.len());
        let opaque = ColorTarget { format: Format::Rgba8Unorm, blend: None, write_mask: 15 };
        let mut blend = D3D12_BLEND_DESC {
            AlphaToCoverageEnable: d.alpha_to_coverage.into(),
            IndependentBlendEnable: (d.targets.len() > 1).into(),
            RenderTarget: [target_blend(&opaque); 8],
        };
        let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
        for (i, t) in d.targets.iter().enumerate() {
            formats[i] = dxgi(t.format);
            blend.RenderTarget[i] = target_blend(t);
        }
        let face = |s: &Option<crate::rhi::StencilState>| match s {
            Some(s) => D3D12_DEPTH_STENCILOP_DESC {
                StencilFailOp: stencil_op(s.fail),
                StencilDepthFailOp: stencil_op(s.depth_fail),
                StencilPassOp: stencil_op(s.pass),
                StencilFunc: compare(s.compare),
            },
            None => D3D12_DEPTH_STENCILOP_DESC {
                StencilFailOp: D3D12_STENCIL_OP_KEEP,
                StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
                StencilPassOp: D3D12_STENCIL_OP_KEEP,
                StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            },
        };
        let stencil = d.depth.and_then(|z| z.stencil);
        let depth_stencil = D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: d.depth.is_some().into(),
            DepthWriteMask: if d.depth.is_some_and(|z| z.write) {
                D3D12_DEPTH_WRITE_MASK_ALL
            } else {
                D3D12_DEPTH_WRITE_MASK_ZERO
            },
            DepthFunc: compare(d.depth.map_or(Compare::Always, |z| z.compare)),
            StencilEnable: stencil.is_some().into(),
            StencilReadMask: stencil.map_or(0xff, |s| s.read_mask),
            StencilWriteMask: stencil.map_or(0xff, |s| s.write_mask),
            FrontFace: face(&stencil),
            BackFace: face(&stencil),
        };
        let rasterizer = D3D12_RASTERIZER_DESC {
            FillMode: if d.wireframe { D3D12_FILL_MODE_WIREFRAME } else { D3D12_FILL_MODE_SOLID },
            CullMode: match d.cull {
                Cull::None => D3D12_CULL_MODE_NONE,
                Cull::Front => D3D12_CULL_MODE_FRONT,
                Cull::Back => D3D12_CULL_MODE_BACK,
            },
            FrontCounterClockwise: false.into(),
            DepthBias: d.depth.map_or(0, |z| z.bias),
            DepthBiasClamp: d.depth.map_or(0.0, |z| z.bias_clamp),
            SlopeScaledDepthBias: d.depth.map_or(0.0, |z| z.slope_bias),
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let (ia, kind) = topology(d.topology);
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: borrowed(&self.inner.root),
            VS: bytecode(d.vs),
            PS: bytecode(d.ps.unwrap_or(&[])),
            BlendState: blend,
            SampleMask: u32::MAX,
            RasterizerState: rasterizer,
            DepthStencilState: depth_stencil,
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: elements.as_ptr(),
                NumElements: elements.len() as u32,
            },
            PrimitiveTopologyType: kind,
            NumRenderTargets: d.targets.len() as u32,
            RTVFormats: formats,
            DSVFormat: d.depth.map_or(DXGI_FORMAT_UNKNOWN, |z| dxgi(z.format)),
            SampleDesc: DXGI_SAMPLE_DESC { Count: if d.msaa4 { 4 } else { 1 }, Quality: 0 },
            ..Default::default()
        };
        let pso_hash = hash_graphics_pso(d);
        let pso_name = pso_wide_name(b'G', pso_hash);
        // Try persistent ID3D12PipelineLibrary before compiling a fresh PSO (backlog G-17.3).
        let cached_state = {
            let guard = self.inner.pipeline_lib.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|cache| {
                cache.known.contains(&pso_hash).then(|| {
                    // SAFETY: `desc` and `pso_name` are alive for the call.
                    unsafe {
                        cache
                            .library
                            .LoadGraphicsPipeline::<_, ID3D12PipelineState>(PCWSTR(pso_name.as_ptr()), &desc)
                            .ok()
                    }
                })?
            })
        };
        let state = match cached_state {
            Some(s) => s,
            None => {
                // SAFETY: the description points into the shader code, the elements and their names, and the root
                // signature, all alive for the call.
                let s = unsafe { check("graphics pipeline", self.inner.device.CreateGraphicsPipelineState(&desc))? };
                if let Ok(mut guard) = self.inner.pipeline_lib.lock()
                    && let Some(cache) = guard.as_mut()
                    && !cache.known.contains(&pso_hash)
                    && unsafe { cache.library.StorePipeline(PCWSTR(pso_name.as_ptr()), &s) }.is_ok()
                {
                    cache.known.insert(pso_hash);
                    cache.dirty = true;
                }
                s
            }
        };
        Ok(Pipeline {
            state,
            compute: false,
            strides: d.vertex.iter().map(|v| v.stride).collect(),
            topology: ia,
            _device: self.inner.clone(),
        })
    }

    /// A compute pipeline of compute shader DXIL.
    pub fn create_compute_pipeline(&self, cs: &[u8]) -> Result<Pipeline, String> {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: borrowed(&self.inner.root),
            CS: bytecode(cs),
            ..Default::default()
        };
        let pso_hash = hash_compute_pso(cs);
        let pso_name = pso_wide_name(b'C', pso_hash);
        let cached_state = {
            let guard = self.inner.pipeline_lib.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|cache| {
                cache.known.contains(&pso_hash).then(|| {
                    // SAFETY: `desc` and `pso_name` are alive for the call.
                    unsafe {
                        cache
                            .library
                            .LoadComputePipeline::<_, ID3D12PipelineState>(PCWSTR(pso_name.as_ptr()), &desc)
                            .ok()
                    }
                })?
            })
        };
        let state = match cached_state {
            Some(s) => s,
            None => {
                // SAFETY: the description points into the code and the root signature, alive for the call.
                let s = unsafe { check("compute pipeline", self.inner.device.CreateComputePipelineState(&desc))? };
                if let Ok(mut guard) = self.inner.pipeline_lib.lock()
                    && let Some(cache) = guard.as_mut()
                    && !cache.known.contains(&pso_hash)
                    && unsafe { cache.library.StorePipeline(PCWSTR(pso_name.as_ptr()), &s) }.is_ok()
                {
                    cache.known.insert(pso_hash);
                    cache.dirty = true;
                }
                s
            }
        };
        let topology = D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
        Ok(Pipeline { state, compute: true, strides: SmallVec::new(), topology, _device: self.inner.clone() })
    }

    /// Bytes of the adapter's local memory this process uses, as the OS counts them (0: unknown).
    pub fn memory_used(&self) -> u64 {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `info` is written by the call.
        let asked = self
            .memory
            .as_ref()
            .map(|a| unsafe { a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) });
        if matches!(asked, Some(Ok(()))) { info.CurrentUsage } else { 0 }
    }

    /// OS-assigned local VRAM budget for this process in bytes (0: unknown).
    pub fn vram_budget(&self) -> u64 {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: `info` is written by the call.
        let asked = self
            .memory
            .as_ref()
            .map(|a| unsafe { a.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) });
        if matches!(asked, Some(Ok(()))) { info.Budget } else { 0 }
    }

    /// `count` timestamp queries for lists to write ([`CommandList::write_timestamp`]).
    pub fn create_timestamps(&self, count: u32) -> Result<TimestampHeap, String> {
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 };
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: the description lives through the call, which fills `heap`.
        unsafe { check("timestamp queries", self.inner.device.CreateQueryHeap(&desc, &mut heap))? };
        Ok(TimestampHeap { heap: heap.ok_or("timestamp queries: no heap")?, _device: self.inner.clone() })
    }

    /// Ticks per second of the timestamps of the queue.
    pub fn timestamp_frequency(&self) -> Result<u64, String> {
        // SAFETY: a plain query.
        unsafe { check("timestamp frequency", self.inner.queue.GetTimestampFrequency()) }
    }

    /// A buffer of `size` bytes: in GPU memory, or for [`BufferUsage::MAP_READ`] in memory the CPU reads back
    /// ([`Device::read_buffer`]).
    pub fn create_buffer(&self, size: u64, usage: BufferUsage) -> Result<Buffer, String> {
        let size = size.max(4).next_multiple_of(4);
        let resource = if usage.contains(BufferUsage::MAP_READ) {
            create_buffer(&self.inner.device, D3D12_HEAP_TYPE_READBACK, size, D3D12_RESOURCE_STATE_COPY_DEST)?
        } else {
            let flags = if usage.contains(BufferUsage::STORAGE) {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            };
            buffer_with_flags(&self.inner.device, D3D12_HEAP_TYPE_DEFAULT, size, D3D12_RESOURCE_STATE_COMMON, flags)?
        };
        Ok(Buffer { resource, size, usage, _device: self.inner.clone() })
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer. Waits for the GPU.
    pub fn read_buffer(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        self.wait_idle()?;
        self.read_buffer_now(b)
    }

    /// The contents of a [`BufferUsage::MAP_READ`] buffer the GPU is done writing ([`Device::reached`] the value of
    /// the list that wrote it), without waiting.
    pub fn read_buffer_now(&self, b: &Buffer) -> Result<Vec<u8>, String> {
        self.read_start(b, b.size)
    }

    /// The first `len` bytes of a [`BufferUsage::MAP_READ`] buffer the GPU is done writing (after [`Device::wait`]
    /// on the submitting list's fence), without waiting for the entire queue to drain.
    pub fn read_buffer_start_now(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        self.read_start(b, len)
    }

    /// The first `len` bytes of a [`BufferUsage::MAP_READ`] buffer. Waits for the GPU.
    pub fn read_buffer_start(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        self.wait_idle()?;
        self.read_start(b, len)
    }

    pub(super) fn read_start(&self, b: &Buffer, len: u64) -> Result<Vec<u8>, String> {
        assert!(b.usage.contains(BufferUsage::MAP_READ), "reading back a buffer without MAP_READ");
        let len = len.min(b.size) as usize;
        let mut data = std::ptr::null_mut();
        // SAFETY: the caller made sure the GPU is done with the buffer; the mapping is read within its size and closed.
        unsafe {
            let read = D3D12_RANGE { Begin: 0, End: len };
            check("mapping a read-back buffer", b.resource.Map(0, Some(&read), Some(&mut data)))?;
            let out = std::slice::from_raw_parts(data as *const u8, len).to_vec();
            b.resource.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(out)
        }
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        let i = &self.inner;
        let reused = i.recycled.lock().unwrap_or_else(|e| e.into_inner()).lists.pop();
        // SAFETY: plain creation calls; the root signature and heaps outlive the list (the device waits for its lists).
        // A reused list and its allocator were retired: the GPU is done with them.
        unsafe {
            let (allocator, list, resources) = match reused {
                Some(Submitted { allocator, list, resources, .. }) => {
                    check("resetting a command allocator", allocator.Reset())?;
                    check("resetting a command list", list.Reset(&allocator, None))?;
                    (allocator, list, resources)
                }
                None => {
                    let allocator: ID3D12CommandAllocator =
                        check("command allocator", i.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT))?;
                    let list = check(
                        "command list",
                        i.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None),
                    )?;
                    (allocator, list, ListResources::default())
                }
            };
            list.SetDescriptorHeaps(&[Some(i.ring.heap.clone()), Some(i.samplers.gpu.clone())]);
            list.SetGraphicsRootSignature(&i.root);
            list.SetComputeRootSignature(&i.root);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            Ok(CommandList {
                inner: i.clone(),
                allocator,
                list,
                resources,
                pipeline: None,
                compute: false,
                compute_queue: false,
                wait_compute_fence: None,
                topology: D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                strides: SmallVec::new(),
                graph_inits: Vec::new(),
                ring_start: u64::MAX,
                ring_end: 0,
                last_srvs: [SmallVec::new(), SmallVec::new()],
                last_uavs: [SmallVec::new(), SmallVec::new()],
                last_samplers: [(0, [0; SAMPLER_SLOTS as usize]); 2],
                vertex_dirty: false,
                last_index: None,
                last_stencil: 0,
                pending_barrier_keys: SmallVec::new(),
                storage: [false; 2],
                bound_uavs: [SmallVec::new(), SmallVec::new()],
                uav_dirty: SmallVec::new(),
            })
        }
    }

    /// A dedicated compute-queue command list for [`Device::submit_compute`]; falls back to a direct list if unavailable.
    pub fn compute_command_list(&self) -> Result<CommandList, String> {
        let i = &self.inner;
        let Some(cq) = &i.compute else {
            return self.command_list();
        };
        let reused = cq.recycled.lock().unwrap_or_else(|e| e.into_inner()).pop();
        // SAFETY: plain creation calls; the root signature and heaps outlive the list (the device waits for its lists).
        // Compute command lists never invoke graphics root signature or input-assembler state calls.
        unsafe {
            let (allocator, list, resources) = match reused {
                Some(Submitted { allocator, list, resources, .. }) => {
                    check("resetting a compute command allocator", allocator.Reset())?;
                    check("resetting a compute command list", list.Reset(&allocator, None))?;
                    (allocator, list, resources)
                }
                None => {
                    let allocator: ID3D12CommandAllocator = check(
                        "compute command allocator",
                        i.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE),
                    )?;
                    let list = check(
                        "compute command list",
                        i.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, None),
                    )?;
                    (allocator, list, ListResources::default())
                }
            };
            list.SetDescriptorHeaps(&[Some(i.ring.heap.clone()), Some(i.samplers.gpu.clone())]);
            list.SetComputeRootSignature(&i.root);
            Ok(CommandList {
                inner: i.clone(),
                allocator,
                list,
                resources,
                pipeline: None,
                compute: true,
                compute_queue: true,
                wait_compute_fence: None,
                topology: D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                strides: SmallVec::new(),
                graph_inits: Vec::new(),
                ring_start: u64::MAX,
                ring_end: 0,
                last_srvs: [SmallVec::new(), SmallVec::new()],
                last_uavs: [SmallVec::new(), SmallVec::new()],
                last_samplers: [(0, [0; SAMPLER_SLOTS as usize]); 2],
                vertex_dirty: false,
                last_index: None,
                last_stencil: 0,
                pending_barrier_keys: SmallVec::new(),
                storage: [false; 2],
                bound_uavs: [SmallVec::new(), SmallVec::new()],
                uav_dirty: SmallVec::new(),
            })
        }
    }

    /// Closes `list` and queues it on the dedicated async compute queue, optionally waiting on direct-queue fence `wait_direct`.
    pub fn submit_compute(&self, mut list: CommandList, wait_direct: Option<u64>) -> Result<u64, String> {
        let i = &self.inner;
        let Some(cq) = &i.compute else {
            return self.submit(list);
        };
        if !list.compute_queue {
            return self.submit(list);
        }
        i.retire();
        list.flush_barriers();
        // SAFETY: resources stay alive in `cq.in_flight` until `cq.fence` reaches `value`.
        let value = unsafe {
            check("closing a compute command list", list.list.Close())?;
            if let Some(dval) = wait_direct.filter(|&v| v > 0) {
                check("compute queue wait", cq.queue.Wait(&i.fence, dval))?;
            }
            let lists = [Some(check("compute command list", list.list.cast::<ID3D12CommandList>())?)];
            cq.queue.ExecuteCommandLists(&lists);
            let value = cq.signalled.fetch_add(1, Ordering::SeqCst) + 1;
            check("compute signal", cq.queue.Signal(&cq.fence, value))?;
            value
        };
        let submitted = Submitted::from(list);
        let ahead = {
            let mut in_flight = cq.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            in_flight.push((value, submitted));
            in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
        };
        if let Some(oldest) = ahead {
            i.wait_compute(oldest)?;
        }
        Ok(value)
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it.
    pub fn submit(&self, mut list: CommandList) -> Result<u64, String> {
        debug_assert!(!list.compute_queue, "submit a compute_command_list via submit_compute");
        let i = &self.inner;
        i.retire();
        list.flush_barriers();
        // SAFETY: what the list uses stays alive in `in_flight` until the fence passes the value signalled after it.
        unsafe {
            check("closing a command list", list.list.Close())?;
            if let Some(cval) = list.wait_compute_fence
                && let Some(cq) = &i.compute
            {
                check("direct queue wait compute", i.queue.Wait(&cq.fence, cval))?;
            }
            let lists = [Some(check("command list", list.list.cast::<ID3D12CommandList>())?)];
            i.queue.ExecuteCommandLists(&lists);
            for ready in &list.graph_inits {
                ready.store(true, Ordering::Release);
            }
        }
        let value = i.signal()?;
        let submitted = Submitted::from(list);
        let ahead = {
            let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            in_flight.push((value, submitted));
            in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
        };
        // Without a window nothing else paces the CPU: it waits here for the GPU to come within reach.
        if let Some(oldest) = ahead {
            i.wait(oldest)?;
        }
        Ok(value)
    }

    /// Closes and submits `lists` in order in a single `ExecuteCommandLists` + fence signal (backlog G-12.2).
    pub fn submit_many(&self, mut lists: Vec<CommandList>) -> Result<u64, String> {
        if lists.is_empty() {
            return Ok(self.last_submitted_fence());
        }
        if lists.len() == 1 {
            return self.submit(lists.pop().expect("one list"));
        }
        let i = &self.inner;
        i.retire();
        let mut raw: SmallVec<[Option<ID3D12CommandList>; 8]> = SmallVec::with_capacity(lists.len());
        // SAFETY: each list's resources stay alive in `in_flight` until the fence passes the value signalled below.
        unsafe {
            let last_idx = lists.len() - 1;
            for (idx, list) in lists.iter_mut().enumerate() {
                if idx < last_idx {
                    // Buffers decay to COMMON only at `ExecuteCommandLists` end, not between lists in one batch.
                    for (&key, (res, state)) in &mut list.resources.buffer_states {
                        if *state != D3D12_RESOURCE_STATE_COMMON {
                            if list.pending_barrier_keys.contains(&key) {
                                // Flush conflicting pending barriers before decaying this buffer.
                                if !list.resources.pending_barriers.is_empty() {
                                    list.list.ResourceBarrier(&list.resources.pending_barriers);
                                    list.resources.pending_barriers.clear();
                                    list.pending_barrier_keys.clear();
                                }
                            }
                            list.resources.pending_barriers.push(transition(
                                res,
                                0,
                                *state,
                                D3D12_RESOURCE_STATE_COMMON,
                            ));
                            list.pending_barrier_keys.push(key);
                            *state = D3D12_RESOURCE_STATE_COMMON;
                        }
                    }
                }
                list.flush_barriers();
                check("closing a command list", list.list.Close())?;
                raw.push(Some(check("command list", list.list.cast::<ID3D12CommandList>())?));
            }
            let wait_c = lists.iter().filter_map(|l| l.wait_compute_fence).max();
            if let Some(cval) = wait_c
                && let Some(cq) = &i.compute
            {
                check("direct queue wait compute", i.queue.Wait(&cq.fence, cval))?;
            }
            i.queue.ExecuteCommandLists(&raw);
            for ready in lists.iter().flat_map(|l| &l.graph_inits) {
                ready.store(true, Ordering::Release);
            }
        }
        let value = i.signal()?;
        let ahead = {
            let mut in_flight = i.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            for list in lists {
                in_flight.push((value, Submitted::from(list)));
            }
            in_flight.len().checked_sub(MAX_IN_FLIGHT + 1).map(|n| in_flight[n].0)
        };
        if let Some(oldest) = ahead {
            i.wait(oldest)?;
        }
        Ok(value)
    }

    /// Waits until the GPU has reached fence `value`.
    pub fn wait(&self, value: u64) -> Result<(), String> {
        self.inner.wait(value)
    }

    /// Waits until the async compute queue has reached fence `value`.
    pub fn wait_compute(&self, value: u64) -> Result<(), String> {
        self.inner.wait_compute(value)
    }

    /// Whether the device has a dedicated async compute queue.
    pub fn supports_async_compute(&self) -> bool {
        self.inner.compute.is_some()
    }

    /// The GPU's time per frame is not measured on this backend (WebGPU measures it for dynamic resolution).
    pub fn take_gpu_time(&self) -> Option<(f32, u32)> {
        None
    }

    /// Fence value of the most recently submitted command list (0 if none submitted yet).
    pub fn last_submitted_fence(&self) -> u64 {
        self.inner.signalled.load(Ordering::SeqCst)
    }

    /// Whether the GPU has reached fence `value` (of [`Device::submit`]), without waiting.
    pub fn reached(&self, value: u64) -> bool {
        // SAFETY: reading the fence's value.
        unsafe { self.inner.fence.GetCompletedValue() >= value }
    }

    /// Chunks of upload memory made so far: lists reuse those the GPU is done with.
    pub fn upload_chunks_made(&self) -> u64 {
        self.inner.upload_chunks.load(Ordering::Relaxed)
    }

    /// Committed DXR result and scratch pages created on this device, excluding pool hits.
    pub fn accel_buffers_made(&self) -> u64 {
        self.inner.accel_pool.made.load(Ordering::Relaxed)
    }

    /// Waits for everything submitted across direct and async compute queues.
    pub fn wait_idle(&self) -> Result<(), String> {
        self.inner.wait(self.inner.signalled.load(Ordering::SeqCst))?;
        if let Some(cq) = &self.inner.compute {
            self.inner.wait_compute(cq.signalled.load(Ordering::SeqCst))?;
        }
        Ok(())
    }

    /// Whether compute kernels can trace rays (ray queries, DXR 1.1): what [`CommandList::build_blas`] and
    /// [`CommandList::build_tlas`] need.
    pub fn ray_queries(&self) -> bool {
        self.inner.ray_queries
    }

    pub fn bindless(&self) -> bool {
        self.inner.bindless.limit > 0
    }

    /// Typed UAV stores in compact formats (`R8Unorm`, `R16Float`, `Rg16Float`, `R11G11B10Float`) are guaranteed on D3D12.
    pub fn compact_storage(&self) -> bool {
        true
    }

    pub fn supports_indirect_first_instance(&self) -> bool {
        true
    }

    pub fn bindless_index(&self, v: &View) -> Option<u32> {
        if !self.bindless() || v.desc().dimension != Dimension::D2 || v.layers.len() != 1 {
            return None;
        }
        let srv = v.srv.as_ref()?;
        let cached = v.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let mut guard = v.bindless_guard.lock().unwrap_or_else(|e| e.into_inner());
        let cached = v.bindless_slot.load(Ordering::Acquire);
        if cached != u32::MAX {
            return Some(cached);
        }
        let index = self.inner.bindless.alloc()?;
        let dst = self.inner.bindless.cpu(index);
        // SAFETY: both handles point to valid SRV descriptors; `dst` belongs exclusively to `index`.
        unsafe {
            self.inner.device.CopyDescriptorsSimple(1, dst, srv.handle, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        }
        *guard = Some(Arc::new(BindlessSlot { index, state: self.inner.bindless.state.clone() }));
        v.bindless_slot.store(index, Ordering::Release);
        Some(index)
    }

    /// The pixels of the view's first mip and layer as tightly packed rows (blocks for compressed formats), top row
    /// first. Waits for the GPU.
    pub fn read_back(&self, v: &View) -> Result<Vec<u8>, String> {
        let i = &self.inner;
        let mut list = self.command_list()?;
        let tex = &v.texture;
        let sub = tex.subresource(v.mips.start, v.layers.start);
        // SAFETY: descriptors and out pointers are locals; the buffer is mapped only after the GPU is done with it.
        unsafe {
            let desc = tex.resource.GetDesc();
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            i.device.GetCopyableFootprints(&desc, sub, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let buffer = create_buffer(&i.device, D3D12_HEAP_TYPE_READBACK, total, D3D12_RESOURCE_STATE_COPY_DEST)?;
            list.transition_range(tex, v.mips.start..v.mips.start + 1, v.layers.start..v.layers.start + 1, {
                D3D12_RESOURCE_STATE_COPY_SOURCE
            });
            list.flush_barriers();
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&tex.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
            };
            list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            let value = self.submit(list)?;
            self.wait(value)?;
            let mut data = std::ptr::null_mut();
            let read = D3D12_RANGE { Begin: 0, End: total as usize };
            check("mapping the read-back buffer", buffer.Map(0, Some(&read), Some(&mut data)))?;
            let (row, rows) = tex.desc.format.rows(v.width, v.height);
            let (row, rows) = (row as usize, rows as usize);
            let pitch = footprint.Footprint.RowPitch as usize;
            let base = (data as *const u8).add(footprint.Offset as usize);
            let mut out = Vec::with_capacity(row * rows);
            for y in 0..rows {
                out.extend_from_slice(std::slice::from_raw_parts(base.add(y * pitch), row));
            }
            buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(out)
        }
    }

    /// The debug layer's warnings, errors and corruption reports since the last call (empty without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(q) = &self.info {
            // SAFETY: each message is read into a buffer of the length the first call reports, 8-byte aligned.
            unsafe {
                for i in 0..q.GetNumStoredMessages() {
                    let mut len = 0usize;
                    if q.GetMessage(i, None, &mut len).is_err() || len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u64; len.div_ceil(8)];
                    let msg = buf.as_mut_ptr() as *mut D3D12_MESSAGE;
                    if q.GetMessage(i, Some(msg), &mut len).is_err() {
                        continue;
                    }
                    let m = &*msg;
                    if m.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
                        continue; // info and messages
                    }
                    let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                    out.push(String::from_utf8_lossy(text).into_owned());
                }
                q.ClearStoredMessages();
            }
        }
        if let Some(q) = &self.dxgi_info {
            // SAFETY: as above, with DXGI's messages.
            unsafe {
                for i in 0..q.GetNumStoredMessages(DXGI_DEBUG_DXGI) {
                    let mut len = 0usize;
                    if q.GetMessage(DXGI_DEBUG_DXGI, i, None, &mut len).is_err() || len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u64; len.div_ceil(8)];
                    let msg = buf.as_mut_ptr() as *mut DXGI_INFO_QUEUE_MESSAGE;
                    if q.GetMessage(DXGI_DEBUG_DXGI, i, Some(msg), &mut len).is_err() {
                        continue;
                    }
                    let m = &*msg;
                    if m.Severity.0 > DXGI_INFO_QUEUE_MESSAGE_SEVERITY_WARNING.0 {
                        continue;
                    }
                    let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                    out.push(String::from_utf8_lossy(text).into_owned());
                }
                q.ClearStoredMessages(DXGI_DEBUG_DXGI);
            }
        }
        out
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.wait_idle();
        // Textures of lists in flight hold the `Inner`: let them go even when the wait failed (a removed device
        // completes everything), or nothing would drop it.
        self.inner.retire();
    }
}
