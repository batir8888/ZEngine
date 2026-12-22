//! Asset tools UI Toolkit state, shared glyph button helper and forwarding hooks (implementation in
//! `zengine-editor-tools`).

use std::rc::Rc;

use zengine_math::Vec2;
use zengine_ui::uitk::{Button, Handle, Painter, Rect, StyleSheet};

use crate::app::EditorApp;
use crate::form::Form;
use crate::icons;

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
.mem-live { flex-shrink: 0; min-height: 18px; padding: 2px 4px; }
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

pub fn use_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(ASSET_TOOLS_SHEET.with(|s| s.clone()));
}

/// Draws a list button's glyph in its text colour: 0 up, 1 down, 2 remove.
pub fn glyph_button(b: Handle<Button>, glyph: u8, tooltip: &str) {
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

impl EditorApp {
    pub fn build_build_profiles_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_build_profiles_ui)(self, f);
    }
    pub fn build_references_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_references_ui)(self, f);
    }
    pub fn build_export_package_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_export_package_ui)(self, f);
    }
    pub fn build_import_package_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_import_package_ui)(self, f);
    }
    pub fn build_memory_profiler_ui(&mut self, f: &mut Form<EditorApp>) {
        (crate::hooks::get().tools.build_memory_profiler_ui)(self, f);
    }
}
