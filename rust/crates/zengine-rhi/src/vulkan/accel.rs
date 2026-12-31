//! Vulkan ray-query acceleration structure builds (BLAS / TLAS) and suballocated storage/scratch pools.

use super::*;

/// Vulkan requires `VkAccelerationStructureCreateInfoKHR::offset` to be a multiple of 256 bytes.
const AS_ALIGN: u64 = 256;
const PAGE: u64 = 2 << 20;
const MAX_IDLE: u64 = 32 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Result,
    Scratch,
}

struct Page {
    buffer: vk::Buffer,
    allocation: Allocation,
    base: u64,
    usable_start: u64,
    capacity: u64,
    kind: Kind,
    free: Vec<(u64, u64)>,
}

impl Page {
    fn idle(&self) -> bool {
        self.free.first() == Some(&(self.usable_start, self.capacity - self.usable_start))
    }
}

#[derive(Default)]
struct Pages {
    slots: Vec<Option<Page>>,
    idle: u64,
}

// Keep large spans intact when smaller holes can hold the next replacement, even on later pages.
fn best_fit<'a>(pages: impl Iterator<Item = (usize, &'a [(u64, u64)])>, need: u64) -> Option<(usize, usize)> {
    let mut best = None;
    let mut shortest = u64::MAX;
    for (index, free) in pages {
        for (at, &(_, len)) in free.iter().enumerate() {
            if len == need {
                return Some((index, at));
            }
            if len > need && len < shortest {
                best = Some((index, at));
                shortest = len;
            }
        }
    }
    best
}

#[derive(Default)]
pub(super) struct Pool {
    pages: Mutex<Pages>,
    pub(super) made: AtomicU64,
}

/// A suballocated range inside a pooled acceleration-structure storage or scratch buffer.
/// Dropping the lease returns its range to [`Pool`] once the GPU is done with all command lists that kept it.
pub(super) struct Lease {
    pub(super) kept: AtomicU64,
    inner: Arc<Inner>,
    pub(super) buffer: vk::Buffer,
    pub(super) offset: u64,
    pub(super) address: u64,
    page: usize,
    size: u64,
}

impl Pool {
    pub(super) fn acquire(inner: &Arc<Inner>, bytes: u64, kind: Kind) -> Result<Arc<Lease>, String> {
        let align = match kind {
            Kind::Result => AS_ALIGN,
            Kind::Scratch => inner.scratch_align.max(AS_ALIGN),
        };
        let need = bytes.max(1).next_multiple_of(align);
        let dedicated = need > PAGE / 2;
        {
            let mut pages = inner.accel_pool.pages.lock().unwrap_or_else(|e| e.into_inner());
            let Pages { slots, idle } = &mut *pages;
            let eligible = slots.iter().enumerate().filter_map(|(index, slot)| {
                let page = slot.as_ref()?;
                let compatible = if dedicated {
                    page.idle() && page.capacity <= need.saturating_mul(2) && page.capacity - page.usable_start >= need
                } else {
                    page.capacity == PAGE
                };
                (page.kind == kind && compatible).then_some((index, page.free.as_slice()))
            });
            if let Some((index, at)) = best_fit(eligible, need) {
                let page = slots[index].as_mut().expect("selected a live Vulkan RT page");
                let size = if dedicated { page.capacity - page.usable_start } else { need };
                if page.idle() {
                    *idle -= page.capacity;
                }
                let offset = crate::ranges::take_at(&mut page.free, at, size, align);
                return Ok(Arc::new(Lease {
                    kept: AtomicU64::new(0),
                    inner: inner.clone(),
                    buffer: page.buffer,
                    offset,
                    address: page.base + offset,
                    page: index,
                    size,
                }));
            }
        }

        // Allocate outside the pool lock so other threads can retire completed ranges concurrently.
        let capacity = if dedicated { need.saturating_add(align).next_multiple_of(PAGE) } else { PAGE };
        use vk::BufferUsageFlags as U;
        let usage = match kind {
            Kind::Result => U::ACCELERATION_STRUCTURE_STORAGE_KHR | U::SHADER_DEVICE_ADDRESS,
            Kind::Scratch => U::STORAGE_BUFFER | U::SHADER_DEVICE_ADDRESS,
        };
        let (buffer, allocation) = {
            let _create = zengine_platform::profile!("VulkanRT.Allocate");
            inner.buffer(capacity, usage, false)?
        };
        inner.accel_pool.made.fetch_add(1, Ordering::Relaxed);
        // SAFETY: buffer was created with SHADER_DEVICE_ADDRESS and is alive until the page is destroyed.
        let base =
            unsafe { inner.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer)) };
        // Result pages only need `offset % AS_ALIGN == 0`; scratch pages need `(base + offset) % scratch_align == 0`.
        let usable_start = match kind {
            Kind::Result => 0,
            Kind::Scratch => base.next_multiple_of(align) - base,
        };
        let size = if dedicated { capacity - usable_start } else { need };
        let mut free = Vec::new();
        let rest_start = usable_start + size;
        if capacity > rest_start {
            free.push((rest_start, capacity - rest_start));
        }
        let page = Some(Page { buffer, allocation, base, usable_start, capacity, kind, free });
        let mut pages = inner.accel_pool.pages.lock().unwrap_or_else(|e| e.into_inner());
        let index = if let Some(index) = pages.slots.iter().position(Option::is_none) {
            pages.slots[index] = page;
            index
        } else {
            pages.slots.push(page);
            pages.slots.len() - 1
        };
        Ok(Arc::new(Lease {
            kept: AtomicU64::new(0),
            inner: inner.clone(),
            buffer,
            offset: usable_start,
            address: base + usable_start,
            page: index,
            size,
        }))
    }

    pub(super) unsafe fn destroy(&self, device: &ash::Device, allocator: &Allocator) {
        let slots = std::mem::take(&mut self.pages.lock().unwrap_or_else(|e| e.into_inner()).slots);
        for page in slots.into_iter().flatten() {
            unsafe { device.destroy_buffer(page.buffer, None) };
            allocator.free(device, &page.allocation);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let evicted = {
            let mut pages = self.inner.accel_pool.pages.lock().unwrap_or_else(|e| e.into_inner());
            let page = pages.slots[self.page].as_mut().expect("a live Vulkan RT lease owns its page");
            crate::ranges::give(&mut page.free, self.offset, self.size);
            if page.idle() {
                let capacity = page.capacity;
                if pages.idle + capacity <= MAX_IDLE {
                    pages.idle += capacity;
                    None
                } else {
                    pages.slots[self.page].take()
                }
            } else {
                None
            }
        };
        if let Some(page) = evicted {
            // SAFETY: all leases on this page have been dropped after GPU completion.
            unsafe { self.inner.device.destroy_buffer(page.buffer, None) };
            self.inner.allocator.free(&self.inner.device, &page.allocation);
        }
    }
}

impl CommandList {
    /// A 16-byte aligned build input. The list returns the mapped chunk only after its fence.
    pub(super) fn build_input_space(&mut self, len: usize) -> Result<(*mut u8, u64), String> {
        if self.inner.accel.is_none() {
            return Err("Vulkan: this GPU has no ray queries".into());
        }
        let (buffer, at, dst, _) = self.upload_space(len.max(4) as u64, 16)?;
        // SAFETY: ray-query devices create their upload buffers with device-address and build-input usage.
        let start = unsafe {
            self.inner.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer))
        };
        Ok((dst, start + at))
    }

    pub(super) fn build_input(&mut self, data: &[u8]) -> Result<u64, String> {
        let (dst, address) = self.build_input_space(data.len())?;
        // SAFETY: the reserved mapped range has at least data.len() bytes.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        Ok(address)
    }

    /// A bottom level acceleration structure of a triangle mesh (`positions`, 32-bit `indices`), opaque, built for
    /// fast tracing; complete for the builds and dispatches recorded after it. Needs [`Device::ray_queries`].
    pub fn build_blas(&mut self, positions: &[[f32; 3]], indices: &[u32]) -> Result<Arc<AccelStructure>, String> {
        self.build_blas_ex(positions, indices, true)
    }

    pub fn build_blas_ex(
        &mut self,
        positions: &[[f32; 3]],
        indices: &[u32],
        opaque: bool,
    ) -> Result<Arc<AccelStructure>, String> {
        let vertices = self.build_input(bytemuck::cast_slice(positions))?;
        let index = self.build_input(bytemuck::cast_slice(indices))?;
        let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
            .vertex_format(vk::Format::R32G32B32_SFLOAT)
            .vertex_data(vk::DeviceOrHostAddressConstKHR { device_address: vertices })
            .vertex_stride(12)
            .max_vertex(positions.len().saturating_sub(1) as u32)
            .index_type(vk::IndexType::UINT32)
            .index_data(vk::DeviceOrHostAddressConstKHR { device_address: index });
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
            .flags(if opaque { vk::GeometryFlagsKHR::OPAQUE } else { vk::GeometryFlagsKHR::empty() });
        let kind = vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL;
        self.build_accel(kind, geometry, (indices.len() / 3) as u32, Vec::new())
    }

    /// A top level acceleration structure of `instances`: bottom level structure, row-major 3x4 object-to-world
    /// transform, custom id (24 bits) and mask. It keeps the bottom level structures.
    pub fn build_tlas(
        &mut self,
        instances: &[(&Arc<AccelStructure>, [f32; 12], u32, u8)],
    ) -> Result<Arc<AccelStructure>, String> {
        let count = instances.len() as u32;
        // A build of no instances still names a buffer.
        let (dst, address) = self.build_input_space(instances.len().max(1) * size_of::<InstanceDesc>())?;
        let mut dependencies = Vec::with_capacity(instances.len());
        for (index, &(blas, transform, id, mask)) in instances.iter().enumerate() {
            let desc = InstanceDesc {
                transform,
                id_mask: (id & 0xFF_FFFF) | (mask as u32) << 24,
                offset_flags: 0,
                blas: blas.inner.address,
            };
            // SAFETY: build_input_space reserved one complete descriptor per instance.
            unsafe { dst.cast::<InstanceDesc>().add(index).write_unaligned(desc) };
            dependencies.push(blas.clone());
        }
        let data = vk::AccelerationStructureGeometryInstancesDataKHR::default()
            .data(vk::DeviceOrHostAddressConstKHR { device_address: address });
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { instances: data });
        let kind = vk::AccelerationStructureTypeKHR::TOP_LEVEL;
        self.build_accel(kind, geometry, count, dependencies)
    }

    pub(super) fn build_accel(
        &mut self,
        kind: vk::AccelerationStructureTypeKHR,
        geometry: vk::AccelerationStructureGeometryKHR<'_>,
        primitives: u32,
        blas: Vec<Arc<AccelStructure>>,
    ) -> Result<Arc<AccelStructure>, String> {
        let i = self.inner.clone();
        let Some(accel) = &i.accel else { return Err("Vulkan: this GPU has no ray queries".into()) };
        self.flush_barriers();
        self.end_rendering();
        let geometries = [geometry];
        let mut build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(kind)
            .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .geometries(&geometries);
        // SAFETY: the descriptions point at locals alive for the calls; the suballocated result and scratch leases
        // and the structure are kept by the list until the GPU finishes, and build inputs live in upload chunks.
        unsafe {
            let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
            let on = vk::AccelerationStructureBuildTypeKHR::DEVICE;
            accel.get_acceleration_structure_build_sizes(on, &build, &[primitives], &mut sizes);
            let storage = Pool::acquire(&i, sizes.acceleration_structure_size, Kind::Result)?;
            let info = vk::AccelerationStructureCreateInfoKHR::default()
                .buffer(storage.buffer)
                .offset(storage.offset)
                .size(sizes.acceleration_structure_size)
                .ty(kind);
            let handle = accel
                .create_acceleration_structure(&info, None)
                .map_err(|e| format!("Vulkan acceleration structure: {e}"))?;
            let of = vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle);
            let address = accel.get_acceleration_structure_device_address(&of);
            let (inner, id) = (i.clone(), i.id());
            let made = Arc::new(AccelInner {
                kept: AtomicU64::new(0),
                inner,
                handle,
                _storage: storage,
                address,
                id,
                _blas: blas,
            });
            self.keep(&made);
            let scratch = Pool::acquire(&i, sizes.build_scratch_size, Kind::Scratch)?;
            self.keep(&scratch);
            build = build
                .dst_acceleration_structure(handle)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: scratch.address });
            let range = vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(primitives);
            accel.cmd_build_acceleration_structures(self.buffer, &[build], &[&[range]]);
            let (src, mut dst, barrier) = accel_build_dependency();
            if self.compute_queue {
                dst &= COMPUTE_STAGES;
            }
            i.device.cmd_pipeline_barrier(self.buffer, src, dst, vk::DependencyFlags::empty(), &[barrier], &[], &[]);
            Ok(Arc::new(AccelStructure { inner: made }))
        }
    }
}

#[test]
fn best_fit_preserves_large_spans_across_pages() {
    let mut spans = [vec![(0, 8 * AS_ALIGN)], vec![(0, 2 * AS_ALIGN), (4 * AS_ALIGN, 4 * AS_ALIGN)]];
    for (units, expected) in [(3, (1, 1)), (2, (1, 0)), (8, (0, 0))] {
        let need = units * AS_ALIGN;
        let fit = best_fit(spans.iter().map(Vec::as_slice).enumerate(), need);
        assert_eq!(fit, Some(expected));
        crate::ranges::take_at(&mut spans[expected.0], expected.1, need, AS_ALIGN);
    }
    assert_eq!(spans[1], [(7 * AS_ALIGN, AS_ALIGN)]);
    assert_eq!(best_fit(spans.iter().map(Vec::as_slice).enumerate(), 2 * AS_ALIGN), None);
}
