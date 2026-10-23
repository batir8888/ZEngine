//! Settings windows on UI Toolkit (C++ `SettingsUITK.cpp`, 556 lines): Preferences, Project Settings (player,
//! audio, editor, tags, sorting layers, script execution order, physics & time, shadows, layers and collision
//! matrix), the contents of the Lighting, Navigation and Physics Debugger windows, `[SettingsProvider]` pages of
//! scripts, and the shared field helpers `AssetField` / `SceneObjectField`.
//!
//! The windows around these contents belong to other modules (`lighting_window`, `navigation_window`, `scene_view`
//! for the Physics Debugger); state they own is reached through the bindings passed in ([`NavigationUiBinding`],
//! [`PhysicsDebuggerBinding`]). `[SettingsProvider]` pages are those the scripting module lists
//! (`editor_scripting.script_settings`, refreshed by `refresh_script_extras`). (`ToolkitWindow` / `ToolkitPanel` are
//! `EditorApp::toolkit_window` / `toolkit_panel`.)
//!
//! Project settings and the scene's settings live behind the engine's `RefCell`s, so their fields are bound with
//! get / set closures instead of the C++ references (`TextAt` and friends).

use std::rc::Rc;

use zengine_assets::AssetType;
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Vec3};
use zengine_scene::components::NavMeshSurface;
use zengine_ui::uitk::{ColorField, EventType, Foldout, Handle, TabView, TextField, VectorField, VisualElement};

use crate::app::{Dialog, EditorApp};
use crate::form::{Form, ObjectField, ObjectFieldExt, editing};

#[derive(Default)]
pub struct State {}

/// State of the Navigation window used by its content (C++ `showNavMesh_`, `showNavPaths_`, `navReport_`).
#[derive(Clone, Copy)]
pub struct NavigationUiBinding {
    pub show_nav_mesh: fn(&mut EditorApp) -> &mut bool,
    pub show_nav_paths: fn(&mut EditorApp) -> &mut bool,
    /// The report of the last bake (empty: hidden).
    pub report: fn(&EditorApp) -> String,
}

/// State of the Physics Debugger used by its content (C++ `physDebug_`, `physDebugStats_`).
#[derive(Clone, Copy)]
pub struct PhysicsDebuggerBinding {
    pub colliders: fn(&mut EditorApp) -> &mut bool,
    pub contacts: fn(&mut EditorApp) -> &mut bool,
    pub selected_only: fn(&mut EditorApp) -> &mut bool,
    /// Colliders, awake bodies, sleeping bodies, contacts.
    pub stats: fn(&EditorApp) -> [i32; 4],
}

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
        "ScriptableObject" => AssetType::ScriptableObject,
        "RenderTexture" => AssetType::RenderTexture,
        _ => AssetType::Texture,
    }
}

/// Whether a picker for assets of type `want` takes an asset of type `t` (texture fields take render textures).
pub fn picker_accepts(want: AssetType, t: AssetType) -> bool {
    t == want || (want == AssetType::Texture && t == AssetType::RenderTexture)
}

/// The name shown for an asset reference: the file name without extension, "X (builtin)" for builtins.
pub fn asset_display_name(r: &str) -> String {
    if r.is_empty() {
        return String::new();
    }
    if let Some(b) = r.strip_prefix("builtin:") {
        return format!("{b} (builtin)");
    }
    let Some(e) = zengine_engine::Engine::current() else { return r.to_string() };
    let Ok(db) = e.db().try_borrow() else { return r.to_string() };
    let p = db.path_from_ref(r);
    if p.is_empty() {
        return format!("{r} (missing)");
    }
    std::path::Path::new(&p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(p)
}

// ------------------------------------------------------------------ field helpers

/// A vector field of `n` floats bound with get / set (C++ `VectorAt` on data behind a `RefCell`).
pub fn vector_in(
    f: &mut Form<EditorApp>,
    label: &str,
    n: usize,
    get: impl Fn(&mut EditorApp) -> Vec<f32> + 'static,
    set: impl Fn(&mut EditorApp, &[f32]) + 'static,
) -> Handle<VectorField> {
    let v = f.add(VectorField::new(n));
    if !label.is_empty() {
        v.set_label(label);
    }
    let el = v.el();
    let q = f.queue();
    let set = Rc::new(set);
    el.register_callback(EventType::Change, move |ev| {
        if ev.target != Some(el) {
            return;
        }
        let a = el.get_value_json();
        let vals: Vec<f32> = (0..n).map(|i| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32).collect();
        let set = set.clone();
        q.push(move |app| set(app, &vals));
    });
    f.on_sync(move |app| {
        if editing(el) {
            return;
        }
        let a = Json::Array(get(app).iter().take(n).map(|&x| Json::from(x as f64)).collect());
        if a != el.get_value_json() {
            el.set_value_json(&a, false);
        }
    });
    v
}

/// A colour field bound with get / set (C++ `ColorAt` on data behind a `RefCell`).
pub fn color_in(
    f: &mut Form<EditorApp>,
    label: &str,
    alpha: bool,
    get: impl Fn(&mut EditorApp) -> Color + 'static,
    set: impl Fn(&mut EditorApp, Color) + 'static,
) -> Handle<ColorField> {
    let c = f.add(ColorField::new(label));
    c.kind().show_alpha.set(alpha);
    let el = c.el();
    let q = f.queue();
    let set = Rc::new(set);
    el.register_callback(EventType::Change, move |ev| {
        if ev.target != Some(el) {
            return;
        }
        let v = c.value();
        let set = set.clone();
        q.push(move |app| set(app, v));
    });
    f.on_sync(move |app| {
        let mut v = get(app);
        if !alpha {
            v.a = 1.0;
        }
        let cur = c.value();
        if !editing(el) && (v.r != cur.r || v.g != cur.g || v.b != cur.b || v.a != cur.a) {
            c.set_value(v, false);
        }
    });
    c
}

fn vec3(v: Vec3) -> Vec<f32> {
    vec![v.x, v.y, v.z]
}

fn join(v: &[String]) -> String {
    v.iter().map(|x| format!("{x}\n")).collect()
}

/// A row of [text field][button] that adds the typed name to a list (C++ `AddNameRow`).
fn add_name_row(
    f: &mut Form<EditorApp>,
    placeholder: &str,
    button: &str,
    add: impl Fn(&mut EditorApp, &str) -> bool + 'static,
) {
    f.begin_row("");
    let t = f.add(TextField::new(""));
    t.input().set_placeholder(placeholder);
    t.set_inline_style("width: 200px; flex-grow: 0");
    let q = f.queue();
    let add = Rc::new(add);
    let commit = Rc::new(move || {
        let v = t.value();
        if v.is_empty() {
            return;
        }
        let add = add.clone();
        q.push(move |a| {
            if add(a, &v) {
                t.set_value("", false);
            }
        });
    });
    {
        let commit = commit.clone();
        t.input().set_on_commit(move || commit());
    }
    f.btn_plain(button, "ed-mini").set_clicked(move || commit());
    f.end();
}

fn solution_format_index(s: &str) -> i32 {
    match s {
        "sln" => 1,
        "slnx" => 2,
        _ => 0,
    }
}

const UI_SCALES: [f32; 8] = [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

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
            "Mesh" => zengine_assets::BUILTIN_MESHES.to_vec(),
            "Material" => zengine_assets::BUILTIN_MATERIALS.to_vec(),
            "Texture" => zengine_assets::BUILTIN_TEXTURES.to_vec(),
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
            if let Some(e) = zengine_engine::Engine::current()
                && let Ok(db) = e.db().try_borrow()
            {
                for r in db.all() {
                    if picker_accepts(want, r.asset_type) && !r.is_folder {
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
            let Some(e) = zengine_engine::Engine::current() else { return Json::Null };
            let Ok(db) = e.db().try_borrow() else { return Json::Null };
            match db.find_by_path(path) {
                Some(r) if picker_accepts(want, r.asset_type) => Json::from(r.guid.to_string()),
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

    /// `[SettingsProvider]` pages from scripts (`scope`: 0 user, 1 project): a section per page whose guiHandler
    /// builds its UI in an immediate-mode block.
    pub fn script_settings_ui(&mut self, f: &mut Form<EditorApp>, scope: i64) {
        let pages = move |a: &EditorApp| -> Vec<(String, i64)> {
            a.editor_scripting
                .script_settings
                .as_array()
                .map(|v| {
                    v.iter()
                        .filter(|p| p.get("scope").and_then(Json::as_i64).unwrap_or(1) == scope)
                        .map(|p| {
                            (
                                p.get("label").and_then(Json::as_str).unwrap_or("").to_string(),
                                p.get("index").and_then(Json::as_i64).unwrap_or(0),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        f.rebuilding(
            move |a| {
                a.refresh_script_extras();
                let mut k = a.engine.scripts().code_generation().to_string();
                for (label, _) in pages(a) {
                    k += "|";
                    k += &label;
                }
                k
            },
            move |b, a| {
                for (label, index) in pages(a) {
                    b.begin_section(if label.is_empty() { "Settings" } else { &label }, false);
                    b.imgui(move |a| {
                        a.begin_script_gui_pass();
                        let cmd = serde_json::json!({"cmd": "settingsGUI", "index": index, "search": ""});
                        a.with_scripts_renderer(|a| a.engine.scripts().call(&cmd));
                        a.end_script_gui_pass();
                    });
                    b.end();
                }
            },
            "",
        );
    }

    // ------------------------------------------------------------------ Preferences

    pub fn build_preferences_ui(&mut self, f: &mut Form<EditorApp>) {
        let save = |a: &mut EditorApp| a.save_preferences();
        f.begin_scroll("");
        f.begin_section("General", true);
        f.choice_at_with("Editor theme", vec!["Dark".into(), "Light".into()], |a| &mut a.prefs.theme, save);
        f.bool_at_with("Auto refresh", |a| &mut a.prefs.auto_refresh, save);
        f.tip("Pick up changed assets and scripts automatically.\nOff: use Assets > Refresh.");
        f.choice_at_with(
            "Script changes while playing",
            vec![
                "Recompile after finished playing".into(),
                "Recompile and continue playing".into(),
                "Stop playing and recompile".into(),
            ],
            |a| &mut a.prefs.script_changes_while_playing,
            save,
        );
        f.tip(
            "Continue playing: running scripts switch to the new code and keep their serialized fields\n\
             (OnDisable / OnEnable are called; coroutines and non-serialized state are lost).",
        );
        f.bool_at_with("Allow local agents", |a| &mut a.prefs.allow_local_agents, |a| {
            a.save_preferences();
            a.sync_remote_server();
        });
        f.tip(
            "Run the control server the zengine CLI and AI agents on this computer use to drive the editor\n\
             (127.0.0.1 only; the token is in Temp/ZEngineRemote.json). Off: only editors started with --remote.",
        );
        f.end();

        // Display: the interface scale applies immediately and is stored per user.
        f.begin_section("Display", true);
        f.choice(
            "UI scale",
            |_| UI_SCALES.iter().map(|s| format!("{}%", (s * 100.0).round() as i32)).collect(),
            |a| {
                let mut best = 0;
                for (i, s) in UI_SCALES.iter().enumerate().skip(1) {
                    if (s - a.prefs.ui_scale).abs() < (UI_SCALES[best] - a.prefs.ui_scale).abs() {
                        best = i;
                    }
                }
                best as i32
            },
            |a, i| {
                a.prefs.ui_scale = UI_SCALES[i.clamp(0, UI_SCALES.len() as i32 - 1) as usize];
                a.save_preferences();
            },
        );
        f.tip("Scales the whole editor interface (text, panels, menus). 3D views keep their sharpness.");
        f.end();

        // Graphics: the API list is read at startup, so it is edited as a draft and applied with a restart.
        super::asset_tools_uitk::use_styles(f);
        f.begin_section("Graphics", true);
        f.info("Active", |a| a.graphics_active.clone());
        f.text("Graphics APIs", "ed-header");
        f.tip("The editor starts on the first API that works on this machine; the ones below it are fallbacks.");
        // A row per supported API (the count never changes): rows follow the draft, so reordering rebuilds nothing.
        for i in 0..self.graphics_api_draft.len() {
            f.begin_row("ed-check-row");
            f.bool(
                "",
                move |a| a.graphics_api_draft.get(i).is_some_and(|r| r.1),
                move |a, v| {
                    // At least one API stays on.
                    let enabled = a.graphics_api_draft.iter().filter(|r| r.1).count();
                    if let Some(r) = a.graphics_api_draft.get_mut(i)
                        && (v || enabled > 1)
                    {
                        r.1 = v;
                    }
                },
            );
            f.tip("Off: never used.");
            f.dyn_text(
                move |a| a.graphics_api_draft.get(i).map_or("", |r| r.0.name()).to_string(),
                "ed-cell ed-cell--grow",
            );
            f.dyn_text(
                move |a| match a.graphics_api_draft.get(i) {
                    Some(r) if r.1 => a.graphics_api_draft[..=i].iter().filter(|r| r.1).count().to_string(),
                    _ => "-".to_string(),
                },
                "bs-index",
            );
            let up = f.btn(
                "",
                move |a| {
                    if i > 0 && i < a.graphics_api_draft.len() {
                        a.graphics_api_draft.swap(i, i - 1);
                    }
                },
                "ed-mini",
            );
            super::asset_tools_uitk::glyph_button(up, 0, "Move up");
            let down = f.btn(
                "",
                move |a| {
                    if i + 1 < a.graphics_api_draft.len() {
                        a.graphics_api_draft.swap(i, i + 1);
                    }
                },
                "ed-mini",
            );
            super::asset_tools_uitk::glyph_button(down, 1, "Move down");
            f.end();
        }
        let changed = |a: &mut EditorApp| {
            !a.graphics_api_draft.iter().filter(|r| r.1).map(|r| r.0).eq(a.prefs.graphics_apis.iter().copied())
        };
        f.begin_row("bs-actions");
        let revert = f.btn("Revert", |a| a.graphics_api_draft = a.prefs.graphics_api_rows(), "");
        f.enable_if(revert, changed);
        let apply = f.btn(
            "Apply",
            |a| {
                a.prefs.graphics_apis = a.graphics_api_draft.iter().filter(|r| r.1).map(|r| r.0).collect();
                a.save_preferences();
                a.dialog_text.clear();
                a.dialog = Dialog::RestartRequired;
            },
            "",
        );
        f.enable_if(apply, changed);
        f.end();
        f.end();
        self.script_settings_ui(f, 0); // [SettingsProvider] pages with SettingsScope.User
        f.end();
    }

    // ------------------------------------------------------------------ Project Settings

    pub fn build_project_settings_ui(&mut self, f: &mut Form<EditorApp>) {
        macro_rules! text {
            ($label:expr, $field:ident) => {
                f.text_in(
                    $label,
                    |a| a.engine.settings().$field.clone(),
                    |a, v| a.engine.settings_mut().$field = v,
                    true,
                )
            };
        }
        f.begin_scroll("");
        // Player
        f.begin_section("Player", true);
        text!("Product name", product_name);
        text!("Company name", company_name);
        text!("Version", version);
        f.choice(
            "Script solution",
            |_| vec!["Auto".into(), ".sln".into(), ".slnx".into()],
            |a| solution_format_index(&a.engine.settings().script_solution),
            |a, i| {
                a.engine.settings_mut().script_solution = match i {
                    1 => "sln",
                    2 => "slnx",
                    _ => "auto",
                }
                .into()
            },
        );
        f.tip(
            "Solution file used to open scripts in Visual Studio / Rider.\nAuto picks .slnx when the installed Visual \
             Studio supports it.",
        );
        text!("Scripting defines", scripting_defines);
        f.tip("Preprocessor symbols for all scripts, separated by ';'.\nScripts are recompiled when this changes.");
        let scenes = |a: &mut EditorApp| -> Vec<String> {
            a.db().all().iter().filter(|r| r.asset_type == AssetType::Scene).map(|r| r.path.clone()).collect()
        };
        f.choice(
            "Start scene",
            scenes,
            move |a| {
                let s = scenes(a);
                let start = a.engine.settings().start_scene.clone();
                s.iter().position(|p| *p == start).map_or(-1, |i| i as i32)
            },
            move |a, i| {
                let s = scenes(a);
                if let Some(p) = s.get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.engine.settings_mut().start_scene = p.clone();
                }
            },
        );
        f.end();

        // Audio
        f.begin_section("Audio", false);
        let mixers = |a: &mut EditorApp| -> Vec<(String, String)> {
            let mut out = vec![("None (Master only)".to_string(), String::new())];
            out.extend(
                a.db()
                    .all()
                    .iter()
                    .filter(|r| r.asset_type == AssetType::AudioMixer)
                    .map(|r| (r.path.clone(), r.guid.to_string())),
            );
            out
        };
        f.choice(
            "Mixer",
            move |a| mixers(a).into_iter().map(|m| m.0).collect(),
            move |a| {
                let cur = a.engine.settings().audio_mixer.clone();
                mixers(a).iter().position(|m| m.1 == cur).unwrap_or(0) as i32
            },
            move |a, i| {
                if let Some(m) = mixers(a).get(i.max(0) as usize).filter(|_| i >= 0) {
                    a.engine.settings_mut().audio_mixer = m.1.clone();
                }
            },
        );
        f.range(
            "Max real voices",
            1.0,
            128.0,
            |a| a.engine.settings().max_real_voices as f32,
            |a, v| a.engine.settings_mut().max_real_voices = v.round() as i32,
            true,
        );
        f.tip("Sources beyond this count keep playing silently (lowest priority first).");
        f.end();

        // Editor
        f.begin_section("Editor", true);
        f.bool(
            "Reset script statics on Play",
            |a| a.engine.settings().reload_scripts_on_play,
            |a, v| a.engine.settings_mut().reload_scripts_on_play = v,
        );
        f.tip(
            "Reload script assemblies when entering Play mode, so static fields start fresh.\n\
             Turn off for faster entering of Play mode (statics then keep their values between sessions).",
        );
        f.end();

        // Tags
        let tags = f.begin_section("Tags", false);
        f.note(
            "Built-in: Untagged, Respawn, Finish, EditorOnly (removed from builds), MainCamera, Player, GameController",
        );
        f.rebuilding(
            |a| join(&a.engine.settings().tags),
            |b, a| {
                let tags = a.engine.settings().tags.clone();
                for tag in tags {
                    b.begin_row("");
                    let t = tag.clone();
                    b.btn("-", move |a| a.engine.settings_mut().tags.retain(|x| *x != t), "ed-mini");
                    b.text(&tag, "");
                    b.end();
                }
            },
            "",
        );
        add_name_row(f, "New tag", "Add Tag", |a, n| {
            if a.engine.settings().all_tags().iter().any(|t| t == n) {
                return false;
            }
            a.engine.settings_mut().tags.push(n.to_string());
            true
        });
        f.end();

        // Sorting layers
        let sorting = f.begin_section("Sorting Layers", false);
        f.note("Sprites draw layer by layer (later layers on top), then by Order in Layer.");
        f.rebuilding(
            |a| join(&a.engine.settings().sorting_layers),
            |b, a| {
                b.text("Default", "ed-cell--dim");
                let layers = a.engine.settings().sorting_layers.clone();
                for (i, name) in layers.iter().enumerate() {
                    b.begin_row("");
                    b.btn(
                        "-",
                        move |a| {
                            let l = &mut a.engine.settings_mut().sorting_layers;
                            if i < l.len() {
                                l.remove(i);
                            }
                        },
                        "ed-mini",
                    );
                    let up = b.btn(
                        "^",
                        move |a| {
                            let l = &mut a.engine.settings_mut().sorting_layers;
                            if i > 0 && i < l.len() {
                                l.swap(i, i - 1);
                            }
                        },
                        "ed-mini",
                    );
                    up.set_enabled(i > 0);
                    b.text(name, "");
                    b.end();
                }
            },
            "",
        );
        add_name_row(f, "New sorting layer", "Add Layer", |a, n| {
            if a.engine.settings().all_sorting_layers().iter().any(|t| t == n) {
                return false;
            }
            a.engine.settings_mut().sorting_layers.push(n.to_string());
            true
        });
        f.choice(
            "Transparency Sort Mode",
            |_| vec!["Default".into(), "Perspective".into(), "Orthographic".into(), "Custom Axis".into()],
            |a| a.engine.settings().transparency_sort_mode,
            |a, i| a.engine.settings_mut().transparency_sort_mode = i,
        );
        let axis = vector_in(
            f,
            "Transparency Sort Axis",
            3,
            |a| vec3(a.engine.settings().transparency_sort_axis),
            |a, v| a.engine.settings_mut().transparency_sort_axis = Vec3::new(v[0], v[1], v[2]),
        );
        f.show_if(axis, |a| a.engine.settings().transparency_sort_mode == 3);
        f.end();
        f.on_sync(move |a| {
            if a.settings_section.is_empty() {
                return;
            }
            tags.set_value(a.settings_section == "Tags", false);
            sorting.set_value(a.settings_section == "Sorting Layers", false);
            a.settings_section.clear();
        });

        // Script execution order
        f.begin_section("Script Execution Order", false);
        f.note("Lower values run first. Unset classes use [DefaultExecutionOrder] (or 0).");
        f.rebuilding(
            |a| join(&a.engine.scripts().script_types()),
            |b, a| {
                let types = a.engine.scripts().script_types();
                for ty in types.iter() {
                    b.begin_row("");
                    let custom = {
                        let ty = ty.clone();
                        move |a: &mut EditorApp| a.engine.settings().execution_order.contains_key(&ty)
                    };
                    let order = {
                        let ty = ty.clone();
                        move |a: &mut EditorApp| {
                            let o = a.engine.settings().execution_order.get(&ty).copied();
                            o.unwrap_or_else(|| a.engine.scripts().default_execution_order(&ty))
                        }
                    };
                    {
                        let (ty, order) = (ty.clone(), order.clone());
                        b.bool("", custom.clone(), move |a, on| {
                            if on {
                                let o = order(a);
                                a.engine.settings_mut().execution_order.insert(ty.clone(), o);
                            } else {
                                a.engine.settings_mut().execution_order.remove(&ty);
                            }
                        });
                    }
                    b.tip("Override the order of this class");
                    let t2 = ty.clone();
                    let n = b.number(
                        "",
                        true,
                        move |a| order(a) as f64,
                        move |a, v| {
                            let mut s = a.engine.settings_mut();
                            if let Some(o) = s.execution_order.get_mut(&t2) {
                                *o = v.round() as i32;
                            }
                        },
                    );
                    n.set_inline_style("width: 90px; flex-grow: 0");
                    b.enable_if(n, custom);
                    b.text(ty, "");
                    b.end();
                }
            },
            "",
        );
        f.end();

        // Physics & time
        f.begin_section("Physics & Time", true);
        vector_in(
            f,
            "Gravity",
            3,
            |a| vec3(a.engine.settings().gravity),
            |a, v| a.engine.settings_mut().gravity = Vec3::new(v[0], v[1], v[2]),
        );
        vector_in(
            f,
            "Gravity 2D",
            2,
            |a| {
                let g = a.engine.settings().gravity_2d;
                vec![g.x, g.y]
            },
            |a, v| a.engine.settings_mut().gravity_2d = zengine_math::Vec2::new(v[0], v[1]),
        );
        let ts = f.number(
            "Fixed timestep",
            false,
            |a| a.engine.settings().fixed_timestep as f64,
            |a, v| a.engine.settings_mut().fixed_timestep = v.clamp(0.001, 0.1) as f32,
        );
        *ts.kind().format.borrow_mut() = "%.4f".into();
        f.end();

        // Shadows of the directional light: cascades split the view so near shadows stay sharp in large scenes.
        f.begin_section("Shadows", true);
        f.range(
            "Shadow cascades",
            1.0,
            4.0,
            |a| a.engine.settings().shadow_cascades as f32,
            |a, v| a.engine.settings_mut().shadow_cascades = v.round() as i32,
            true,
        );
        f.number(
            "Shadow distance",
            false,
            |a| a.engine.settings().shadow_distance as f64,
            |a, v| a.engine.settings_mut().shadow_distance = v.clamp(1.0, 100000.0) as f32,
        );
        f.end();

        // Mipmap streaming: textures imported with Streaming Mipmaps keep the levels their objects need on the GPU.
        f.begin_section("Texture Streaming", false);
        f.bool(
            "Streaming mipmaps",
            |a| a.engine.settings().texture_streaming,
            |a, v| a.engine.settings_mut().texture_streaming = v,
        );
        f.number(
            "Memory budget (MB)",
            false,
            |a| a.engine.settings().streaming_budget_mb as f64,
            |a, v| a.engine.settings_mut().streaming_budget_mb = v.clamp(0.0, 1048576.0) as f32,
        );
        f.range(
            "Max level reduction",
            0.0,
            7.0,
            |a| a.engine.settings().streaming_max_level_reduction as f32,
            |a, v| a.engine.settings_mut().streaming_max_level_reduction = v.round() as i32,
            true,
        );
        f.note("For textures with Streaming Mipmaps in their import settings; the budget counts all textures.");
        f.end();

        // The graphics APIs the game tries, in order (the editor's own are in Preferences).
        f.begin_section("Graphics APIs", false);
        f.text_in(
            "Order",
            |a| a.engine.settings().graphics_apis.join(", "),
            |a, v| {
                a.engine.settings_mut().graphics_apis =
                    v.split(',').map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
            },
            true,
        );
        f.note("d3d12, vulkan, metal, opengl; empty: the platform's order (Windows: d3d12, vulkan, opengl).");
        f.end();

        // Upscaling of the game's frames (the scene at a lower resolution, then up to the window).
        f.begin_section("Upscaling", false);
        f.choice(
            "Upscaling",
            |_| zengine_engine::UPSCALING_NAMES.map(String::from).to_vec(),
            |a| a.engine.settings().upscaling,
            |a, v| a.engine.settings_mut().upscaling = v.clamp(0, 2),
        );
        f.range(
            "Render scale",
            0.25,
            1.0,
            |a| a.engine.settings().render_scale,
            |a, v| a.engine.settings_mut().render_scale = v.clamp(0.25, 1.0),
            false,
        );
        f.range(
            "FSR sharpness",
            0.0,
            1.0,
            |a| a.engine.settings().fsr_sharpness,
            |a, v| a.engine.settings_mut().fsr_sharpness = v.clamp(0.0, 1.0),
            false,
        );
        f.note("FSR 1: AMD FidelityFX Super Resolution (edge-adaptive upscaling and sharpening). The UI stays sharp.");
        f.end();

        // Ray tracing: devices with ray queries for compute kernels (RayTracingAccelerationStructure).
        f.begin_section("Ray Tracing", true);
        f.bool(
            "Ray tracing (DX12, Vulkan)",
            |a| a.engine.settings().ray_tracing,
            |a, v| {
                a.engine.settings_mut().ray_tracing = v;
                // The GPU device is made when the editor starts.
                if v != zengine_render::gpu::ray_tracing_requested() {
                    a.dialog_text = "Ray Tracing changes how the GPU device is made.".into();
                    a.dialog = Dialog::RestartRequired;
                }
            },
        );
        f.tip(
            "Inline ray tracing: WGSL compute kernels trace rays through RayTracingAccelerationStructure.\n\
             Applies after restarting the editor. On DX12 shaders then compile with DXC, whose library\n\
             (about 24 MB) Windows builds include.",
        );
        f.end();

        // Layers & collision matrix
        f.begin_section("Layers & Collision Matrix", false);
        let names = f.add(Foldout::new("Layer names"));
        names.set_value(false, false);
        f.push(names.el());
        for i in 0..32usize {
            f.text_in(
                &format!("Layer {i}"),
                move |a| a.engine.settings().layer_names[i].clone(),
                move |a, v| a.engine.settings_mut().layer_names[i] = v,
                true,
            );
        }
        f.end();
        f.rebuilding(
            |a| join(&a.engine.settings().layer_names),
            |b, a| {
                let names = a.engine.settings().layer_names.clone();
                let named: Vec<usize> = (0..32).filter(|&i| !names[i].is_empty()).collect();
                b.begin_row("ed-matrix-head");
                b.text("", "ed-matrix-name");
                for &j in &named {
                    b.text(&names[j], "ed-matrix-col").set_tooltip(&names[j]);
                }
                b.end();
                for &i in &named {
                    b.begin_row("ed-matrix-row");
                    b.text(&names[i], "ed-matrix-name");
                    for &j in &named {
                        let t = b.bool(
                            "",
                            move |a| (a.engine.settings().collision_matrix[i] >> j) & 1 != 0,
                            move |a, on| {
                                let m = &mut a.engine.settings_mut().collision_matrix;
                                if on {
                                    m[i] |= 1 << j;
                                    m[j] |= 1 << i;
                                } else {
                                    m[i] &= !(1 << j);
                                    m[j] &= !(1 << i);
                                }
                            },
                        );
                        t.add_class("ed-matrix-cell");
                        t.set_tooltip(&format!("{} / {}", names[i], names[j]));
                    }
                    b.end();
                }
            },
            "",
        );
        f.end();

        self.script_settings_ui(f, 1); // [SettingsProvider] pages with SettingsScope.Project
        f.end();
        f.begin_box("ed-footer");
        f.btn(
            "Save",
            |a| {
                if a.engine.save_project_settings() {
                    a.set_status("Project settings saved", 0);
                }
            },
            "",
        );
        f.end();
    }

    // ------------------------------------------------------------------ Lighting

    /// The Lighting window's content: environment and fog of the open scene (stored in the scene file).
    pub fn build_lighting_ui(&mut self, f: &mut Form<EditorApp>) {
        let changed = |a: &mut EditorApp| a.mark_changed("Edit Lighting");
        macro_rules! color {
            ($label:expr, $field:ident) => {
                color_in(
                    f,
                    $label,
                    false,
                    |a| a.scene().settings.$field,
                    move |a, c| {
                        a.scene_mut().settings.$field = c;
                        changed(a);
                    },
                )
            };
        }
        macro_rules! float {
            ($label:expr, $field:ident, $lo:expr, $hi:expr) => {
                f.number(
                    $label,
                    false,
                    |a| a.scene().settings.$field as f64,
                    move |a, v| {
                        a.scene_mut().settings.$field = v.clamp($lo, $hi) as f32;
                        changed(a);
                    },
                )
            };
        }
        macro_rules! range {
            ($label:expr, $field:ident, $lo:expr, $hi:expr) => {
                f.range(
                    $label,
                    $lo,
                    $hi,
                    |a| a.scene().settings.$field,
                    move |a, v| {
                        a.scene_mut().settings.$field = v;
                        changed(a);
                    },
                    false,
                )
            };
        }
        f.begin_scroll("");
        f.begin_section("Environment", true);
        color!("Ambient colour", ambient);
        range!("Ambient intensity", ambient_intensity, 0.0, 3.0);
        self.asset_field(
            f,
            "Sky panorama",
            |a| a.scene().settings.sky_texture.clone(),
            move |a, v| {
                a.scene_mut().settings.sky_texture = v;
                changed(a);
            },
            "Texture",
        );
        let gradient = |a: &mut EditorApp| a.scene().settings.sky_texture.is_empty();
        let e = color!("Sky top", sky_top);
        f.show_if(e, gradient);
        let e = color!("Sky horizon", sky_horizon);
        f.show_if(e, gradient);
        let e = color!("Ground", sky_ground);
        f.show_if(e, gradient);
        let e = range!("Exposure", sky_exposure, 0.0, 4.0);
        f.show_if(e, move |a| !gradient(a));
        f.end();
        f.begin_section("Fog", true);
        f.choice(
            "Mode",
            |_| vec!["Off".into(), "Linear".into(), "Exponential".into()],
            |a| a.scene().settings.fog_mode,
            move |a, i| {
                a.scene_mut().settings.fog_mode = i;
                changed(a);
            },
        );
        let e = color!("Fog colour", fog_color);
        f.show_if(e, |a| a.scene().settings.fog_mode != 0);
        let e = float!("Start", fog_start, 0.0, 10000.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 1);
        let e = float!("End", fog_end, 0.0, 10000.0);
        f.show_if(e, |a| a.scene().settings.fog_mode == 1);
        let density = float!("Density", fog_density, 0.0, 1.0);
        *density.kind().format.borrow_mut() = "%.4f".into();
        f.show_if(density, |a| a.scene().settings.fog_mode == 2);
        f.end();
        f.begin_section("Global Illumination", true);
        f.note(
            "Generate Lighting bakes lightmaps for the static objects (Contribute GI) and the light probes of the \
             scene's ProbeVolumes: bounced light of Mixed and Baked lights, emissive surfaces and occluded ambient \
             light, plus the direct light of Baked lights. The views update after each pass.",
        );
        f.number(
            "Samples per probe",
            true,
            |a| a.lighting_window.settings.probe_samples as f64,
            |a, v| a.lighting_window.settings.probe_samples = v.clamp(16.0, 65536.0) as u32,
        );
        f.number(
            "Samples per texel",
            true,
            |a| a.lighting_window.settings.lightmap_samples as f64,
            |a, v| a.lighting_window.settings.lightmap_samples = v.clamp(16.0, 65536.0) as u32,
        );
        f.number(
            "Bounces",
            true,
            |a| a.lighting_window.settings.bounces as f64,
            |a, v| a.lighting_window.settings.bounces = v.clamp(0.0, 8.0) as u32,
        );
        f.number(
            "Lightmap texels per unit",
            false,
            |a| a.lighting_window.settings.texels_per_unit as f64,
            |a, v| a.lighting_window.settings.texels_per_unit = v.clamp(0.25, 256.0) as f32,
        );
        f.choice(
            "Max lightmap size",
            |_| ["256", "512", "1024", "2048", "4096"].map(String::from).to_vec(),
            |a| (a.lighting_window.settings.max_lightmap_size.max(256).ilog2() as i32 - 8).clamp(0, 4),
            |a, i| a.lighting_window.settings.max_lightmap_size = 256 << i.clamp(0, 4),
        );
        f.progress(
            |a| a.lighting_window.job.as_ref().map_or(0.0, |j| j.progress()),
            Some(Box::new(|a: &mut EditorApp| a.lighting_bake_status())),
        );
        f.begin_row("");
        let generate = f.btn("Generate Lighting", |a| a.generate_lighting(), "");
        f.enable_if(generate, |a| a.lighting_window.job.as_ref().is_none_or(|j| !j.is_running()));
        let cancel = f.btn(
            "Cancel",
            |a| {
                if let Some(j) = a.lighting_window.job.as_ref() {
                    j.cancel();
                }
            },
            "",
        );
        f.enable_if(cancel, |a| a.lighting_window.job.as_ref().is_some_and(|j| j.is_running()));
        let resume = f.btn(
            "Resume",
            |a| {
                if let Some(j) = a.lighting_window.job.as_mut() {
                    j.resume();
                }
            },
            "",
        );
        f.enable_if(resume, |a| a.lighting_window.job.as_ref().is_some_and(|j| !j.is_running() && !j.is_done()));
        let clear = f.btn("Clear Baked Data", |a| a.clear_baked_lighting(), "");
        f.enable_if(clear, |a| !a.scene().settings.lighting_data.is_empty());
        f.end();
        f.end();
        f.begin_section("Occlusion Culling", true);
        f.note(
            "Bake finds which static renderers (Occludee Static) can be seen from each cell past the Occluder Static \
             geometry; cameras with Use Occlusion Culling skip the others. Dynamic objects are always drawn.",
        );
        f.number(
            "Cell size",
            false,
            |a| a.lighting_window.cell_size as f64,
            |a, v| a.lighting_window.cell_size = v.clamp(0.25, 100.0) as f32,
        );
        f.number(
            "Samples per cell",
            true,
            |a| a.lighting_window.occlusion_samples as f64,
            |a, v| a.lighting_window.occlusion_samples = v.clamp(1.0, 256.0) as u32,
        );
        f.progress(
            |a| a.lighting_window.occlusion_job.as_ref().map_or(0.0, |j| j.progress()),
            Some(Box::new(|a: &mut EditorApp| match a.lighting_window.occlusion_job.as_ref() {
                Some(j) if j.is_running() => format!("Baking {:.0}%", j.progress() * 100.0),
                Some(_) => "Done".into(),
                None => String::new(),
            })),
        );
        f.begin_row("");
        let bake = f.btn("Bake", |a| a.bake_occlusion(), "");
        f.enable_if(bake, |a| a.lighting_window.occlusion_job.as_ref().is_none_or(|j| !j.is_running()));
        let cancel = f.btn(
            "Cancel",
            |a| {
                if let Some(j) = a.lighting_window.occlusion_job.as_ref() {
                    j.cancel();
                }
            },
            "",
        );
        f.enable_if(cancel, |a| a.lighting_window.occlusion_job.as_ref().is_some_and(|j| j.is_running()));
        let clear = f.btn("Clear", |a| a.clear_occlusion(), "");
        f.enable_if(clear, |a| !a.scene().settings.occlusion_data.is_empty());
        f.end();
        f.end();
        f.begin_section("Reflection Probes", true);
        f.note(
            "Baked probes capture the objects marked Reflection Probe Static once; bake them again after changing \
             those objects. Realtime probes capture everything (On Awake, Every Frame or Via Scripting).",
        );
        f.btn(
            "Bake Reflection Probes",
            |a| {
                if let Some(r) = a.renderer.as_mut() {
                    r.bake_reflection_probes();
                }
            },
            "",
        );
        f.end();
        f.note("Settings are stored in the scene file.");
        f.end();
    }

    // ------------------------------------------------------------------ Navigation

    /// The Navigation window's content: the scene's NavMeshSurfaces (bake / clear) and the project's areas.
    pub fn build_navigation_ui(&mut self, f: &mut Form<EditorApp>, nav: NavigationUiBinding) {
        let surfaces = |a: &EditorApp| -> Vec<(ObjectId, ObjectId)> {
            let scene = a.scene();
            scene.view::<NavMeshSurface>().iter().filter_map(|&c| scene.component_owner(c).map(|go| (go, c))).collect()
        };
        f.begin_toolbar();
        f.bool_at("", nav.show_nav_mesh).set_text("Show NavMesh");
        f.bool_at("", nav.show_nav_paths).set_text("Show Agent Paths");
        f.end();
        let tabs = f.add(TabView::new());
        tabs.set_inline_style("flex-grow: 1");
        f.push(tabs.add_tab("Surfaces").el());
        f.begin_scroll("");
        f.rebuilding(
            move |a| surfaces(a).iter().map(|(go, _)| format!("{go},")).collect(),
            move |b, a| {
                let list = surfaces(a);
                if list.is_empty() {
                    b.note(
                        "No NavMeshSurface in the scene. Add one (Add Component > NavMeshSurface) to the floor or to an \
                         empty object; it bakes everything below it, inside its volume or in the whole scene.",
                    );
                    b.begin_row("");
                    b.btn(
                        "Create Surface",
                        |a| {
                            let go = {
                                let mut scene = a.scene_mut();
                                let go = scene.create("NavMesh Surface", None);
                                scene.add(go, NavMeshSurface { use_geometry: 0, ..Default::default() });
                                go
                            };
                            a.select(go);
                            a.mark_changed("Create NavMesh Surface");
                        },
                        "",
                    );
                    b.end();
                    return;
                }
                for (go, comp) in list {
                    let name = a.scene().get(go).map(|g| g.name.clone()).unwrap_or_default();
                    b.begin_row("");
                    b.text(&name, "ed-cell").set_inline_style("width: 180px");
                    b.dyn_text(
                        move |a| {
                            let scene = a.scene();
                            match scene.get_as::<NavMeshSurface>(comp).and_then(zengine_nav::surface_data) {
                                Some(d) => format!("{} cells", d.spans.len()),
                                None => "not baked".into(),
                            }
                        },
                        "ed-cell ed-cell--dim ed-cell--grow",
                    );
                    b.btn(
                        "Bake",
                        move |a| {
                            if a.scene().get_as::<NavMeshSurface>(comp).is_some() {
                                a.bake_nav_surface(comp);
                            }
                        },
                        "ed-mini",
                    );
                    b.btn("Select", move |a| a.select(go), "ed-mini");
                    b.end();
                }
                b.begin_row("");
                b.btn(
                    "Bake All",
                    move |a| {
                        for (_, c) in surfaces(a) {
                            a.bake_nav_surface(c);
                        }
                    },
                    "",
                );
                b.btn(
                    "Clear All",
                    move |a| {
                        for (_, c) in surfaces(a) {
                            a.clear_nav_surface(c);
                        }
                    },
                    "",
                );
                b.end();
            },
            "",
        );
        let report = f.dyn_text(move |a| (nav.report)(a), "ed-note");
        f.show_if(report, move |a| !(nav.report)(a).is_empty());
        f.end();
        f.end();

        f.push(tabs.add_tab("Areas").el());
        f.begin_scroll("");
        f.note("Cost multiplies the distance walked through an area. 0-2 are built in.");
        f.rebuilding(
            |a| a.engine.settings().nav_areas.len().to_string(),
            |b, a| {
                let n = a.engine.settings().nav_areas.len();
                for i in 0..n {
                    b.begin_row("");
                    b.text(&i.to_string(), "ed-cell ed-cell--dim").set_inline_style("width: 28px");
                    let name = b.text_in(
                        "",
                        move |a| a.engine.settings().nav_areas.get(i).map(|x| x.name.clone()).unwrap_or_default(),
                        move |a, v| {
                            if let Some(x) = a.engine.settings_mut().nav_areas.get_mut(i) {
                                x.name = v;
                            }
                        },
                        true,
                    );
                    name.set_inline_style("width: 180px; flex-grow: 0");
                    name.set_enabled(i >= 3);
                    let cost = b.number(
                        "",
                        false,
                        move |a| a.engine.settings().nav_areas.get(i).map_or(0.0, |x| x.cost as f64),
                        move |a, v| {
                            if let Some(x) = a.engine.settings_mut().nav_areas.get_mut(i) {
                                x.cost = v.clamp(0.01, 1000.0) as f32;
                            }
                        },
                    );
                    cost.set_inline_style("width: 90px; flex-grow: 0");
                    cost.set_enabled(i as i32 != zengine_nav::NAV_AREA_NOT_WALKABLE);
                    if i >= 3 {
                        b.btn(
                            "-",
                            move |a| {
                                let areas = &mut a.engine.settings_mut().nav_areas;
                                if i < areas.len() {
                                    areas.remove(i);
                                }
                            },
                            "ed-mini",
                        );
                    }
                    b.end();
                }
            },
            "",
        );
        f.begin_row("");
        let add = f.btn(
            "Add Area",
            |a| {
                let areas = &mut a.engine.settings_mut().nav_areas;
                if (areas.len() as i32) < zengine_nav::NAV_MAX_AREAS {
                    let name = format!("Area {}", areas.len());
                    areas.push(zengine_nav::NavArea::new(&name, 1.0));
                }
            },
            "",
        );
        f.enable_if(add, |a| (a.engine.settings().nav_areas.len() as i32) < zengine_nav::NAV_MAX_AREAS);
        f.btn(
            "Save",
            |a| {
                a.engine.save_project_settings();
            },
            "",
        );
        f.end();
        f.end();
        f.end();
    }

    // ------------------------------------------------------------------ Physics Debugger

    /// The Physics Debugger's content: what is drawn, the colour legend and the counters of the last frame.
    pub fn build_physics_debugger_ui(&mut self, f: &mut Form<EditorApp>, dbg: PhysicsDebuggerBinding) {
        f.begin_scroll("");
        f.bool_at("Show colliders", dbg.colliders);
        f.bool_at("Show contacts", dbg.contacts);
        f.bool_at("Selected objects only", dbg.selected_only);
        f.header("Legend");
        for (colour, text) in [
            ("rgb(140, 153, 140)", "Static"),
            ("rgb(77, 255, 102)", "Dynamic, awake"),
            ("rgb(89, 140, 255)", "Dynamic, sleeping"),
            ("rgb(191, 115, 255)", "Kinematic"),
            ("rgb(255, 217, 64)", "Trigger"),
            ("rgb(255, 64, 51)", "Contact point / normal"),
        ] {
            f.begin_row("");
            f.add(VisualElement::new()).set_inline_style(&format!(
                "width: 12px; height: 12px; margin: 0 6px 0 6px; border-radius: 2px; background-color: {colour}"
            ));
            f.text(text, "");
            f.end();
        }
        f.space(6.0);
        f.dyn_text(
            move |a| {
                let s = (dbg.stats)(a);
                format!("Colliders {}   awake {}   sleeping {}   contacts {}", s[0], s[1], s[2], s[3])
            },
            "",
        );
        let note = f.note("Body states and contacts appear in Play mode.");
        f.show_if(note, |a| a.editing());
        f.end();
    }
}
