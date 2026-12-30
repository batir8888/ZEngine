//! The Timeline window's UI Toolkit panels (C++ `TimelineUITK.cpp`): the empty state, toolbar, track headers (name,
//! binding, mute, delete; they scroll with the lanes) and the inspector of the selected clip / marker. The lanes
//! canvas and the timeline logic are in `timeline_window`.
//!
//! Also the JSON-backed colour / vector fields (`json_color_field`, `json_vector_field`) the Timeline and Shader
//! Graph inspectors use for values that live in documents (C++ bound them through scratch buffers).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use zengine_core::{Json, ObjectId, files};
use zengine_engine::PlayState;
use zengine_math::{Color, Vec2};
use zengine_scene::components::PlayableDirector;
use zengine_ui::uitk::{ColorField, EventType, Handle, MenuItem, StyleSheet, VectorField};

use crate::timeline_window::{jb, jf, js};
use zengine_editor_core::app::EditorApp;
use zengine_editor_core::form::{Form, ObjectFieldExt, editing};

use crate::timeline_window::TimelineWindowExt;
pub use zengine_editor_core::panels::timeline_uitk::State;

const TIMELINE_USS: &str = r#"
.tl { flex-direction: row; align-items: center; flex-grow: 1; padding: 0 4px; background-color: var(--bg-header); }
.tl .unity-button { min-height: 18px; margin: 0 2px; padding: 0 8px; flex-shrink: 0; }
.tl .unity-toggle { margin: 0 6px 0 2px; flex-shrink: 0; flex-grow: 0; }
.tl .unity-toggle .unity-toggle__input { flex-grow: 0; }
.tl > .unity-base-field { flex-grow: 0; flex-shrink: 0; margin: 0 3px; }
.tl .unity-base-field > .unity-base-field__label { width: auto; min-width: 0; max-width: none; padding-right: 3px; flex-shrink: 0; }
.tl-dim { color: var(--text-muted); padding: 0 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; flex-shrink: 1; }
.tl-insp { flex-grow: 1; background-color: var(--bg-chrome); border-width: 1px; border-color: var(--line); }
.tl-insp .unity-base-field__label { width: 120px; min-width: 60px; }
.tl-grid { flex-direction: row; flex-wrap: wrap; flex-shrink: 0; }
.tl-grid > .unity-base-field { width: 210px; flex-grow: 0; }
.tl-grid .unity-base-field__label { width: 80px; }
.tl-tracks { flex-grow: 1; background-color: var(--bg-chrome); overflow: hidden; }
.tl-tracks__ruler { height: 24px; flex-direction: row; align-items: center; padding: 0 8px; background-color: var(--canvas-ruler); }
.tl-tracks__body { position: absolute; left: 0; right: 0; }
.tl-track { flex-direction: row; height: 44px; margin-bottom: 2px; background-color: var(--bg-raised); }
.tl-track--sel { background-color: var(--accent-tint); }
.tl-track__strip { width: 4px; flex-shrink: 0; }
.tl-track__col { flex-grow: 1; flex-shrink: 1; padding: 1px 4px; }
.tl-track__line { flex-direction: row; align-items: center; height: 21px; }
.tl-track__line .unity-text-field { width: 96px; flex-shrink: 0; margin: 0 3px 0 0; }
.tl-track__line .zengine-object-field { flex-grow: 1; flex-shrink: 1; margin: 0; }
.tl-track__line .unity-base-field__label { display: none; }
.tl-mini { min-height: 17px; height: 17px; padding: 0 6px; margin: 0 3px 0 0; flex-shrink: 0; }
.tl-mini--on { background-color: #8C5A1E; }
"#;

const TIMELINE_TEMPLATE: &str =
    "{\n  \"format\": \"zengine.timeline\",\n  \"version\": 1,\n  \"frameRate\": 60,\n  \"tracks\": []\n}\n";

thread_local! {
    static TIMELINE_SHEET: Rc<StyleSheet> = StyleSheet::parse(TIMELINE_USS, "builtin:timeline.uss");
}

fn use_styles(f: &Form<EditorApp>) {
    f.root().add_style_sheet(TIMELINE_SHEET.with(|s| s.clone()));
}

/// A colour field over a value read and written through closures (not a lens).
pub(crate) fn json_color_field(
    f: &mut Form<EditorApp>,
    label: &str,
    get: impl Fn(&mut EditorApp) -> [f32; 4] + 'static,
    set: impl Fn(&mut EditorApp, [f32; 4]) + 'static,
    alpha: bool,
) -> Handle<ColorField> {
    let c = f.add(ColorField::new(label));
    c.kind().show_alpha.set(alpha);
    let el = c.el();
    el.register_callback(
        EventType::Change,
        f.callback(move |a, e| {
            if e.target != Some(el) {
                return;
            }
            let v = c.value();
            set(a, [v.r, v.g, v.b, v.a]);
        }),
    );
    f.on_sync(move |a| {
        let v = get(a);
        let cur = c.value();
        if !editing(el) && (cur.r != v[0] || cur.g != v[1] || cur.b != v[2] || cur.a != v[3]) {
            c.set_value(Color::rgba(v[0], v[1], v[2], v[3]), false);
        }
    });
    c
}

/// A vector field of `n` floats over a value read and written through closures.
pub(crate) fn json_vector_field(
    f: &mut Form<EditorApp>,
    label: &str,
    n: usize,
    get: impl Fn(&mut EditorApp) -> [f32; 4] + 'static,
    set: impl Fn(&mut EditorApp, [f32; 4]) + 'static,
) -> Handle<VectorField> {
    let v = f.add(VectorField::new(n));
    if !label.is_empty() {
        v.set_label(label);
    }
    let el = v.el();
    let get = Rc::new(get);
    let g2 = get.clone();
    el.register_callback(
        EventType::Change,
        f.callback(move |a, e| {
            if e.target != Some(el) {
                return;
            }
            let j = el.get_value_json();
            let mut cur = g2(a);
            for (i, x) in cur.iter_mut().enumerate().take(n) {
                if let Some(f) = j.get(i).and_then(Json::as_f64) {
                    *x = f as f32;
                }
            }
            set(a, cur);
        }),
    );
    f.on_sync(move |a| {
        if editing(el) {
            return;
        }
        let j = Json::Array(get(a).iter().take(n).map(|&x| Json::from(x as f64)).collect());
        if j != el.get_value_json() {
            el.set_value_json(&j, false);
        }
    });
    v
}

/// Floats of a JSON array (missing entries: `def`).
pub(crate) fn json_floats(v: Option<&Json>, def: [f32; 4]) -> [f32; 4] {
    let mut out = def;
    if let Some(a) = v.and_then(Json::as_array) {
        for (i, x) in a.iter().take(4).enumerate() {
            out[i] = x.as_f64().unwrap_or(0.0) as f32;
        }
    }
    out
}

/// A float as nlohmann writes a `float` stored in JSON (the shortest text that reads back as the same float).
pub(crate) fn f32_json(v: f32) -> Json {
    let s = format!("{v}");
    Json::from(s.parse::<f64>().unwrap_or(v as f64))
}

fn director_mut<R>(a: &mut EditorApp, f: impl FnOnce(&mut PlayableDirector) -> R) -> Option<R> {
    let d = a.timeline_director()?;
    let mut scene = a.scene_mut();
    scene.get_as_mut::<PlayableDirector>(d).map(f)
}

pub(crate) trait TimelineUitkExt {
    fn build_timeline_empty_ui(&mut self, f: &mut Form<EditorApp>);
    fn timeline_create_asset(&mut self, name: &str) -> String;
    fn build_timeline_tracks_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_timeline_track_row(&mut self, b: &mut Form<EditorApp>, ti: usize);
    fn build_timeline_toolbar_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_timeline_inspector_ui(&mut self, f: &mut Form<EditorApp>);
    fn build_timeline_inspector_block(&mut self, b: &mut Form<EditorApp>);
    fn build_timeline_clip_inspector(&mut self, b: &mut Form<EditorApp>, ti: usize, ci: usize, ty: &str, fps: f64);
    fn build_timeline_custom_field(&mut self, b: &mut Form<EditorApp>, ti: usize, ci: usize, name: &str, ft: &str);
}

impl TimelineUitkExt for EditorApp {
    /// Shown instead of the timeline when there is no director or no timeline asset.
    fn build_timeline_empty_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.begin_scroll("");
        let note = f.note("Select a GameObject with a PlayableDirector (or a .timeline asset).");
        f.show_if(note, |a| a.timeline_director().is_none());
        let create = f.btn(
            "",
            |a| {
                let Some(name) = a.scene().get(a.selected).map(|g| g.name.clone()) else { return };
                let path = a.timeline_create_asset(&name);
                let sel = a.selected;
                let r = a.db().ref_from_path(&path);
                {
                    let mut scene = a.scene_mut();
                    if let Some(c) = scene.add_component(sel, "PlayableDirector")
                        && let Some(d) = scene.get_as_mut::<PlayableDirector>(c)
                    {
                        d.timeline = r;
                    }
                }
                a.graphs.timeline_window.director_object = sel;
                a.mark_changed("Create Timeline");
            },
            "",
        );
        f.on_sync(move |a| {
            let t = a
                .scene()
                .get(a.selected)
                .map(|g| format!("Create Director and Timeline for '{}'", g.name))
                .unwrap_or_default();
            if create.text() != t {
                create.set_text(&t);
            }
        });
        create.set_style("align-self", "flex-start");
        f.show_if(create, |a| a.timeline_director().is_none() && a.scene().is_alive(a.selected));
        let make = f.btn(
            "Create Timeline Asset",
            |a| {
                let Some(name) = a.timeline_director_name() else { return };
                let path = a.timeline_create_asset(&name);
                let r = a.db().ref_from_path(&path);
                director_mut(a, |d| d.timeline = r);
                a.mark_changed("Create Timeline");
            },
            "",
        );
        f.show_if(make, |a| a.timeline_director().is_some());
        make.set_style("align-self", "flex-start");
        f.end();
    }

    /// Writes an empty `<name> Timeline.timeline` in the current Project folder: its path.
    fn timeline_create_asset(&mut self, name: &str) -> String {
        let folder = self.current_folder.clone();
        let mut db = self.db();
        let path = db.unique_path(&folder, &format!("{name} Timeline"), ".timeline");
        let _ = files::write_text_file(db.absolute_path(&path), TIMELINE_TEMPLATE);
        db.refresh();
        path
    }

    /// Track headers beside the lanes canvas: name, binding (pick or drop an object from the Hierarchy), mute and
    /// delete. The rows scroll with the lanes (`scroll_y`; the wheel scrolls both).
    fn build_timeline_tracks_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.root().add_class("tl-tracks");
        f.root().register_callback(
            EventType::Wheel,
            f.callback(|a, e| {
                a.graphs.timeline_window.scroll_y = (a.graphs.timeline_window.scroll_y + e.delta.y * 40.0).max(0.0)
            }),
        );
        f.begin_box("tl-tracks__ruler");
        f.text("Tracks", "tl-dim");
        f.end();
        let body = f.begin_box("tl-tracks__body");
        f.on_sync(move |a| body.set_style("top", &format!("{}px", 24.0 - a.graphs.timeline_window.scroll_y.round())));
        f.rebuilding(
            |a| {
                let tracks = a.graphs.timeline_window.doc.get("tracks").and_then(Json::as_array).into_iter().flatten();
                let k: String = tracks
                    .map(|t| format!("{}{};", t.get("id").and_then(Json::as_i64).unwrap_or(0), js(t, "type", "")))
                    .collect();
                k + if a.timeline_director().is_some() { "d" } else { "" }
            },
            |b, app| {
                let n = app.graphs.timeline_window.doc.get("tracks").and_then(Json::as_array).map_or(0, Vec::len);
                for ti in 0..n {
                    app.build_timeline_track_row(b, ti);
                }
            },
            "",
        );
        f.end();
    }

    fn build_timeline_track_row(&mut self, b: &mut Form<EditorApp>, ti: usize) {
        let track = self.timeline_track(ti).cloned().unwrap_or_default();
        let ty = js(&track, "type", "Animation");
        let row = b.begin_box("tl-track");
        row.register_callback(
            EventType::PointerDown,
            b.callback(move |a, _| {
                a.graphs.timeline_window.sel_track = ti as i32;
                a.graphs.timeline_window.sel_clip = -1;
                a.graphs.timeline_window.sel_marker = -1;
            }),
        );
        b.on_sync(move |a| row.enable_class("tl-track--sel", a.graphs.timeline_window.sel_track == ti as i32));
        let strip = b.add(zengine_ui::uitk::VisualElement::new()).el();
        strip.add_class("tl-track__strip");
        let c = self.track_color_of(&ty);
        strip.set_style(
            "background-color",
            &format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF),
        );
        b.begin_box("tl-track__col");
        b.begin_box("tl-track__line");
        let ty2 = ty.clone();
        b.text_in(
            "",
            move |a| a.timeline_track(ti).map(|t| js(t, "name", &ty2)).unwrap_or_default(),
            move |a, v| {
                if let Some(t) = a.timeline_track(ti) {
                    t["name"] = json!(v);
                    a.graphs.timeline_window.changed = true;
                }
            },
            false,
        );
        let want = self.track_binding_component(&ty);
        let key = track.get("id").and_then(Json::as_i64).unwrap_or(0).to_string();
        let (k1, k2) = (key.clone(), key);
        let of = self.scene_object_field(
            b,
            "",
            move |a| {
                director_mut(a, |d| d.bindings.get(&k1).and_then(|x| x.get("$ref")).and_then(Json::as_u64))
                    .flatten()
                    .unwrap_or(0) as ObjectId
            },
            move |a, id| {
                let k = k2.clone();
                let done = director_mut(a, move |d| {
                    if !d.bindings.is_object() {
                        d.bindings = Json::Object(Default::default());
                    }
                    if id != 0 {
                        d.bindings[k.as_str()] = json!({"$ref": id});
                    } else if let Some(o) = d.bindings.as_object_mut() {
                        o.shift_remove(&k);
                    }
                });
                if done.is_some() {
                    a.stop_timeline_preview();
                    a.mark_changed("Timeline Binding");
                }
            },
        );
        let fits = |want: &str, go: ObjectId| -> bool {
            let Some(e) = zengine_engine::Engine::current() else { return false };
            let Ok(scene) = e.scene().try_borrow() else { return false };
            scene.is_alive(go) && (want.is_empty() || scene.find_component_by_name(go, want).is_some())
        };
        let w1 = want.clone();
        of.set_choices(move || {
            let Some(e) = zengine_engine::Engine::current() else { return Vec::new() };
            let Ok(scene) = e.scene().try_borrow() else { return Vec::new() };
            scene
                .objects()
                .iter()
                .filter(|&&g| w1.is_empty() || scene.find_component_by_name(g, &w1).is_some())
                .filter_map(|&g| scene.get(g).map(|o| (o.name.clone(), Json::from(g))))
                .collect()
        });
        let w2 = want.clone();
        of.set_accept_drop(move |p| {
            if p.get("type").and_then(Json::as_str) != Some("gameObject") {
                return Json::Null;
            }
            let id = p.get("id").and_then(Json::as_u64).unwrap_or(0) as ObjectId;
            if fits(&w2, id) { Json::from(id) } else { Json::Null }
        });
        of.set_tooltip(&format!(
            "{ty} track bound to {}",
            if want.is_empty() { "a GameObject".to_string() } else { want.clone() }
        ));
        b.enable_if(of, |a| a.timeline_director().is_some());
        b.end();
        b.begin_box("tl-track__line");
        let mute = b.btn(
            "m",
            move |a| {
                if let Some(t) = a.timeline_track(ti) {
                    t["muted"] = json!(!jb(t, "muted", false));
                    a.graphs.timeline_window.changed = true;
                }
            },
            "tl-mini",
        );
        b.on_sync(move |a| {
            let m = a.timeline_track(ti).is_some_and(|t| jb(t, "muted", false));
            mute.set_text(if m { "M" } else { "m" });
            mute.enable_class("tl-mini--on", m);
            mute.set_tooltip(if m { "Muted (click to unmute)" } else { "Mute" });
        });
        b.btn(
            "x",
            move |a| {
                let Some(id) = a.timeline_track(ti).map(|t| t.get("id").and_then(Json::as_i64).unwrap_or(0)) else {
                    return;
                };
                director_mut(a, |d| {
                    if let Some(o) = d.bindings.as_object_mut() {
                        o.shift_remove(&id.to_string());
                    }
                });
                if let Some(t) = a.graphs.timeline_window.doc.get_mut("tracks").and_then(Json::as_array_mut) {
                    t.remove(ti);
                }
                let s = &mut a.graphs.timeline_window;
                s.sel_track = -1;
                s.sel_clip = -1;
                s.sel_marker = -1;
                s.changed = true;
            },
            "tl-mini",
        );
        b.tip("Delete track");
        b.text(&ty, "tl-dim");
        b.end();
        b.end();
        b.end();
    }

    fn build_timeline_toolbar_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        let can_preview = |a: &mut EditorApp| a.timeline_director().is_some() && a.engine.state() == PlayState::Edit;
        f.begin_box("tl");
        let preview = f.bool(
            "",
            |a| a.graphs.timeline_window.preview,
            |a, on| {
                if on {
                    let t = a.graphs.timeline_window.time;
                    a.timeline_preview_at(t, false);
                } else {
                    a.stop_timeline_preview();
                }
            },
        );
        preview.set_text("Preview");
        f.enable_if(preview, can_preview);
        let play = f.btn(
            "Play",
            |a| {
                a.graphs.timeline_window.playing.toggle();
                if a.graphs.timeline_window.playing && !a.graphs.timeline_window.preview {
                    let t = a.graphs.timeline_window.time;
                    a.timeline_preview_at(t, false);
                }
            },
            "",
        );
        f.enable_if(play, can_preview);
        f.on_sync(move |a| play.set_text(if a.graphs.timeline_window.playing { "Pause" } else { "Play" }));
        f.btn(
            "|<",
            |a| {
                a.graphs.timeline_window.time = 0.0;
                if a.graphs.timeline_window.preview {
                    a.timeline_preview_at(0.0, false);
                }
            },
            "",
        );
        let time = f.number(
            "",
            false,
            |a| a.graphs.timeline_window.time,
            |a, t| {
                a.graphs.timeline_window.time = t.max(0.0);
                if a.graphs.timeline_window.preview {
                    let t = a.graphs.timeline_window.time;
                    a.timeline_preview_at(t, false);
                }
            },
        );
        *time.kind().format.borrow_mut() = "%.3f s".into();
        time.set_style("width", "96px");
        f.dyn_text(
            |a| {
                let fps = jf(&a.graphs.timeline_window.doc, "frameRate", 60.0);
                format!(
                    "frame {} / {:.2} s",
                    (a.graphs.timeline_window.time * fps).round() as i64,
                    a.timeline_duration()
                )
            },
            "tl-dim",
        );
        let zoom = f.range_at("", |a| &mut a.graphs.timeline_window.pixels_per_second, 30.0, 600.0);
        zoom.set_style("width", "120px");
        zoom.set_tooltip("Zoom (pixels per second)");
        f.bool_at("", |a| &mut a.graphs.timeline_window.snap).set_text("Snap");
        let lock = f.bool_at("", |a| &mut a.graphs.timeline_window.locked);
        lock.set_text("Lock");
        lock.set_tooltip("Keep showing this director when the selection changes");
        let add = f.btn_plain("+ Track", "");
        let types: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let t2 = types.clone();
        let last_custom = std::cell::Cell::new(usize::MAX);
        f.on_sync(move |a| {
            let custom_slice = a.graphs.timeline_window.custom_types.as_array().map_or(&[][..], Vec::as_slice);
            if last_custom.get() == custom_slice.len() && !t2.borrow().is_empty() {
                return;
            }
            last_custom.set(custom_slice.len());
            let custom = custom_slice.iter().map(|c| js(c, "name", ""));
            *t2.borrow_mut() = ["Animation", "Audio", "Activation", "Control", "Signal"]
                .map(String::from)
                .into_iter()
                .chain(custom)
                .collect();
        });
        let q = f.queue();
        add.set_clicked(move || {
            let Some(panel) = add.el().panel() else { return };
            let wb = add.el().world_bound();
            let items: Vec<MenuItem> = types
                .borrow()
                .iter()
                .filter(|t| !t.is_empty())
                .map(|tt| {
                    let (q, tt) = (q.clone(), tt.clone());
                    MenuItem::new(&tt.clone(), move || {
                        let tt = tt.clone();
                        q.push(move |a: &mut EditorApp| {
                            let id = a.timeline_next_track_id();
                            let track = json!({"id": id, "type": tt, "name": format!("{tt} Track"), "clips": [], "markers": []});
                            crate::timeline_window::arr(&mut a.graphs.timeline_window.doc, "tracks").push(track);
                            a.graphs.timeline_window.changed = true;
                        })
                    })
                })
                .collect();
            zengine_ui::uitk::show_menu(&panel, Vec2::new(wb.x, wb.bottom()), items, 0.0);
        });
        f.dyn_text(
            |a| {
                let p = a.db().path_from_ref(&a.graphs.timeline_window.asset_ref);
                match a.timeline_director_name() {
                    Some(n) => format!("{p}  ->  {n}"),
                    None => format!("{p}  (no director: bindings unavailable)"),
                }
            },
            "tl-dim",
        );
        f.end();
    }

    fn build_timeline_inspector_ui(&mut self, f: &mut Form<EditorApp>) {
        use_styles(f);
        f.begin_scroll("tl-insp");
        f.rebuilding(
            |a| {
                let s = &a.graphs.timeline_window;
                let tracks: &[Json] = s.doc.get("tracks").and_then(Json::as_array).map_or(&[], Vec::as_slice);
                let mut k = format!("{}|{}|{}|{}", s.sel_track, s.sel_clip, s.sel_marker, tracks.len());
                if s.sel_track >= 0
                    && let Some(tr) = tracks.get(s.sel_track as usize)
                {
                    let n = |l: &str| tr.get(l).and_then(Json::as_array).map_or(0, Vec::len);
                    k += &format!("|{}{}/{}", js(tr, "type", ""), n("clips"), n("markers"));
                }
                let types = s.custom_types.as_array().map_or(0, Vec::len);
                k + &format!("|{}{}", a.timeline_director().is_some() as i32, types)
            },
            |b, app| app.build_timeline_inspector_block(b),
            "",
        );
        f.end();
    }

    fn build_timeline_inspector_block(&mut self, b: &mut Form<EditorApp>) {
        let fps = jf(&self.graphs.timeline_window.doc, "frameRate", 60.0);
        let (st, sc, sm) = (
            self.graphs.timeline_window.sel_track,
            self.graphs.timeline_window.sel_clip,
            self.graphs.timeline_window.sel_marker,
        );
        let track = if st >= 0 { self.timeline_track(st as usize).cloned() } else { None };
        match track {
            None => {
                b.note("Select a clip or marker to edit it.");
            }
            Some(track) => {
                let ti = st as usize;
                let ty = js(&track, "type", "");
                let n = |l: &str| track.get(l).and_then(Json::as_array).map_or(0, Vec::len);
                if sc >= 0 && (sc as usize) < n("clips") {
                    self.build_timeline_clip_inspector(b, ti, sc as usize, &ty, fps);
                } else if sm >= 0 && (sm as usize) < n("markers") {
                    let mi = sm as usize;
                    b.header("Marker");
                    for (k, label) in [("name", "Name"), ("method", "Method"), ("parameter", "Parameter")] {
                        let t = b.text_in(
                            label,
                            move |a| a.timeline_item(ti, "markers", mi).map(|m| js(m, k, "")).unwrap_or_default(),
                            move |a, v| {
                                if let Some(m) = a.timeline_item(ti, "markers", mi) {
                                    m[k] = json!(v);
                                    a.graphs.timeline_window.edited = true;
                                }
                            },
                            false,
                        );
                        if k == "method" {
                            t.input().set_placeholder("(name)");
                        }
                    }
                    let t = b.number(
                        "Time",
                        false,
                        move |a| a.timeline_item(ti, "markers", mi).map_or(0.0, |m| jf(m, "time", 0.0)),
                        move |a, v| {
                            if let Some(m) = a.timeline_item(ti, "markers", mi) {
                                m["time"] = json!(v.max(0.0));
                                a.graphs.timeline_window.edited = true;
                            }
                        },
                    );
                    *t.kind().format.borrow_mut() = "%.3f".into();
                    b.btn(
                        "Delete Marker",
                        move |a| {
                            a.timeline_remove_item(ti, "markers", mi);
                            a.graphs.timeline_window.sel_marker = -1;
                            a.graphs.timeline_window.changed = true;
                        },
                        "ed-mini",
                    );
                    b.note("The bound object receives SendMessage(method or name, parameter) when playback passes the marker.");
                } else if ty == "Activation" {
                    const OPTS: [&str; 4] = ["Active", "Inactive", "Revert", "LeaveAsIs"];
                    b.choice(
                        "Post-playback state",
                        |_| OPTS.map(String::from).to_vec(),
                        move |a| {
                            let pp = a.timeline_track(ti).map(|t| js(t, "postPlayback", "Revert")).unwrap_or_default();
                            OPTS.iter().position(|o| *o == pp).unwrap_or(2) as i32
                        },
                        move |a, k| {
                            if let (Some(t), Some(o)) = (a.timeline_track(ti), OPTS.get(k.max(0) as usize)) {
                                t["postPlayback"] = json!(o);
                                a.graphs.timeline_window.changed = true;
                            }
                        },
                    );
                } else {
                    b.note(
                        "Right-click a track lane to add clips (or drop .anim / audio assets on it). Drag clips to move \
                         them, their edges to trim.",
                    );
                }
            }
        }
        if self.timeline_director().is_some() {
            b.space(4.0);
            b.begin_row("");
            let wrap = b.choice(
                "Wrap Mode",
                |_| ["Hold", "Loop", "None"].map(String::from).to_vec(),
                |a| director_mut(a, |d| d.wrap_mode).unwrap_or(0),
                |a, m| {
                    if director_mut(a, |d| d.wrap_mode = m).is_some() {
                        a.mark_changed("Timeline Wrap");
                    }
                },
            );
            wrap.set_inline_style("width: 260px; flex-grow: 0");
            b.bool(
                "",
                |a| director_mut(a, |d| d.play_on_awake).unwrap_or(false),
                |a, on| {
                    if director_mut(a, |d| d.play_on_awake = on).is_some() {
                        a.mark_changed("Timeline Play On Awake");
                    }
                },
            )
            .set_text("Play On Awake");
            b.end();
        }
    }

    fn build_timeline_clip_inspector(&mut self, b: &mut Form<EditorApp>, ti: usize, ci: usize, ty: &str, fps: f64) {
        let get =
            move |a: &mut EditorApp, k: &str, def: f64| a.timeline_item(ti, "clips", ci).map_or(def, |c| jf(c, k, def));
        b.begin_row("");
        b.text_in(
            "Clip",
            move |a| a.timeline_item(ti, "clips", ci).map(|c| js(c, "name", "")).unwrap_or_default(),
            move |a, v| {
                if let Some(c) = a.timeline_item(ti, "clips", ci) {
                    c["name"] = json!(v);
                    a.graphs.timeline_window.edited = true;
                }
            },
            false,
        );
        b.btn(
            "Delete Clip",
            move |a| {
                a.timeline_remove_item(ti, "clips", ci);
                a.graphs.timeline_window.sel_clip = -1;
                a.graphs.timeline_window.changed = true;
            },
            "ed-mini",
        );
        b.end();
        b.begin_box("tl-grid");
        let fields: [(&str, &'static str, f64, f64); 6] = [
            ("Start", "start", 0.0, 0.0),
            ("Duration", "duration", 1.0, 1.0 / fps),
            ("Clip In", "clipIn", 0.0, 0.0),
            ("Speed", "speed", 1.0, 0.01),
            ("Ease In", "easeIn", 0.0, 0.0),
            ("Ease Out", "easeOut", 0.0, 0.0),
        ];
        for (label, key, def, min_v) in fields {
            let n = b.number(
                label,
                false,
                move |a| get(a, key, def),
                move |a, v| {
                    if let Some(c) = a.timeline_item(ti, "clips", ci) {
                        c[key] = json!(v.max(min_v));
                        a.graphs.timeline_window.edited = true;
                    }
                },
            );
            *n.kind().format.borrow_mut() = "%.3f".into();
        }
        b.end();
        let set_key = move |a: &mut EditorApp, k: &str, v: Json| {
            if let Some(c) = a.timeline_item(ti, "clips", ci) {
                c[k] = v;
                a.graphs.timeline_window.edited = true;
            }
        };
        if ty == "Animation" || ty == "Audio" {
            self.asset_field(
                b,
                "Asset",
                move |a| a.timeline_item(ti, "clips", ci).map(|c| js(c, "asset", "")).unwrap_or_default(),
                move |a, v| set_key(a, "asset", json!(v)),
                if ty == "Animation" { "AnimationClip" } else { "Audio" },
            );
        } else if ty == "Control" {
            self.scene_object_field(
                b,
                "Source Object",
                move |a| {
                    a.timeline_item(ti, "clips", ci).and_then(|c| c.get("target")?.as_u64()).unwrap_or(0) as ObjectId
                },
                move |a, id| set_key(a, "target", json!(id)),
            );
        } else {
            let custom = self.graphs.timeline_window.custom_types.as_array().cloned().unwrap_or_default();
            for ct in custom.iter().filter(|c| js(c, "name", "") == ty) {
                let Some(fields) = ct.get("fields").and_then(Json::as_array) else { continue };
                for fd in fields {
                    self.build_timeline_custom_field(b, ti, ci, &js(fd, "name", ""), &js(fd, "type", ""));
                }
            }
        }
    }

    /// A field of a custom track type's clip data (`clip.data[name]`).
    fn build_timeline_custom_field(&mut self, b: &mut Form<EditorApp>, ti: usize, ci: usize, name: &str, ft: &str) {
        fn data(a: &mut EditorApp, ti: usize, ci: usize) -> Option<&mut Json> {
            let c = a.timeline_item(ti, "clips", ci)?;
            if !c.get("data").is_some_and(Json::is_object) {
                c["data"] = Json::Object(Default::default());
            }
            c.get_mut("data")
        }
        let (n1, n2) = (name.to_string(), name.to_string());
        let set = move |a: &mut EditorApp, v: Json| {
            if let Some(d) = data(a, ti, ci) {
                d[n2.as_str()] = v;
                a.graphs.timeline_window.edited = true;
            }
        };
        let get = move |a: &mut EditorApp| data(a, ti, ci).and_then(|d| d.get(&n1).cloned()).unwrap_or(Json::Null);
        match ft {
            "Single" | "Double" | "Int32" => {
                let int = ft == "Int32";
                b.number(
                    name,
                    int,
                    move |a| get(a).as_f64().unwrap_or(0.0),
                    move |a, v| set(a, if int { json!(v.round() as i64) } else { json!(v) }),
                );
            }
            "Boolean" => {
                b.bool(name, move |a| get(a).as_bool().unwrap_or(false), move |a, v| set(a, json!(v)));
            }
            "Vector3" | "Color" => {
                let color = ft == "Color";
                let g = Rc::new(get);
                let s = Rc::new(set);
                let (g2, s2) = (g.clone(), s.clone());
                let read = move |a: &mut EditorApp| json_floats(Some(&g2(a)), [0.0, 0.0, 0.0, 1.0]);
                let write = move |a: &mut EditorApp, v: [f32; 4]| {
                    let vals: Vec<Json> = v.iter().take(if color { 4 } else { 3 }).map(|x| f32_json(*x)).collect();
                    s2(a, Json::Array(vals));
                };
                if color {
                    json_color_field(b, name, read, write, true);
                } else {
                    json_vector_field(b, name, 3, read, write);
                }
                let _ = (g, s);
            }
            "String" => {
                b.text_in(
                    name,
                    move |a| get(a).as_str().unwrap_or("").to_string(),
                    move |a, v| set(a, json!(v)),
                    false,
                );
            }
            _ => {
                b.note(&format!("{name} ({ft}): edit in the .timeline file"));
            }
        }
    }
}
