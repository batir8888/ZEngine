//! Lightweight tagged memory counters and leak-check helpers.
//!
//! Subsystems report allocations and deallocations into fixed atomic slots with negligible overhead.
//! Enable stricter diagnostics (e.g. reporting non-zero live bytes on shutdown) via [`set_leak_checks`].

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// Engine memory categories tracked for native/CPU memory profiling and leak checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(usize)]
pub enum MemTag {
    Mesh = 0,
    Texture = 1,
    Audio = 2,
    Physics = 3,
    Ecs = 4,
    Ui = 5,
    Shader = 6,
    Script = 7,
    Scene = 8,
    Nav = 9,
    Tilemap = 10,
    Animation = 11,
    Font = 12,
    Other = 13,
}

pub const MEM_TAG_COUNT: usize = 14;

impl MemTag {
    pub const ALL: [MemTag; MEM_TAG_COUNT] = [
        MemTag::Mesh,
        MemTag::Texture,
        MemTag::Audio,
        MemTag::Physics,
        MemTag::Ecs,
        MemTag::Ui,
        MemTag::Shader,
        MemTag::Script,
        MemTag::Scene,
        MemTag::Nav,
        MemTag::Tilemap,
        MemTag::Animation,
        MemTag::Font,
        MemTag::Other,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            MemTag::Mesh => "Mesh",
            MemTag::Texture => "Texture",
            MemTag::Audio => "Audio",
            MemTag::Physics => "Physics",
            MemTag::Ecs => "ECS",
            MemTag::Ui => "UI",
            MemTag::Shader => "Shader",
            MemTag::Script => "Script",
            MemTag::Scene => "Scene",
            MemTag::Nav => "Navigation",
            MemTag::Tilemap => "Tilemap",
            MemTag::Animation => "Animation",
            MemTag::Font => "Font",
            MemTag::Other => "Other",
        }
    }
}

/// Cache-line-aligned atomic counter slot to prevent false sharing between memory tags (backlog C-4.2).
#[repr(align(64))]
struct TagSlot {
    live_bytes: AtomicI64,
    live_count: AtomicI64,
    peak_bytes: AtomicU64,
    total_allocs: AtomicU64,
}

impl TagSlot {
    const fn new() -> Self {
        Self {
            live_bytes: AtomicI64::new(0),
            live_count: AtomicI64::new(0),
            peak_bytes: AtomicU64::new(0),
            total_allocs: AtomicU64::new(0),
        }
    }
}

static SLOTS: [TagSlot; MEM_TAG_COUNT] = [const { TagSlot::new() }; MEM_TAG_COUNT];
static LEAK_CHECKS: AtomicBool = AtomicBool::new(false);

/// Snapshot of one memory tag.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemTagStats {
    pub tag: String,
    pub live_bytes: u64,
    pub live_count: u64,
    pub peak_bytes: u64,
    pub total_allocs: u64,
}

/// Enables or disables leak reporting when [`leak_report`] is queried.
pub fn set_leak_checks(enabled: bool) {
    LEAK_CHECKS.store(enabled, Ordering::Relaxed);
}

pub fn leak_checks_enabled() -> bool {
    LEAK_CHECKS.load(Ordering::Relaxed)
}

/// Records an allocation of `bytes` under `tag`.
pub fn record_alloc(tag: MemTag, bytes: usize) {
    let slot = &SLOTS[tag as usize];
    let live = slot.live_bytes.fetch_add(bytes as i64, Ordering::Relaxed) + bytes as i64;
    slot.live_count.fetch_add(1, Ordering::Relaxed);
    slot.total_allocs.fetch_add(1, Ordering::Relaxed);
    if live > 0 {
        let live_u = live as u64;
        let mut cur = slot.peak_bytes.load(Ordering::Relaxed);
        while live_u > cur {
            match slot.peak_bytes.compare_exchange_weak(cur, live_u, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
    }
}

/// Records a deallocation of `bytes` under `tag`.
pub fn record_free(tag: MemTag, bytes: usize) {
    let slot = &SLOTS[tag as usize];
    slot.live_bytes.fetch_sub(bytes as i64, Ordering::Relaxed);
    slot.live_count.fetch_sub(1, Ordering::Relaxed);
}

/// Updates `tag` to an exact measured live total (for subsystem caches that report aggregate byte counts).
pub fn set_live(tag: MemTag, bytes: u64, count: u64) {
    let slot = &SLOTS[tag as usize];
    slot.live_bytes.store(bytes as i64, Ordering::Relaxed);
    slot.live_count.store(count as i64, Ordering::Relaxed);
    let mut cur = slot.peak_bytes.load(Ordering::Relaxed);
    while bytes > cur {
        match slot.peak_bytes.compare_exchange_weak(cur, bytes, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(next) => cur = next,
        }
    }
}

/// Returns current stats for all tracked memory tags.
pub fn snapshot() -> Vec<MemTagStats> {
    MemTag::ALL
        .iter()
        .map(|&tag| {
            let slot = &SLOTS[tag as usize];
            MemTagStats {
                tag: tag.name().to_owned(),
                live_bytes: slot.live_bytes.load(Ordering::Relaxed).max(0) as u64,
                live_count: slot.live_count.load(Ordering::Relaxed).max(0) as u64,
                peak_bytes: slot.peak_bytes.load(Ordering::Relaxed),
                total_allocs: slot.total_allocs.load(Ordering::Relaxed),
            }
        })
        .collect()
}

/// Returns tags that still hold positive live bytes (used for leak checks).
pub fn leak_report() -> Vec<MemTagStats> {
    snapshot().into_iter().filter(|s| s.live_bytes > 0 || s.live_count > 0).collect()
}

/// RAII guard for tracking a scoped native allocation under `tag`.
pub struct MemGuard {
    tag: MemTag,
    bytes: usize,
}

impl MemGuard {
    pub fn new(tag: MemTag, bytes: usize) -> Self {
        record_alloc(tag, bytes);
        Self { tag, bytes }
    }
}

impl Drop for MemGuard {
    fn drop(&mut self) {
        record_free(self.tag, self.bytes);
    }
}
