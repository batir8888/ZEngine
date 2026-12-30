//! 16 KiB Structure-of-Arrays (SoA) chunks and `ArchetypeData` headers.
//!
//! All `#[repr(C)]` structs in this module match the exact memory layout of `managed/ZEngine/Entities/Chunks.cs`
//! so C# `SystemAPI.Query`, `IJobChunk`, `IJobEntity`, and Burst can read/write chunk columns directly by pointer.

use std::alloc::{Layout, alloc_zeroed, dealloc, realloc};
use std::mem::size_of;
use std::ptr;

use crate::Entity;
use crate::types::{ComponentKind, TypeRegistry};

pub const CHUNK_SIZE: usize = 16 * 1024;
pub const CHUNK_HEADER_SIZE: usize = 64;
pub const CHUNK_ALIGN: usize = 64;

/// DynamicBuffer header stored inline in a chunk column (matches C# `BufferHeader`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BufferHeader {
    pub pointer: *mut u8,
    pub length: i32,
    pub capacity: i32,
}

impl Default for BufferHeader {
    fn default() -> Self {
        Self { pointer: ptr::null_mut(), length: 0, capacity: 0 }
    }
}

impl BufferHeader {
    /// Frees the heap allocation backing this buffer header, if any.
    ///
    /// # Safety
    /// `element_size` must match the size used when allocating `self.pointer`.
    pub unsafe fn free(&mut self, element_size: usize) {
        if !self.pointer.is_null() && self.capacity > 0 && element_size > 0 {
            let bytes = self.capacity as usize * element_size;
            if let Ok(layout) = Layout::from_size_align(bytes, 16) {
                unsafe { dealloc(self.pointer, layout) };
            }
        }
        self.pointer = ptr::null_mut();
        self.length = 0;
        self.capacity = 0;
    }

    /// Ensures capacity for at least `needed` elements of `element_size` bytes.
    ///
    /// # Safety
    /// `element_size` must match the buffer's element type size.
    pub unsafe fn ensure_capacity(&mut self, needed: i32, element_size: usize) {
        if needed <= self.capacity || element_size == 0 {
            return;
        }
        let new_cap = (self.capacity.max(4) * 2).max(needed);
        let new_bytes = new_cap as usize * element_size;
        let new_ptr = if self.pointer.is_null() || self.capacity <= 0 {
            let layout = Layout::from_size_align(new_bytes, 16).expect("valid buffer layout");
            unsafe { alloc_zeroed(layout) }
        } else {
            let old_bytes = self.capacity as usize * element_size;
            let old_layout = Layout::from_size_align(old_bytes, 16).expect("valid old buffer layout");
            unsafe { realloc(self.pointer, old_layout, new_bytes) }
        };
        assert!(!new_ptr.is_null(), "out of memory allocating DynamicBuffer");
        self.pointer = new_ptr;
        self.capacity = new_cap;
    }

    /// Appends raw element bytes to this buffer.
    ///
    /// # Safety
    /// `elem` must point to `element_size` readable bytes.
    pub unsafe fn push_raw(&mut self, elem: *const u8, element_size: usize) {
        unsafe {
            self.ensure_capacity(self.length + 1, element_size);
            let dst = self.pointer.add(self.length as usize * element_size);
            ptr::copy_nonoverlapping(elem, dst, element_size);
            self.length += 1;
        }
    }
}

/// Native layout descriptor of an archetype's chunks (matches C# `ArchetypeData`).
#[repr(C)]
pub struct ArchetypeData {
    pub type_count: i32,
    pub capacity: i32,
    pub entity_offset: i32,
    pub managed_count: i32,
    pub enableable_count: i32,
    pub types: *mut i32,
    pub offsets: *mut i32,
    pub sizes: *mut i32,
    pub managed_slots: *mut i32,
    pub shared_values: *mut i32,
    pub enable_offsets: *mut i32,
    pub kinds: *mut u8,
    pub store: isize,
}

impl ArchetypeData {
    /// Binary search for `type_index` in the sorted `types` array (`-1` if absent).
    ///
    /// # Safety
    /// `self.types` must be valid for `self.type_count` elements.
    #[inline]
    pub unsafe fn index_of(&self, type_index: i32) -> i32 {
        let mut lo = 0i32;
        let mut hi = self.type_count - 1;
        while lo <= hi {
            let mid = (lo + hi) >> 1;
            let t = unsafe { *self.types.add(mid as usize) };
            if t == type_index {
                return mid;
            }
            if t < type_index {
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }
        -1
    }
}

/// Header at the start of every 16 KiB aligned chunk (matches C# `Chunk`).
#[repr(C)]
pub struct Chunk {
    pub archetype: *mut ArchetypeData,
    pub count: i32,
    pub capacity: i32,
    pub list_index: i32,
    pub not_full_index: i32,
    pub managed_index: i32,
    pub archetype_index: i32,
}

const _: () = assert!(size_of::<Chunk>() <= CHUNK_HEADER_SIZE);

impl Chunk {
    /// Per-component change versions array (one `u32` per type in the archetype).
    ///
    /// # Safety
    /// `chunk` must point to a valid 16 KiB allocated chunk.
    #[inline]
    pub unsafe fn change_versions(chunk: *mut Chunk) -> *mut u32 {
        unsafe { (chunk as *mut u8).add(CHUNK_HEADER_SIZE) as *mut u32 }
    }

    /// Entity column pointer (`count` entries).
    ///
    /// # Safety
    /// `chunk` must point to a valid 16 KiB allocated chunk.
    #[inline]
    pub unsafe fn entities(chunk: *mut Chunk) -> *mut Entity {
        unsafe {
            let off = (*(*chunk).archetype).entity_offset as usize;
            (chunk as *mut u8).add(off) as *mut Entity
        }
    }

    /// Raw component column pointer for `index_in_archetype`.
    ///
    /// # Safety
    /// `chunk` must be valid and `index_in_archetype` in bounds.
    #[inline]
    pub unsafe fn column(chunk: *mut Chunk, index_in_archetype: usize) -> *mut u8 {
        unsafe {
            let off = *(*(*chunk).archetype).offsets.add(index_in_archetype) as usize;
            (chunk as *mut u8).add(off)
        }
    }

    /// Enableable bitmask pointer (`u64` words, 1 bit per row) for `index_in_archetype`.
    ///
    /// # Safety
    /// `chunk` must be valid and `index_in_archetype` must be an enableable component.
    #[inline]
    pub unsafe fn enable_bits(chunk: *mut Chunk, index_in_archetype: usize) -> *mut u64 {
        unsafe {
            let off = *(*(*chunk).archetype).enable_offsets.add(index_in_archetype) as usize;
            (chunk as *mut u8).add(off) as *mut u64
        }
    }

    /// Reads whether component `index_in_archetype` is enabled at `row`.
    ///
    /// # Safety
    /// `chunk` must be valid and `row < (*chunk).count`.
    #[inline]
    pub unsafe fn is_enabled(chunk: *mut Chunk, index_in_archetype: usize, row: i32) -> bool {
        unsafe {
            let off = *(*(*chunk).archetype).enable_offsets.add(index_in_archetype);
            if off == 0 {
                return true;
            }
            let bits = (chunk as *mut u8).add(off as usize) as *const u64;
            let word = *bits.add((row as usize) >> 6);
            ((word >> ((row as usize) & 63)) & 1) != 0
        }
    }

    /// Sets the enableable bit for component `index_in_archetype` at `row`.
    ///
    /// # Safety
    /// `chunk` must be valid and `row < (*chunk).capacity`.
    #[inline]
    pub unsafe fn set_enabled(chunk: *mut Chunk, index_in_archetype: usize, row: i32, enabled: bool) {
        unsafe {
            let off = *(*(*chunk).archetype).enable_offsets.add(index_in_archetype);
            if off == 0 {
                return;
            }
            let bits = (chunk as *mut u8).add(off as usize) as *mut u64;
            let word = bits.add((row as usize) >> 6);
            let mask = 1u64 << ((row as usize) & 63);
            if enabled {
                *word |= mask;
            } else {
                *word &= !mask;
            }
        }
    }
}

#[inline]
const fn align16(v: i32) -> i32 {
    (v + 15) & !15
}

/// Allocates and initializes a native [`ArchetypeData`] layout for sorted `types` and parallel `shared_values`.
pub fn alloc_archetype_data(
    registry: &TypeRegistry,
    types: &[i32],
    shared_values: &[i32],
    store: isize,
) -> *mut ArchetypeData {
    let n = types.len();
    assert_eq!(n, shared_values.len(), "one shared value per type");
    // Validate a single row before allocating the layout. Clamping the capacity to one
    // cannot make an oversized archetype fit and would allow a write beyond the chunk.
    let mut minimum =
        (CHUNK_HEADER_SIZE + size_of_val(types)).next_multiple_of(16) + size_of::<Entity>().next_multiple_of(16);
    for &ty in types {
        let info = registry.get(ty).expect("registered component type");
        minimum += (info.size_in_chunk as usize).next_multiple_of(16) + usize::from(info.enableable) * 16;
        assert!(minimum <= CHUNK_SIZE, "archetype does not fit in a 16 KiB chunk");
    }
    let data = Box::into_raw(Box::new(ArchetypeData {
        type_count: n as i32,
        capacity: 1,
        entity_offset: 0,
        managed_count: 0,
        enableable_count: 0,
        types: ptr::null_mut(),
        offsets: ptr::null_mut(),
        sizes: ptr::null_mut(),
        managed_slots: ptr::null_mut(),
        shared_values: ptr::null_mut(),
        enable_offsets: ptr::null_mut(),
        kinds: ptr::null_mut(),
        store,
    }));

    let int_count = (n * 6).max(1);
    let int_layout = Layout::array::<i32>(int_count).expect("int array layout");
    let ints = unsafe { alloc_zeroed(int_layout) as *mut i32 };
    let kinds_layout = Layout::array::<u8>(n.max(1)).expect("kinds layout");
    let kinds = unsafe { alloc_zeroed(kinds_layout) };

    unsafe {
        (*data).types = ints;
        (*data).offsets = ints.add(n);
        (*data).sizes = ints.add(n * 2);
        (*data).managed_slots = ints.add(n * 3);
        (*data).shared_values = ints.add(n * 4);
        (*data).enable_offsets = ints.add(n * 5);
        (*data).kinds = kinds;

        let mut per_entity = size_of::<Entity>() as i32;
        let mut columns = 1i32;
        let mut managed = 0i32;
        let mut enableable = 0i32;

        for i in 0..n {
            let info = registry.get(types[i]).expect("registered component type");
            *(*data).types.add(i) = types[i];
            *(*data).sizes.add(i) = info.size_in_chunk;
            *(*data).kinds.add(i) = info.kind as u8;
            *(*data).managed_slots.add(i) = if info.kind == ComponentKind::Managed {
                let s = managed;
                managed += 1;
                s
            } else {
                -1
            };
            *(*data).shared_values.add(i) = shared_values[i];
            *(*data).enable_offsets.add(i) = 0;
            if info.enableable {
                enableable += 1;
            }
            per_entity += info.size_in_chunk;
            if info.size_in_chunk > 0 {
                columns += 1;
            }
        }
        (*data).managed_count = managed;
        (*data).enableable_count = enableable;

        let start = align16(CHUNK_HEADER_SIZE as i32 + n as i32 * size_of::<u32>() as i32);
        let mut capacity = (((CHUNK_SIZE as i32 - start - 16 * (columns + enableable)) * 8)
            / (per_entity * 8 + enableable).max(1))
        .clamp(1, 2048);

        loop {
            let mut at = start;
            (*data).entity_offset = at;
            at = align16(at + capacity * size_of::<Entity>() as i32);
            for i in 0..n {
                let sz = *(*data).sizes.add(i);
                *(*data).offsets.add(i) = if sz > 0 { at } else { 0 };
                if sz > 0 {
                    at = align16(at + capacity * sz);
                }
            }
            let words = (capacity + 63) / 64;
            for (i, &t) in types.iter().enumerate() {
                let info = registry.get(t).expect("registered component type");
                if info.enableable {
                    *(*data).enable_offsets.add(i) = at;
                    at = align16(at + words * size_of::<u64>() as i32);
                }
            }
            if at <= CHUNK_SIZE as i32 {
                (*data).capacity = capacity;
                break;
            }
            debug_assert!(capacity > 1);
            capacity -= 1;
        }
    }

    data
}

/// Frees an [`ArchetypeData`] previously created by [`alloc_archetype_data`].
///
/// # Safety
/// `data` must not be referenced by any live chunk.
pub unsafe fn free_archetype_data(data: *mut ArchetypeData) {
    if data.is_null() {
        return;
    }
    unsafe {
        let n = (*data).type_count.max(0) as usize;
        if !(*data).types.is_null() {
            let int_layout = Layout::array::<i32>((n * 6).max(1)).expect("int layout");
            dealloc((*data).types as *mut u8, int_layout);
        }
        if !(*data).kinds.is_null() {
            let kinds_layout = Layout::array::<u8>(n.max(1)).expect("kinds layout");
            dealloc((*data).kinds, kinds_layout);
        }
        drop(Box::from_raw(data));
    }
}

/// Allocates a zero-initialized 16 KiB aligned [`Chunk`].
///
/// # Safety
/// `data` must point to a valid [`ArchetypeData`] that outlives the chunk.
pub unsafe fn alloc_chunk(data: *mut ArchetypeData, archetype_index: i32, list_index: i32) -> *mut Chunk {
    let layout = Layout::from_size_align(CHUNK_SIZE, CHUNK_ALIGN).expect("chunk layout");
    let raw = unsafe { alloc_zeroed(layout) as *mut Chunk };
    assert!(!raw.is_null(), "out of memory allocating 16 KiB ECS chunk");
    unsafe { init_header(raw, data, archetype_index, list_index) };
    raw
}

unsafe fn init_header(raw: *mut Chunk, data: *mut ArchetypeData, archetype_index: i32, list_index: i32) {
    unsafe {
        (*raw).archetype = data;
        (*raw).count = 0;
        (*raw).capacity = (*data).capacity;
        (*raw).list_index = list_index;
        (*raw).not_full_index = -1;
        (*raw).managed_index = -1;
        (*raw).archetype_index = archetype_index;
    }
}

/// Frees a 16 KiB [`Chunk`] (caller must have already freed any `BufferHeader` allocations inside it).
///
/// # Safety
/// `chunk` must have been allocated by [`alloc_chunk`].
pub unsafe fn free_chunk(chunk: *mut Chunk) {
    if chunk.is_null() {
        return;
    }
    let layout = Layout::from_size_align(CHUNK_SIZE, CHUNK_ALIGN).expect("chunk layout");
    unsafe { dealloc(chunk as *mut u8, layout) };
}

/// Empty chunks shared across a world's archetypes. Keep at most 256 KiB after a burst.
#[derive(Default)]
pub(crate) struct ChunkPool(smallvec::SmallVec<[*mut Chunk; 16]>);

// SAFETY: the pool exclusively owns detached allocations. No live rows or buffer owners remain.
unsafe impl Send for ChunkPool {}

impl ChunkPool {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) unsafe fn take(&mut self, data: *mut ArchetypeData, arch: i32, index: i32) -> *mut Chunk {
        let Some(c) = self.0.pop() else { return unsafe { alloc_chunk(data, arch, index) } };
        // allocate_row overwrites every live column and version before handing out a row.
        // Enable bits are read-modify-write, so initialize their words for the new layout.
        unsafe {
            init_header(c, data, arch, index);
            if (*data).enableable_count != 0 {
                for i in 0..(*data).type_count as usize {
                    if *(*data).enable_offsets.add(i) != 0 {
                        ptr::write_bytes(Chunk::enable_bits(c, i), 0, ((*data).capacity as usize).div_ceil(64));
                    }
                }
            }
        }
        c
    }

    pub(crate) unsafe fn recycle(&mut self, c: *mut Chunk) {
        if self.0.len() < 16 {
            self.0.push(c);
        } else {
            unsafe { free_chunk(c) };
        }
    }
}

impl Drop for ChunkPool {
    fn drop(&mut self) {
        for c in self.0.drain(..) {
            // SAFETY: recycling removed this empty allocation from its archetype.
            unsafe { free_chunk(c) };
        }
    }
}
