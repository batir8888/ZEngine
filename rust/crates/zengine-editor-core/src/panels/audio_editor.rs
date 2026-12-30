//! Audio assets in the Inspector (C++ `AudioEditor.cpp`): the Audio Mixer inspector (groups, effects, snapshots,
//! exposed parameters; saved on every change and heard at once while playing) and the Audio Clip import settings
//! (edited on a copy, written to the .meta on Apply).

use zengine_audio::{AudioEffect, AudioImportSettings, AudioMixerAsset, AudioMixerGroup, AudioSnapshot, LoadType};
use zengine_engine::PlayState;
use zengine_math::Vec4;

use crate::app::EditorApp;
use crate::imtk::ui;

/// Slider range per effect parameter.
fn param_range(p: &str) -> (f32, f32) {
    match p {
        "cutoff" | "frequency" => (20.0, 20000.0),
        "order" => (1.0, 8.0),
        "delay" => (10.0, 2000.0),
        "gain" => (-24.0, 24.0),
        "q" => (0.1, 10.0),
        "drive" => (0.1, 20.0),
        _ => (0.0, 1.0),
    }
}

#[derive(Default)]
pub struct State {
    /// The mixer being edited and its working copy.
    pub mixer_path: String,
    pub mixer_edit: AudioMixerAsset,
    /// The clip whose import settings are edited, the edited and the applied settings.
    pub audio_settings_path: String,
    pub audio_settings: AudioImportSettings,
    pub audio_settings_applied: AudioImportSettings,
    /// Codec, layout and length of that clip.
    pub audio_info: Option<zengine_audio::ClipInfo>,
}

/// Entry points other modules call (Inspector).
impl EditorApp {
    /// The inspector of an Audio Mixer asset (immediate-mode items).
    pub fn draw_audio_mixer_inspector(&mut self, path: &str) {
        let r = self.db().ref_from_path(path);
        if self.views.audio_editor.mixer_path != path {
            self.views.audio_editor.mixer_path = path.to_string();
            let m = zengine_audio::load_mixer(&self.db(), &r);
            self.views.audio_editor.mixer_edit = m;
        }
        let e = self.engine.clone();
        let is_project_mixer = e.settings().audio_mixer == r;
        if !is_project_mixer {
            ui::text_colored(Vec4::new(1.0, 0.75, 0.35, 1.0), "Not the project's mixer.");
            ui::same_line();
            if ui::small_button("Use for project") {
                e.settings_mut().audio_mixer = r.clone();
            }
        }
        let m = &mut self.views.audio_editor.mixer_edit;
        let mut changed = false;

        // ---- groups
        ui::separator_text("Groups");
        let mut remove_group = None;
        let names: Vec<String> = m.groups.iter().map(|g| g.name.clone()).collect();
        let mut renamed: Option<(String, String)> = None;
        for (gi, g) in m.groups.iter_mut().enumerate() {
            if !ui::tree_node_ex(&format!("{}##g{gi}", g.name), ui::DEFAULT_OPEN) {
                continue;
            }
            ui::begin_field("Name");
            let mut name = g.name.clone();
            if ui::input_text("##name", &mut name, 0) && !name.is_empty() && g.name != "Master" {
                renamed = Some((g.name.clone(), name.clone()));
                g.name = name;
                changed = true;
            }
            if g.name != "Master" {
                ui::begin_field("Parent");
                let preview = if g.parent.is_empty() { "Master".to_string() } else { g.parent.clone() };
                if ui::begin_combo("##parent", &preview) {
                    for o in &names {
                        if *o != g.name && ui::selectable(o, *o == g.parent) {
                            g.parent = if o == "Master" { String::new() } else { o.clone() };
                            changed = true;
                        }
                    }
                    ui::end_combo();
                }
            }
            ui::begin_field("Volume");
            changed |= ui::slider_float("##vol", &mut g.volume_db, -80.0, 20.0);
            let mut remove_fx = None;
            for (fi, fx) in g.effects.iter_mut().enumerate() {
                let mut on = !fx.bypass;
                if ui::checkbox(&format!("##on{fi}"), &mut on) {
                    fx.bypass = !on;
                    changed = true;
                }
                if ui::is_item_hovered() {
                    ui::set_tooltip("Enabled (unchecked = bypass)");
                }
                ui::same_line();
                ui::text(&fx.effect_type);
                ui::same_line();
                if ui::small_button(&format!("x##fx{fi}")) {
                    remove_fx = Some(fi);
                }
                for (pname, value) in fx.params.iter_mut() {
                    let (lo, hi) = param_range(pname);
                    ui::begin_field(&format!("  {pname}##{fi}"));
                    changed |= ui::slider_float(&format!("##p{fi}{pname}"), value, lo, hi);
                }
            }
            if let Some(fi) = remove_fx {
                g.effects.remove(fi);
                changed = true;
            }
            if ui::begin_combo("##addfx", "Add Effect...") {
                for t in AudioMixerAsset::EFFECT_TYPES {
                    if ui::selectable(t, false) {
                        g.effects.push(AudioEffect {
                            effect_type: t.to_string(),
                            params: AudioMixerAsset::default_params(t),
                            bypass: false,
                        });
                        changed = true;
                    }
                }
                ui::end_combo();
            }
            if g.name != "Master" && ui::small_button("Delete Group") {
                remove_group = Some(gi);
            }
            ui::tree_pop();
        }
        if let Some((old, new)) = renamed {
            for o in &mut m.groups {
                if o.parent == old {
                    o.parent = new.clone();
                }
            }
        }
        if let Some(gi) = remove_group {
            let gone = m.groups[gi].name.clone();
            for o in &mut m.groups {
                if o.parent == gone {
                    o.parent.clear();
                }
            }
            m.groups.remove(gi);
            changed = true;
        }
        if ui::button("Add Group") {
            let mut n = "Group".to_string();
            let mut i = 1;
            while m.find(&n).is_some() {
                n = format!("Group {i}");
                i += 1;
            }
            m.groups.push(AudioMixerGroup { name: n, parent: String::new(), volume_db: 0.0, effects: Vec::new() });
            changed = true;
        }

        // ---- snapshots
        ui::separator_text("Snapshots");
        let mut remove_snap = None;
        let values = m.values();
        let mut apply_snap = None;
        for (si, s) in m.snapshots.iter_mut().enumerate() {
            let mut name = s.name.clone();
            ui::set_next_item_width(140.0);
            if ui::input_text(&format!("##sn{si}"), &mut name, 0) {
                s.name = name;
                changed = true;
            }
            ui::same_line();
            if ui::small_button(&format!("Capture##{si}")) {
                s.values = values.clone();
                changed = true;
            }
            if ui::is_item_hovered() {
                ui::set_tooltip("Store the current group volumes and effect settings in this snapshot");
            }
            ui::same_line();
            if ui::small_button(&format!("Apply##{si}")) {
                apply_snap = Some(si);
            }
            ui::same_line();
            if ui::small_button(&format!("x##snap{si}")) {
                remove_snap = Some(si);
            }
            ui::same_line();
            ui::text_disabled(&format!("{} values", s.values.len()));
        }
        if let Some(si) = apply_snap {
            let vals = m.snapshots[si].values.clone();
            for (k, v) in vals {
                m.set(&k, v);
            }
            changed = true;
        }
        if let Some(si) = remove_snap {
            m.snapshots.remove(si);
            changed = true;
        }
        if ui::button("Add Snapshot") {
            let s = AudioSnapshot { name: format!("Snapshot {}", m.snapshots.len() + 1), values: m.values() };
            m.snapshots.push(s);
            changed = true;
        }

        // ---- exposed parameters
        ui::separator_text("Exposed Parameters");
        ui::text_disabled("Scripts: AudioMixer.SetFloat(name, value)");
        let mut remove_exposed = None;
        for (name, key) in &m.exposed {
            if ui::small_button(&format!("x##ex{name}")) {
                remove_exposed = Some(name.clone());
            }
            ui::same_line();
            ui::text(&format!("{name}  ->  {key}"));
        }
        if let Some(n) = remove_exposed {
            m.exposed.remove(&n);
            changed = true;
        }
        if ui::begin_combo("##expose", "Expose...") {
            for key in m.values().keys() {
                if !ui::selectable(key, false) {
                    continue;
                }
                let n: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                m.exposed.insert(n, key.clone());
                changed = true;
            }
            ui::end_combo();
        }

        if changed {
            zengine_audio::save_mixer(&self.engine.db().borrow(), &r, &self.views.audio_editor.mixer_edit);
            if is_project_mixer && e.state() != PlayState::Edit {
                // Hear changes while playing.
                e.audio().borrow_mut().set_mixer(&self.views.audio_editor.mixer_edit);
            }
        }
    }

    /// The import settings of an audio clip (immediate-mode items).
    pub fn draw_audio_clip_inspector(&mut self, path: &str) {
        if self.views.audio_editor.audio_settings_path != path {
            self.views.audio_editor.audio_settings_path = path.to_string();
            let s = zengine_audio::audio_import_settings(&self.db(), path);
            self.views.audio_editor.audio_settings = s.clone();
            self.views.audio_editor.audio_settings_applied = s;
            let abs = self.db().absolute_path(path);
            self.views.audio_editor.audio_info = zengine_audio::clip_info(&abs);
        }
        match &self.views.audio_editor.audio_info {
            Some(i) => {
                let channels = match i.channels {
                    1 => "mono".to_string(),
                    2 => "stereo".to_string(),
                    n => format!("{n} channels"),
                };
                let length = i.duration.map_or(String::new(), |d| format!(", {d:.2} s"));
                ui::text(&format!("{}, {channels}, {} Hz{length}", i.codec, i.sample_rate));
            }
            None => ui::text_colored(Vec4::new(1.0, 0.45, 0.4, 1.0), "Unsupported or damaged audio file."),
        }
        let st = &mut self.views.audio_editor;
        ui::separator_text("Import Settings");
        ui::begin_field("Load Type");
        let mut lt = st.audio_settings.load_type as i32;
        if ui::combo("##load", &mut lt, &["Decompress On Load", "Compressed In Memory", "Streaming"]) {
            st.audio_settings.load_type = LoadType::from_index(lt);
        }
        if ui::is_item_hovered() {
            ui::set_tooltip(
                "Decompress On Load: decoded once, fastest to play, most memory.\n\
                 Compressed In Memory: file kept in memory, decoded while playing.\n\
                 Streaming: read from disk while playing (music, long ambience).",
            );
        }
        ui::begin_field("Force To Mono");
        ui::checkbox("##mono", &mut st.audio_settings.force_to_mono);
        ui::begin_field("Preload Audio Data");
        ui::checkbox("##preload", &mut st.audio_settings.preload_audio_data);
        ui::begin_field("Normalize");
        ui::checkbox("##norm", &mut st.audio_settings.normalize);
        ui::begin_field("Quality");
        ui::slider_float("##aqual", &mut st.audio_settings.quality, 0.0, 1.0);
        if ui::is_item_hovered() {
            ui::set_tooltip("1.0 = full precision; lower values apply PCM quantization (16-bit down to 6-bit).");
        }
        ui::begin_field("Sample Rate Override");
        let sr_label = if st.audio_settings.sample_rate_override == 0 {
            "Preserve".to_string()
        } else {
            format!("{} Hz", st.audio_settings.sample_rate_override)
        };
        if ui::begin_combo("##asr", &sr_label) {
            for rate in [0u32, 22_050, 44_100, 48_000, 96_000] {
                let lbl = if rate == 0 { "Preserve".to_string() } else { format!("{rate} Hz") };
                if ui::selectable(&lbl, rate == st.audio_settings.sample_rate_override) {
                    st.audio_settings.sample_rate_override = rate;
                }
            }
            ui::end_combo();
        }
        ui::begin_disabled(st.audio_settings == st.audio_settings_applied);
        if ui::button("Revert") {
            st.audio_settings = st.audio_settings_applied.clone();
        }
        ui::same_line();
        if ui::button("Apply") {
            let s = self.views.audio_editor.audio_settings.clone();
            if zengine_audio::set_audio_import_settings(&mut self.db(), path, &s) {
                self.views.audio_editor.audio_settings_applied = s;
            }
        }
        ui::end_disabled();
        if let Ok(md) = std::fs::metadata(self.db().absolute_path(path)) {
            ui::text_disabled(&format!("File size {:.1} KB", md.len() as f64 / 1024.0));
        }
    }
}
