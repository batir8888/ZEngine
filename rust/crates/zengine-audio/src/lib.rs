//! ZEngine audio (port of Audio.h / Audio.cpp and the audio parts of the asset database): clip decoding
//! (symphonia) and caching per load type, the mixer (groups, volumes, effects, snapshots, exposed values), 3D
//! sources with rolloff, panning and Doppler, the listener, reverb zones and voice priorities. Output goes through
//! cpal (web builds: Web Audio, see `web`); a headless mode renders without a device.
//!
//! The output callback is real-time safe: it owns the mixing graph and talks to the main thread and the streaming
//! worker through lock-free queues only (no locks, allocation, freeing, file I/O or decoding on the callback path).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

mod assets;
mod capture;
mod decode;
mod dsp;
mod graph;
mod live;
mod mixer;
mod ring;
mod stream;
mod system;
#[cfg(target_os = "emscripten")]
mod web;

pub use assets::{audio_import_settings, create_mixer_asset, load_mixer, save_mixer, set_audio_import_settings};
pub use decode::{ClipInfo, Pcm, clip_info, decode_file};
pub use mixer::{
    AudioConfig, AudioEffect, AudioImportSettings, AudioMixerAsset, AudioMixerGroup, AudioSnapshot, LoadType,
    db_to_linear, linear_to_db,
};
pub use system::AudioSystem;

/// Test builds: an allocator that counts allocations and frees made while the current thread is inside the output
/// callback path ([`graph::Renderer::process`]), so tests can assert that path never allocates.
#[cfg(test)]
pub(crate) mod rt_check {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
        static VIOLATIONS: Cell<usize> = const { Cell::new(0) };
    }

    fn note() {
        if FORBIDDEN.try_with(Cell::get).unwrap_or(false) {
            let _ = VIOLATIONS.try_with(|v| v.set(v.get() + 1));
        }
    }

    struct Checked;

    unsafe impl GlobalAlloc for Checked {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc(layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            note();
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            note();
            unsafe { System.realloc(ptr, layout, new_size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            note();
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Checked = Checked;

    /// While the guard lives, allocations and frees on this thread count as violations.
    pub struct Guard(bool);

    pub fn forbid() -> Guard {
        Guard(FORBIDDEN.replace(true))
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            FORBIDDEN.set(self.0);
        }
    }

    /// Violations on this thread so far.
    pub fn violations() -> usize {
        VIOLATIONS.get()
    }

    #[test]
    fn counts_allocations_inside_the_guard() {
        let before = violations();
        drop(Vec::<u8>::with_capacity(16));
        assert_eq!(violations(), before);
        {
            let _g = forbid();
            drop(std::hint::black_box(Vec::<u8>::with_capacity(16)));
        }
        assert_eq!(violations(), before + 2);
    }
}
