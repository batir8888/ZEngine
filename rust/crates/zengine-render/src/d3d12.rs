//! The engine's own D3D12 backend (backlog G-1), growing next to wgpu one subsystem at a time: so far the device with
//! its direct queue and fence, command lists, render textures with the state each is left in, clears, read-back and
//! draws of graphics pipelines made from DXIL, with constants per draw. Nothing in the engine draws through it yet.
//!
//! Every draw has the same root signature, after the engine's binding model (`dxc.rs`): constant buffers `b0..b15`
//! are root descriptors, so each draw can point each of them anywhere in the list's upload memory.
//!
//! Resource states are tracked per texture as the lists are recorded, so lists must be submitted in the order they
//! were recorded (one thread records for now).

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{CloseHandle, HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_DEBUG, DXGI_CREATE_FACTORY_FLAGS,
    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory6,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{IUnknown, Interface, PCWSTR};

use crate::dxc::MAX_CB_SLOTS;

/// Upload memory is taken in chunks of this size (or the size of a larger write).
const UPLOAD_CHUNK: u64 = 64 * 1024;
/// Where constant buffers may start, and the size they are rounded up to.
const CB_ALIGN: u64 = D3D12_CONSTANT_BUFFER_DATA_PLACEMENT_ALIGNMENT as u64;

fn check<T>(what: &str, r: windows::core::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("D3D12 {what}: {e}"))
}

/// An interface pointer for a barrier, a copy location or a pipeline description: no AddRef, and the struct holding
/// it is never dropped.
fn borrowed<T: Interface>(r: &T) -> ManuallyDrop<Option<T>> {
    // SAFETY: `Option<T>` of a COM interface is a nullable pointer with the layout of `T`; ManuallyDrop keeps the
    // copy from releasing the reference it does not own.
    unsafe { std::mem::transmute_copy(r) }
}

fn transition(
    r: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: borrowed(r),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// A buffer of `size` bytes on a heap of type `heap`, created in `state`.
fn create_buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    size: u64,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource, String> {
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: descriptors and the out pointer are locals that outlive the call.
    unsafe {
        check("buffer", device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut buffer))?;
    }
    buffer.ok_or_else(|| "D3D12: buffer not created".into())
}

/// The root signature of every draw: constant buffers `b0..b15` as root descriptors (wgpu allowed 8 buffers with
/// offsets per draw).
fn root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature, String> {
    let params: Vec<D3D12_ROOT_PARAMETER> = (0..MAX_CB_SLOTS)
        .map(|b| D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: b, RegisterSpace: 0 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
        ..Default::default()
    };
    // SAFETY: the description points into `params`, alive for the call; the blob is read while it is alive.
    unsafe {
        let (mut blob, mut error): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
        if let Err(e) = D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, Some(&mut error)) {
            let text = error.map(|b| blob_bytes(&b).to_vec()).unwrap_or_default();
            return Err(format!("D3D12 root signature: {e} {}", String::from_utf8_lossy(&text)));
        }
        let blob = blob.ok_or("D3D12: root signature not serialized")?;
        check("root signature", device.CreateRootSignature(0, blob_bytes(&blob)))
    }
}

/// # Safety
/// The bytes are only valid while `blob` is.
unsafe fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: a blob's pointer and size describe its buffer.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

/// A D3D12 device on the high-performance adapter, with one direct queue.
pub struct Device {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    /// The last value the queue was asked to signal.
    signalled: Cell<u64>,
    event: HANDLE,
    /// Lists the GPU may still be executing, by the fence value that ends them.
    in_flight: RefCell<Vec<(u64, CommandList)>>,
    /// See [`root_signature`].
    root: ID3D12RootSignature,
    /// The debug layer's messages (with `debug`).
    info: Option<ID3D12InfoQueue>,
    /// The adapter's name.
    pub name: String,
}

impl Device {
    /// The first hardware adapter that makes a feature level 11.0 device, by GPU preference. `debug` turns on the
    /// D3D12 debug layer for the whole process (from then on every device has it); see [`Device::debug_messages`].
    pub fn new(debug: bool) -> Result<Device, String> {
        // SAFETY: plain D3D12/DXGI calls; every out pointer is a local that outlives the call.
        unsafe {
            let mut flags = DXGI_CREATE_FACTORY_FLAGS(0);
            if debug {
                let mut layer: Option<ID3D12Debug> = None;
                check("debug layer (Graphics Tools not installed?)", D3D12GetDebugInterface(&mut layer))?;
                if let Some(layer) = layer {
                    layer.EnableDebugLayer();
                }
                flags = DXGI_CREATE_FACTORY_DEBUG;
            }
            let factory: IDXGIFactory6 = check("DXGI factory", CreateDXGIFactory2(flags))?;
            let mut found = None;
            for i in 0.. {
                let Ok(adapter) =
                    factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                else {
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
                    let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
                    found = Some((device, String::from_utf16_lossy(&desc.Description[..len])));
                    break;
                }
            }
            let (device, name) = found.ok_or("D3D12: no hardware adapter makes a device")?;
            let queue: ID3D12CommandQueue = check(
                "command queue",
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                }),
            )?;
            let fence: ID3D12Fence = check("fence", device.CreateFence(0, D3D12_FENCE_FLAG_NONE))?;
            let event = check("fence event", CreateEventW(None, false, false, PCWSTR::null()))?;
            let info = if debug { device.cast::<ID3D12InfoQueue>().ok() } else { None };
            if let Some(q) = &info {
                // Targets are cleared to any colour (camera backgrounds), so a clear value fixed at creation would
                // rarely match: the debug layer's remarks about it are noise (wgpu silences them too).
                let mut ids = [
                    D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE,
                    D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE,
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
            }
            let root = root_signature(&device)?;
            Ok(Device {
                device,
                queue,
                fence,
                signalled: Cell::new(0),
                event,
                in_flight: RefCell::new(Vec::new()),
                root,
                info,
                name,
            })
        }
    }

    /// An RGBA8 texture to draw into, in the common state.
    pub fn create_render_texture(&self, width: u32, height: u32) -> Result<Texture, String> {
        let (width, height) = (width.max(1), height.max(1));
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: width as u64,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        };
        // SAFETY: descriptors and out pointers are locals that outlive the calls; the view is written into a heap
        // the texture keeps.
        unsafe {
            let mut resource: Option<ID3D12Resource> = None;
            check(
                "render texture",
                self.device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut resource,
                ),
            )?;
            let resource = resource.ok_or("D3D12: render texture not created")?;
            let rtv_heap: ID3D12DescriptorHeap = check(
                "render target view heap",
                self.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                }),
            )?;
            let rtv = rtv_heap.GetCPUDescriptorHandleForHeapStart();
            self.device.CreateRenderTargetView(&resource, None, rtv);
            Ok(Texture {
                resource,
                width,
                height,
                state: Cell::new(D3D12_RESOURCE_STATE_COMMON),
                _rtv_heap: rtv_heap,
                rtv,
            })
        }
    }

    /// A pipeline drawing triangles into one RGBA8 target with vertex and pixel shader DXIL (see
    /// [`crate::dxc::compile_dxil_stage`]); no vertex buffers, depth, blending or culling yet.
    pub fn create_pipeline(&self, vs: &[u8], ps: &[u8]) -> Result<Pipeline, String> {
        let write_all = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: false.into(),
            LogicOpEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let keep = D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
            StencilPassOp: D3D12_STENCIL_OP_KEEP,
            StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        };
        let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
        formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: borrowed(&self.root),
            VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vs.as_ptr().cast(), BytecodeLength: vs.len() },
            PS: D3D12_SHADER_BYTECODE { pShaderBytecode: ps.as_ptr().cast(), BytecodeLength: ps.len() },
            BlendState: D3D12_BLEND_DESC {
                AlphaToCoverageEnable: false.into(),
                IndependentBlendEnable: false.into(),
                RenderTarget: [write_all; 8],
            },
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: false.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
                DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
                StencilEnable: false.into(),
                StencilReadMask: 0xff,
                StencilWriteMask: 0xff,
                FrontFace: keep,
                BackFace: keep,
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            RTVFormats: formats,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // SAFETY: the description points into `vs`, `ps` and the root signature, all alive for the call.
        let state = unsafe { check("graphics pipeline", self.device.CreateGraphicsPipelineState(&desc))? };
        Ok(Pipeline { state })
    }

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        // SAFETY: plain creation calls; the root signature outlives the list (the device waits for its lists).
        unsafe {
            let allocator: ID3D12CommandAllocator =
                check("command allocator", self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT))?;
            let list: ID3D12GraphicsCommandList = check(
                "command list",
                self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None),
            )?;
            list.SetGraphicsRootSignature(&self.root);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            Ok(CommandList {
                device: self.device.clone(),
                _allocator: allocator,
                list,
                uploads: Vec::new(),
                keep: Vec::new(),
                pipeline: None,
            })
        }
    }

    /// Closes `list` and queues it; the returned fence value is reached when the GPU is done with it.
    pub fn submit(&self, list: CommandList) -> Result<u64, String> {
        self.retire();
        let value = self.signalled.get() + 1;
        // SAFETY: the list stays alive in `in_flight` until the fence passes `value`.
        unsafe {
            check("closing a command list", list.list.Close())?;
            let lists = [Some(check("command list", list.list.cast::<ID3D12CommandList>())?)];
            self.queue.ExecuteCommandLists(&lists);
            check("signal", self.queue.Signal(&self.fence, value))?;
        }
        self.signalled.set(value);
        self.in_flight.borrow_mut().push((value, list));
        Ok(value)
    }

    /// Waits until the GPU has reached fence `value`.
    pub fn wait(&self, value: u64) -> Result<(), String> {
        // SAFETY: the event lives as long as the device.
        unsafe {
            if self.fence.GetCompletedValue() < value {
                check("fence wait", self.fence.SetEventOnCompletion(value, self.event))?;
                WaitForSingleObject(self.event, INFINITE);
            }
        }
        self.retire();
        Ok(())
    }

    /// Waits for everything submitted.
    pub fn wait_idle(&self) -> Result<(), String> {
        self.wait(self.signalled.get())
    }

    /// Drops the lists the GPU has finished.
    fn retire(&self) {
        // SAFETY: reading the fence's value.
        let done = unsafe { self.fence.GetCompletedValue() };
        self.in_flight.borrow_mut().retain(|(v, _)| *v > done);
    }

    /// The texture's pixels as RGBA8 rows, top row first. Waits for the GPU.
    pub fn read_back(&self, t: &Texture) -> Result<Vec<u8>, String> {
        let mut list = self.command_list()?;
        // SAFETY: descriptors and out pointers are locals; the buffer is mapped only after the GPU is done with it.
        unsafe {
            let desc = t.resource.GetDesc();
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
            let buffer = create_buffer(&self.device, D3D12_HEAP_TYPE_READBACK, total, D3D12_RESOURCE_STATE_COPY_DEST)?;
            list.transition(t, D3D12_RESOURCE_STATE_COPY_SOURCE);
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(&t.resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            let value = self.submit(list)?;
            self.wait(value)?;
            let mut data = std::ptr::null_mut();
            let read = D3D12_RANGE { Begin: 0, End: total as usize };
            check("mapping the read-back buffer", buffer.Map(0, Some(&read), Some(&mut data)))?;
            let row = t.width as usize * 4;
            let pitch = footprint.Footprint.RowPitch as usize;
            let base = (data as *const u8).add(footprint.Offset as usize);
            let mut out = Vec::with_capacity(row * t.height as usize);
            for y in 0..t.height as usize {
                out.extend_from_slice(std::slice::from_raw_parts(base.add(y * pitch), row));
            }
            buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(out)
        }
    }

    /// The debug layer's warnings, errors and corruption reports since the last call (empty without the layer).
    pub fn debug_messages(&self) -> Vec<String> {
        let Some(q) = &self.info else { return Vec::new() };
        let mut out = Vec::new();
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
        out
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.wait_idle();
        // SAFETY: the event was created by `Device::new` and nothing waits on it any more.
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

/// A 2D texture with the state the recorded lists leave it in.
pub struct Texture {
    resource: ID3D12Resource,
    pub width: u32,
    pub height: u32,
    state: Cell<D3D12_RESOURCE_STATES>,
    /// Keeps the heap of `rtv` alive.
    _rtv_heap: ID3D12DescriptorHeap,
    rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
}

/// Shaders and fixed-function state for draws; see [`Device::create_pipeline`].
pub struct Pipeline {
    state: ID3D12PipelineState,
}

/// Upload memory of a list, mapped for as long as it lives.
struct UploadChunk {
    buffer: ID3D12Resource,
    data: *mut u8,
    size: u64,
    used: u64,
}

/// Commands recorded for [`Device::submit`].
pub struct CommandList {
    device: ID3D12Device,
    /// Must outlive the GPU's use of the list (the device keeps submitted lists until then).
    _allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    /// The constants the draws read.
    uploads: Vec<UploadChunk>,
    /// What the recorded commands use, alive until the GPU is done with the list.
    keep: Vec<IUnknown>,
    pipeline: Option<ID3D12PipelineState>,
}

impl CommandList {
    /// Moves `t` into state `to` (nothing when it is there already).
    fn transition(&mut self, t: &Texture, to: D3D12_RESOURCE_STATES) {
        let from = t.state.replace(to);
        if from != to {
            // SAFETY: the barrier borrows a resource the texture keeps alive.
            unsafe { self.list.ResourceBarrier(&[transition(&t.resource, from, to)]) };
        }
    }

    /// Fills `t` with a colour (linear RGBA, as stored).
    pub fn clear(&mut self, t: &Texture, rgba: [f32; 4]) {
        self.transition(t, D3D12_RESOURCE_STATE_RENDER_TARGET);
        self.keep.push(t.resource.clone().into());
        // SAFETY: the view belongs to `t`, which is in the render target state.
        unsafe { self.list.ClearRenderTargetView(t.rtv, &rgba, None) };
    }

    /// The next draws go to all of `t`, which stays a render target until other commands of the list use it.
    pub fn set_target(&mut self, t: &Texture) {
        self.transition(t, D3D12_RESOURCE_STATE_RENDER_TARGET);
        self.keep.push(t.resource.clone().into());
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: t.width as f32,
            Height: t.height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: the view belongs to `t`, which is in the render target state.
        unsafe {
            self.list.OMSetRenderTargets(1, Some(&t.rtv), false, None);
            self.list.RSSetViewports(&[viewport]);
            self.list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: t.width as i32, bottom: t.height as i32 }]);
        }
    }

    /// The pipeline of the next draws.
    pub fn set_pipeline(&mut self, p: &Pipeline) {
        if self.pipeline.as_ref() != Some(&p.state) {
            // SAFETY: the list keeps the pipeline alive.
            unsafe { self.list.SetPipelineState(&p.state) };
            self.keep.push(p.state.clone().into());
            self.pipeline = Some(p.state.clone());
        }
    }

    /// Constant buffer `b<slot>` of the next draws reads a copy of `data`; other draws keep theirs.
    pub fn set_constants(&mut self, slot: u32, data: &[u8]) -> Result<(), String> {
        assert!(slot < MAX_CB_SLOTS, "constant buffer b{slot}");
        let address = self.upload(data)?;
        // SAFETY: the address points into upload memory the list keeps.
        unsafe { self.list.SetGraphicsRootConstantBufferView(slot, address) };
        Ok(())
    }

    /// Draws `vertices` vertices (`SV_VertexID` from 0) `instances` times as a triangle list.
    pub fn draw(&mut self, vertices: u32, instances: u32) {
        // SAFETY: the target, pipeline and constants were set by the list's own methods.
        unsafe { self.list.DrawInstanced(vertices, instances, 0, 0) };
    }

    /// Copies `data` into the list's upload memory at a constant buffer's alignment; the copy's GPU address. The
    /// space is rounded up to the alignment, so a shader reading a whole 256-byte block stays inside the buffer.
    fn upload(&mut self, data: &[u8]) -> Result<u64, String> {
        let len = (data.len() as u64).max(1).next_multiple_of(CB_ALIGN);
        if !self.uploads.last().is_some_and(|c| c.used + len <= c.size) {
            let size = len.max(UPLOAD_CHUNK);
            let buffer = create_buffer(&self.device, D3D12_HEAP_TYPE_UPLOAD, size, D3D12_RESOURCE_STATE_GENERIC_READ)?;
            let mut mapped = std::ptr::null_mut();
            // SAFETY: an upload buffer stays mapped for its lifetime; the CPU never reads it (empty read range).
            unsafe {
                check(
                    "mapping upload memory",
                    buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut mapped)),
                )?
            };
            self.uploads.push(UploadChunk { buffer, data: mapped.cast(), size, used: 0 });
        }
        let chunk = self.uploads.last_mut().expect("an upload chunk");
        let offset = chunk.used;
        // SAFETY: `offset + len` fits the mapped chunk, and the GPU reads this part only after the list is submitted.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), chunk.data.add(offset as usize), data.len()) };
        chunk.used = offset + len;
        // SAFETY: reading a buffer's address.
        Ok(unsafe { chunk.buffer.GetGPUVirtualAddress() } + offset)
    }
}
