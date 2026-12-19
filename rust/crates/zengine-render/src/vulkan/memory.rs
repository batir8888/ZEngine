//! Device memory of the Vulkan backend: Vulkan gives a process a few thousand allocations at most, so buffers and
//! textures share blocks. A block serves one memory type and either buffers or images (the two may not share a page
//! on some devices); a resource of half a block or more gets a block of its own. Host-visible blocks stay mapped and are smaller.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use ash::vk;

/// The size of a shared block of device-local memory.
const BLOCK: u64 = 64 << 20;
/// The size of a shared block of host-visible memory: mapped, so the process pays for all of it at once.
const HOST_BLOCK: u64 = 8 << 20;

/// Part of a block; freed with [`Allocator::free`].
pub struct Allocation {
    pub memory: vk::DeviceMemory,
    pub offset: u64,
    pub size: u64,
    /// Where host-visible memory is mapped (null otherwise).
    pub mapped: *mut u8,
    block: usize,
}

// SAFETY: the mapping is written or read only by the owner of the allocation.
unsafe impl Send for Allocation {}
// SAFETY: as above.
unsafe impl Sync for Allocation {}

struct Block {
    memory: vk::DeviceMemory,
    size: u64,
    memory_type: u32,
    /// Buffers (false: images).
    linear: bool,
    /// Dedicated block for one large resource (not sub-allocated to others).
    dedicated: bool,
    mapped: *mut u8,
    /// Free ranges (offset, size) by offset, never adjacent.
    free: Vec<(u64, u64)>,
}

// SAFETY: the mapping is only handed to allocations.
unsafe impl Send for Block {}

pub struct Allocator {
    addresses: bool,
    types: Vec<vk::MemoryType>,
    blocks: Mutex<Vec<Option<Block>>>,
    /// Bytes of the blocks in device-local memory.
    device_local: AtomicU64,
}

impl Allocator {
    /// `addresses`: buffers in this memory can be asked for their device address (ray tracing builds).
    pub fn new(properties: &vk::PhysicalDeviceMemoryProperties, addresses: bool) -> Allocator {
        Allocator {
            addresses,
            types: properties.memory_types[..properties.memory_type_count as usize].to_vec(),
            blocks: Mutex::default(),
            device_local: AtomicU64::new(0),
        }
    }

    /// Bytes of device-local memory taken from Vulkan so far.
    pub fn device_local(&self) -> u64 {
        self.device_local.load(Ordering::Relaxed)
    }

    /// Memory for `requirements` in a type with `flags`; `linear`: for a buffer.
    pub fn alloc(
        &self,
        device: &ash::Device,
        requirements: vk::MemoryRequirements,
        flags: vk::MemoryPropertyFlags,
        linear: bool,
    ) -> Result<Allocation, String> {
        let memory_type = (0..self.types.len() as u32)
            .find(|&i| {
                requirements.memory_type_bits & (1 << i) != 0 && self.types[i as usize].property_flags.contains(flags)
            })
            .ok_or_else(|| format!("Vulkan: no memory type with {flags:?}"))?;
        let (size, align) = (requirements.size.max(1), requirements.alignment.max(1));
        let host = self.types[memory_type as usize].property_flags.contains(vk::MemoryPropertyFlags::HOST_VISIBLE);
        let max_shared = if host { HOST_BLOCK } else { BLOCK };
        let mut blocks = self.blocks.lock().unwrap_or_else(|e| e.into_inner());
        let mut existing_shared = 0usize;
        if size < max_shared / 2 {
            for (index, block) in blocks.iter_mut().enumerate() {
                let Some(block) = block else { continue };
                if block.memory_type == memory_type && block.linear == linear && !block.dedicated {
                    existing_shared += 1;
                    if let Some(offset) = take(&mut block.free, size, align) {
                        return Ok(allocation(block, index, offset, size));
                    }
                }
            }
        }
        // Grow shared blocks geometrically (16 -> 32 -> 64 MiB device-local; 4 -> 8 MiB host-visible) to avoid
        // committing hundreds of MiB of mostly-empty 64 MiB blocks on small/medium scenes.
        let dedicated = size >= max_shared / 2;
        let block_size = if dedicated {
            size
        } else {
            let step = if host {
                if existing_shared == 0 { 4 << 20 } else { HOST_BLOCK }
            } else {
                match existing_shared {
                    0 => 16 << 20,
                    1 => 32 << 20,
                    _ => BLOCK,
                }
            };
            step.max((size * 2).next_power_of_two()).min(max_shared)
        };
        let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let mut info = vk::MemoryAllocateInfo::default().allocation_size(block_size).memory_type_index(memory_type);
        // Only linear buffer allocations need device addresses (ray-tracing acceleration structure inputs / scratch).
        if self.addresses && linear {
            info = info.push_next(&mut flags);
        }
        // SAFETY: plain allocation; the memory is freed when its last range is.
        let memory = unsafe { device.allocate_memory(&info, None) }
            .map_err(|e| format!("Vulkan: allocating {} MB of memory: {e}", block_size >> 20))?;
        let mapped = if host {
            // SAFETY: the whole of a host-visible allocation, mapped once for as long as it lives.
            match unsafe { device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) } {
                Ok(p) => p.cast(),
                Err(e) => {
                    // SAFETY: nothing uses the memory yet.
                    unsafe { device.free_memory(memory, None) };
                    return Err(format!("Vulkan: mapping memory: {e}"));
                }
            }
        } else {
            std::ptr::null_mut()
        };
        if self.types[memory_type as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) {
            self.device_local.fetch_add(block_size, Ordering::Relaxed);
        }
        let mut block =
            Block { memory, size: block_size, memory_type, linear, dedicated, mapped, free: vec![(0, block_size)] };
        let offset = take(&mut block.free, size, align).expect("a new block holds its first allocation");
        let index = blocks.iter().position(Option::is_none).unwrap_or_else(|| {
            blocks.push(None);
            blocks.len() - 1
        });
        let a = allocation(&block, index, offset, size);
        blocks[index] = Some(block);
        Ok(a)
    }

    /// Gives the range back; a block left empty is freed. Nothing may use the memory any more.
    pub fn free(&self, device: &ash::Device, a: &Allocation) {
        let mut blocks = self.blocks.lock().unwrap_or_else(|e| e.into_inner());
        let Some(block) = blocks[a.block].as_mut() else { return };
        let at = block.free.partition_point(|&(o, _)| o < a.offset);
        block.free.insert(at, (a.offset, a.size));
        if at + 1 < block.free.len() && block.free[at].0 + block.free[at].1 == block.free[at + 1].0 {
            block.free[at].1 += block.free[at + 1].1;
            block.free.remove(at + 1);
        }
        if at > 0 && block.free[at - 1].0 + block.free[at - 1].1 == block.free[at].0 {
            block.free[at - 1].1 += block.free[at].1;
            block.free.remove(at);
        }
        if block.free.first() == Some(&(0, block.size)) {
            let block = blocks[a.block].take().expect("the block");
            if self.types[block.memory_type as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) {
                self.device_local.fetch_sub(block.size, Ordering::Relaxed);
            }
            // SAFETY: every range of the block was given back; freeing unmaps it.
            unsafe { device.free_memory(block.memory, None) };
        }
    }

    /// Frees what is left (resources that outlived their users); the device goes next.
    pub fn destroy(&self, device: &ash::Device) {
        for block in self.blocks.lock().unwrap_or_else(|e| e.into_inner()).drain(..).flatten() {
            // SAFETY: the device is being destroyed: nothing uses its memory.
            unsafe { device.free_memory(block.memory, None) };
        }
    }
}

fn allocation(block: &Block, index: usize, offset: u64, size: u64) -> Allocation {
    let mapped = if block.mapped.is_null() {
        block.mapped
    } else {
        // SAFETY: the offset lies inside the mapped block.
        unsafe { block.mapped.add(offset as usize) }
    };
    Allocation { memory: block.memory, offset, size, mapped, block: index }
}

/// `size` bytes at `align` from the first free range that holds them.
fn take(free: &mut Vec<(u64, u64)>, size: u64, align: u64) -> Option<u64> {
    let (at, start) = free.iter().enumerate().find_map(|(n, &(offset, len))| {
        let start = offset.next_multiple_of(align);
        (start + size <= offset + len).then_some((n, start))
    })?;
    let (offset, len) = free[at];
    let (before, after) = (start - offset, offset + len - start - size);
    match (before > 0, after > 0) {
        (false, false) => drop(free.remove(at)),
        (true, false) => free[at] = (offset, before),
        (false, true) => free[at] = (start + size, after),
        (true, true) => {
            free[at] = (offset, before);
            free.insert(at + 1, (start + size, after));
        }
    }
    Some(start)
}
