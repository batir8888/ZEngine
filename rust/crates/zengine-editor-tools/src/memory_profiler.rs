//! The Memory Profiler (C++ `MemoryProfiler.cpp`, 110 lines; FR-DIA-02; its UI is `build_memory_profiler_ui` in
//! `asset_tools_uitk`): snapshots of loaded assets (`AssetDatabase::memory_items`), scene objects and the managed
//! heap, saved under Library/MemoryCaptures; "referenced by" lists (scene objects and assets that keep an asset
//! loaded), comparison of two snapshots, live process and managed numbers.
//!
//! "gpu" sizes are estimated for the meshes and textures the renderer holds a copy of, as the C++ engine did.
//!
//! Automation: "memory-capture".

use serde_json::json;
use std::collections::BTreeMap;
use zengine_core::Json;
use zengine_math::Vec2;

use zengine_editor_core::app::EditorApp;
use zengine_editor_core::platform;

pub use zengine_editor_core::panels::memory_profiler::State;

/// 32-character lowercase hex runs in `text` (GUIDs).
fn collect_guids_in(text: &str, out: &mut Vec<String>) {
    let b = text.as_bytes();
    let mut run = 0;
    for i in 0..=b.len() {
        if i < b.len() && (b[i].is_ascii_digit() || (b'a'..=b'f').contains(&b[i])) {
            run += 1;
            continue;
        }
        if run == 32 {
            out.push(text[i - run..i].to_string());
        }
        run = 0;
    }
}

/// "2026-10-16 12-30-00" (UTC, as C++ formatted the system clock).
fn stamp_now() -> String {
    let secs =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (y, m, d) = platform::civil_from_days(secs.div_euclid(86400));
    let rem = secs.rem_euclid(86400);
    format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The process's memory: working set and private bytes (Windows: `PrivateUsage`; Linux: the anonymous resident and
/// swapped memory from /proc/self/status).
pub fn process_memory() -> Json {
    let ws = (zengine_platform::profiler::process_memory_mb() * 1024.0 * 1024.0) as u64;
    json!({"workingSet": ws, "private": private_bytes()})
}

#[cfg(windows)]
fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: the counters are written into a local of the size passed.
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut pmc).cast(), size) == 0 {
            return 0;
        }
        pmc.PrivateUsage as u64
    }
}

#[cfg(not(windows))]
fn private_bytes() -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    (kb("RssAnon:") + kb("VmSwap:")) * 1024
}

pub(crate) trait MemoryProfilerExt {
    fn capture_memory_snapshot(&mut self);
    fn draw_memory_profiler(&mut self);
    fn memory_profiler_test_command(&mut self, c: &str) -> bool;
}

impl MemoryProfilerExt for EditorApp {
    /// Captures a snapshot into Library/MemoryCaptures and selects it.
    fn capture_memory_snapshot(&mut self) {
        let items = {
            let r = self.renderer.as_ref();
            self.db().memory_items_with_gpu(
                |m| r.is_some_and(|r| r.has_gpu_mesh(m)),
                |t| r.is_some_and(|r| r.has_gpu_texture(t)),
            )
        };
        // Retainers: scene objects and assets that reference each asset.
        let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let scene = zengine_scene::SceneSerializer::save(&self.scene());
        let mut components: BTreeMap<String, i64> = BTreeMap::new();
        let mut objects = 0usize;
        for o in scene.get("objects").and_then(Json::as_array).into_iter().flatten() {
            objects += 1;
            let mut g = Vec::new();
            collect_guids_in(&o.to_string(), &mut g);
            let who = format!("Scene: {}", o.get("name").and_then(Json::as_str).unwrap_or("?"));
            for x in g {
                refs.entry(x).or_default().push(who.clone());
            }
            for c in o.get("components").and_then(Json::as_array).into_iter().flatten() {
                *components.entry(c.get("type").and_then(Json::as_str).unwrap_or("?").to_string()).or_default() += 1;
            }
        }
        {
            let mut db = self.db();
            let paths: Vec<String> = db.all().iter().filter(|r| !r.is_folder).map(|r| r.path.clone()).collect();
            for p in paths {
                for g in db.referenced_guids(&p) {
                    refs.entry(g).or_default().push(format!("Asset: {p}"));
                }
            }
        }
        let gpu_breakdown = self.renderer.as_ref().map(|r| r.gpu_memory_breakdown()).unwrap_or_default();
        let native_tags = zengine_core::mem_track::snapshot();
        let audio_st = self.engine.audio().borrow().stats();
        let p3_st = self.engine.physics().borrow().stats();
        let ecs_st = self.engine.ecs().borrow().default_world().map(|w| w.stats()).unwrap_or_default();
        let mut j_items = Vec::new();
        for it in &items {
            let mut j =
                json!({"category": it.category, "name": it.name, "id": it.id, "bytes": it.bytes, "gpu": it.gpu});
            let guid = it.id.split('#').next().unwrap_or("");
            if let Some(v) = refs.get(guid) {
                let mut v = v.clone();
                v.sort();
                v.dedup();
                j["refs"] = json!(v);
            }
            j_items.push(j);
        }
        // Include real GPU resource categories and live subsystem footprints (`FR-DIA-02`).
        let mut add_sys = |cat: &str, name: &str, id: &str, cpu: u64, gpu: u64| {
            if cpu > 0 || gpu > 0 {
                j_items.push(json!({"category": cat, "name": name, "id": id, "bytes": cpu, "gpu": gpu}));
            }
        };
        add_sys("RenderTarget", "Render Targets & Backbuffer", "gpu:render_targets", 0, gpu_breakdown.render_targets);
        add_sys("ShadowMap", "Shadow Map Arrays", "gpu:shadow_maps", 0, gpu_breakdown.shadow_maps);
        add_sys("GpuBuffer", "Other GPU Buffers / Heaps", "gpu:other_buffers", 0, gpu_breakdown.other_buffers);
        add_sys(
            "AudioClip",
            "Audio PCM & Compressed Cache",
            "sys:audio_cache",
            audio_st.pcm_bytes + audio_st.file_bytes,
            0,
        );
        add_sys(
            "Physics",
            "Rapier 3D Bodies & Colliders",
            "sys:physics3d",
            ((p3_st.active_bodies + p3_st.sleeping_bodies + p3_st.static_bodies) as u64 * 512)
                + (p3_st.colliders as u64 * 256),
            0,
        );
        add_sys("ECS", "SoA Chunks (16 KiB)", "sys:ecs_chunks", ecs_st.chunk_bytes, 0);
        let managed = if self.engine.scripts().ready() {
            self.engine.scripts().call(&json!({"cmd": "memoryReport"}))
        } else {
            json!({})
        };
        let stamp = stamp_now();
        let scene_name = self.scene().name.clone();
        let snap = json!({
            "time": stamp,
            "scene": scene_name,
            "process": process_memory(),
            "gpuBreakdown": gpu_breakdown,
            "nativeTags": native_tags,
            "items": j_items,
            "objects": objects,
            "components": components,
            "managed": managed,
        });
        let dir = self.memory_capture_dir();
        let _ = std::fs::create_dir_all(&dir);
        let name = format!("Snapshot {stamp}.json");
        let _ = zengine_core::files::write_text_file(dir.join(&name), &zengine_editor_core::json_dump(&snap, 1));
        let st = &mut self.tools.memory_profiler;
        st.snapshots.clear(); // re-listed
        st.selected = name.clone();
        st.snap_a = snap;
        self.set_status(&format!("Memory snapshot saved: {name}"), 0);
    }

    fn draw_memory_profiler(&mut self) {
        self.dock_window(
            "Memory Profiler",
            Vec2::new(820.0, 520.0),
            |a| &mut a.show.memory_profiler,
            |app| app.toolkit_window("Memory Profiler", |f, app| app.build_memory_profiler_ui(f), None, 0.0, 0.0),
        );
    }

    fn memory_profiler_test_command(&mut self, c: &str) -> bool {
        use zengine_editor_core::panels::profiler_window::ProfilerTab;
        match c {
            "memory-capture" => {
                self.show.memory_profiler = true;
                self.capture_memory_snapshot();
                true
            }
            "memory-close" => {
                self.show.memory_profiler = false;
                true
            }
            "profiler-layout" => {
                self.show.profiler = true;
                self.show.hierarchy = false;
                self.show.inspector = false;
                self.show.game = true;
                self.show.scene = true;
                self.pending_dock_tree = json!({
                    "split": "v",
                    "ratio": 0.34,
                    "a": {"tabs": ["Scene", "Game"], "active": "Game"},
                    "b": {"tabs": ["Profiler", "Console", "Project"], "active": "Profiler"}
                });
                true
            }
            _ if c.starts_with("frame-event-pass:") => {
                let want = c["frame-event-pass:".len()..].trim().to_ascii_lowercase();
                if let Some(r) = self.renderer.as_ref()
                    && let Some(idx) = r.frame_events().iter().position(|e| e.pass.to_ascii_lowercase().contains(&want))
                {
                    self.tools.frame_debugger.selected = idx as i32;
                    true
                } else {
                    false
                }
            }
            "profiler-open" => {
                self.show.profiler = true;
                true
            }
            "profiler-audit" => {
                self.show.profiler = true;
                self.tools.profiler_window.tab = ProfilerTab::Audit;
                crate::profiler_window::run_project_audit(self);
                true
            }
            "profiler-shaders" => {
                self.show.profiler = true;
                self.tools.profiler_window.tab = ProfilerTab::Shaders;
                crate::profiler_window::run_shader_analysis(self);
                true
            }
            "profiler-snap-a" => {
                let meta = zengine_platform::profiler::RecordingMeta {
                    target: "Editor".into(),
                    scene: self.scene().name.clone(),
                    ..Default::default()
                };
                self.tools.profiler_window.recording_a =
                    Some(zengine_platform::Profiler::get().snapshot_recording(meta));
                self.tools.profiler_window.recording_label_a = "Baseline".into();
                true
            }
            "profiler-snap-b" => {
                let meta = zengine_platform::profiler::RecordingMeta {
                    target: "Editor".into(),
                    scene: self.scene().name.clone(),
                    ..Default::default()
                };
                self.tools.profiler_window.recording_b =
                    Some(zengine_platform::Profiler::get().snapshot_recording(meta));
                self.tools.profiler_window.recording_label_b = "Current".into();
                true
            }
            "profiler-deep-on" => {
                zengine_platform::profiler::set_deep_profiling(true);
                true
            }
            _ if c.starts_with("profiler-tab:") => {
                self.show.profiler = true;
                let tab = match &c["profiler-tab:".len()..] {
                    "cpu" => ProfilerTab::Cpu,
                    "timeline" => ProfilerTab::Timeline,
                    "gpu" => ProfilerTab::Gpu,
                    "gc" => ProfilerTab::Gc,
                    "stats" => ProfilerTab::Stats,
                    "compare" => ProfilerTab::Compare,
                    "audit" => ProfilerTab::Audit,
                    "shaders" => ProfilerTab::Shaders,
                    _ => return false,
                };
                self.tools.profiler_window.tab = tab;
                true
            }
            _ => false,
        }
    }
}

pub fn capture_memory_snapshot(app: &mut EditorApp) {
    <EditorApp as MemoryProfilerExt>::capture_memory_snapshot(app);
}
pub fn draw_memory_profiler(app: &mut EditorApp) {
    <EditorApp as MemoryProfilerExt>::draw_memory_profiler(app);
}
pub fn memory_profiler_test_command(app: &mut EditorApp, c: &str) -> bool {
    <EditorApp as MemoryProfilerExt>::memory_profiler_test_command(app, c)
}
