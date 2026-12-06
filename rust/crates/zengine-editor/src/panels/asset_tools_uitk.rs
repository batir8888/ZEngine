//! Asset tool windows on UI Toolkit (C++ `AssetToolsUITK.cpp`, 551 lines): Build Profiles (profiles, scenes in
//! build, options, last build report), References, Export Package, Import Package, Memory Profiler. The data is in
//! `EditorApp::asset_ops` (`asset_ops.rs`), `build_pipeline` and `memory_profiler`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde_json::json;
use zengine_assets::AssetType;
use zengine_core::Json;
use zengine_engine::{BuildProfile, BuildScene, ProjectSettings};
use zengine_math::Vec2;
use zengine_ui::uitk::{
    Button, Element, EventType, Handle, Label, Owned, Painter, ProgressBar, Rect, SelectionType, StyleSheet, Toggle,
    VisualElement,
};

use crate::app::EditorApp;
use crate::form::{Form, Queue, row_index};
use crate::{icons, platform};

use super::build_pipeline::{BuildReport, Target};

/// The platforms a build profile can target, by `BuildProfile::target`.
const PLATFORMS: [&str; 3] = ["Windows x64", "Linux x64", "Web (WebGL 2)"];

const ASSET_TOOLS_USS: &str = r#"
.bs-side-head { flex-direction: row; align-items: center; padding: 2px 8px 6px 14px; flex-shrink: 0; }
.bs-side-head .st-nav-group { padding: 0; }
.bs-profile-head { flex-direction: row; align-items: center; padding-bottom: 2px; flex-shrink: 0; }
.bs-profile-head .st-title { padding: 0; flex-grow: 1; flex-shrink: 1; overflow: hidden; text-overflow: ellipsis; }
.bs-profile-head > .unity-button { margin-left: 4px; flex-shrink: 0; }
.bs-scenes { height: 132px; flex-shrink: 0; margin: 0 0 4px 0; border-width: 1px; border-color: var(--line); background-color: var(--bg-sunken); border-radius: 4px; }
.bs-scene { min-height: 22px; padding: 0 2px; }
.bs-scene:hover { background-color: var(--bg-raised); }
.bs-empty { color: var(--text-muted); padding: 8px; -unity-text-align: middle-center; }
.bs-group-head { margin: 0; }
.bs-group-head .st-group__title { padding-bottom: 4px; }
.bs-result { margin: 0 0 4px 0; }
.bs-badge { padding: 1px 8px; border-radius: 9px; -unity-font-style: bold; margin: 0 8px 0 0; flex-shrink: 0; }
.bs-badge--ok { background-color: var(--ok-tint); color: var(--ok); }
.bs-badge--fail { background-color: var(--error-tint); color: var(--error); }
.bs-error { padding: 4px 2px; }
.bs-chips { flex-wrap: wrap; align-items: flex-start; margin: 4px 0 6px 0; }
.bs-chip { background-color: var(--bg-raised); border-radius: 5px; padding: 4px 10px; margin: 0 6px 4px 0; flex-shrink: 0; }
.bs-chip__value { -unity-font-style: bold; color: var(--text-strong); font-size: 15px; padding: 0; }
.bs-chip__caption { color: var(--text-muted); font-size: 11px; padding: 0; }
.bs-step { flex-direction: row; align-items: center; min-height: 20px; flex-shrink: 0; }
.bs-step__name { width: 220px; flex-shrink: 0; padding: 0 4px 0 2px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.bs-step .unity-progress-bar { flex-grow: 1; flex-shrink: 1; margin: 1px 6px 1px 0; }
.bs-size { width: 80px; flex-shrink: 0; -unity-text-align: middle-right; color: var(--text-label); padding-right: 4px; }
.bs-scenes--drop { border-color: var(--accent); background-color: var(--accent-tint); }
.bs-missing { color: var(--error); }
.bs-index { width: 30px; color: var(--text-muted); -unity-text-align: middle-right; padding-right: 6px; }
.ed-window .bs-root .unity-base-field__label { width: 190px; min-width: 190px; max-width: 190px; }
.bs-glyph { width: 20px; min-width: 20px; padding: 0; }
.bs-hint { flex-grow: 1; flex-shrink: 1; }
.bs-actions { justify-content: flex-end; margin-top: 6px; }
.bs-actions > .unity-button { min-width: 96px; min-height: 22px; }
.ed-check-row .unity-toggle { margin: 0 2px 0 4px; flex-grow: 0; }
.pkg-status-0 { color: var(--ok); }
.pkg-status-1 { color: var(--warn); }
.pkg-status-2 { color: var(--accent-strong); }
.mem-split { flex-direction: row; flex-grow: 1; min-height: 160px; }
.mem-items { width: 62%; flex-shrink: 0; border-right-width: 1px; border-color: var(--line); }
.mem-refs { flex-grow: 1; }
.mem-table { flex-shrink: 0; margin: 0 4px 4px 4px; }
.mem-sel { background-color: var(--selection); }
"#;

thread_local! {
    static ASSET_TOOLS_SHEET: Rc<StyleSheet> = StyleSheet::parse(ASSET_TOOLS_USS, "builtin:asset-tools.uss");
}

#[derive(Default)]
pub struct State {}

pub(crate) fn use_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(ASSET_TOOLS_SHEET.with(|s| s.clone()));
}

/// A byte count as "1.5 MB" (C++ `Bytes` of AssetToolsUITK.cpp).
pub fn bytes(b: f64) -> String {
    let a = b.abs();
    if a >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    } else if a >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if a >= 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{b:.0} B")
    }
}

/// A list row: [toggle][label grow][label]; the toggle reports (row, on) (C++ `CheckRow`).
fn check_row(q: &Queue<EditorApp>, toggled: fn(&mut EditorApp, usize, bool)) -> Owned {
    let row = VisualElement::new();
    row.add_class("ed-list-row");
    row.add_class("ed-check-row");
    let t = row.add(Toggle::new(""));
    t.add_class("unity-toggle--no-label");
    let te = t.el();
    let q = q.clone();
    t.register_callback(EventType::Change, move |e| {
        if e.target != Some(te) {
            return;
        }
        let (i, on) = (row_index(te), t.value());
        if i >= 0 {
            q.push(move |a| toggled(a, i as usize, on));
        }
    });
    let l = row.add(Label::new(""));
    l.add_class("ed-cell");
    l.add_class("ed-cell--grow");
    row.add(Label::new("")).add_class("ed-cell");
    row.upcast()
}

/// Draws a list button's glyph in its text colour: 0 up, 1 down, 2 remove.
pub(crate) fn glyph_button(b: Handle<Button>, glyph: u8, tooltip: &str) {
    b.add_class("bs-glyph");
    b.set_tooltip(tooltip);
    b.set_generate_visual_content(move |p: &mut Painter, r: Rect| {
        let c = b.style().color;
        let (cx, cy) = ((r.w * 0.5).round(), (r.h * 0.5).round());
        match glyph {
            0 | 1 => {
                let d = if glyph == 0 { -1.0 } else { 1.0 };
                p.triangles(
                    &[
                        Vec2::new(cx - 4.0, cy - 2.0 * d),
                        Vec2::new(cx + 4.0, cy - 2.0 * d),
                        Vec2::new(cx, cy + 2.5 * d),
                    ],
                    &[0, 1, 2],
                    c,
                );
            }
            _ => {
                icons::line(p, Vec2::new(cx - 3.5, cy - 3.5), Vec2::new(cx + 3.5, cy + 3.5), c, 1.4);
                icons::line(p, Vec2::new(cx + 3.5, cy - 3.5), Vec2::new(cx - 3.5, cy + 3.5), c, 1.4);
            }
        }
    });
}

fn format_scenes(scenes: &[BuildScene]) -> String {
    scenes.iter().map(|b| format!("{}{}\n", b.path, if b.enabled { "1" } else { "0" })).collect()
}

fn active_profile_scenes(s: &ProjectSettings) -> &Vec<BuildScene> {
    match s.active_profile() {
        Some(p) if p.override_scenes => &p.scenes,
        _ => &s.build_scenes,
    }
}

fn active_profile_scenes_mut(s: &mut ProjectSettings) -> &mut Vec<BuildScene> {
    if s.active_profile().is_some_and(|p| p.override_scenes)
        && let Some(i) = s.active_profile_index()
    {
        return &mut s.build_profiles[i].scenes;
    }
    &mut s.build_scenes
}

fn active_scenes_key(a: &EditorApp) -> String {
    let s = a.engine.settings();
    let active = &s.active_build_profile;
    let override_flag = s.active_profile().is_some_and(|p| p.override_scenes);
    format!("{active}|{}|{}", if override_flag { "1" } else { "0" }, format_scenes(active_profile_scenes(&s)))
}

fn profiles_sidebar_key(a: &EditorApp) -> String {
    let s = a.engine.settings();
    let mut out = String::new();
    for p in &s.build_profiles {
        out.push_str(&format!(
            "{}|{}|{}|{}|{}\n",
            p.name, p.target, p.scripting_backend, p.development_build, p.server_build
        ));
    }
    out
}

fn build_settings_persist_key(a: &EditorApp) -> String {
    let s = a.engine.settings();
    let mut out = format!("{}|{}\n", s.active_build_profile, format_scenes(&s.build_scenes));
    for p in &s.build_profiles {
        out.push_str(&format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
            p.name,
            p.target,
            p.scripting_backend,
            p.development_build,
            p.server_build,
            p.scripting_defines,
            p.output,
            p.override_scenes,
            format_scenes(&p.scenes)
        ));
    }
    out
}

fn platform_label(target: Target) -> String {
    let i = match target {
        Target::Windows => 0,
        Target::Linux => 1,
        Target::Web => 2,
    };
    if target == Target::host() { format!("{} (this PC)", PLATFORMS[i]) } else { PLATFORMS[i].to_string() }
}

fn profile_summary_parts(p: &BuildProfile) -> (&'static str, &'static str, &'static str) {
    let target = Target::from_index(p.target);
    let backend = if target == Target::Web {
        if p.scripting_backend == 1 { "Mono AOT" } else { "Mono" }
    } else if p.scripting_backend == 1 {
        "NativeAOT"
    } else {
        "CoreCLR"
    };
    let kind = if target != Target::Web && p.server_build {
        "server"
    } else if p.development_build {
        "development"
    } else {
        "release"
    };
    (PLATFORMS[p.target.clamp(0, PLATFORMS.len() as i32 - 1) as usize], backend, kind)
}

fn num(j: &Json, k: &str) -> f64 {
    j.get(k).and_then(Json::as_f64).unwrap_or(0.0)
}

fn text(j: &Json, k: &str) -> String {
    j.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}

/// "category|id" of a memory item.
fn mem_key(it: &Json) -> String {
    format!("{}|{}", text(it, "category"), text(it, "id"))
}

/// A labelled bar (0..1) with `title` on it.
fn bar(f: &mut Form<EditorApp>, frac: f32, title: &str) {
    let bar = f.add(ProgressBar::new());
    bar.kind().low_value.set(0.0);
    bar.kind().high_value.set(1.0);
    bar.set_value(frac.clamp(0.0, 1.0));
    bar.set_title(title);
}

/// A "value / caption" tile of the build summary.
fn chip(f: &mut Form<EditorApp>, value: &str, caption: &str) {
    f.begin_box("bs-chip");
    f.text(value, "bs-chip__value");
    f.text(caption, "bs-chip__caption");
    f.end();
}

fn duration_text(ms: f64) -> String {
    if ms >= 60000.0 {
        format!("{}m {:02}s", (ms / 60000.0) as i64, ((ms % 60000.0) / 1000.0) as i64)
    } else if ms >= 1000.0 {
        format!("{:.1} s", ms / 1000.0)
    } else {
        format!("{ms:.0} ms")
    }
}

/// The Last Build card of Build Settings: result, summary tiles, time per step, size by category, largest files and
/// warnings.
fn build_report_card(b: &mut Form<EditorApp>, r: &BuildReport) {
    super::settings_uitk::begin_group(b, "Last Build");
    b.begin_row("bs-result");
    if r.success {
        b.text("Succeeded", "bs-badge bs-badge--ok");
    } else {
        b.text("Failed", "bs-badge bs-badge--fail");
    }
    let platform = PLATFORMS
        .iter()
        .find(|p| p.split(' ').next().is_some_and(|os| r.platform.contains(os)))
        .copied()
        .unwrap_or(r.platform.as_str());
    let what =
        [r.profile.as_str(), platform, r.scripting_backend.as_str(), if r.development { "development" } else { "" }]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
    b.text(&if what.is_empty() { r.time.clone() } else { format!("{}  ·  {what}", r.time) }, "ed-cell--dim");
    b.end();
    if !r.success {
        b.text(&r.error, "ed-error bs-error").set_style("white-space", "normal");
    } else {
        b.begin_row("bs-chips");
        chip(b, &bytes(r.total_size as f64), "total size");
        chip(b, &r.files.len().to_string(), "files");
        chip(b, &duration_text(r.total_ms), "build time");
        chip(b, &format!("{} / {} / {}", r.copied, r.skipped, r.removed), "copied / up to date / removed");
        b.end();
        if !r.output_path.is_empty() {
            b.info("Output", {
                let p = r.output_path.clone();
                move |_| p.clone()
            });
        }
    }
    if r.shader_variants + r.stripped_variants > 0 {
        b.info("Shader variants", {
            let t = format!(
                "{} precompiled, {} stripped (shader_feature keywords no material enables)",
                r.shader_variants, r.stripped_variants
            );
            move |_| t.clone()
        });
    }
    if !r.steps.is_empty() {
        b.begin_section("Steps", false);
        let total: f64 = r.steps.iter().map(|s| s.1).sum::<f64>().max(1.0);
        for (name, ms) in &r.steps {
            b.begin_row("bs-step");
            b.text(name, "bs-step__name");
            bar(b, (*ms / total) as f32, &duration_text(*ms));
            b.end();
        }
        b.end();
    }
    if !r.files.is_empty() {
        b.begin_section("Size by category", true);
        let mut cats: BTreeMap<String, u64> = BTreeMap::new();
        for (_, cat, size) in &r.files {
            *cats.entry(cat.clone()).or_default() += size;
        }
        let mut sorted: Vec<(String, u64)> = cats.into_iter().collect();
        sorted.sort_by_key(|x| std::cmp::Reverse(x.1));
        for (cat, size) in sorted {
            let frac = if r.total_size > 0 { size as f32 / r.total_size as f32 } else { 0.0 };
            b.begin_row("bs-step");
            b.text(&cat, "bs-step__name");
            bar(b, frac, &format!("{:.1}%", frac * 100.0));
            b.text(&bytes(size as f64), "bs-size");
            b.end();
        }
        b.end();
        b.begin_section("Largest files", false);
        for (path, _, size) in r.files.iter().take(15) {
            b.begin_row("st-list-row");
            b.text(path, "ed-cell ed-cell--grow");
            b.text(&bytes(*size as f64), "bs-size");
            b.end();
        }
        b.end();
    }
    if !r.warnings.is_empty() {
        b.begin_section(&format!("Warnings ({})", r.warnings.len()), false);
        for w in &r.warnings {
            b.text(w, "ed-warn").set_style("white-space", "normal");
        }
        b.end();
    }
    b.end();
}

impl EditorApp {
    // ------------------------------------------------------------------ Build Profiles

    pub fn build_build_profiles_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        super::settings_uitk::use_settings_styles(f);
        // The player reads the copied ProjectSettings.json, so profile and scene edits are written to disk right away.
        let mut saved_key: Option<String> = None;
        f.on_sync(move |a| {
            let mut s = a.engine.settings_mut();
            // An empty list starts from the start scene, so the window shows what would be built.
            if s.build_scenes.is_empty() && !s.start_scene.is_empty() {
                let start = s.start_scene.clone();
                s.build_scenes.push(BuildScene { path: start, enabled: true });
            }
            if let Some(first) = s.scenes_in_build().into_iter().next() {
                s.start_scene = first;
            }
            s.ensure_default_build_profiles();
            drop(s);

            let k = build_settings_persist_key(a);
            match &saved_key {
                None => saved_key = Some(k), // first sync: settings as loaded/initialized
                Some(prev) if *prev != k => {
                    saved_key = Some(k);
                    a.engine.save_project_settings();
                }
                _ => {}
            }
            if !a.build_pipeline.last_build_loaded {
                a.build_pipeline.last_build_loaded = true;
                let file = a.project_root.join("Library").join("LastBuildReport.json");
                if let Ok(t) = zengine_core::files::read_text_file(file) {
                    a.build_pipeline.last_build =
                        BuildReport::from_json(&serde_json::from_str(&t).unwrap_or(Json::Null));
                }
            }
        });

        f.begin_box("st-split bs-root");
        // Sidebar: named Build Profiles.
        f.begin_box("st-side");
        f.begin_row("bs-side-head");
        f.text("Build Profiles", "st-nav-group");
        f.flex();
        f.btn(
            "+ Add",
            |a| {
                let mut s = a.engine.settings_mut();
                let name = s.unique_build_profile_name("New Profile", None);
                s.build_profiles
                    .push(BuildProfile::default_for_target(name.clone(), ProjectSettings::host_build_target()));
                s.active_build_profile = name;
            },
            "ed-mini",
        )
        .set_tooltip("Create a new build profile");
        f.end();
        f.begin_scroll("st-nav");
        f.rebuilding(
            |a| profiles_sidebar_key(a),
            |b, a| {
                let s = a.engine.settings();
                let active_idx = s.active_profile_index();
                let profiles = s.build_profiles.clone();
                drop(s);
                for (i, p) in profiles.iter().enumerate() {
                    let name = p.name.clone();
                    let label = if Target::from_index(p.target) == Target::host() {
                        format!("{name}  (PC)")
                    } else {
                        name.clone()
                    };
                    let item = b.btn(
                        &label,
                        move |a| {
                            a.engine.settings_mut().active_build_profile = name.clone();
                        },
                        "st-item",
                    );
                    if active_idx == Some(i) {
                        item.add_class("st-item--on");
                    }
                    let name_sync = p.name.clone();
                    b.on_sync(move |a| {
                        let on = a.engine.settings().active_profile().is_some_and(|p| p.name == name_sync);
                        if item.el().has_class("st-item--on") != on {
                            item.el().enable_class("st-item--on", on);
                        }
                    });
                    let (_, backend, kind) = profile_summary_parts(p);
                    item.set_tooltip(&format!("{} · {backend} · {kind}", platform_label(Target::from_index(p.target))));
                }
            },
            "",
        );
        f.end();
        f.end();

        f.begin_box("st-main");
        let page = f.begin_scroll("st-page");
        super::settings_uitk::pad_page(page.el());

        f.begin_row("bs-profile-head");
        f.dyn_text(|a| a.engine.settings().active_profile().map_or_else(String::new, |p| p.name.clone()), "st-title");
        f.btn(
            "Duplicate",
            |a| {
                let mut s = a.engine.settings_mut();
                let Some(idx) = s.active_profile_index() else { return };
                let mut copy = s.build_profiles[idx].clone();
                let name = s.unique_build_profile_name(&format!("{} Copy", copy.name), None);
                copy.name = name.clone();
                copy.output.clear();
                s.build_profiles.insert(idx + 1, copy);
                s.active_build_profile = name;
            },
            "",
        )
        .set_tooltip("Duplicate the selected build profile");
        let del = f.btn(
            "Delete",
            |a| {
                let mut s = a.engine.settings_mut();
                if s.build_profiles.len() <= 1 {
                    return;
                }
                let Some(idx) = s.active_profile_index() else { return };
                s.build_profiles.remove(idx);
                let next = idx.min(s.build_profiles.len() - 1);
                s.active_build_profile = s.build_profiles[next].name.clone();
            },
            "",
        );
        del.set_tooltip("Delete the selected build profile");
        f.enable_if(del, |a| a.engine.settings().build_profiles.len() > 1);
        f.end();

        f.dyn_text(
            |a| {
                let target =
                    a.engine.settings().active_profile().map_or_else(Target::host, |p| Target::from_index(p.target));
                if target == Target::Web {
                    "A page that runs the game in the browser: the player compiled to WebAssembly (players/web/ next \
                     to the editor), the game packed into game.pak. C# scripts run on .NET's Mono interpreter."
                        .to_string()
                } else if target == Target::host() {
                    format!("A {} player built on this machine.", target.name())
                } else {
                    format!(
                        "A {} player made with players/{}/ next to the editor (its player, .NET runtime and shader \
                         compiler).",
                        target.name(),
                        target.rid()
                    )
                }
            },
            "st-desc",
        );

        // Profile identity & target platform.
        super::settings_uitk::begin_group(f, "Profile");
        f.text_in(
            "Name",
            |a| a.engine.settings().active_profile().map_or_else(String::new, |p| p.name.clone()),
            |a, v| {
                let mut s = a.engine.settings_mut();
                let Some(idx) = s.active_profile_index() else { return };
                let trimmed = v.trim();
                if trimmed.is_empty() || s.build_profiles[idx].name == trimmed {
                    return;
                }
                let unique = s.unique_build_profile_name(trimmed, Some(idx));
                s.build_profiles[idx].name = unique.clone();
                s.active_build_profile = unique;
            },
            true,
        );
        f.choice(
            "Platform",
            |_| [Target::Windows, Target::Linux, Target::Web].into_iter().map(platform_label).collect(),
            |a| a.engine.settings().active_profile().map_or(0, |p| p.target.clamp(0, 2)),
            |a, i| {
                let mut s = a.engine.settings_mut();
                if let Some(p) = s.active_profile_mut() {
                    p.target = i.clamp(0, 2);
                    if p.target == 2 {
                        p.server_build = false;
                    }
                }
            },
        );
        f.end();

        // Scenes in build (shared across profiles unless the active profile overrides them).
        f.begin_box("st-group");
        f.begin_row("bs-group-head");
        f.text("Scenes In Build", "st-group__title");
        f.flex();
        f.dyn_text(
            |a| {
                let s = a.engine.settings();
                let list = active_profile_scenes(&s);
                let on = list.iter().filter(|b| b.enabled).count();
                let count = match list.len() {
                    0 => "No scenes".to_string(),
                    n if n == on => format!("{n} scene(s)"),
                    n => format!("{on} of {n} scenes"),
                };
                let scope =
                    if s.active_profile().is_some_and(|p| p.override_scenes) { "profile override" } else { "shared" };
                format!("{count} · {scope}")
            },
            "ed-cell--dim",
        );
        f.end();
        f.bool(
            "Override Global Scene List",
            |a| a.engine.settings().active_profile().is_some_and(|p| p.override_scenes),
            |a, v| {
                let mut s = a.engine.settings_mut();
                let shared = s.build_scenes.clone();
                if let Some(p) = s.active_profile_mut() {
                    p.override_scenes = v;
                    if v && p.scenes.is_empty() {
                        p.scenes = shared;
                    }
                }
            },
        );
        f.tip("Use a separate scene list for this build profile instead of the shared project scene list.");
        let scenes = f.begin_scroll("bs-scenes");
        f.rebuilding(
            |a| active_scenes_key(a),
            |b, a| {
                let list = {
                    let s = a.engine.settings();
                    active_profile_scenes(&s).clone()
                };
                if list.is_empty() {
                    b.text("Drop scenes here from the Project panel.", "bs-empty");
                }
                let mut index = 0;
                for (i, sc) in list.iter().enumerate() {
                    b.begin_row("ed-check-row bs-scene");
                    b.bool(
                        "",
                        move |a| {
                            let s = a.engine.settings();
                            active_profile_scenes(&s).get(i).is_some_and(|s| s.enabled)
                        },
                        move |a, v| {
                            let mut s = a.engine.settings_mut();
                            if let Some(item) = active_profile_scenes_mut(&mut s).get_mut(i) {
                                item.enabled = v;
                            }
                        },
                    );
                    let path = b.text(&sc.path, "ed-cell ed-cell--grow");
                    if a.db().find_by_path(&sc.path).is_none() {
                        path.add_class("bs-missing");
                        path.set_tooltip("Missing scene");
                    }
                    let idx = if sc.enabled {
                        index += 1;
                        (index - 1).to_string()
                    } else {
                        "-".to_string()
                    };
                    b.text(&idx, "bs-index");
                    let glyph = b.btn(
                        "",
                        move |a| {
                            let mut s = a.engine.settings_mut();
                            let l = active_profile_scenes_mut(&mut s);
                            if i > 0 && i < l.len() {
                                l.swap(i, i - 1);
                            }
                        },
                        "ed-mini",
                    );
                    glyph_button(glyph, 0, "Move up");
                    let glyph = b.btn(
                        "",
                        move |a| {
                            let mut s = a.engine.settings_mut();
                            let l = active_profile_scenes_mut(&mut s);
                            if i + 1 < l.len() {
                                l.swap(i, i + 1);
                            }
                        },
                        "ed-mini",
                    );
                    glyph_button(glyph, 1, "Move down");
                    let glyph = b.btn(
                        "",
                        move |a| {
                            let mut s = a.engine.settings_mut();
                            let l = active_profile_scenes_mut(&mut s);
                            if i < l.len() {
                                l.remove(i);
                            }
                        },
                        "ed-mini",
                    );
                    glyph_button(glyph, 2, "Remove from the build");
                    b.end();
                }
            },
            "",
        );
        f.end();
        // Scenes can be dropped from the Project panel.
        let scene_from_payload = |p: &Json| -> String {
            if p.get("type").and_then(Json::as_str) != Some("asset") {
                return String::new();
            }
            let path = p.get("path").and_then(Json::as_str).unwrap_or("").to_string();
            let Some(e) = zengine_engine::Engine::current() else { return String::new() };
            let is_scene = e.db().try_borrow().ok().and_then(|db| db.find_by_path(&path).map(|r| r.asset_type))
                == Some(AssetType::Scene);
            let s = e.settings();
            let dup = active_profile_scenes(&s).iter().any(|b| b.path == path);
            if is_scene && !dup { path } else { String::new() }
        };
        let se = scenes.el();
        scenes.register_callback(EventType::DragUpdated, move |e| {
            se.enable_class("bs-scenes--drop", !scene_from_payload(&e.new_value).is_empty());
            se.schedule(move || se.remove_class("bs-scenes--drop"), 120, 0);
        });
        {
            let q = f.queue();
            scenes.register_callback(EventType::DragPerform, move |e| {
                se.remove_class("bs-scenes--drop");
                let p = scene_from_payload(&e.new_value).replace('\\', "/");
                if !p.is_empty() {
                    q.push(move |a| {
                        let mut s = a.engine.settings_mut();
                        active_profile_scenes_mut(&mut s).push(BuildScene { path: p, enabled: true });
                    });
                }
            });
        }
        f.begin_row("");
        let add_open = f.btn(
            "Add Open Scene",
            |a| {
                let p = a.scene().path.replace('\\', "/");
                let mut s = a.engine.settings_mut();
                active_profile_scenes_mut(&mut s).push(BuildScene { path: p, enabled: true });
            },
            "",
        );
        f.enable_if(add_open, |a| {
            let open = a.scene().path.clone();
            let s = a.engine.settings();
            !open.is_empty() && !active_profile_scenes(&s).iter().any(|b| b.path == open)
        });
        f.note("Drag scenes here from the Project panel. Index 0 starts the game.").add_class("bs-hint");
        f.end();
        f.end();

        // Player options for the active profile.
        super::settings_uitk::begin_group(f, "Player");
        let backend = f.choice(
            "Scripting Backend",
            |_| vec!["CoreCLR (JIT)".into(), "NativeAOT".into()],
            |a| a.engine.settings().active_profile().map_or(0, |p| p.scripting_backend.clamp(0, 1)),
            |a, i| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.scripting_backend = i.clamp(0, 1);
                }
            },
        );
        f.tip(
            "CoreCLR: the scripts run on the .NET runtime that goes along with the game.\nNativeAOT: the scripts and \
             the engine's C# layer are compiled to native code (GameAssembly.dll/.so; no .NET runtime, faster start). \
             Needs the .NET 11 SDK and the platform linker (Visual Studio C++ tools, clang or gcc), and builds for \
             this machine's OS only.",
        );
        f.show_if(backend, |a| {
            a.engine.settings().active_profile().is_none_or(|p| Target::from_index(p.target) != Target::Web)
        });
        let aot_other = f.help("NativeAOT builds for this machine's OS only: use CoreCLR for this platform.", 2);
        f.show_if(aot_other, |a| {
            a.engine.settings().active_profile().is_some_and(|p| {
                let target = Target::from_index(p.target);
                p.scripting_backend == 1 && target != Target::host() && target != Target::Web
            })
        });
        let web_backend = f.choice(
            "Scripting Backend",
            |_| vec!["Mono (Interpreter)".into(), "Mono (AOT)".into()],
            |a| a.engine.settings().active_profile().map_or(0, |p| p.scripting_backend.clamp(0, 1)),
            |a, i| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.scripting_backend = i.clamp(0, 1);
                }
            },
        );
        f.tip(
            "Mono (Interpreter): fast web builds; C# scripts are interpreted by Mono.\n\
             Mono (AOT): compiles ZEngine and all game C# scripts ahead-of-time into WebAssembly (much faster C#, \
             slower build; requires the .NET 11 SDK with wasm-tools).",
        );
        f.show_if(web_backend, |a| {
            a.engine.settings().active_profile().is_some_and(|p| Target::from_index(p.target) == Target::Web)
        });
        let web_mt = f.bool(
            "Enable Multithreading",
            |a| a.engine.settings().active_profile().is_some_and(|p| p.web_multithreading),
            |a, v| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.web_multithreading = v;
                }
            },
        );
        f.tip(
            "Enables WebAssembly threads (SharedArrayBuffer / JobSystem worker pool) in web builds.\n\
             Requires Cross-Origin-Opener-Policy: same-origin and Cross-Origin-Embedder-Policy: require-corp headers \
             on the web host (Build And Run sends them automatically).",
        );
        f.show_if(web_mt, |a| {
            a.engine.settings().active_profile().is_some_and(|p| Target::from_index(p.target) == Target::Web)
        });
        f.bool(
            "Development Build",
            |a| a.engine.settings().active_profile().is_some_and(|p| p.development_build),
            |a, v| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.development_build = v;
                }
            },
        );
        f.tip("Keeps debug symbols (.pdb) and defines DEVELOPMENT_BUILD for scripts.");
        let server_toggle = f.bool(
            "Dedicated Server Build",
            |a| a.engine.settings().active_profile().is_some_and(|p| p.server_build),
            |a, v| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.server_build = v;
                }
            },
        );
        f.tip(
            "Headless player for game servers: no window, graphics or audio; textures, audio clips and fonts are left \
             out.\nScripts see ZENGINE_SERVER and Application.isBatchMode.",
        );
        f.show_if(server_toggle, |a| {
            a.engine.settings().active_profile().is_none_or(|p| Target::from_index(p.target) != Target::Web)
        });
        let defines = f.text_in(
            "Scripting Defines",
            |a| a.engine.settings().active_profile().map_or_else(String::new, |p| p.scripting_defines.clone()),
            |a, v| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.scripting_defines = v;
                }
            },
            true,
        );
        defines.input().set_placeholder("DEMO;NO_IAP");
        f.tip(
            "Extra preprocessor symbols for this build profile, separated by ';'.\nCombined with Project Settings > \
             Player > Scripting defines.",
        );
        f.end();

        super::settings_uitk::begin_group(f, "Output");
        f.begin_row("");
        let out_field = f.text_in(
            "Folder",
            |a| a.engine.settings().active_profile().map_or_else(String::new, |p| p.output.clone()),
            |a, v| {
                if let Some(p) = a.engine.settings_mut().active_profile_mut() {
                    p.output = v;
                }
            },
            true,
        );
        out_field.input().set_placeholder("Default (Build/<Product>-<Profile>)");
        f.btn(
            "Browse...",
            |a| {
                if let Some(p) = platform::pick_folder("Select the output folder")
                    && let Some(prof) = a.engine.settings_mut().active_profile_mut()
                {
                    prof.output = p.to_string_lossy().into_owned();
                }
            },
            "",
        );
        f.end();
        f.dyn_text(
            |a| {
                let s = a.engine.settings();
                let Some(p) = s.active_profile() else { return String::new() };
                let resolved = if p.output.is_empty() {
                    format!("Default folder: {}. ", s.default_profile_output(p, &a.project_root).display())
                } else {
                    String::new()
                };
                match Target::from_index(p.target) {
                    Target::Linux if !cfg!(unix) => {
                        format!(
                            "{resolved}Files of earlier builds that this one does not make are removed. A Linux build \
                             made here is also packed into <folder>.tar.gz, which keeps the executable bit."
                        )
                    }
                    _ => format!("{resolved}Files of earlier builds that this one does not make are removed."),
                }
            },
            "ed-note",
        );
        f.end();

        // Last build report.
        f.rebuilding(
            |a| {
                let r = &a.build_pipeline.last_build;
                format!("{}{}", r.time, if r.success { "1" } else { "0" })
            },
            |b, a| {
                let r = a.build_pipeline.last_build.clone();
                if r.time.is_empty() {
                    return;
                }
                build_report_card(b, &r);
            },
            "",
        );
        f.end(); // page
        f.end(); // main
        f.end(); // split

        f.begin_box("ed-footer st-footer");
        f.dyn_text(
            |a| {
                let s = a.engine.settings();
                let Some(p) = s.active_profile() else { return String::new() };
                let (plat, backend, kind) = profile_summary_parts(p);
                format!("{} — {plat}, {backend}, {kind}", p.name)
            },
            "st-status",
        );
        f.flex();
        let build = f.btn("Build", |a| a.request_build(false), "");
        f.enable_if(build, |a| a.editing());
        let build_run = f.btn("Build And Run", |a| a.request_build(true), "st-primary");
        f.enable_if(build_run, |a| {
            let target =
                a.engine.settings().active_profile().map_or_else(Target::host, |p| Target::from_index(p.target));
            a.editing() && (target == Target::host() || target == Target::Web)
        });
        f.tip("Builds, then starts the game (builds for this machine's platform; web builds open in the browser)");
        f.end();
    }

    // ------------------------------------------------------------------ References

    pub fn build_references_ui(&mut self, f: &mut Form<EditorApp>) {
        f.dyn_text(|a| a.asset_ops.ref_results.title.clone(), "ed-header").set_style("white-space", "normal");
        let none = f.note("None found.");
        f.show_if(none, |a| a.asset_ops.ref_results.assets.is_empty() && a.asset_ops.ref_results.objects.is_empty());
        let list = f.list(
            |a| (a.asset_ops.ref_results.assets.len() + a.asset_ops.ref_results.objects.len()) as i32,
            || {
                let l = Label::new("");
                l.add_class("ed-cell");
                l.upcast()
            },
            |a, row: Element, i| {
                let r = &a.asset_ops.ref_results;
                let i = i as usize;
                let na = r.assets.len();
                if i < na {
                    let p = r.assets[i].clone();
                    let ty = a.db().find_by_path(&p).map(|rec| rec.asset_type.name());
                    row.set_text(&match ty {
                        Some(t) => format!("{p}  ({t})"),
                        None => p,
                    });
                } else if let Some(&id) = r.objects.get(i - na) {
                    let name = a.scene().get(id).map(|g| g.name.clone());
                    row.set_text(&name.unwrap_or_else(|| "(deleted)".into()));
                }
            },
            "ed-list",
        );
        let q = f.queue();
        list.set_on_selection_changed(move |sel: &[i32]| {
            let Some(&i) = sel.first() else { return };
            q.push(move |a: &mut EditorApp| {
                let i = i as usize;
                let na = a.asset_ops.ref_results.assets.len();
                if i < na {
                    let p = a.asset_ops.ref_results.assets[i].clone();
                    a.selected = 0;
                    a.extra_selection.clear();
                    if let Some(slash) = p.rfind('/') {
                        a.current_folder = p[..slash].to_string();
                    }
                    a.selected_asset = p;
                } else if let Some(&id) = a.asset_ops.ref_results.objects.get(i - na) {
                    a.select(id);
                }
            });
        });
    }

    // ------------------------------------------------------------------ Export / Import Package

    pub fn build_export_package_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.begin_toolbar();
        f.bool_at_with("", |a| &mut a.asset_ops.export_include_deps, |a| a.refresh_export_dependencies())
            .set_text("Include dependencies");
        f.end();
        let q = f.queue();
        f.list(
            |a| a.asset_ops.export_items.len() as i32,
            move || {
                check_row(&q, |a, i, on| {
                    if let Some(e) = a.asset_ops.export_items.get_mut(i) {
                        e.selected = on;
                    }
                })
            },
            |a, row: Element, i| {
                let Some(e) = a.asset_ops.export_items.get(i as usize) else { return };
                if let Some(t) = row.child_at(0).downcast::<Toggle>() {
                    t.set_value(e.selected, false);
                }
                row.child_at(1).set_text(&e.path);
                let tag = row.child_at(2);
                tag.set_text(if e.dependency { "(dependency)" } else { "" });
                tag.add_class("ed-cell--dim");
            },
            "ed-list",
        );
        f.begin_box("ed-footer");
        f.text_at("File", |a| &mut a.asset_ops.export_path, true).set_style("flex-grow", "1");
        f.btn(
            "...",
            |a| {
                let def = std::path::Path::new(&a.asset_ops.export_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "Package.zenginepackage".into());
                if let Some(p) = platform::pick_save_file("Export package", &def, "zenginepackage") {
                    a.asset_ops.export_path = p.to_string_lossy().into_owned();
                }
            },
            "",
        );
        let count = |a: &mut EditorApp| a.asset_ops.export_items.iter().filter(|e| e.selected).count();
        let go = f.btn(
            "Export",
            |a| {
                let paths: Vec<String> =
                    a.asset_ops.export_items.iter().filter(|e| e.selected).map(|e| e.path.clone()).collect();
                let file = std::path::PathBuf::from(&a.asset_ops.export_path);
                let r = a.db().export_package(&paths, &file);
                match r {
                    Ok(()) => {
                        let msg = format!("Exported {} asset(s) to {}", paths.len(), a.asset_ops.export_path);
                        a.set_status(&msg, 0);
                        a.show.export_package = false;
                    }
                    Err(e) => a.set_status(&format!("Export failed: {e}"), 2),
                }
            },
            "",
        );
        f.enable_if(go, move |a| count(a) > 0 && !a.asset_ops.export_path.is_empty());
        f.on_sync(move |a| {
            let t = format!("Export {} asset(s)", count(a));
            if go.text() != t {
                go.set_text(&t);
            }
        });
        f.end();
    }

    pub fn build_import_package_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let file_name = |a: &EditorApp| {
            a.asset_ops.import_package_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        };
        f.dyn_text(move |a| file_name(a), "ed-note");
        let q = f.queue();
        f.list(
            |a| a.asset_ops.import_items.len() as i32,
            move || {
                check_row(&q, |a, i, on| {
                    if let Some(it) = a.asset_ops.import_items.get_mut(i) {
                        it.selected = on;
                    }
                })
            },
            |a, row: Element, i| {
                const STATUS: [&str; 3] = ["new", "replaces existing", "renamed (path in use)"];
                let Some(it) = a.asset_ops.import_items.get(i as usize) else { return };
                let st = it.status.clamp(0, 2) as usize;
                if let Some(t) = row.child_at(0).downcast::<Toggle>() {
                    t.set_value(it.selected, false);
                }
                row.child_at(1).set_text(&it.target);
                let tag = row.child_at(2);
                tag.set_text(STATUS[st]);
                for k in 0..3 {
                    tag.enable_class(&format!("pkg-status-{k}"), k == st);
                }
            },
            "ed-list",
        );
        f.begin_box("ed-footer");
        let count = |a: &mut EditorApp| a.asset_ops.import_items.iter().filter(|it| it.selected).count();
        let go = f.btn(
            "Import",
            move |a| {
                let items = a.asset_ops.import_items.clone();
                let n = a.db().import_package(&items);
                let msg = format!("Imported {n} asset(s) from {}", file_name(a));
                a.set_status(&msg, 0);
                a.show.import_package = false;
            },
            "",
        );
        f.enable_if(go, move |a| count(a) > 0);
        f.on_sync(move |a| {
            let t = format!("Import {} asset(s)", count(a));
            if go.text() != t {
                go.set_text(&t);
            }
        });
        f.end();
    }

    // ------------------------------------------------------------------ Memory Profiler

    pub fn build_memory_profiler_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let load = |a: &EditorApp, name: &str| -> Json {
            if name.is_empty() {
                return Json::Null;
            }
            let Ok(t) = zengine_core::files::read_text_file(a.memory_capture_dir().join(name)) else {
                return Json::Null;
            };
            serde_json::from_str::<Json>(&t).ok().filter(Json::is_object).unwrap_or(Json::Null)
        };
        f.on_sync(|a| {
            let t = crate::gui::get_time();
            if t - a.memory_profiler.live_time > 0.5 {
                // Live numbers twice a second.
                a.memory_profiler.live_time = t;
                let mut live = super::memory_profiler::process_memory();
                if a.engine.scripts().ready() {
                    live["managed"] = a.engine.scripts().call(&json!({"cmd": "memoryReport"}));
                }
                a.memory_profiler.live = live;
            }
            if a.memory_profiler.snapshots.is_empty() {
                let mut names: Vec<String> = std::fs::read_dir(a.memory_capture_dir())
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "json"))
                    .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .collect();
                names.sort_by(|x, y| y.cmp(x));
                if names.is_empty() {
                    names.push(String::new());
                }
                a.memory_profiler.snapshots = names;
            }
        });
        f.dyn_text(
            |a| {
                let l = &a.memory_profiler.live;
                let mut s = format!("Live: working set {}", bytes(num(l, "workingSet")));
                if num(l, "private") > 0.0 {
                    s += &format!("   private {}", bytes(num(l, "private")));
                }
                if let Some(m) = l.get("managed").filter(|m| m.is_object()) {
                    let n = |k: &str| m.get(k).and_then(Json::as_i64).unwrap_or(0);
                    s += &format!(
                        "   managed heap {} (GC gen0 {}, gen1 {}, gen2 {})",
                        bytes(num(m, "heapSize")),
                        n("gen0"),
                        n("gen1"),
                        n("gen2")
                    );
                }
                s
            },
            "ed-note",
        );
        f.begin_toolbar();
        f.btn("Capture", |a| a.capture_memory_snapshot(), "");
        let snaps = |a: &EditorApp| -> Vec<String> {
            a.memory_profiler.snapshots.iter().filter(|s| !s.is_empty()).cloned().collect()
        };
        f.choice(
            "Snapshot",
            move |a| snaps(a),
            move |a| snaps(a).iter().position(|s| *s == a.memory_profiler.selected).map_or(-1, |i| i as i32),
            move |a, i| {
                if let Some(s) = snaps(a).get(i.max(0) as usize).filter(|_| i >= 0).cloned() {
                    a.memory_profiler.snap_a = load(a, &s);
                    a.memory_profiler.selected = s;
                }
            },
        );
        let others = move |a: &EditorApp| -> Vec<String> {
            let mut out = vec!["(none)".to_string()];
            out.extend(snaps(a).into_iter().filter(|s| *s != a.memory_profiler.selected));
            out
        };
        f.choice(
            "Compare with",
            move |a| others(a),
            move |a| others(a).iter().position(|s| *s == a.memory_profiler.compare).unwrap_or(0) as i32,
            move |a, i| {
                let s = others(a);
                if i <= 0 || i as usize >= s.len() {
                    a.memory_profiler.compare.clear();
                    a.memory_profiler.snap_b = Json::Null;
                } else {
                    let name = s[i as usize].clone();
                    a.memory_profiler.snap_b = load(a, &name);
                    a.memory_profiler.compare = name;
                }
            },
        );
        f.end();
        let hint = f.note("Capture a snapshot to see what uses memory.");
        f.show_if(hint, |a| !a.memory_profiler.snap_a.is_object());

        let body = f.begin_box("");
        body.set_style("flex-grow", "1");
        f.show_if(body, |a| a.memory_profiler.snap_a.is_object());
        // Summary per category (rebuilt when the snapshots change).
        f.rebuilding(
            |a| {
                let m = &a.memory_profiler;
                format!("{}|{}|{}{}", m.selected, m.compare, m.snap_a.is_object() as i32, m.snap_b.is_object() as i32)
            },
            |b, a| {
                let m = &a.memory_profiler;
                if !m.snap_a.is_object() {
                    return;
                }
                let per_cat = |snap: &Json| {
                    let mut cat: BTreeMap<String, (f64, f64)> = BTreeMap::new();
                    for it in snap.get("items").and_then(Json::as_array).into_iter().flatten() {
                        let c = cat.entry(text(it, "category")).or_default();
                        c.0 += num(it, "bytes");
                        c.1 += num(it, "gpu");
                    }
                    cat
                };
                let cat = per_cat(&m.snap_a);
                let compare = m.snap_b.is_object();
                let cat_b = if compare { per_cat(&m.snap_b) } else { BTreeMap::new() };
                b.header("Summary");
                b.begin_box("mem-table");
                let row = |b: &mut Form<EditorApp>, cells: &[String], header: bool| {
                    b.begin_row(if header { "ed-table-header" } else { "" });
                    for (i, c) in cells.iter().enumerate() {
                        let l = b.text(c, if i == 0 { "ed-cell ed-cell--grow" } else { "ed-cell ed-cell--right" });
                        if i > 0 {
                            l.set_style("width", "110px");
                        }
                    }
                    b.end();
                };
                let mut head = vec!["Category".to_string(), "CPU".into(), "GPU".into()];
                if compare {
                    head.push("CPU change".into());
                    head.push("GPU change".into());
                }
                row(b, &head, true);
                let names: BTreeSet<&String> = cat.keys().chain(cat_b.keys()).collect();
                for k in names {
                    let x = cat.get(k).copied().unwrap_or_default();
                    let o = cat_b.get(k).copied().unwrap_or_default();
                    let mut cells = vec![k.clone(), bytes(x.0), bytes(x.1)];
                    if compare {
                        let sign = |d: f64| if d >= 0.0 { "+" } else { "" };
                        cells.push(format!("{}{}", sign(x.0 - o.0), bytes(x.0 - o.0)));
                        cells.push(format!("{}{}", sign(x.1 - o.1), bytes(x.1 - o.1)));
                    }
                    row(b, &cells, false);
                }
                b.end();
                let mut line =
                    format!("Scene objects: {}", m.snap_a.get("objects").and_then(Json::as_i64).unwrap_or(0));
                if let Some(mg) = m.snap_a.get("managed").filter(|x| x.is_object()) {
                    line += &format!(
                        "   Managed heap: {}, committed {}",
                        bytes(num(mg, "heapSize")),
                        bytes(num(mg, "committed"))
                    );
                }
                b.text(&line, "");
            },
            "",
        );

        // Objects, largest first, and what references the selected one.
        f.begin_row("");
        f.header("Objects");
        f.text_at("", |a| &mut a.memory_profiler.filter, false).set_inline_style("width: 200px; flex-grow: 0");
        f.tip("Filter");
        f.end();
        let rows: Rc<RefCell<Vec<Json>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let rows = rows.clone();
            let mut rows_key = String::new();
            f.on_sync(move |a| {
                let m = &a.memory_profiler;
                let n = m.snap_a.get("items").and_then(Json::as_array).map_or(0, |v| v.len());
                let k = format!(
                    "{}|{}|{}|{n}",
                    m.selected,
                    m.filter,
                    m.snap_a.get("time").map(|t| t.to_string()).unwrap_or_default()
                );
                if k == rows_key {
                    return;
                }
                rows_key = k;
                let mut out = Vec::new();
                let needle = m.filter.to_lowercase();
                for it in m.snap_a.get("items").and_then(Json::as_array).into_iter().flatten() {
                    let n = format!("{} {}", text(it, "name"), text(it, "category")).to_lowercase();
                    if needle.is_empty() || n.contains(&needle) {
                        out.push(it.clone());
                    }
                }
                out.sort_by(|x, y| {
                    let s = |j: &Json| num(j, "bytes") + num(j, "gpu");
                    s(y).partial_cmp(&s(x)).unwrap_or(std::cmp::Ordering::Equal)
                });
                *rows.borrow_mut() = out;
            });
        }
        f.begin_box("mem-split");
        f.begin_box("mem-items");
        f.begin_row("ed-table-header");
        f.text("Name", "ed-cell ed-cell--grow");
        for h in ["Type", "CPU", "GPU", "Change"] {
            f.text(h, "ed-cell ed-cell--right").set_style("width", "80px");
        }
        f.end();
        let (r1, r2, r3) = (rows.clone(), rows.clone(), rows.clone());
        let items = f.list(
            move |_| r1.borrow().len() as i32,
            || {
                let row = VisualElement::new();
                row.add_class("ed-list-row");
                let l = row.add(Label::new(""));
                l.add_class("ed-cell");
                l.add_class("ed-cell--grow");
                for _ in 0..4 {
                    let l = row.add(Label::new(""));
                    l.add_class("ed-cell");
                    l.add_class("ed-cell--right");
                    l.set_style("width", "80px");
                }
                row.upcast()
            },
            move |a, row: Element, i| {
                let rows = r2.borrow();
                let Some(it) = rows.get(i as usize) else { return };
                row.child_at(0).set_text(&text(it, "name"));
                row.child_at(1).set_text(&text(it, "category"));
                row.child_at(2).set_text(&bytes(num(it, "bytes")));
                row.child_at(3).set_text(&bytes(num(it, "gpu")));
                let m = &a.memory_profiler;
                let mut change = String::new();
                if m.snap_b.is_object() {
                    change = "new".into();
                    let key = mem_key(it);
                    if let Some(o) =
                        m.snap_b.get("items").and_then(Json::as_array).into_iter().flatten().find(|o| mem_key(o) == key)
                    {
                        let d = num(it, "bytes") + num(it, "gpu") - num(o, "bytes") - num(o, "gpu");
                        change = if d.abs() < 1.0 {
                            "-".into()
                        } else {
                            format!("{}{}", if d > 0.0 { "+" } else { "" }, bytes(d))
                        };
                    }
                }
                row.child_at(4).set_text(&change);
                if let Some(p) = row.parent() {
                    p.enable_class("mem-sel", m.item == mem_key(it));
                }
            },
            "ed-list",
        );
        items.set_selection_type(SelectionType::Single);
        {
            let q = f.queue();
            items.set_on_selection_changed(move |sel: &[i32]| {
                if let Some(k) = sel.first().and_then(|&i| r3.borrow().get(i as usize).map(mem_key)) {
                    q.push(move |a: &mut EditorApp| a.memory_profiler.item = k);
                }
            });
        }
        f.end();
        f.begin_scroll("mem-refs");
        f.rebuilding(
            |a| {
                let m = &a.memory_profiler;
                format!("{}|{}|{}", m.item, m.selected, m.compare)
            },
            |b, a| {
                let m = &a.memory_profiler;
                if !m.snap_a.is_object() {
                    return;
                }
                let items_a: Vec<Json> = m.snap_a.get("items").and_then(Json::as_array).cloned().unwrap_or_default();
                b.header("Referenced by");
                for it in items_a.iter().filter(|it| mem_key(it) == m.item) {
                    match it.get("refs").and_then(Json::as_array) {
                        None => {
                            b.note("Nothing in the open scene or the project references it.");
                        }
                        Some(refs) => {
                            for r in refs {
                                b.text(&format!("• {}", r.as_str().unwrap_or("")), "");
                            }
                        }
                    }
                }
                if m.snap_b.is_object() {
                    b.header("Only in the other snapshot");
                    let here: BTreeSet<String> = items_a.iter().map(mem_key).collect();
                    for o in m.snap_b.get("items").and_then(Json::as_array).into_iter().flatten() {
                        if !here.contains(&mem_key(o)) {
                            b.text(&format!("• {}  ({})", text(o, "id"), bytes(num(o, "bytes") + num(o, "gpu"))), "");
                        }
                    }
                }
                if let Some(scripts) = m.snap_a.get("managed").and_then(|x| x.get("scripts")).and_then(Json::as_array) {
                    b.header("Script instances");
                    for s in scripts {
                        let count = s.get("count").and_then(Json::as_i64).unwrap_or(0);
                        b.begin_section(&format!("{}  x{count}", text(s, "type")), false);
                        for r in s.get("references").and_then(Json::as_array).into_iter().flatten() {
                            b.text(&format!("• {}", r.as_str().unwrap_or("")), "");
                        }
                        b.end();
                    }
                }
            },
            "",
        );
        f.end();
        f.end();
        f.end();
    }
}
