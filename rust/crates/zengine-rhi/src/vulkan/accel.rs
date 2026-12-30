//! Vulkan ray-query acceleration structure builds (BLAS / TLAS).

use super::*;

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
        use vk::BufferUsageFlags as U;
        // SAFETY: the descriptions point at locals alive for the calls; the buffers and the structure are kept by
        // the list, the inputs' buffers too (`build_input`).
        unsafe {
            let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
            let on = vk::AccelerationStructureBuildTypeKHR::DEVICE;
            accel.get_acceleration_structure_build_sizes(on, &build, &[primitives], &mut sizes);
            let usage = U::ACCELERATION_STRUCTURE_STORAGE_KHR | U::SHADER_DEVICE_ADDRESS;
            let (buffer, allocation) = i.buffer(sizes.acceleration_structure_size.max(4), usage, false)?;
            let info = vk::AccelerationStructureCreateInfoKHR::default()
                .buffer(buffer)
                .size(sizes.acceleration_structure_size)
                .ty(kind);
            let handle = match accel.create_acceleration_structure(&info, None) {
                Ok(h) => h,
                Err(e) => {
                    i.device.destroy_buffer(buffer, None);
                    i.allocator.free(&i.device, &allocation);
                    return Err(format!("Vulkan acceleration structure: {e}"));
                }
            };
            let of = vk::AccelerationStructureDeviceAddressInfoKHR::default().acceleration_structure(handle);
            let address = accel.get_acceleration_structure_device_address(&of);
            let (inner, id) = (i.clone(), i.id());
            let made = Arc::new(AccelInner {
                kept: AtomicU64::new(0),
                inner,
                handle,
                buffer,
                allocation,
                address,
                id,
                _blas: blas,
            });
            self.keep(&made);
            // Scratch memory from an address the device takes.
            let usage = U::STORAGE_BUFFER | U::SHADER_DEVICE_ADDRESS;
            let (scratch, allocation) = i.buffer(sizes.build_scratch_size + i.scratch_align, usage, false)?;
            let start = i.device.get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(scratch));
            let state = AtomicU8::new(BufferState::Storage as u8);
            self.keep(&Arc::new(BufferInner {
                kept: AtomicU64::new(0),
                inner: i.clone(),
                buffer: scratch,
                allocation,
                id: i.id(),
                state,
            }));
            build = build
                .dst_acceleration_structure(handle)
                .scratch_data(vk::DeviceOrHostAddressKHR { device_address: start.next_multiple_of(i.scratch_align) });
            let range = vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(primitives);
            accel.cmd_build_acceleration_structures(self.buffer, &[build], &[&[range]]);
            let (src, dst, barrier) = accel_build_dependency();
            i.device.cmd_pipeline_barrier(self.buffer, src, dst, vk::DependencyFlags::empty(), &[barrier], &[], &[]);
            Ok(Arc::new(AccelStructure { inner: made }))
        }
    }
}
