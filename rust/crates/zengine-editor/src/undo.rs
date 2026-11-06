//! Snapshot-based undo/redo of the whole scene (C++ `UndoStack` in EditorApp.h / .cpp). The states are kept as
//! compact JSON text: a scene as a `serde_json::Value` takes about 13 times the memory of its text (10k objects:
//! 44 MB against 3.4 MB per step, docs/BACKLOG.md A-3).

use zengine_core::Json;

#[derive(Default)]
pub struct UndoStack {
    undo: Vec<Box<str>>,
    redo: Vec<Box<str>>,
    undo_labels: Vec<String>,
    redo_labels: Vec<String>,
    current: Box<str>,
}

fn text(state: &Json) -> Box<str> {
    state.to_string().into_boxed_str()
}

fn parse(text: &str) -> Json {
    serde_json::from_str(text).expect("an undo state is JSON text")
}

impl UndoStack {
    pub const MAX_STEPS: usize = 100;

    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the history; `state` is the new current state.
    pub fn reset(&mut self, state: Json) {
        self.undo.clear();
        self.redo.clear();
        self.undo_labels.clear();
        self.redo_labels.clear();
        self.current = text(&state);
    }

    /// Records `state` as a new undo step if it differs from the last recorded state.
    pub fn commit(&mut self, state: Json, label: &str) -> bool {
        let state = text(&state);
        if state == self.current {
            return false;
        }
        self.undo.push(std::mem::replace(&mut self.current, state));
        self.undo_labels.push(label.to_string());
        if self.undo.len() > Self::MAX_STEPS {
            self.undo.remove(0);
            self.undo_labels.remove(0);
        }
        self.redo.clear();
        self.redo_labels.clear();
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    /// The label of the step [`UndoStack::undo`] would revert.
    pub fn undo_label(&self) -> &str {
        self.undo_labels.last().map_or("", |s| s.as_str())
    }
    /// Oldest first.
    pub fn undo_labels(&self) -> &[String] {
        &self.undo_labels
    }
    /// The next redo last.
    pub fn redo_labels(&self) -> &[String] {
        &self.redo_labels
    }
    /// The last recorded state as JSON text.
    pub fn current(&self) -> &str {
        &self.current
    }

    /// Steps back; returns the state to restore.
    pub fn undo(&mut self) -> Option<Json> {
        let prev = self.undo.pop()?;
        self.redo.push(std::mem::replace(&mut self.current, prev));
        self.redo_labels.push(self.undo_labels.pop().unwrap_or_default());
        Some(parse(&self.current))
    }

    /// Steps forward; returns the state to restore.
    pub fn redo(&mut self) -> Option<Json> {
        let next = self.redo.pop()?;
        self.undo.push(std::mem::replace(&mut self.current, next));
        self.undo_labels.push(self.redo_labels.pop().unwrap_or_default());
        Some(parse(&self.current))
    }
}
