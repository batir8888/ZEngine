//! Branching, opt-in authoring history. Direct edits and geometry operations
//! checkpoint the document without its history. Consecutive texture operations
//! store their inputs only and replay against the nearest checkpoint.
use crate::{
    ModelDocument, ModelError, Result,
    paint::{self, BatchReport},
    recipe::RecipeStep,
};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
};
use zengine_core::base64;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum State {
    Snapshot { deflate_base64: String },
    Paint { steps: Vec<RecipeStep> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Revision {
    parent: Option<usize>,
    label: String,
    state: State,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct History {
    head: usize,
    checkpoints: BTreeMap<String, usize>,
    revisions: Vec<Revision>,
}

fn is_paint(step: &RecipeStep) -> bool {
    matches!(
        step,
        RecipeStep::Paint { .. }
            | RecipeStep::PbrPaint(_)
            | RecipeStep::ProjectPaint { .. }
            | RecipeStep::MaterialLayer(_)
            | RecipeStep::PaintPath(_)
    )
}

impl History {
    pub fn is_empty(&self) -> bool {
        self.revisions.is_empty()
    }

    pub(crate) fn paint_steps_mut(&mut self) -> impl Iterator<Item = &mut RecipeStep> {
        self.revisions
            .iter_mut()
            .filter_map(|node| match &mut node.state {
                State::Paint { steps } => Some(steps),
                _ => None,
            })
            .flatten()
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let n = self.revisions.len();
        if self.head >= n.max(1) || self.checkpoints.iter().any(|(s, &i)| s.trim().is_empty() || i >= n) {
            return Err(ModelError::invalid("invalid history head or checkpoint"));
        }
        for (i, node) in self.revisions.iter().enumerate() {
            if node.parent.map_or(i != 0, |p| p >= i) {
                return Err(ModelError::invalid("invalid history parent"));
            }
            if let State::Paint { steps } = &node.state
                && (i == 0 || steps.is_empty() || !steps.iter().all(is_paint))
            {
                return Err(ModelError::invalid("history replay requires paint operations and a base"));
            }
        }
        Ok(())
    }

    pub fn list(&self) -> Value {
        let revisions = self
            .revisions
            .iter()
            .enumerate()
            .map(|(id, node)| {
                let paint = match &node.state {
                    State::Paint { steps } => steps.len(),
                    _ => 0,
                };
                json!({"id":id,"parent":node.parent,"label":node.label,"paint_steps":paint})
            })
            .collect::<Vec<_>>();
        json!({"head":(!self.is_empty()).then_some(self.head),"checkpoints":self.checkpoints,"revisions":revisions})
    }

    pub fn show(&self, id: Option<usize>) -> Result<Value> {
        let id = id.unwrap_or(self.head);
        let node = self.revisions.get(id).ok_or_else(|| ModelError::not_found("missing history revision"))?;
        let steps = match &node.state {
            State::Paint { steps } => Some(steps),
            _ => None,
        };
        Ok(json!({"id":id,"parent":node.parent,"label":node.label,"paint":steps}))
    }

    fn restore(&self, mut id: usize) -> Result<(ModelDocument, BatchReport)> {
        let mut replay = Vec::new();
        let mut doc = loop {
            let revision = self.revisions.get(id).ok_or_else(|| ModelError::not_found("missing history revision"))?;
            match &revision.state {
                State::Snapshot { deflate_base64 } => {
                    let bytes = base64::decode(deflate_base64);
                    let mut data = String::new();
                    DeflateDecoder::new(bytes.as_slice())
                        .take(MAX_SNAPSHOT + 1)
                        .read_to_string(&mut data)
                        .map_err(|e| ModelError::invalid(format!("invalid history snapshot: {e}")))?;
                    if data.len() as u64 > MAX_SNAPSHOT {
                        return Err(ModelError::invalid("history snapshot too large"));
                    }
                    let doc = ModelDocument::from_json_str(&data)?;
                    if !doc.history.is_empty() {
                        return Err(ModelError::invalid("nested history snapshot"));
                    }
                    break doc;
                }
                State::Paint { steps } => {
                    replay.push(steps);
                    id = revision.parent.ok_or_else(|| ModelError::invalid("missing paint base"))?;
                }
            }
        };
        let flat: Vec<RecipeStep> = replay.into_iter().rev().flatten().cloned().collect();
        // Recreate only embedded paint inputs in a single deferred PNG batch (M-108).
        // No arbitrary recipe or file-backed operation is run when switching branches.
        let report = paint::execute_paint_batch(&mut doc, &flat)?;
        Ok((doc, report))
    }

    /// If `target` is a direct descendant of `from` connected purely by `State::Paint` revisions,
    /// returns the ordered delta paint steps so navigation can fast-forward without restoring a snapshot.
    fn paint_delta_path(&self, from: usize, target: usize) -> Option<Vec<RecipeStep>> {
        if target == from {
            return Some(Vec::new());
        }
        let mut chain = Vec::new();
        let mut cur = target;
        while cur != from {
            let rev = self.revisions.get(cur)?;
            match &rev.state {
                State::Paint { steps } => {
                    chain.push(steps);
                    cur = rev.parent?;
                }
                State::Snapshot { .. } => return None,
            }
        }
        Some(chain.into_iter().rev().flatten().cloned().collect())
    }
}

const MAX_SNAPSHOT: u64 = 512 * 1024 * 1024;

impl ModelDocument {
    fn snapshot(&mut self) -> Result<State> {
        // Exclude the revision graph from its own snapshots, including on error.
        let history = std::mem::take(&mut self.history);
        let encoded = self.to_json_string();
        self.history = history;
        let encoded = encoded?;
        if encoded.len() as u64 > MAX_SNAPSHOT {
            return Err(ModelError::invalid("history snapshot exceeds 512 MiB"));
        }
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(encoded.as_bytes()).map_err(|e| ModelError::io(e.to_string()))?;
        let bytes = encoder.finish().map_err(|e| ModelError::io(e.to_string()))?;
        Ok(State::Snapshot { deflate_base64: base64::encode(&bytes) })
    }

    pub fn checkpoint(&mut self, name: &str) -> Result<()> {
        if name.trim().is_empty() || self.history.checkpoints.contains_key(name) {
            return Err(ModelError::invalid("use a unique nonempty checkpoint name"));
        }
        if self.history.is_empty() {
            let state = self.snapshot()?;
            self.history.revisions.push(Revision { parent: None, label: "base".into(), state });
        }
        self.history.checkpoints.insert(name.into(), self.history.head);
        Ok(())
    }

    /// Call once after a successful operation or atomic batch. Passing no
    /// recipe operations records a self-contained snapshot of a direct edit.
    pub fn record_edit(&mut self, label: &str, steps: &[RecipeStep]) -> Result<()> {
        if self.history.is_empty() {
            return Ok(());
        }
        let state = if !steps.is_empty() && steps.iter().all(is_paint) {
            State::Paint { steps: steps.to_vec() }
        } else {
            self.snapshot()?
        };
        let parent = Some(self.history.head);
        self.history.head = self.history.revisions.len();
        self.history.revisions.push(Revision { parent, label: label.into(), state });
        Ok(())
    }

    pub fn navigate(&mut self, action: &str, id: Option<usize>, name: Option<&str>) -> Result<()> {
        self.history.validate()?;
        let h = &self.history;
        if h.is_empty() {
            return Err(ModelError::not_found("empty history; create a checkpoint first"));
        }
        let target = match action {
            "undo" if id.is_none() && name.is_none() => {
                h.revisions[h.head].parent.ok_or_else(|| ModelError::selection("already at history root"))?
            }
            "redo" if name.is_none() => {
                let mut children = h
                    .revisions
                    .iter()
                    .enumerate()
                    .filter(|(i, node)| node.parent == Some(h.head) && id.is_none_or(|v| *i == v));
                let child = children.next().ok_or_else(|| ModelError::selection("no matching redo revision"))?.0;
                if children.next().is_some() {
                    return Err(ModelError::selection("multiple redo branches, specify id"));
                }
                child
            }
            "switch" => match (id, name) {
                (Some(i), None) => i,
                (None, Some(name)) => {
                    *h.checkpoints.get(name).ok_or_else(|| ModelError::not_found("unknown checkpoint"))?
                }
                _ => return Err(ModelError::invalid("switch needs a name or revision id")),
            },
            _ => return Err(ModelError::invalid("use undo, redo [id] or switch with name or id")),
        };
        // Fast-forward incremental replay when moving forward along pure paint revisions (M-108).
        if let Some(delta) = h.paint_delta_path(h.head, target) {
            if !delta.is_empty() {
                paint::execute_paint_batch(self, &delta)?;
            }
            self.history.head = target;
            return Ok(());
        }
        let (mut next, _) = h.restore(target)?;
        next.history = std::mem::take(&mut self.history);
        next.history.head = target;
        *self = next;
        Ok(())
    }

    /// Replaces the paint steps at an earlier `State::Paint` revision and replays the active branch
    /// atomically through `PaintBatch`, reporting affected dirty rectangles (M-108).
    pub fn edit_paint_revision(&mut self, rev_id: usize, steps: Vec<RecipeStep>) -> Result<BatchReport> {
        self.history.validate()?;
        if steps.is_empty() || !steps.iter().all(is_paint) {
            return Err(ModelError::invalid("edit_paint_revision requires non-empty paint steps"));
        }
        let rev =
            self.history.revisions.get(rev_id).ok_or_else(|| ModelError::not_found("missing history revision"))?;
        if !matches!(rev.state, State::Paint { .. }) {
            return Err(ModelError::invalid("can only edit a paint history revision"));
        }
        let mut next_history = self.history.clone();
        next_history.revisions[rev_id].state = State::Paint { steps };
        let head = next_history.head;
        let (mut next_doc, report) = next_history.restore(head)?;
        next_doc.history = next_history;
        *self = next_doc;
        Ok(report)
    }
}
