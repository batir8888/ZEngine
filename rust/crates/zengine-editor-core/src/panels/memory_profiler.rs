//! Memory profiler state and forwarding hooks (implementation in `zengine-editor-tools`).

use std::path::PathBuf;

use serde_json::json;
use zengine_core::Json;

use crate::app::EditorApp;

pub struct State {
    pub snapshots: Vec<String>,
    pub selected: String,
    pub compare: String,
    pub item: String,
    pub filter: String,
    pub snap_a: Json,
    pub snap_b: Json,
    pub live: Json,
    pub live_time: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            snapshots: Vec::new(),
            selected: String::new(),
            compare: String::new(),
            item: String::new(),
            filter: String::new(),
            snap_a: Json::Null,
            snap_b: Json::Null,
            live: json!({}),
            live_time: -1.0,
        }
    }
}

impl EditorApp {
    pub fn memory_capture_dir(&self) -> PathBuf {
        self.project_root.join("Library/MemoryCaptures")
    }
    pub fn capture_memory_snapshot(&mut self) {
        (crate::hooks::get().tools.capture_memory_snapshot)(self);
    }
    pub fn draw_memory_profiler(&mut self) {
        (crate::hooks::get().tools.draw_memory_profiler)(self);
    }
    pub fn memory_profiler_test_command(&mut self, c: &str) -> bool {
        (crate::hooks::get().tools.memory_profiler_test_command)(self, c)
    }
}
