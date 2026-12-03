//! Incremental delta-based undo / redo stack (C++ `UndoStack` in EditorApp.h).
//!
//! Each step stores only the [`SceneDelta`] of objects, hierarchy order, and scene settings that actually changed
//! between commits, recorded copy-on-write by [`Scene`]. Untouched objects in large scenes are never serialized or
//! copied.

use zengine_scene::{Scene, SceneDelta};

#[derive(Default)]
pub struct UndoStack {
    undo: Vec<SceneDelta>,
    redo: Vec<SceneDelta>,
    undo_labels: Vec<String>,
    redo_labels: Vec<String>,
}

impl UndoStack {
    pub const MAX_STEPS: usize = 100;

    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets history and arms the scene's change recorder at the current state.
    pub fn reset(&mut self, scene: &mut Scene) {
        self.undo.clear();
        self.redo.clear();
        self.undo_labels.clear();
        self.redo_labels.clear();
        scene.reset_recording();
    }

    /// Records the delta of changes since the last reset/commit/undo/redo if anything actually changed.
    pub fn commit(&mut self, scene: &mut Scene, label: &str) -> bool {
        let delta = scene.take_delta();
        if delta.is_empty() {
            return false;
        }
        self.undo.push(delta);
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
    /// All recorded undo labels, oldest first.
    pub fn undo_labels(&self) -> &[String] {
        &self.undo_labels
    }
    /// The label of the step [`UndoStack::redo`] would reapply.
    pub fn redo_label(&self) -> &str {
        self.redo_labels.last().map_or("", |s| s.as_str())
    }
    /// All redo labels, oldest redo step first (next to redo is last).
    pub fn redo_labels(&self) -> &[String] {
        &self.redo_labels
    }

    /// Approximate heap bytes currently held by all undo and redo deltas.
    pub fn approx_bytes(&self) -> usize {
        self.undo.iter().chain(&self.redo).map(SceneDelta::approx_bytes).sum()
    }

    /// Reverts the latest step in-place on `scene`. Returns whether a step was undone.
    pub fn undo(&mut self, scene: &mut Scene) -> bool {
        let Some(delta) = self.undo.pop() else {
            return false;
        };
        scene.apply_delta(&delta, false);
        self.redo.push(delta);
        self.redo_labels.push(self.undo_labels.pop().unwrap_or_default());
        true
    }

    /// Reapplies the latest undone step in-place on `scene`. Returns whether a step was redone.
    pub fn redo(&mut self, scene: &mut Scene) -> bool {
        let Some(delta) = self.redo.pop() else {
            return false;
        };
        scene.apply_delta(&delta, true);
        self.undo.push(delta);
        self.undo_labels.push(self.redo_labels.pop().unwrap_or_default());
        true
    }
}
