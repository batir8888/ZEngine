//! Sorted (offset, length) free spans for Vulkan memory and D3D12 ray tracing buffers.

/// `size` bytes at `align` from the first free range that holds them.
pub(super) fn take(free: &mut Vec<(u64, u64)>, size: u64, align: u64) -> Option<u64> {
    let at = free.iter().position(|&(offset, len)| offset.next_multiple_of(align) + size <= offset + len)?;
    Some(take_at(free, at, size, align))
}

/// Carve out a range already selected by the allocator's fit policy.
pub(super) fn take_at(free: &mut Vec<(u64, u64)>, at: usize, size: u64, align: u64) -> u64 {
    let (offset, len) = free[at];
    let start = offset.next_multiple_of(align);
    debug_assert!(start + size <= offset + len);
    let (before, after) = (start - offset, offset + len - start - size);
    match (before > 0, after > 0) {
        (false, false) => {
            free.remove(at);
        }
        (true, false) => free[at] = (offset, before),
        (false, true) => free[at] = (start + size, after),
        (true, true) => {
            free[at] = (offset, before);
            free.insert(at + 1, (start + size, after));
        }
    }
    start
}

/// Return a non-overlapping allocation, joining the free space on both sides.
pub(super) fn give(free: &mut Vec<(u64, u64)>, offset: u64, size: u64) {
    let at = free.partition_point(|&(o, _)| o < offset);
    debug_assert!(at == 0 || free[at - 1].0 + free[at - 1].1 <= offset);
    debug_assert!(at == free.len() || offset + size <= free[at].0);
    let left = at > 0 && free[at - 1].0 + free[at - 1].1 == offset;
    let right = at < free.len() && offset + size == free[at].0;
    match (left, right) {
        (true, true) => {
            free[at - 1].1 += size + free[at].1;
            free.remove(at);
        }
        (true, false) => free[at - 1].1 += size,
        (false, true) => free[at] = (offset, free[at].1 + size),
        (false, false) => free.insert(at, (offset, size)),
    }
}

#[test]
fn aligned_pages_recover_after_out_of_order_retirement() {
    let mut free = vec![(0, 2048)];
    assert_eq!(take(&mut free, 24, 16), Some(0));
    assert_eq!(take(&mut free, 512, 256), Some(256));
    assert_eq!(take(&mut free, 1024, 256), Some(768));
    assert_eq!(take(&mut free, 512, 256), None);
    assert_eq!(take(&mut free, 256, 256), Some(1792));
    assert_eq!(free, [(24, 232)]);
    give(&mut free, 768, 1024);
    give(&mut free, 256, 512);
    give(&mut free, 1792, 256);
    give(&mut free, 0, 24);
    assert_eq!(free, [(0, 2048)]);
}
