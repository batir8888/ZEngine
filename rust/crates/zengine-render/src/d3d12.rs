//! The engine's own D3D12 backend (backlog G-1), growing next to wgpu one subsystem at a time: so far the device with
//! its direct queue and fence, command lists, render textures with the state each is left in, clears and read-back.
//! Nothing draws through it yet.
//!
//! Resource states are tracked per texture as the lists are recorded, so lists must be submitted in the order they
//! were recorded (one thread records for now).

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_DEBUG, DXGI_CREATE_FACTORY_FLAGS,
    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIFactory6,
};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Interface, PCWSTR};

fn check<T>(what: &str, r: windows::core::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("D3D12 {what}: {e}"))
}

/// A resource pointer for a barrier or a copy location: no AddRef, and the struct holding it is never dropped.
fn borrowed(r: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    // SAFETY: `Option<ID3D12Resource>` is a nullable COM pointer with the layout of `ID3D12Resource`; ManuallyDrop
    // keeps the copy from releasing the reference it does not own.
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
            Ok(Device {
                device,
                queue,
                fence,
                signalled: Cell::new(0),
                event,
                in_flight: RefCell::new(Vec::new()),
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

    /// A list to record into; [`Device::submit`] runs it.
    pub fn command_list(&self) -> Result<CommandList, String> {
        // SAFETY: plain creation calls.
        unsafe {
            let allocator: ID3D12CommandAllocator =
                check("command allocator", self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT))?;
            let list: ID3D12GraphicsCommandList = check(
                "command list",
                self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None),
            )?;
            Ok(CommandList { _allocator: allocator, list })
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
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            let buffer_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Alignment: 0,
                Width: total,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_UNKNOWN,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_NONE,
            };
            let mut buffer: Option<ID3D12Resource> = None;
            check(
                "read-back buffer",
                self.device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &buffer_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut buffer,
                ),
            )?;
            let buffer = buffer.ok_or("D3D12: read-back buffer not created")?;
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

/// Commands recorded for [`Device::submit`].
pub struct CommandList {
    /// Must outlive the GPU's use of the list (the device keeps submitted lists until then).
    _allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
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
        // SAFETY: the view belongs to `t`, which is in the render target state.
        unsafe { self.list.ClearRenderTargetView(t.rtv, &rgba, None) };
    }
}
