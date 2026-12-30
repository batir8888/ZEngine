//! Shared vertex and index buffers of meshes (backlog G-3): a mesh is a range of vertices and a range of indices in a
//! page of the pool, so one bind of a page serves the draws of many meshes (multi-draw indirect of shadow casters).
//! Draws that bind one mesh bind its page from the mesh's offsets and stay as they were.
//!
//! A dropped mesh gives its ranges back once the GPU is past every list that could still read them: drops wait in
//! `pending` until [`MeshPool::seal`] (at the start of a scene pass, when the lists of earlier frames are all
//! submitted) tags them with a fence value, and allocations take them back when the GPU has reached it.

use std::sync::{Arc, Mutex};

use super::{OwnCommandList, OwnDevice, RenderBackend};
use crate::rhi::BufferUsage;

/// Bytes of a vertex of a mesh's first stream (`resources::mesh_vertex_bytes`: pos, nrm, uv, tangent).
pub(super) const VERTEX_BYTES: u64 = 48;
/// Atlas XY and independent material UV1 ZW, kept together across vertex splits.
pub(super) const UV2_BYTES: u64 = 16;
/// Bytes of an index (32-bit indices).
pub(super) const INDEX_BYTES: u64 = 4;
/// Vertices of the first page; each new page doubles it up to [`MAX_PAGE_VERTICES`], and a mesh bigger than that
/// gets a page of its own size.
const FIRST_PAGE_VERTICES: u32 = 1 << 16;
const MAX_PAGE_VERTICES: u32 = 1 << 20;
/// Index room of a page per vertex of room (a triangle mesh has about two triangles a vertex).
const INDICES_PER_VERTEX: u32 = 6;

/// Free ranges of a page's buffer: sorted, disjoint and not touching.
struct Free(Vec<(u32, u32)>);

impl Free {
    /// The start of `len` free elements, first fit.
    fn take(&mut self, len: u32) -> Option<u32> {
        let i = self.0.iter().position(|&(_, n)| n >= len)?;
        let (start, n) = &mut self.0[i];
        let at = *start;
        (*start, *n) = (at + len, *n - len);
        if *n == 0 {
            self.0.remove(i);
        }
        Some(at)
    }

    /// Gives `len` elements from `start` back, merged with the free neighbours.
    fn give(&mut self, start: u32, len: u32) {
        if len == 0 {
            return;
        }
        let i = self.0.partition_point(|&(s, _)| s < start);
        debug_assert!(i == 0 || self.0[i - 1].0 + self.0[i - 1].1 <= start, "a range given back twice");
        debug_assert!(i == self.0.len() || start + len <= self.0[i].0, "a range given back twice");
        let joins_left = i > 0 && self.0[i - 1].0 + self.0[i - 1].1 == start;
        let joins_right = i < self.0.len() && start + len == self.0[i].0;
        match (joins_left, joins_right) {
            (true, true) => {
                self.0[i - 1].1 += len + self.0[i].1;
                self.0.remove(i);
            }
            (true, false) => self.0[i - 1].1 += len,
            (false, true) => self.0[i] = (start, len + self.0[i].1),
            (false, false) => self.0.insert(i, (start, len)),
        }
    }
}

struct Page<B: RenderBackend> {
    vb: Arc<B::Buffer>,
    uv2: Option<Arc<B::Buffer>>,
    ib: Arc<B::Buffer>,
    vertices: Free,
    indices: Free,
}

/// Where a mesh lies: its page, first vertex and vertex count, first index and index count.
#[derive(Clone, Copy)]
struct Ranges {
    page: u32,
    vertices: (u32, u32),
    indices: (u32, u32),
}

struct Pool<B: RenderBackend> {
    has_uv2: bool,
    pages: Vec<Page<B>>,
    /// Ranges of dropped meshes not tagged yet, and tagged ones with the fence value the GPU must reach first.
    pending: Vec<Ranges>,
    sealed: Vec<(u64, Vec<Ranges>)>,
}

impl<B: RenderBackend> Default for Pool<B> {
    fn default() -> Self {
        Self { has_uv2: false, pages: Vec::new(), pending: Vec::new(), sealed: Vec::new() }
    }
}

impl<B: RenderBackend> Pool<B> {
    fn give(&mut self, r: Ranges) {
        let page = &mut self.pages[r.page as usize];
        page.vertices.give(r.vertices.0, r.vertices.1);
        page.indices.give(r.indices.0, r.indices.1);
    }
}

/// The pool of a renderer's device.
pub(super) struct MeshPool<B: RenderBackend> {
    shared: Arc<Mutex<Pool<B>>>,
    vertices: crate::resources::MeshVertexScratch,
}

impl<B: RenderBackend> Default for MeshPool<B> {
    fn default() -> Self {
        Self { shared: Arc::new(Mutex::new(Pool::default())), vertices: Default::default() }
    }
}

impl<B: RenderBackend> MeshPool<B> {
    /// A pool whose pages also carry a parallel per-vertex lightmap UV buffer (`UV2_BYTES` per vertex).
    pub(super) fn with_uv2() -> Self {
        Self { shared: Arc::new(Mutex::new(Pool { has_uv2: true, ..Pool::default() })), vertices: Default::default() }
    }
}

/// A mesh's place in the pool, given back when dropped.
pub(super) struct Slot<B: RenderBackend> {
    pool: Arc<Mutex<Pool<B>>>,
    ranges: Ranges,
}

impl<B: RenderBackend> Drop for Slot<B> {
    fn drop(&mut self) {
        self.pool.lock().unwrap_or_else(|e| e.into_inner()).pending.push(self.ranges);
    }
}

/// A mesh written into the pool: its page's buffers, page number and first vertex and index there.
pub(super) struct Placed<B: RenderBackend> {
    pub vb: Arc<B::Buffer>,
    pub uv2: Option<Arc<B::Buffer>>,
    pub ib: Arc<B::Buffer>,
    pub page: u32,
    pub first_vertex: u32,
    pub first_index: u32,
    pub slot: Slot<B>,
}

impl<B: RenderBackend> MeshPool<B> {
    /// Writes a mesh's vertices ([`VERTEX_BYTES`] each) and 32-bit indices into free ranges of a page (a new page
    /// when none has room), through `list`.
    pub fn place(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        mesh: &zengine_assets::Mesh,
    ) -> Result<Placed<B>, String> {
        // Keep ordinary dynamic uploads warm. A one-off large import must not set the steady memory footprint.
        let mut large;
        let vertices = if mesh.vertices.len() <= 65_536 {
            self.vertices.pack(mesh)
        } else {
            large = crate::resources::MeshVertexScratch::default();
            large.pack(mesh)
        };
        Self::place_inner(&self.shared, device, list, vertices, bytemuck::cast_slice(&mesh.indices), None)
    }

    /// Like [`MeshPool::place`], also writing a parallel lightmap UV stream ([`UV2_BYTES`] per vertex) into the page.
    pub fn place_uv2(
        &self,
        device: &B::Device,
        list: &mut B::CommandList,
        vertices: &[u8],
        indices: &[u8],
        uv2: &[u8],
    ) -> Result<Placed<B>, String> {
        Self::place_inner(&self.shared, device, list, vertices, indices, Some(uv2))
    }

    fn place_inner(
        shared: &Arc<Mutex<Pool<B>>>,
        device: &B::Device,
        list: &mut B::CommandList,
        vertices: &[u8],
        indices: &[u8],
        uv2: Option<&[u8]>,
    ) -> Result<Placed<B>, String> {
        let (nv, ni) = ((vertices.len() as u64 / VERTEX_BYTES) as u32, (indices.len() as u64 / INDEX_BYTES) as u32);
        debug_assert!(nv > 0 && ni > 0, "an empty mesh");
        let mut pool = shared.lock().unwrap_or_else(|e| e.into_inner());
        debug_assert_eq!(pool.has_uv2, uv2.is_some(), "uv2 stream mismatch with pool kind");
        let reached: Vec<Ranges> = {
            let (done, waiting): (Vec<_>, Vec<_>) =
                std::mem::take(&mut pool.sealed).into_iter().partition(|(fence, _)| device.reached(*fence));
            pool.sealed = waiting;
            done.into_iter().flat_map(|(_, r)| r).collect()
        };
        for r in reached {
            pool.give(r);
        }
        let mut found = None;
        for (n, page) in pool.pages.iter_mut().enumerate() {
            let Some(v) = page.vertices.take(nv) else { continue };
            match page.indices.take(ni) {
                Some(i) => {
                    found = Some((n, v, i));
                    break;
                }
                None => page.vertices.give(v, nv),
            }
        }
        let (n, v, i) = match found {
            Some(at) => at,
            None => {
                let grown = FIRST_PAGE_VERTICES.saturating_mul(1 << pool.pages.len().min(4)).min(MAX_PAGE_VERTICES);
                let room_v = grown.max(nv);
                let room_i = (grown * INDICES_PER_VERTEX).max(ni);
                let vb = device.create_buffer(room_v as u64 * VERTEX_BYTES, BufferUsage::VERTEX)?;
                let uv2_buf = if pool.has_uv2 {
                    Some(Arc::new(device.create_buffer(room_v as u64 * UV2_BYTES, BufferUsage::VERTEX)?))
                } else {
                    None
                };
                let ib = device.create_buffer(room_i as u64 * INDEX_BYTES, BufferUsage::INDEX)?;
                pool.pages.push(Page {
                    vb: Arc::new(vb),
                    uv2: uv2_buf,
                    ib: Arc::new(ib),
                    vertices: Free(vec![(nv, room_v - nv)]),
                    indices: Free(vec![(ni, room_i - ni)]),
                });
                (pool.pages.len() - 1, 0, 0)
            }
        };
        let page = &pool.pages[n];
        list.write_buffer(&page.vb, v as u64 * VERTEX_BYTES, vertices)?;
        if let (Some(buf), Some(bytes)) = (&page.uv2, uv2) {
            list.write_buffer(buf, v as u64 * UV2_BYTES, bytes)?;
        }
        list.write_buffer(&page.ib, i as u64 * INDEX_BYTES, indices)?;
        let ranges = Ranges { page: n as u32, vertices: (v, nv), indices: (i, ni) };
        Ok(Placed {
            vb: page.vb.clone(),
            uv2: page.uv2.clone(),
            ib: page.ib.clone(),
            page: n as u32,
            first_vertex: v,
            first_index: i,
            slot: Slot { pool: shared.clone(), ranges },
        })
    }

    /// Tags the ranges of meshes dropped so far with the device's last submitted fence value so no empty
    /// command list is submitted: call it when no list that could draw them is still being recorded.
    pub fn seal(&self, device: &B::Device) -> Result<(), String> {
        let mut pool = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if pool.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut pool.pending);
        let fence = device.last_submitted_fence();
        if device.reached(fence) {
            for r in pending {
                pool.give(r);
            }
        } else {
            pool.sealed.push((fence, pending));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Free;

    #[test]
    fn free_ranges_merge_and_split() {
        let mut f = Free(vec![(0, 100)]);
        assert_eq!(f.take(10), Some(0));
        assert_eq!(f.take(20), Some(10));
        assert_eq!(f.take(30), Some(30));
        assert_eq!(f.0, vec![(60, 40)]);
        f.give(10, 20);
        assert_eq!(f.take(25), Some(60), "first fit skips a hole too small");
        assert_eq!(f.take(15), Some(10));
        f.give(0, 10);
        f.give(30, 30);
        assert_eq!(f.0, vec![(0, 10), (25, 35), (85, 15)]);
        f.give(10, 15);
        f.give(60, 25);
        assert_eq!(f.0, vec![(0, 100)], "everything merges back into one range");
        assert_eq!(f.take(101), None);
    }
}
