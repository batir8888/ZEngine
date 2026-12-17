//! Incremental delta-based undo / redo stack (C++ `UndoStack` in EditorApp.h).
//!
//! Each step stores only the [`SceneDelta`] of objects, hierarchy order, and scene settings that actually changed
//! between commits, recorded copy-on-write by [`Scene`]. Untouched objects in large scenes are never serialized or
//! copied.
//!
//! Multi-agent commits also tag each step with an optional `agent_id`, enabling selective out-of-order undo/redo
//! ([`UndoStack::undo_for`], [`UndoStack::redo_for`]) whenever later steps by other agents touch disjoint objects.

use zengine_scene::{DeltaConflict, Scene, SceneDelta};

/// Failure reason for selective per-agent undo/redo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectiveUndoError {
    NothingToUndo,
    NothingToRedo,
    Conflict { blocked_by: Option<String>, step_label: String, conflict: DeltaConflict },
}

#[derive(Default)]
pub struct UndoStack {
    undo: Vec<SceneDelta>,
    redo: Vec<SceneDelta>,
    undo_labels: Vec<String>,
    redo_labels: Vec<String>,
    undo_agents: Vec<Option<String>>,
    redo_agents: Vec<Option<String>>,
    undo_seqs: Vec<u64>,
    redo_seqs: Vec<u64>,
    next_seq: u64,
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
        self.undo_agents.clear();
        self.redo_agents.clear();
        self.undo_seqs.clear();
        self.redo_seqs.clear();
        scene.reset_recording();
    }

    /// Records the delta of changes since the last reset/commit/undo/redo if anything actually changed.
    pub fn commit(&mut self, scene: &mut Scene, label: &str) -> bool {
        self.commit_for(scene, label, None)
    }

    /// Records a delta attributed to `agent_id`.
    /// When `agent_id` is `Some(id)`, only redo entries belonging to `id` are cleared so other agents keep their
    /// own redo history.
    pub fn commit_for(&mut self, scene: &mut Scene, label: &str, agent_id: Option<&str>) -> bool {
        let delta = scene.take_delta();
        if delta.is_empty() {
            return false;
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        self.undo.push(delta);
        self.undo_labels.push(label.to_string());
        self.undo_agents.push(agent_id.map(str::to_owned));
        self.undo_seqs.push(seq);
        if self.undo.len() > Self::MAX_STEPS {
            self.undo.remove(0);
            self.undo_labels.remove(0);
            self.undo_agents.remove(0);
            self.undo_seqs.remove(0);
        }
        match agent_id {
            None => {
                self.redo.clear();
                self.redo_labels.clear();
                self.redo_agents.clear();
                self.redo_seqs.clear();
            }
            Some(id) => {
                let mut i = 0;
                while i < self.redo_agents.len() {
                    if self.redo_agents[i].as_deref() == Some(id) {
                        self.redo.remove(i);
                        self.redo_labels.remove(i);
                        self.redo_agents.remove(i);
                        self.redo_seqs.remove(i);
                    } else {
                        i += 1;
                    }
                }
            }
        }
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn can_undo_for(&self, agent_id: &str) -> bool {
        self.undo_agents.iter().any(|a| a.as_deref() == Some(agent_id))
    }
    pub fn can_redo_for(&self, agent_id: &str) -> bool {
        self.redo_agents.iter().any(|a| a.as_deref() == Some(agent_id))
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
        self.redo_agents.push(self.undo_agents.pop().unwrap_or(None));
        self.redo_seqs.push(self.undo_seqs.pop().unwrap_or(0));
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
        self.undo_agents.push(self.redo_agents.pop().unwrap_or(None));
        self.undo_seqs.push(self.redo_seqs.pop().unwrap_or(0));
        true
    }

    /// Selectively reverts the latest step committed by `agent_id`.
    ///
    /// If other agents committed steps afterwards, succeeds when all later steps touch disjoint objects
    /// (preserving other agents' work); otherwise returns [`SelectiveUndoError::Conflict`].
    pub fn undo_for(&mut self, scene: &mut Scene, agent_id: &str) -> Result<String, SelectiveUndoError> {
        let Some(idx) = self.undo_agents.iter().rposition(|a| a.as_deref() == Some(agent_id)) else {
            return Err(SelectiveUndoError::NothingToUndo);
        };
        if idx + 1 == self.undo.len() {
            let label = self.undo_labels[idx].clone();
            self.undo(scene);
            return Ok(label);
        }
        for j in (idx + 1)..self.undo.len() {
            let conflict = self.undo[idx].conflict_with(&self.undo[j]);
            if !conflict.is_empty() {
                return Err(SelectiveUndoError::Conflict {
                    blocked_by: self.undo_agents[j].clone(),
                    step_label: self.undo_labels[j].clone(),
                    conflict,
                });
            }
        }
        let delta = self.undo.remove(idx);
        let label = self.undo_labels.remove(idx);
        let agent = self.undo_agents.remove(idx);
        let seq = self.undo_seqs.remove(idx);
        scene.apply_delta_selective(&delta, false);
        self.redo.push(delta);
        self.redo_labels.push(label.clone());
        self.redo_agents.push(agent);
        self.redo_seqs.push(seq);
        Ok(label)
    }

    /// Selectively reapplies the latest undone step belonging to `agent_id`.
    pub fn redo_for(&mut self, scene: &mut Scene, agent_id: &str) -> Result<String, SelectiveUndoError> {
        let Some(idx) = self.redo_agents.iter().rposition(|a| a.as_deref() == Some(agent_id)) else {
            return Err(SelectiveUndoError::NothingToRedo);
        };
        let target_seq = self.redo_seqs[idx];
        let mut later_exists = false;
        for j in 0..self.undo.len() {
            if self.undo_seqs[j] > target_seq {
                later_exists = true;
                let conflict = self.redo[idx].conflict_with(&self.undo[j]);
                if !conflict.is_empty() {
                    return Err(SelectiveUndoError::Conflict {
                        blocked_by: self.undo_agents[j].clone(),
                        step_label: self.undo_labels[j].clone(),
                        conflict,
                    });
                }
            }
        }
        let delta = self.redo.remove(idx);
        let label = self.redo_labels.remove(idx);
        let agent = self.redo_agents.remove(idx);
        self.next_seq += 1;
        let new_seq = self.next_seq;
        let _ = self.redo_seqs.remove(idx);
        if later_exists {
            scene.apply_delta_selective(&delta, true);
        } else {
            scene.apply_delta(&delta, true);
        }
        self.undo.push(delta);
        self.undo_labels.push(label.clone());
        self.undo_agents.push(agent);
        self.undo_seqs.push(new_seq);
        Ok(label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_undo_reverts_only_own_step_when_disjoint() {
        let mut scene = Scene::new();
        let mut stack = UndoStack::new();
        stack.reset(&mut scene);

        let prev = scene.set_id_namespace(Some("agent-a"));
        let a_id = scene.create("Alpha", None);
        scene.restore_id_namespace(prev);
        assert!(stack.commit_for(&mut scene, "Agent[agent-a]: create", Some("agent-a")));

        let prev = scene.set_id_namespace(Some("agent-b"));
        let b_id = scene.create("Beta", None);
        scene.restore_id_namespace(prev);
        assert!(stack.commit_for(&mut scene, "Agent[agent-b]: create", Some("agent-b")));

        assert!(scene.is_alive(a_id) && scene.is_alive(b_id));

        // Agent A undoes its step even though Agent B committed afterwards.
        let step = stack.undo_for(&mut scene, "agent-a").unwrap();
        assert_eq!(step, "Agent[agent-a]: create");
        assert!(!scene.is_alive(a_id), "Alpha was undone");
        assert!(scene.is_alive(b_id), "Beta stays intact");

        // Agent A redoes its step cleanly.
        let redone = stack.redo_for(&mut scene, "agent-a").unwrap();
        assert_eq!(redone, "Agent[agent-a]: create");
        assert!(scene.is_alive(a_id) && scene.is_alive(b_id));
    }

    #[test]
    fn selective_undo_reports_conflict_when_another_agent_edited_same_object() {
        let mut scene = Scene::new();
        let shared = scene.create("Shared", None);
        let mut stack = UndoStack::new();
        stack.reset(&mut scene);

        scene.get_mut(shared).unwrap().name = "ByA".into();
        assert!(stack.commit_for(&mut scene, "Agent[agent-a]: rename", Some("agent-a")));

        scene.get_mut(shared).unwrap().name = "ByB".into();
        assert!(stack.commit_for(&mut scene, "Agent[agent-b]: rename", Some("agent-b")));

        let err = stack.undo_for(&mut scene, "agent-a").unwrap_err();
        match err {
            SelectiveUndoError::Conflict { blocked_by, conflict, .. } => {
                assert_eq!(blocked_by.as_deref(), Some("agent-b"));
                assert_eq!(conflict.objects, vec![shared]);
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(scene.get(shared).unwrap().name, "ByB");
    }
}
