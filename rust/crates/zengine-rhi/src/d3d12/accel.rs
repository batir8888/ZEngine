//! Suballocate aligned DXR ranges. A recorded or submitted command keeps its leases until
//! the last GPU user is done, including all of a TLAS's references to BLAS addresses.
use super::*;

const ALIGN: u64 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT as u64;
const PAGE: u64 = 2 << 20;
const MAX_IDLE: u64 = 32 << 20;

struct Page {
    resource: ID3D12Resource,
    base: u64,
    capacity: u64,
    state: D3D12_RESOURCE_STATES,
    free: Vec<(u64, u64)>,
}

impl Page {
    fn idle(&self) -> bool {
        self.free.first() == Some(&(0, self.capacity))
    }
}

#[derive(Default)]
struct Pages {
    slots: Vec<Option<Page>>,
    idle: u64,
}

// Every DXR span starts and ends on ALIGN. Keep large spans intact when smaller
// holes can hold the next replacement, even if those holes are on later pages.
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

// No Arc<Inner> here: the device owns submitted lists. A TLAS retains the actual
// BLAS leases, since a raw COM reference alone would not prevent address reuse.
pub(super) struct Allocation {
    pub(super) resource: ID3D12Resource,
    pub(super) address: u64,
    page: usize,
    size: u64,
    pool: Arc<Pool>,
    _blas: Vec<Arc<Allocation>>,
}

impl Pool {
    pub(super) fn acquire(
        self: &Arc<Self>,
        device: &ID3D12Device,
        bytes: u64,
        state: D3D12_RESOURCE_STATES,
        blas: Vec<Arc<Allocation>>,
    ) -> Result<Arc<Allocation>, String> {
        // Scratch and result ranges must never share a resource. Large allocations
        // get exclusive pages so that a small persistent mesh cannot pin a large buffer.
        let need = bytes.max(1).next_multiple_of(ALIGN);
        let dedicated = need > PAGE / 2;
        let mut pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        let Pages { slots, idle } = &mut *pages;
        let eligible = slots.iter().enumerate().filter_map(|(index, slot)| {
            let page = slot.as_ref()?;
            let compatible =
                if dedicated { page.idle() && page.capacity <= need.saturating_mul(2) } else { page.capacity == PAGE };
            (page.state == state && compatible).then_some((index, page.free.as_slice()))
        });
        if let Some((index, at)) = best_fit(eligible, need) {
            let page = slots[index].as_mut().expect("selected a live DXR page");
            let size = if dedicated { page.capacity } else { need };
            if page.idle() {
                *idle -= page.capacity;
            }
            let offset = crate::ranges::take_at(&mut page.free, at, size, ALIGN);
            return Ok(Arc::new(Allocation {
                resource: page.resource.clone(),
                address: page.base + offset,
                page: index,
                size,
                pool: self.clone(),
                _blas: blas,
            }));
        }
        // The driver can block here. Other threads must still be able to retire completed pages.
        drop(pages);
        let capacity = need.next_multiple_of(PAGE);
        let resource = {
            let _create = zengine_platform::profile!("DXR.Allocate");
            buffer_with_flags(
                device,
                D3D12_HEAP_TYPE_DEFAULT,
                capacity,
                state,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            )?
        };
        self.made.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the committed resource is a buffer, kept alive by the page and its leases.
        let base = unsafe { resource.GetGPUVirtualAddress() };
        let size = if dedicated { capacity } else { need };
        let mut free = Vec::new();
        if capacity > size {
            free.push((size, capacity - size));
        }
        let page = Some(Page { resource: resource.clone(), base, capacity, state, free });
        let mut pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        let index = if let Some(index) = pages.slots.iter().position(Option::is_none) {
            pages.slots[index] = page;
            index
        } else {
            pages.slots.push(page);
            pages.slots.len() - 1
        };
        Ok(Arc::new(Allocation { resource, address: base, page: index, size, pool: self.clone(), _blas: blas }))
    }
}

impl Drop for Allocation {
    fn drop(&mut self) {
        let mut pages = self.pool.pages.lock().unwrap_or_else(|e| e.into_inner());
        let page = pages.slots[self.page].as_mut().expect("a live DXR range owns its page");
        crate::ranges::give(&mut page.free, self.address - page.base, self.size);
        if page.idle() {
            let capacity = page.capacity;
            if pages.idle + capacity <= MAX_IDLE {
                pages.idle += capacity;
            } else {
                pages.slots[self.page] = None;
            }
        }
    }
}

#[test]
fn replacements_preserve_room_for_larger_builds() {
    let mut spans = [vec![(0, 8 * ALIGN)], vec![(0, 2 * ALIGN), (4 * ALIGN, 4 * ALIGN)]];
    for (units, expected) in [(3, (1, 1)), (2, (1, 0)), (8, (0, 0))] {
        let need = units * ALIGN;
        let fit = best_fit(spans.iter().map(Vec::as_slice).enumerate(), need);
        assert_eq!(fit, Some(expected));
        crate::ranges::take_at(&mut spans[expected.0], expected.1, need, ALIGN);
    }
    assert_eq!(spans[1], [(7 * ALIGN, ALIGN)]);
    assert_eq!(best_fit(spans.iter().map(Vec::as_slice).enumerate(), 2 * ALIGN), None);
}
