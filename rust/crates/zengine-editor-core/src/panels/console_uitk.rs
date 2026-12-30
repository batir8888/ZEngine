//! The Console on UI Toolkit (C++ `ConsoleUITK.cpp`): toolbar (clear, collapse, play/build options, search, level
//! filters with counts), a virtualised log list with collapsed duplicates, double-click to open script locations,
//! a context menu, and a detail pane with clickable call-stack lines.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use zengine_core::log::{self, LogEntry, LogLevel, SyncResult};
use zengine_math::Vec2;
use zengine_ui::uitk::{
    self, EventType, Handle, Label, ListView, MenuItem, PickingMode, ScrollMode, ScrollView, TextField, Toggle,
    VisualElement,
};

use crate::app::EditorApp;
use crate::form::{Form, Queue};
use crate::panels::panels::script_location_in;
use crate::{gui, icons};

const CONSOLE_USS: &str = r#"
.con-toolbar { flex-direction: row; align-items: center; padding: 1px 3px; border-bottom-width: 1px; border-color: var(--line); flex-shrink: 0; flex-wrap: wrap; background-color: var(--bg-header); }
.con-toolbar .unity-button { min-height: 19px; margin: 0 2px; background-color: rgba(0, 0, 0, 0); border-width: 0; }
.con-toolbar .unity-button:hover { background-color: var(--bg-raised); }
.con-toolbar .unity-toggle { margin: 0 6px 0 2px; }
.con-toolbar .unity-toggle .unity-toggle__input { flex-grow: 0; }
.con-search { flex-grow: 1; min-width: 80px; margin: 1px 6px; }
.con-toolbar .con-filter { margin: 0 1px; padding-left: 19px; border-radius: 2px; min-height: 18px; }
.con-filter .unity-toggle__checkmark { width: 0; height: 0; border-width: 0; margin: 0; }
.con-filter .unity-toggle__text { padding: 0 6px 0 1px; }
.con-filter:hover { background-color: var(--bg-raised); }
.con-filter:checked { background-color: var(--button-hover); }
.con-list { flex-grow: 1; }
.con-empty { position: absolute; left: 0; right: 0; top: 46px; -unity-text-align: upper-center; color: var(--text-muted); }
.con-row { flex-direction: row; align-items: center; height: 20px; padding-right: 6px; }
.con-icon { width: 14px; height: 14px; margin: 0 5px 0 2px; flex-shrink: 0; }
.con-row__text { flex-grow: 1; flex-shrink: 1; padding: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.con-row--warn .con-row__text { color: var(--warn); }
.con-row--error .con-row__text { color: var(--error); }
.con-row--exception .con-row__text { color: #FF7AA2; }
.con-badge { padding: 0 6px; border-radius: 8px; background-color: var(--button-hover); color: var(--text-strong); font-size: 85%; margin-left: 4px; }
.con-detail { height: 38%; max-height: 180px; min-height: 48px; flex-shrink: 0; border-top-width: 1px; border-color: var(--line); background-color: var(--bg-chrome); }
.con-detail-content { padding: 4px 6px; }
.con-line { padding: 0; white-space: nowrap; }
.con-line--link { color: var(--accent-strong); cursor: link; }
.con-line--link:hover { color: var(--accent-strong); }
"#;

/// A list row: a log entry and how many identical entries it stands for (collapse).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleRow {
    pub index: usize,
    pub count: i32,
}

/// What the list's callbacks read: the log copy and the rows.
#[derive(Default)]
struct Data {
    cache: Vec<LogEntry>,
    rows: Vec<ConsoleRow>,
}

pub struct State {
    /// The search text.
    pub search: String,
    pub show_info: bool,
    pub show_warn: bool,
    pub show_error: bool,
    /// Follow new messages while the list is scrolled to the bottom.
    pub auto_scroll: bool,
    /// The selected log entry (index into the log copy; -1: none).
    pub selected_log: i32,
    /// The log version the copy is at.
    pub log_version: u64,
    data: Rc<RefCell<Data>>,
    /// Collapse: `(level, message) -> stable group id`.
    groups: HashMap<(i32, String), u32>,
    /// Collapse: `group_id -> index in Data::rows`.
    group_to_row: HashMap<u32, usize>,
    /// Parallel to `Data::rows` when `collapse` is active: `(group_id, (level, message))`.
    row_meta: Vec<(u32, (i32, String))>,
    /// Parallel to `Data::cache` when `collapse` is active: `group_id` or `u32::MAX` if filtered out.
    entry_groups: VecDeque<u32>,
    next_group_id: u32,
    /// Log entries already filtered into rows.
    scanned: usize,
    filter_key: Option<(String, bool, bool, bool, bool)>,
    last_counts: (usize, usize, usize),
    detail_for: i32,
    last_count: usize,
    list: Option<Handle<ListView>>,
    detail: Option<Handle<ScrollView>>,
    empty: Option<Handle<Label>>,
    filters: Vec<Handle<Toggle>>,
    queue: Queue<EditorApp>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            search: String::new(),
            show_info: true,
            show_warn: true,
            show_error: true,
            auto_scroll: true,
            selected_log: -1,
            log_version: log::NO_VERSION,
            data: Rc::default(),
            groups: HashMap::new(),
            group_to_row: HashMap::new(),
            row_meta: Vec::new(),
            entry_groups: VecDeque::new(),
            next_group_id: 0,
            scanned: 0,
            filter_key: None,
            last_counts: (usize::MAX, usize::MAX, usize::MAX),
            detail_for: -2,
            last_count: 0,
            list: None,
            detail: None,
            empty: None,
            filters: Vec::new(),
            queue: Queue::default(),
        }
    }
}

impl State {
    /// The rows the list shows (tests, tools).
    pub fn rows(&self) -> Vec<ConsoleRow> {
        self.data.borrow().rows.clone()
    }
    /// The message of a row's entry.
    pub fn row_message(&self, row: usize) -> Option<String> {
        let d = self.data.borrow();
        d.rows.get(row).and_then(|r| d.cache.get(r.index)).map(|e| e.message.clone())
    }
    /// The lines of the detail pane (empty when hidden).
    pub fn detail_lines(&self) -> Vec<String> {
        match self.detail {
            Some(d) if !d.style().display_none => d.content().children().iter().map(|l| l.text()).collect(),
            _ => Vec::new(),
        }
    }
}

impl EditorApp {
    /// The window content (called inside the Console dock window).
    pub fn draw_uitk_console(&mut self) {
        self.toolkit_window("Console", |f, a| a.build_uitk_console(f), Some(CONSOLE_USS), 0.0, 0.0);
    }

    fn build_uitk_console(&mut self, f: &mut Form<EditorApp>) {
        let q = f.queue();
        self.workspace.console_uitk.queue = q.clone();
        let data = self.workspace.console_uitk.data.clone();
        f.begin_box("con-toolbar");
        f.btn(
            "Clear",
            |a| {
                log::clear();
                a.workspace.console_uitk.log_version = log::NO_VERSION;
                a.workspace.console_uitk.selected_log = -1;
            },
            "",
        );
        let prefs: [(&str, bool, fn(&mut EditorApp) -> &mut bool, &str); 4] = [
            ("Collapse", self.prefs.console_collapse, |a| &mut a.prefs.console_collapse, ""),
            ("Clear on Play", self.prefs.console_clear_on_play, |a| &mut a.prefs.console_clear_on_play, ""),
            ("Clear on Build", self.prefs.console_clear_on_build, |a| &mut a.prefs.console_clear_on_build, ""),
            (
                "Error Pause",
                self.prefs.console_error_pause,
                |a| &mut a.prefs.console_error_pause,
                "Pause Play mode when an error or exception is logged",
            ),
        ];
        for (label, value, field, tip) in prefs {
            let t = f.add(Toggle::new(""));
            t.set_text(label);
            t.set_value(value, false);
            if !tip.is_empty() {
                t.set_tooltip(tip);
            }
            let q = q.clone();
            t.register_callback(EventType::Change, move |e| {
                if e.target != Some(t.el()) {
                    return;
                }
                let v = t.value();
                q.push(move |a: &mut EditorApp| {
                    *field(a) = v;
                    a.save_preferences();
                });
            });
        }
        let search = f.add(TextField::new(""));
        search.set_name("search");
        search.add_class("con-search");
        search.input().set_placeholder("Search...");
        search.set_value(&self.workspace.console_uitk.search, false);
        {
            let q = q.clone();
            search.register_callback(EventType::Change, move |e| {
                if e.target == Some(search.el()) {
                    let v = search.value();
                    q.push(move |a: &mut EditorApp| a.workspace.console_uitk.search = v);
                }
            });
        }
        // Level filters: toggle buttons with the level's icon and its count (like Unity's).
        let filters: [(&str, icons::Id, &str, bool, fn(&mut EditorApp) -> &mut bool); 3] = [
            ("f-info", icons::Id::Info, "Show messages", self.workspace.console_uitk.show_info, |a| {
                &mut a.workspace.console_uitk.show_info
            }),
            ("f-warn", icons::Id::Warning, "Show warnings", self.workspace.console_uitk.show_warn, |a| {
                &mut a.workspace.console_uitk.show_warn
            }),
            ("f-error", icons::Id::Error, "Show errors", self.workspace.console_uitk.show_error, |a| {
                &mut a.workspace.console_uitk.show_error
            }),
        ];
        self.workspace.console_uitk.filters.clear();
        for (name, icon, tip, value, field) in filters {
            let t = f.add(Toggle::new(""));
            t.set_name(name);
            t.set_tooltip(tip);
            t.add_class("con-filter");
            t.set_value(value, false);
            t.set_generate_visual_content(move |p, r| {
                let a = if t.value() { 1.0 } else { 0.45 };
                icons::draw(
                    p,
                    uitk::Rect::new(4.0, (r.h - 13.0) * 0.5, 13.0, 13.0),
                    icon,
                    zengine_math::Color::rgba(1.0, 1.0, 1.0, a),
                );
            });
            let q = q.clone();
            t.register_callback(EventType::Change, move |e| {
                if e.target != Some(t.el()) {
                    return;
                }
                let v = t.value();
                t.mark_dirty_repaint();
                q.push(move |a: &mut EditorApp| *field(a) = v);
            });
            self.workspace.console_uitk.filters.push(t);
        }
        f.end();

        let list = f.add(ListView::new());
        list.set_name("list");
        list.add_class("con-list");
        let empty = f.add(Label::new(""));
        empty.set_name("empty");
        empty.add_class("con-empty");
        empty.set_picking_mode(PickingMode::Ignore);
        list.set_fixed_item_height(20.0);
        list.set_make_item(|| {
            let row = VisualElement::new();
            row.add_class("con-row");
            let raw = row.el();
            let icon = row.add(VisualElement::new());
            icon.add_class("con-icon");
            icon.set_generate_visual_content(move |p, r| {
                let err = raw.has_class("con-row--error") || raw.has_class("con-row--exception");
                let id = if err {
                    icons::Id::Error
                } else if raw.has_class("con-row--warn") {
                    icons::Id::Warning
                } else {
                    icons::Id::Info
                };
                icons::draw(p, r, id, icons::default_tint());
            });
            row.add(Label::new("")).add_class("con-row__text");
            row.add(Label::new("")).add_class("con-badge");
            row.upcast()
        });
        {
            let data = data.clone();
            list.set_bind_item(move |row, i| {
                let d = data.borrow();
                let Some(r) = d.rows.get(i as usize).copied() else { return };
                let Some(e) = d.cache.get(r.index) else { return };
                row.enable_class("con-row--warn", e.level == LogLevel::Warning);
                row.enable_class("con-row--error", e.level == LogLevel::Error);
                row.enable_class("con-row--exception", e.level == LogLevel::Exception);
                row.child_at(0).mark_dirty_repaint();
                let first = e.message.split('\n').next().unwrap_or("");
                row.child_at(1).set_text(&format!("[{:7.2}] {first}", e.timestamp));
                let badge = row.child_at(2);
                badge.set_text(&r.count.to_string());
                badge.set_style("display", if r.count > 1 { "" } else { "none" });
                row.set_user_value("log", r.index);
            });
        }
        {
            let (data, q) = (data.clone(), q.clone());
            list.set_on_selection_changed(move |sel| {
                let idx = sel.first().and_then(|&s| data.borrow().rows.get(s as usize).map(|r| r.index as i32));
                let idx = idx.unwrap_or(-1);
                q.push(move |a: &mut EditorApp| a.workspace.console_uitk.selected_log = idx);
            });
        }
        {
            let (data, q) = (data.clone(), q.clone());
            list.set_on_items_chosen(move |sel| {
                let d = data.borrow();
                let Some(r) = sel.first().and_then(|&s| d.rows.get(s as usize)) else { return };
                let Some(e) = d.cache.get(r.index) else { return };
                if let Some((path, line)) = script_location_in(&e.message) {
                    q.push(move |a: &mut EditorApp| {
                        let file = a.project_root.join(&path);
                        a.open_script(&file, line);
                    });
                }
            });
        }
        {
            let data = data.clone();
            list.register_callback(EventType::ContextClick, move |ev| {
                let mut cur = ev.target;
                while let Some(x) = cur {
                    if x.has_class("con-row") {
                        break;
                    }
                    cur = x.parent();
                }
                let Some(row) = cur else { return };
                let Some(idx) = row.user_value("log").and_then(|v| v.as_u64()) else { return };
                let Some(msg) = data.borrow().cache.get(idx as usize).map(|e| e.message.clone()) else { return };
                let Some(panel) = list.panel() else { return };
                let copy = MenuItem {
                    text: "Copy".into(),
                    action: Some(Rc::new(move || gui::set_clipboard_text(&msg))),
                    ..Default::default()
                };
                uitk::show_menu(&panel, ev.position, vec![copy], 0.0);
            });
        }
        let detail = f.add(ScrollView::new(ScrollMode::VerticalAndHorizontal));
        detail.set_name("detail");
        detail.add_class("con-detail");
        detail.content().add_class("con-detail-content");
        detail.set_style("display", "none");
        f.on_sync(|a| a.sync_uitk_console());
        self.workspace.console_uitk.list = Some(list);
        self.workspace.console_uitk.detail = Some(detail);
        self.workspace.console_uitk.empty = Some(empty);
        // A rebuilt panel shows everything again.
        self.workspace.console_uitk.filter_key = None;
        self.workspace.console_uitk.detail_for = -2;
    }

    /// Per frame before the panel is drawn: the log copy, counts, rows and the detail pane.
    fn sync_uitk_console(&mut self) {
        let (Some(list), Some(detail), Some(empty)) =
            (self.workspace.console_uitk.list, self.workspace.console_uitk.detail, self.workspace.console_uitk.empty)
        else {
            return;
        };
        let st = &mut self.workspace.console_uitk;
        // The log copy is brought up to date incrementally: only new messages are copied and filtered.
        let dropped: i64 = {
            let mut d = st.data.borrow_mut();
            match log::sync(&mut d.cache, &mut st.log_version) {
                SyncResult::Replaced => -1,
                SyncResult::Dropped(n) => n as i64,
            }
        };
        if dropped != 0 && st.selected_log >= 0 {
            st.selected_log =
                if dropped < 0 || (st.selected_log as i64) < dropped { -1 } else { st.selected_log - dropped as i32 };
        }
        let counts = log::count_by_level();
        let triple = (counts.info, counts.warnings, counts.errors);
        if triple != st.last_counts {
            st.last_counts = triple;
            for (t, n) in st.filters.iter().zip([counts.info, counts.warnings, counts.errors]) {
                let text = if n > 999 { "999+".to_string() } else { n.to_string() };
                if t.text_element().text() != text {
                    t.set_text(&text);
                }
            }
        }

        // Rows: refiltered from the start when the filters change or the log was cleared, otherwise new messages
        // are appended (messages that fell off the front of the log update counts / drop rows incrementally,
        // including in Collapse mode without rescanning all 10k entries).
        let collapse = self.prefs.console_collapse;
        let same_filter = st.filter_key.as_ref().is_some_and(|k| {
            k.0 == st.search && k.1 == st.show_info && k.2 == st.show_warn && k.3 == st.show_error && k.4 == collapse
        });
        let refilter = !same_filter || dropped < 0;
        let mut d = st.data.borrow_mut();
        if !refilter && dropped > 0 {
            let n = dropped as usize;
            if collapse {
                let drain = n.min(st.entry_groups.len());
                let mut any_zero = false;
                for _ in 0..drain {
                    if let Some(gid) = st.entry_groups.pop_front()
                        && gid != u32::MAX
                        && let Some(&r) = st.group_to_row.get(&gid)
                    {
                        d.rows[r].count -= 1;
                        if d.rows[r].count <= 0 {
                            any_zero = true;
                        }
                    }
                }
                for r in &mut d.rows {
                    r.index = r.index.saturating_sub(n);
                }
                if any_zero {
                    let mut write = 0usize;
                    let len = d.rows.len();
                    for read in 0..len {
                        if d.rows[read].count > 0 {
                            let gid = st.row_meta[read].0;
                            if write != read {
                                d.rows[write] = d.rows[read];
                                st.row_meta.swap(write, read);
                            }
                            st.group_to_row.insert(gid, write);
                            write += 1;
                        } else {
                            let (gid, ref key) = st.row_meta[read];
                            st.group_to_row.remove(&gid);
                            st.groups.remove(key);
                        }
                    }
                    let removed = len - write;
                    d.rows.truncate(write);
                    st.row_meta.truncate(write);
                    st.last_count = st.last_count.saturating_sub(removed);
                }
                st.scanned -= st.scanned.min(n);
            } else {
                let gone = d.rows.iter().take_while(|r| r.index < n).count();
                d.rows.drain(..gone);
                for r in &mut d.rows {
                    r.index -= n;
                }
                st.scanned -= st.scanned.min(n);
                st.last_count -= st.last_count.min(gone);
            }
        }
        if refilter {
            st.filter_key = Some((st.search.clone(), st.show_info, st.show_warn, st.show_error, collapse));
            d.rows.clear();
            st.groups.clear();
            st.group_to_row.clear();
            st.row_meta.clear();
            st.entry_groups.clear();
            st.next_group_id = 0;
            st.scanned = 0;
        }
        if refilter || dropped != 0 || st.scanned != d.cache.len() {
            let needle = st.search.to_ascii_lowercase();
            let Data { cache, rows } = &mut *d;
            for (i, e) in cache.iter().enumerate().skip(st.scanned) {
                let shown = match e.level {
                    LogLevel::Info => st.show_info,
                    LogLevel::Warning => st.show_warn,
                    LogLevel::Error | LogLevel::Exception => st.show_error,
                };
                if !shown || (!needle.is_empty() && !e.message.to_ascii_lowercase().contains(&needle)) {
                    if collapse {
                        st.entry_groups.push_back(u32::MAX);
                    }
                    continue;
                }
                if collapse {
                    let key = (e.level as i32, e.message.clone());
                    if let Some(&gid) = st.groups.get(&key)
                        && let Some(&r) = st.group_to_row.get(&gid)
                    {
                        rows[r].count += 1;
                        rows[r].index = i;
                        st.entry_groups.push_back(gid);
                        continue;
                    }
                    let gid = st.next_group_id;
                    st.next_group_id = st.next_group_id.wrapping_add(1);
                    if st.next_group_id == u32::MAX {
                        st.next_group_id = 0;
                    }
                    let r = rows.len();
                    st.groups.insert(key.clone(), gid);
                    st.group_to_row.insert(gid, r);
                    st.row_meta.push((gid, key));
                    st.entry_groups.push_back(gid);
                }
                rows.push(ConsoleRow { index: i, count: 1 });
            }
            st.scanned = cache.len();
            let n_rows = rows.len();
            let empty_log = cache.is_empty();
            let sel = rows.iter().position(|r| r.index as i32 == st.selected_log);
            drop(d);
            // Follow new messages while the list is scrolled to the bottom.
            let sv = list.scroll_view();
            let at_bottom = sv.scroll_offset().y >= sv.max_offset().y - 30.0;
            list.set_item_count(n_rows as i32);
            list.refresh_items();
            if st.auto_scroll && at_bottom && n_rows > st.last_count && n_rows > 0 {
                list.scroll_to_item(n_rows as i32 - 1);
            }
            st.last_count = n_rows;
            empty.set_text(if empty_log { "No messages" } else { "No messages match the search and level filters" });
            empty.set_style("display", if n_rows == 0 { "" } else { "none" });
            let indices: Vec<i32> = sel.map(|s| vec![s as i32]).unwrap_or_default();
            list.set_selection(&indices, false);
            if refilter || dropped != 0 {
                st.detail_for = -2; // the selected entry may have moved
            }
        } else {
            drop(d);
        }

        // Detail pane: the full message; script locations open the file at the line.
        let message = {
            let d = st.data.borrow();
            usize::try_from(st.selected_log).ok().and_then(|i| d.cache.get(i)).map(|e| e.message.clone())
        };
        let show = message.is_some();
        if detail.style().display_none == show {
            detail.set_style("display", if show { "" } else { "none" });
        }
        if let Some(message) = message
            && st.detail_for != st.selected_log
        {
            st.detail_for = st.selected_log;
            detail.content().clear();
            for line in message.lines() {
                let l = detail.add(Label::new(line));
                l.add_class("con-line");
                if let Some((path, ln)) = script_location_in(line) {
                    l.add_class("con-line--link");
                    l.set_tooltip(&format!("Open {path}:{ln}"));
                    let q = st.queue.clone();
                    l.register_callback(EventType::Click, move |_| {
                        let path = path.clone();
                        q.push(move |a: &mut EditorApp| {
                            let file = a.project_root.join(&path);
                            a.open_script(&file, ln);
                        });
                    });
                }
            }
            detail.set_scroll_offset(Vec2::new(0.0, 0.0));
        }
    }
}
