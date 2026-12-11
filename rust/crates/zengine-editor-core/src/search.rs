//! Unified search (C++ `Search.cpp`, FR-COL-01): one box (Ctrl+K) for commands and menu items, scene objects,
//! assets and settings. Filters: "h:" scene only, "p:" assets only, ">" or "m:" commands only, "s:" settings
//! only, "t:Type" asset type or component/script class, "tag:Name" object tag. Results are ranked by a fuzzy
//! subsequence match.

use zengine_core::ObjectId;

use crate::app::EditorApp;

/// Kinds of [`SearchHit`].
pub const HIT_COMMAND: i32 = 0;
pub const HIT_OBJECT: i32 = 1;
pub const HIT_ASSET: i32 = 2;
pub const HIT_SETTING: i32 = 3;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchHit {
    pub score: i32,
    /// 0 command, 1 object, 2 asset, 3 setting.
    pub kind: i32,
    pub label: String,
    pub detail: String,
    pub key: String,
    pub id: ObjectId,
}

/// The Search popup's state.
pub struct SearchState {
    pub text: String,
    pub focus: bool,
    pub hits: Vec<SearchHit>,
    pub selected: i32,
    /// A hit clicked in the list (-1: none).
    pub activate: i32,
    /// The popup was shown last frame.
    pub shown: bool,
}

impl Default for SearchState {
    fn default() -> Self {
        Self { text: String::new(), focus: false, hits: Vec::new(), selected: 0, activate: -1, shown: false }
    }
}

const SETTINGS_SECTIONS: [&str; 12] = [
    "Player",
    "Editor",
    "Script Execution Order",
    "Audio",
    "Graphics",
    "Quality",
    "Physics",
    "Time",
    "Tags & Layers",
    "Tags",
    "Sorting Layers",
    "Layers & Collision Matrix",
];

/// Subsequence match with bonuses for contiguous runs and word starts; < 0 = no match. `pattern` is lower case.
pub fn fuzzy_score(text: &str, pattern: &str) -> i32 {
    if pattern.is_empty() {
        return 1;
    }
    let t: Vec<u8> = text.bytes().map(|c| c.to_ascii_lowercase()).collect();
    let orig = text.as_bytes();
    let p = pattern.as_bytes();
    let (mut pi, mut score, mut run) = (0usize, 0i32, 0i32);
    for i in 0..t.len() {
        if pi >= p.len() {
            break;
        }
        if t[i] == p[pi] {
            pi += 1;
            run += 1;
            score += 2 + run * 3;
            let word_start = i == 0
                || matches!(t[i - 1], b' ' | b'/' | b'_' | b'.')
                || (orig[i].is_ascii_uppercase() && i > 0 && orig[i - 1].is_ascii_lowercase());
            if word_start {
                score += 8;
            }
        } else {
            run = 0;
        }
    }
    if pi < p.len() {
        return -1;
    }
    let lower = String::from_utf8_lossy(&t);
    if lower.contains(pattern) {
        score += 25;
    }
    score - t.len() as i32 / 8
}

impl EditorApp {
    pub fn open_search(&mut self) {
        self.show.search = true;
        self.search.focus = true;
        self.search.selected = 0;
    }

    pub fn draw_search(&mut self) {
        if self.show.search {
            self.draw_search_uitk();
        }
    }

    /// The hits for the search text, best first (at most 60).
    pub fn search_hits(&mut self) -> Vec<SearchHit> {
        let (mut only_scene, mut only_assets, mut only_commands, mut only_settings) = (false, false, false, false);
        let (mut ty, mut tag, mut words) = (String::new(), String::new(), String::new());
        {
            let mut q = self.search.text.as_str();
            if let Some(rest) = q.strip_prefix('>') {
                only_commands = true;
                q = rest;
            }
            for tok in q.split(' ') {
                let lt = tok.to_lowercase();
                if lt == "h:" {
                    only_scene = true;
                } else if lt == "p:" {
                    only_assets = true;
                } else if lt == "m:" {
                    only_commands = true;
                } else if lt == "s:" {
                    only_settings = true;
                } else if let Some(t) = lt.strip_prefix("t:") {
                    ty = t.to_string();
                } else if lt.starts_with("tag:") {
                    tag = tok[4..].to_string();
                } else if !tok.is_empty() {
                    if !words.is_empty() {
                        words.push(' ');
                    }
                    words += &lt;
                }
            }
        }
        let any = !only_scene && !only_assets && !only_commands && !only_settings;
        let filters_only = words.is_empty() && (!ty.is_empty() || !tag.is_empty());
        let mut hits = Vec::new();
        if (any || only_commands) && ty.is_empty() && tag.is_empty() && (!words.is_empty() || only_commands) {
            for c in &self.shortcuts.commands {
                let s = fuzzy_score(&c.id, &words);
                if s >= 0 {
                    hits.push(SearchHit {
                        score: s + 5,
                        kind: HIT_COMMAND,
                        label: c.id.clone(),
                        detail: self.shortcut_binding(&c.id).to_text(),
                        key: c.id.clone(),
                        id: 0,
                    });
                }
            }
            self.refresh_script_menus();
            for m in &self.script_menus {
                if m.path.starts_with("CONTEXT/") {
                    continue;
                }
                let s = fuzzy_score(&m.path, &words);
                if s >= 0 {
                    let id = format!("Menu/{}", m.path);
                    hits.push(SearchHit {
                        score: s + 5,
                        kind: HIT_COMMAND,
                        label: m.path.clone(),
                        detail: self.shortcut_binding(&id).to_text(),
                        key: id,
                        id: 0,
                    });
                }
            }
        }
        if (any || only_scene) && (!words.is_empty() || filters_only || only_scene) {
            let scene = self.scene();
            for &id in scene.objects() {
                let Some(go) = scene.get(id) else { continue };
                if !tag.is_empty() && go.tag.to_lowercase() != tag.to_lowercase() {
                    continue;
                }
                if !ty.is_empty() {
                    let has = go.components().iter().any(|&c| {
                        let Some(e) = scene.component(c) else { return false };
                        if e.data.type_name().to_lowercase() == ty {
                            return true;
                        }
                        if let Some(sc) = e.data.downcast_ref::<zengine_scene::components::ScriptComponent>() {
                            let st = sc.script_type.to_lowercase();
                            return st == ty || st.rsplit('.').next() == Some(ty.as_str());
                        }
                        false
                    });
                    if !has {
                        continue;
                    }
                }
                let s = fuzzy_score(&go.name, &words);
                if s < 0 {
                    continue;
                }
                let mut path = String::new();
                let mut p = scene.transform(id).parent();
                while let Some(pid) = p {
                    path = format!("{}/{path}", scene.get(pid).map(|g| g.name.as_str()).unwrap_or(""));
                    p = scene.transform(pid).parent();
                }
                hits.push(SearchHit {
                    score: s,
                    kind: HIT_OBJECT,
                    label: go.name.clone(),
                    detail: if path.is_empty() { "Scene".into() } else { path },
                    key: String::new(),
                    id,
                });
            }
        }
        if (any || only_assets) && (!words.is_empty() || filters_only || only_assets) {
            let db = self.db();
            for r in db.all() {
                if r.is_folder && ty != "folder" {
                    continue;
                }
                if !ty.is_empty()
                    && r.asset_type.name().to_lowercase() != ty
                    && !(ty == "script" && r.asset_type == zengine_assets::AssetType::Script)
                {
                    continue;
                }
                if !tag.is_empty() {
                    continue;
                }
                let name = r.path.rsplit('/').next().unwrap_or(&r.path).to_string();
                let mut s = fuzzy_score(&name, &words);
                if s < 0 {
                    s = fuzzy_score(&r.path, &words) - 10;
                }
                if s < 0 && !words.is_empty() {
                    continue;
                }
                hits.push(SearchHit {
                    score: s.max(0),
                    kind: HIT_ASSET,
                    label: name,
                    detail: r.path.clone(),
                    key: r.path.clone(),
                    id: 0,
                });
            }
        }
        if (any || only_settings) && ty.is_empty() && tag.is_empty() && (!words.is_empty() || only_settings) {
            for sname in SETTINGS_SECTIONS {
                let label = format!("Project Settings/{sname}");
                let s = fuzzy_score(&label, &words);
                if s >= 0 {
                    hits.push(SearchHit {
                        score: s,
                        kind: HIT_SETTING,
                        label,
                        detail: String::new(),
                        key: sname.into(),
                        id: 0,
                    });
                }
            }
            for p in ["Preferences/General (theme, console, script changes)", "Preferences/Shortcuts"] {
                let s = fuzzy_score(p, &words);
                if s >= 0 {
                    hits.push(SearchHit {
                        score: s,
                        kind: HIT_SETTING,
                        label: p.into(),
                        detail: String::new(),
                        key: "prefs".into(),
                        id: 0,
                    });
                }
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(60);
        hits
    }

    pub fn activate_search_hit(&mut self, hit: &SearchHit) {
        self.show.search = false;
        match hit.kind {
            HIT_COMMAND => {
                self.run_command(&hit.key);
            }
            HIT_OBJECT => {
                self.select(hit.id);
                self.focus_selection();
            }
            HIT_ASSET => {
                let is_scene =
                    self.db().find_by_path(&hit.key).is_some_and(|r| r.asset_type == zengine_assets::AssetType::Scene);
                if is_scene {
                    self.request_open_scene(&hit.key);
                } else {
                    self.selected_asset = hit.key.clone();
                    self.selected = 0;
                    self.extra_selection.clear();
                    if let Some(i) = hit.key.rfind('/') {
                        self.current_folder = hit.key[..i].to_string();
                    }
                    self.show.project = true;
                    self.show.inspector = true;
                }
            }
            HIT_SETTING => {
                if hit.key == "prefs" {
                    if hit.label.contains("Shortcuts") {
                        self.show.shortcuts = true;
                    } else {
                        self.show.prefs = true;
                    }
                } else {
                    self.show.settings = true;
                    self.settings_section = hit.key.clone();
                }
            }
            _ => {}
        }
        self.search.text.clear();
    }
}
