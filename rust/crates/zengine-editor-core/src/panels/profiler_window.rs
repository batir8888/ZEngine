//! Profiler window state and forwarding hooks (implementation in `zengine-editor-tools`).

use std::collections::HashSet;
use std::path::Path;

use zengine_core::Json;
use zengine_platform::profiler::ProfilerRecording;

use crate::app::EditorApp;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfilerTab {
    #[default]
    Cpu,
    Timeline,
    Gpu,
    Gc,
    Stats,
    Compare,
    Audit,
    Shaders,
}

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
    pub tab: ProfilerTab,
    pub hierarchy: bool,
    pub sort: SortBy,
    pub descending: bool,
    pub filter: String,
    pub hide_idle: bool,
    pub target_fps: i32,
    pub selected_track: String,
    pub selected_frame: Option<usize>,
    pub collapsed: HashSet<String>,
    pub timeline_zoom: f32,
    pub recording_a: Option<ProfilerRecording>,
    pub recording_b: Option<ProfilerRecording>,
    pub recording_label_a: String,
    pub recording_label_b: String,
    pub remote_player_url: String,
    pub remote_status: String,
    pub audit_json: Option<Json>,
    pub audit_min_severity: i32,
    pub shader_reports: Vec<Json>,
    pub gc_prev_alloc: u64,
    pub gc_prev_gen0: u32,
    pub gc_prev_gen1: u32,
    pub gc_prev_gen2: u32,
    pub gc_prev_pause_ms: f64,
    pub gc_last_poll: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: ProfilerTab::Cpu,
            hierarchy: true,
            sort: SortBy::Total,
            descending: true,
            filter: String::new(),
            hide_idle: true,
            target_fps: 60,
            selected_track: String::new(),
            selected_frame: None,
            collapsed: HashSet::new(),
            timeline_zoom: 1.0,
            recording_a: None,
            recording_b: None,
            recording_label_a: String::new(),
            recording_label_b: String::new(),
            remote_player_url: String::new(),
            remote_status: String::new(),
            audit_json: None,
            audit_min_severity: 0,
            shader_reports: Vec::new(),
            gc_prev_alloc: 0,
            gc_prev_gen0: 0,
            gc_prev_gen1: 0,
            gc_prev_gen2: 0,
            gc_prev_pause_ms: 0.0,
            gc_last_poll: -1.0,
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
