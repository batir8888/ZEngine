//! Profiler window state and forwarding hooks (implementation in `zengine-editor-tools`).

use std::collections::HashSet;
use std::path::Path;

use crate::app::EditorApp;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    Name,
    #[default]
    Total,
    SelfTime,
    Calls,
    Average,
    Peak,
}

pub struct State {
    pub hierarchy: bool,
    pub sort: SortBy,
    pub descending: bool,
    pub filter: String,
    pub hide_idle: bool,
    pub target_fps: i32,
    pub selected_track: String,
    pub selected_frame: Option<usize>,
    pub collapsed: HashSet<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            hierarchy: true,
            sort: SortBy::Total,
            descending: true,
            filter: String::new(),
            hide_idle: true,
            target_fps: 60,
            selected_track: String::new(),
            selected_frame: None,
            collapsed: HashSet::new(),
        }
    }
}

impl State {
    pub fn budget_ms(&self) -> f32 {
        1000.0 / self.target_fps.max(1) as f32
    }
    pub fn sort_by(&mut self, s: SortBy) {
        if self.sort == s {
            self.descending = !self.descending;
        } else {
            self.sort = s;
            self.descending = s != SortBy::Name;
        }
    }
}

impl EditorApp {
    pub fn draw_profiler(&mut self) {
        (crate::hooks::get().tools.draw_profiler)(self);
    }
    pub fn select_profiler_frame(&mut self, ago: Option<usize>) {
        (crate::hooks::get().tools.select_profiler_frame)(self, ago);
    }
    pub fn export_profiler_csv(&mut self, path: &Path) -> bool {
        (crate::hooks::get().tools.export_profiler_csv)(self, path)
    }
}
