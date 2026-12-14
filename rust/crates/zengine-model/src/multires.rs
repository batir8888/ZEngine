//! Non-destructive Catmull-Clark detail layers. Each displacement is stored in the
//! unedited child surface's local frame, never in object space or as a replayed dab.

use crate::modifiers::catmull_clark_once;
use crate::sculpt::{SculptOp, apply_sculpt};
use crate::{BMesh, ModelError, ModelPart, Modifier, Result, VertId};
use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

const MAX_LEVELS: usize = 6;
const MAX_FACES: usize = 2_000_000;
// Ordered pairs keep indices numeric inside serde's internally tagged modifier enum.
type Layer = Vec<(u32, [f32; 3])>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stack {
    topology: u64,
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edit {
    /// Allocate or extend the stack. Lower levels never truncate existing detail.
    #[serde(default)]
    pub levels: Option<usize>,
    /// Zero is the original cage. Default to the finest available level.
    #[serde(default)]
    pub level: Option<usize>,
    #[serde(default)]
    pub sculpt: Option<SculptOp>,
    #[serde(default)]
    pub clear_level: bool,
}

fn signature(mesh: &BMesh) -> u64 {
    // Stable across vertex compaction, unlike hashing the raw vertex IDs.
    let mut ids = vec![0; mesh.vert_slots()];
    for (i, id) in mesh.vert_ids().enumerate() {
        ids[id.0 as usize] = i as u64;
    }
    let mut hash = 0xcbf29ce484222325u64;
    let mut append = |value: u64| {
        hash = (hash ^ value).wrapping_mul(0x100000001b3);
    };
    append(mesh.vert_count() as u64);
    for f in mesh.face_ids() {
        let vs = &mesh.face(f).unwrap().verts;
        append(vs.len() as u64);
        for id in vs {
            append(ids[id.0 as usize]);
        }
    }
    hash
}

fn capacity(mesh: &BMesh, levels: usize) -> Result<()> {
    if !(1..=MAX_LEVELS).contains(&levels) || mesh.face_count() == 0 {
        return Err(ModelError::invalid("multires needs a surface and 1..6 levels"));
    }
    let corners: usize = mesh.face_ids().map(|f| mesh.face(f).unwrap().verts.len()).sum();
    if corners.saturating_mul(4usize.pow((levels - 1) as u32)) > MAX_FACES {
        return Err(ModelError::invalid("multires would exceed two million faces, reduce levels or simplify the cage"));
    }
    if mesh.edge_ids().any(|e| mesh.edge_faces(e).is_empty()) {
        return Err(ModelError::invalid("remove loose edges before multires"));
    }
    Ok(())
}

pub fn stack(part: &ModelPart) -> Option<&Stack> {
    match part.modifiers.first() {
        Some(Modifier::Multires { stack }) => Some(stack),
        _ => None,
    }
}

pub fn validate_part(part: &ModelPart) -> Result<()> {
    if part.modifiers.iter().skip(1).any(|m| matches!(m, Modifier::Multires { .. })) {
        return Err(ModelError::invalid("multires must be the first and only multires modifier"));
    }
    if let Some(s) = stack(part) {
        s.validate(&part.mesh)?;
    }
    Ok(())
}

fn frame(mesh: &BMesh, id: VertId) -> Result<[Vec3; 3]> {
    let n = mesh.vert_normal(id);
    // Choose a topological direction so the tangent rotates with the mesh, even at poles.
    let mut neighbors = mesh.vert_neighbors(id);
    neighbors.sort_unstable();
    for other in neighbors {
        let b = n.cross(mesh.pos(other) - mesh.pos(id)).normalize();
        if b != Vec3::ZERO {
            return Ok([b.cross(n), b, n]);
        }
    }
    Err(ModelError::topology(format!("degenerate detail frame at vertex {}", id.0)))
}

fn restore(mesh: &mut BMesh, layer: &Layer) -> Result<()> {
    let mut offsets = Vec::with_capacity(layer.len());
    for &(index, [x, y, z]) in layer {
        let id = VertId(index);
        let [u, v, n] = frame(mesh, id)?;
        offsets.push((id, u * x + v * y + n * z));
    }
    for (id, delta) in offsets {
        mesh.vert_mut(id).unwrap().pos += delta;
    }
    Ok(())
}

impl Stack {
    fn validate(&self, base: &BMesh) -> Result<()> {
        capacity(base, self.layers.len())?;
        if self.topology != signature(base) {
            return Err(ModelError::topology(
                "multires cage topology changed, apply the modifier before topology edits",
            ));
        }
        let mut verts = base.vert_count();
        let mut edges = base.edge_count();
        let mut faces = base.face_count();
        let mut corners: usize = base.face_ids().map(|f| base.face(f).unwrap().verts.len()).sum();
        for layer in &self.layers {
            verts += edges + faces;
            edges = edges * 2 + corners;
            faces = corners;
            corners *= 4;
            if layer.windows(2).any(|pair| pair[0].0 >= pair[1].0)
                || layer.iter().any(|(id, d)| *id as usize >= verts || !d.iter().all(|v| v.is_finite()))
            {
                return Err(ModelError::invalid("invalid multires displacement"));
            }
        }
        Ok(())
    }

    pub fn evaluate(&self, base: &BMesh, level: usize) -> Result<BMesh> {
        self.validate(base)?;
        if level > self.layers.len() {
            return Err(ModelError::invalid("multires level out of range"));
        }
        let mut mesh = base.clone();
        for layer in &self.layers[..level] {
            mesh = catmull_clark_once(&mesh, true);
            restore(&mut mesh, layer)?;
        }
        Ok(mesh)
    }

    fn edit_level(
        &mut self,
        base: &BMesh,
        level: usize,
        edit: impl FnOnce(&mut BMesh) -> Result<usize>,
    ) -> Result<usize> {
        let parent = self.evaluate(base, level - 1)?;
        let reference = catmull_clark_once(&parent, true);
        drop(parent);
        let mut current = reference.clone();
        restore(&mut current, &self.layers[level - 1])?;
        let moved = edit(&mut current)?;
        let mut layer = Layer::new();
        for id in current.vert_ids() {
            let d = current.pos(id) - reference.pos(id);
            if !d.length().is_finite() {
                return Err(ModelError::invalid("non-finite multires edit"));
            }
            if d.length() > 1e-8 {
                layer.push((id.0, frame(&reference, id)?.map(|axis| axis.dot(d))));
            }
        }
        self.layers[level - 1] = layer;
        Ok(moved)
    }
}

/// Edit only positions. Changes are committed after the whole operation succeeds.
pub(crate) fn edit_positions(
    part: &mut ModelPart,
    level: usize,
    edit: impl FnOnce(&mut BMesh) -> Result<usize>,
) -> Result<usize> {
    if level == 0 {
        let mut mesh = part.mesh.clone();
        let moved = edit(&mut mesh)?;
        part.mesh = mesh;
        return Ok(moved);
    }
    let Some(Modifier::Multires { stack }) = part.modifiers.first_mut() else {
        return Err(ModelError::invalid("create multires levels before displacing a fine surface"));
    };
    if level > stack.layers.len() {
        return Err(ModelError::invalid("multires level out of range"));
    }
    stack.edit_level(&part.mesh, level, edit)
}

pub fn apply(part: &mut ModelPart, op: &Edit) -> Result<(usize, usize, usize)> {
    let previous = stack(part);
    let count = op.levels.or_else(|| previous.map(|s| s.layers.len())).unwrap_or(0);
    capacity(&part.mesh, count)?;
    let level = op.level.unwrap_or(count);
    if level > count || previous.is_some_and(|s| s.layers.len() > count) {
        return Err(ModelError::invalid("cannot truncate multires layers or edit a missing level"));
    }
    if op.clear_level && (level == 0 || op.sculpt.is_some()) {
        return Err(ModelError::invalid("clear_level requires a detail level without a sculpt operation"));
    }
    let mut next = previous.cloned().unwrap_or_else(|| Stack { topology: signature(&part.mesh), layers: Vec::new() });
    next.layers.resize_with(count, Layer::new);
    next.validate(&part.mesh)?;
    let moved = if op.clear_level {
        let layer = &mut next.layers[level - 1];
        let n = layer.len();
        layer.clear();
        n
    } else if let Some(brush) = &op.sculpt {
        if level == 0 {
            edit_positions(part, 0, |m| apply_sculpt(m, brush))?
        } else {
            if matches!(brush, SculptOp::Warp { morph: Some(_), .. }) {
                return Err(ModelError::invalid("create morph targets on the base cage (level 0)"));
            }
            next.edit_level(&part.mesh, level, |m| apply_sculpt(m, brush))?
        }
    } else {
        0
    };
    if let Some(Modifier::Multires { stack }) = part.modifiers.first_mut() {
        *stack = next;
    } else {
        part.modifiers.insert(0, Modifier::Multires { stack: next });
    }
    Ok((count, level, moved))
}
