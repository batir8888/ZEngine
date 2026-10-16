//! Settings windows on UI Toolkit (C++ `SettingsUITK.cpp`, 556 lines): Preferences, Project Settings (player,
//! audio, editor, tags, sorting layers, navigation areas, script execution order, physics & time, collision
//! matrix), Lighting, Navigation, Physics Debugger contents, `[SettingsProvider]` pages of scripts, and the shared
//! field helpers `AssetField` / `SceneObjectField`.
//!
//! PARTIAL STUB. Ported: `AssetField` / `SceneObjectField` (shared by every form-based window),
//! `AssetTypeForPicker`, a minimal Preferences page (the fields of `EditorPrefs`). To port:
//! `BuildProjectSettingsUI` (`EditorApp::settings_section` opens a section), `BuildLightingUI`,
//! `BuildNavigationUI`, `BuildPhysicsDebuggerUI`, `ScriptSettingsUI`, the full `BuildPreferencesUI`.
//! (`ToolkitWindow` / `ToolkitPanel` are `EditorApp::toolkit_window` / `toolkit_panel`.)

use prism_assets::AssetType;
use prism_core::{Json, ObjectId};
use prism_ui::uitk::Handle;

use crate::app::EditorApp;
use crate::form::{Form, ObjectField, ObjectFieldExt};

#[derive(Default)]
pub struct State {}

/// Inspector field type name -> asset type (C++ `AssetTypeForPicker`; unknown names: Texture).
pub fn asset_type_for_picker(t: &str) -> AssetType {
    match t {
        "Mesh" => AssetType::Mesh,
        "Material" => AssetType::Material,
        "Audio" => AssetType::Audio,
        "AnimationClip" => AssetType::Animation,
        "AnimatorController" => AssetType::Controller,
        "Font" => AssetType::Font,
        "Model" => AssetType::Model,
        "Prefab" => AssetType::Prefab,
        "Tile" => AssetType::Tile,
        "TilePalette" => AssetType::TilePalette,
        "Scene" => AssetType::Scene,
        "Script" => AssetType::Script,
        "Text" => AssetType::Text,
        "Shader" => AssetType::Shader,
        "Timeline" => AssetType::Timeline,
        "VisualTreeAsset" => AssetType::VisualTreeAsset,
        "StyleSheet" => AssetType::StyleSheet,
        _ => AssetType::Texture,
    }
}

/// The name shown for an asset reference: the file name without extension, "X (builtin)" for builtins.
pub fn asset_display_name(r: &str) -> String {
    if r.is_empty() {
        return String::new();
    }
    if let Some(b) = r.strip_prefix("builtin:") {
        return format!("{b} (builtin)");
    }
    let Some(e) = prism_engine::Engine::current() else { return r.to_string() };
    let Ok(db) = e.db().try_borrow() else { return r.to_string() };
    let p = db.path_from_ref(r);
    if p.is_empty() {
        return format!("{r} (missing)");
    }
    std::path::Path::new(&p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(p)
}

impl EditorApp {
    /// An asset reference field (picker, drag & drop, ping) for forms; refs are GUIDs or "builtin:..." names
    /// (`asset_type`: an Inspector field type name, see [`asset_type_for_picker`]).
    pub fn asset_field(
        &mut self,
        f: &mut Form<EditorApp>,
        label: &str,
        get: impl Fn(&mut EditorApp) -> String + 'static,
        set: impl Fn(&mut EditorApp, String) + 'static,
        asset_type: &str,
    ) -> Handle<ObjectField> {
        let want = asset_type_for_picker(asset_type);
        let builtins: Vec<&'static str> = match asset_type {
            "Mesh" => prism_assets::BUILTIN_MESHES.to_vec(),
            "Material" => prism_assets::BUILTIN_MATERIALS.to_vec(),
            "Texture" => prism_assets::BUILTIN_TEXTURES.to_vec(),
            _ => Vec::new(),
        };
        let of = f.object(
            label,
            move |a| {
                let s = get(a);
                if s.is_empty() { Json::Null } else { Json::from(s) }
            },
            move |a, v| set(a, v.as_str().unwrap_or("").to_string()),
        );
        of.set_describe(|v| v.as_str().map(asset_display_name).unwrap_or_default());
        of.set_choices(move || {
            let mut out: Vec<(String, Json)> =
                builtins.iter().map(|b| (format!("{b} (builtin)"), Json::from(format!("builtin:{b}")))).collect();
            if let Some(e) = prism_engine::Engine::current()
                && let Ok(db) = e.db().try_borrow()
            {
                for r in db.all() {
                    if r.asset_type == want && !r.is_folder {
                        let stem = std::path::Path::new(&r.path)
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        out.push((stem, Json::from(r.guid.to_string())));
                    }
                }
            }
            out
        });
        of.set_accept_drop(move |p| {
            if p.get("type").and_then(|t| t.as_str()) != Some("asset") {
                return Json::Null;
            }
            let path = p.get("path").and_then(|t| t.as_str()).unwrap_or("");
            let Some(e) = prism_engine::Engine::current() else { return Json::Null };
            let Ok(db) = e.db().try_borrow() else { return Json::Null };
            match db.find_by_path(path) {
                Some(r) if r.asset_type == want => Json::from(r.guid.to_string()),
                _ => Json::Null,
            }
        });
        of.set_ping(|v| {
            if let Some(r) = v.as_str() {
                let r = r.to_string();
                crate::app::defer(move |a| {
                    let p = a.db().path_from_ref(&r);
                    if !p.is_empty() {
                        a.ping_asset(&p);
                    }
                });
            }
        });
        of
    }

    /// A scene object reference field (picker of the open scene's objects, hierarchy drops, ping).
    pub fn scene_object_field(
        &mut self,
        f: &mut Form<EditorApp>,
        label: &str,
        get: impl Fn(&mut EditorApp) -> ObjectId + 'static,
        set: impl Fn(&mut EditorApp, ObjectId) + 'static,
    ) -> Handle<ObjectField> {
        let of = f.object(
            label,
            move |a| match get(a) {
                0 => Json::Null,
                id => Json::from(id),
            },
            move |a, v| set(a, v.as_u64().unwrap_or(0) as ObjectId),
        );
        of.set_describe(|v| {
            let Some(id) = v.as_u64() else { return String::new() };
            crate::imtk::scene_objects_matching("GameObject")
                .into_iter()
                .find(|(i, _)| *i as u64 == id)
                .map(|(_, n)| n)
                .unwrap_or_else(|| "(missing)".into())
        });
        of.set_choices(|| {
            crate::imtk::scene_objects_matching("GameObject").into_iter().map(|(id, n)| (n, Json::from(id))).collect()
        });
        of.set_accept_drop(|p| {
            if p.get("type").and_then(|t| t.as_str()) == Some("gameObject") {
                p.get("id").cloned().unwrap_or(Json::Null)
            } else {
                Json::Null
            }
        });
        of.set_ping(|v| {
            if let Some(id) = v.as_u64() {
                crate::app::defer(move |a| a.ping_object(id as ObjectId));
            }
        });
        of
    }
}

impl EditorApp {
    pub fn build_preferences_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_scroll("");
        f.begin_section("General", true);
        f.bool_at_with("Auto Refresh", |a| &mut a.prefs.auto_refresh, |a| a.save_preferences());
        f.choice_at_with(
            "Script Changes While Playing",
            vec![
                "Recompile After Finished Playing".into(),
                "Recompile And Continue Playing".into(),
                "Stop Playing And Recompile".into(),
            ],
            |a| &mut a.prefs.script_changes_while_playing,
            |a| a.save_preferences(),
        );
        f.float_at_with("UI Scale", |a| &mut a.prefs.ui_scale, 0.75, 2.0, |a| a.save_preferences());
        f.int_at_with("Frame Rate Limit", |a| &mut a.prefs.frame_limit, -1, 1000, |a| a.save_preferences());
        f.end();
        f.begin_section("Console", true);
        f.bool_at_with("Collapse", |a| &mut a.prefs.console_collapse, |a| a.save_preferences());
        f.bool_at_with("Clear On Play", |a| &mut a.prefs.console_clear_on_play, |a| a.save_preferences());
        f.bool_at_with("Clear On Build", |a| &mut a.prefs.console_clear_on_build, |a| a.save_preferences());
        f.bool_at_with("Error Pause", |a| &mut a.prefs.console_error_pause, |a| a.save_preferences());
        f.end();
        f.end();
    }

    pub fn build_project_settings_ui(&mut self, f: &mut Form<EditorApp>) {
        f.begin_box("ed-window");
        f.header("Project Settings");
        f.note("This window is not ported to Rust yet.");
        f.end();
    }
}
