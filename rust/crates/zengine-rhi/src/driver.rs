//! One lock around the drivers' own start-up and shutdown of the devices of the engine's own backends.
//!
//! NVIDIA's drivers deadlock when a D3D12 device goes away on one thread while a Vulkan device is made on another:
//! the D3D12 driver holds a lock of `nvcuda64.dll` and waits for one of `nvoglv64.dll`, which the Vulkan driver holds
//! while it waits for the first (stacks of a frozen test run, 2026-11-22). A game or the editor runs one API, tests run
//! both side by side.

use std::sync::{Mutex, MutexGuard};

static LOCK: Mutex<()> = Mutex::new(());

/// Held while a device is made, and while it is destroyed.
pub(crate) fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The last field of a device's shared state: its `Drop` [`Teardown::begin`]s, the fields before this one (the driver
/// objects) drop with the lock held, and this one lets it go.
#[derive(Default)]
pub(crate) struct Teardown(Option<MutexGuard<'static, ()>>);

impl Teardown {
    pub(crate) fn begin(&mut self) {
        self.0 = Some(lock());
    }
}

// SAFETY: the guard is only held from the owner's `Drop` to the end of it, on the thread that drops it.
unsafe impl Send for Teardown {}
