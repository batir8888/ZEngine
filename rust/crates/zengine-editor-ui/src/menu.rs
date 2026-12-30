//! Immediate-mode menu code (begin_menu / menu_item / separator) that is recorded into a `uitk::MenuItem` tree (UI
//! Toolkit menus), or replayed to activate the item the user chose in a recorded menu (its path of item indices)
//! (C++ `MenuAdapter.h` / `.cpp`). Outside a recording or a replay the calls do nothing.
//!
//! Menu code takes the editor by `&mut` (the C++ code captured `this`): [`record`] and [`activate`] take the build
//! code as `&mut dyn FnMut()`, so callers pass a closure over their own state. The recorded items' actions only
//! report the chosen path; the owner replays the menu code with [`activate`] at a safe point (the editor: the start
//! of the next frame).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use zengine_ui::uitk::MenuItem;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Record,
    Activate,
    Titles,
}

pub type ActivateFn = Rc<dyn Fn(&[i32])>;
pub type ShowFn = Rc<dyn Fn(Vec<MenuItem>)>;

struct State {
    mode: Mode,
    /// Record: the item lists being filled (one per open submenu; the last one receives items).
    lists: Vec<Vec<MenuItem>>,
    /// Index of the next item at each depth (Record / Activate).
    path: Vec<i32>,
    activate: Option<ActivateFn>,
    /// Activate: the chosen path.
    target: Vec<i32>,
    /// Menus entered (all modes).
    depth: i32,
    /// Activate: how many leading path entries the entered menus match.
    matched: i32,
    done: bool,
    titles: Vec<(String, bool)>,
    /// Set for popup frames: the popup's id when it records (shown at end_popup).
    popup_recording: Option<String>,
}

impl State {
    fn new(mode: Mode) -> State {
        State {
            mode,
            lists: vec![Vec::new()],
            path: vec![0],
            activate: None,
            target: Vec::new(),
            depth: 0,
            matched: 0,
            done: false,
            titles: Vec::new(),
            popup_recording: None,
        }
    }
}

#[derive(Default)]
struct Globals {
    /// Non-empty while recording / activating (Direct otherwise); popups push their own frame.
    stack: Vec<State>,
    toolkit_enabled: Option<Rc<dyn Fn() -> bool>>,
    show: Option<ShowFn>,
    open_requests: HashSet<String>,
    pending: HashMap<String, Vec<i32>>,
}

thread_local! {
    static G: RefCell<Globals> = RefCell::new(Globals::default());
}

fn with<R>(f: impl FnOnce(&mut Globals) -> R) -> R {
    G.with(|g| f(&mut g.borrow_mut()))
}

/// The label without its "##id" suffix.
pub fn display_text(label: &str) -> String {
    match label.find("##") {
        Some(h) => label[..h].to_string(),
        None => label.to_string(),
    }
}

/// True outside a recording or a replay.
pub fn direct() -> bool {
    with(|g| g.stack.is_empty())
}

fn next_index(s: &mut State) -> i32 {
    let n = s.path.last_mut().expect("path");
    let i = *n;
    *n += 1;
    i
}

fn path_to(s: &State, index: i32) -> Vec<i32> {
    // The counters of the enclosing levels have moved past their submenu (next_index post-increments).
    let mut p: Vec<i32> = s.path[..s.path.len() - 1].iter().map(|&x| x - 1).collect();
    p.push(index);
    p
}

fn at_target(s: &State, index: i32) -> bool {
    !s.done && s.matched == s.depth && s.target.len() as i32 == s.depth + 1 && s.target[s.depth as usize] == index
}

/// A leaf item. Returns true when it is the item being activated (and toggles `toggle`).
fn leaf(label: &str, shortcut: Option<&str>, checked: bool, enabled: bool, toggle: Option<&mut bool>) -> bool {
    let hit = with(|g| {
        let Some(s) = g.stack.last_mut() else { return false };
        if s.mode == Mode::Titles {
            return false;
        }
        let index = next_index(s);
        if s.mode == Mode::Record {
            let p = path_to(s, index);
            let activate = s.activate.clone();
            let it = MenuItem {
                text: display_text(label),
                shortcut: shortcut.unwrap_or("").to_string(),
                checked: toggle.as_ref().map_or(checked, |t| **t),
                enabled,
                action: Some(Rc::new(move || {
                    if let Some(a) = &activate {
                        a(&p);
                    }
                })),
                ..Default::default()
            };
            s.lists.last_mut().expect("list").push(it);
            return false;
        }
        if at_target(s, index) && enabled {
            s.done = true;
            return true;
        }
        false
    });
    if hit && let Some(t) = toggle {
        t.toggle();
    }
    hit
}

pub fn begin_menu(label: &str, enabled: bool) -> bool {
    with(|g| {
        let Some(s) = g.stack.last_mut() else { return false };
        if s.mode == Mode::Titles {
            if s.depth == 0 {
                s.titles.push((display_text(label), enabled));
            }
            return false;
        }
        let index = next_index(s);
        if s.mode == Mode::Record {
            s.lists.last_mut().expect("list").push(MenuItem {
                text: display_text(label),
                enabled,
                ..Default::default()
            });
            if !enabled {
                return false;
            }
            s.lists.push(Vec::new());
            s.path.push(0);
            s.depth += 1;
            return true;
        }
        // Activate: enter only the menus on the chosen path.
        let on_path = s.matched == s.depth && s.depth < s.target.len() as i32 && s.target[s.depth as usize] == index;
        if !on_path || !enabled || s.done {
            return false;
        }
        s.matched += 1;
        s.path.push(0);
        s.depth += 1;
        true
    })
}

pub fn end_menu() {
    with(|g| {
        let Some(s) = g.stack.last_mut() else { return };
        if s.mode == Mode::Titles {
            return;
        }
        if s.mode == Mode::Record {
            let children = s.lists.pop().unwrap_or_default();
            if let Some(parent) = s.lists.last_mut().and_then(|l| l.last_mut()) {
                parent.children = children;
            }
        }
        s.path.pop();
        s.depth -= 1;
        if s.mode == Mode::Activate && s.matched > s.depth {
            s.matched = s.depth;
        }
    });
}

pub fn menu_item(label: &str, shortcut: Option<&str>, selected: bool, enabled: bool) -> bool {
    leaf(label, shortcut, selected, enabled, None)
}
/// An item that toggles `selected` when chosen.
pub fn menu_item_toggle(label: &str, shortcut: Option<&str>, selected: &mut bool, enabled: bool) -> bool {
    leaf(label, shortcut, false, enabled, Some(selected))
}
/// A checkbox row (toggles `value` when chosen).
pub fn checkbox(label: &str, value: &mut bool) -> bool {
    leaf(label, None, false, true, Some(value))
}

pub fn separator() {
    with(|g| {
        let Some(s) = g.stack.last_mut() else { return };
        if s.mode != Mode::Record {
            return;
        }
        let list = s.lists.last_mut().expect("list");
        if list.last().is_some_and(|l| !l.separator) {
            list.push(MenuItem::separator());
        }
    });
}

/// Grey caption row (not selectable).
pub fn caption(text: &str) {
    with(|g| {
        let Some(s) = g.stack.last_mut() else { return };
        if s.mode != Mode::Record {
            return;
        }
        s.lists.last_mut().expect("list").push(MenuItem {
            text: text.to_string(),
            enabled: false,
            ..Default::default()
        });
    });
}

// ------------------------------------------------------------------ popups

/// `enabled` decides per frame whether popups are toolkit menus; `show` displays a recorded menu at the mouse.
pub fn set_toolkit_popups(enabled: Option<Rc<dyn Fn() -> bool>>, show: Option<ShowFn>) {
    with(|g| {
        g.toolkit_enabled = enabled;
        g.show = show;
    });
}

pub fn open_popup(id: &str) {
    with(|g| {
        g.open_requests.insert(id.to_string());
    });
}

/// The frame a popup opens, its body is recorded into a toolkit menu (in place, so the body's locals are
/// available); after the user chooses an item, the next frame replays the same body to run it.
pub fn begin_popup(id: &str) -> bool {
    with(|g| {
        let key = id.to_string();
        if g.open_requests.remove(&key) {
            let mut s = State::new(Mode::Record);
            let k = key.clone();
            s.activate = Some(Rc::new(move |path: &[i32]| {
                let path = path.to_vec();
                let k = k.clone();
                with(|g| {
                    g.pending.insert(k, path);
                });
            }));
            s.popup_recording = Some(key);
            g.stack.push(s);
            return true;
        }
        if let Some(path) = g.pending.remove(&key) {
            let mut s = State::new(Mode::Activate);
            s.target = path;
            s.popup_recording = Some(String::new());
            g.stack.push(s);
            return true;
        }
        false
    })
}

/// Opens on a right click of the last immediate-mode item.
pub fn begin_popup_context_item(id: &str) -> bool {
    if crate::imtk::ui::is_item_clicked(1) {
        open_popup(id);
    }
    begin_popup(id)
}

pub fn end_popup() {
    let (items, show) = with(|g| {
        let Some(pos) = g.stack.iter().rposition(|s| s.popup_recording.is_some()) else { return (None, None) };
        let s = g.stack.remove(pos);
        let recording = s.mode == Mode::Record;
        let mut root = s.lists.into_iter().next().unwrap_or_default();
        while root.last().is_some_and(|i| i.separator) {
            root.pop();
        }
        if recording && !root.is_empty() { (Some(root), g.show.clone()) } else { (None, None) }
    });
    if let (Some(items), Some(show)) = (items, show) {
        show(items);
    }
}

// ------------------------------------------------------------------ record / replay

fn trim(l: &mut Vec<MenuItem>) {
    while l.last().is_some_and(|i| i.separator) {
        l.pop();
    }
    for i in l.iter_mut() {
        trim(&mut i.children);
    }
}

/// Records `build` (which uses the functions above) as menu items. `activate` is called with the chosen item's
/// path; replay it with [`activate`].
pub fn record(build: &mut dyn FnMut(), activate: ActivateFn) -> Vec<MenuItem> {
    let mut s = State::new(Mode::Record);
    s.activate = Some(activate);
    with(|g| g.stack.push(s));
    build();
    let s = with(|g| g.stack.pop()).expect("record state");
    let mut root = s.lists.into_iter().next().unwrap_or_default();
    trim(&mut root);
    root
}

/// Runs `build` so that only the item at `path` reports a click (and checkboxes on it toggle).
pub fn activate(build: &mut dyn FnMut(), path: &[i32]) {
    let mut s = State::new(Mode::Activate);
    s.target = path.to_vec();
    with(|g| g.stack.push(s));
    build();
    with(|g| g.stack.pop());
}

/// Top-level menu titles of a menu bar built by `build` (begin_menu calls at depth 0), with their enabled state.
pub fn titles(build: &mut dyn FnMut()) -> Vec<(String, bool)> {
    with(|g| g.stack.push(State::new(Mode::Titles)));
    build();
    with(|g| g.stack.pop()).map(|s| s.titles).unwrap_or_default()
}

/// Finds an item by its label path ("2D/Rule Tile") in a recorded tree (choose it by running its action).
pub fn find_item<'a>(items: &'a [MenuItem], label_path: &str) -> Option<&'a MenuItem> {
    let mut list = items;
    let parts: Vec<&str> = label_path.split('/').collect();
    for (n, part) in parts.iter().enumerate() {
        let it = list.iter().find(|it| !it.separator && it.text == *part)?;
        if n + 1 == parts.len() {
            return Some(it);
        }
        list = &it.children;
    }
    None
}
