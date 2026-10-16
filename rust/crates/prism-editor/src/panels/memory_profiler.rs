//! The Memory Profiler (C++ `MemoryProfiler.cpp`, 110 lines; its UI is `BuildMemoryProfilerUI` in
//! `asset_tools_uitk`): snapshots of assets, GPU resources and managed memory (`AssetDatabase::memory_items`),
//! saved under Library/MemoryCaptures, compared and filtered.
//!
//! STUB. To port: `MemoryCaptureDir`, `CaptureMemorySnapshot`, `DrawMemoryProfiler`; C++ members `memSnapshots_`,
//! `memSelected_`, `memCompare_`, `memItem_`, `memFilter_`, `memSnapA_`, `memSnapB_`, `memLive_`, `memLiveTime_`.
//! Automation: "memory-capture".

use prism_math::Vec2;

use crate::app::EditorApp;

#[derive(Default)]
pub struct State {}

impl EditorApp {
    pub fn draw_memory_profiler(&mut self) {
        self.dock_window(
            "Memory Profiler",
            Vec2::new(720.0, 480.0),
            |a| &mut a.show.memory_profiler,
            |app| app.placeholder_content("Memory Profiler"),
        );
    }

    pub fn memory_profiler_test_command(&mut self, c: &str) -> bool {
        if c == "memory-capture" {
            self.show.memory_profiler = true;
            return true;
        }
        false
    }
}
