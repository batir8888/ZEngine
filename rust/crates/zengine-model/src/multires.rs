//! Non-destructive Catmull-Clark detail layers with optional per-level local region refinement (M-51).
//! Each displacement is stored in the unedited child surface's local frame, never in object space
//! or as a replayed dab.

use std::collections::BTreeSet;

use crate::modifiers::{catmull_clark_local, catmull_clark_once};
use crate::sculpt::{SculptOp, apply_sculpt};
use crate::select::{self, FaceQuery};
use crate::{BMesh, FaceId, ModelError, ModelPart, Modifier, Result, VertId};
use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

const MAX_LEVELS: usize = 8;
const MAX_FACES: usize = 2_000_000;
// Ordered pairs keep indices numeric inside serde's internally tagged modifier enum.
type Layer = Vec<(u32, [f32; 3])>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stack {
    topology: u64,
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<Channel>,
    /// Optional per-level local subdivision face masks (sorted parent face IDs).
    /// Empty or `None` entry means global Catmull-Clark subdivision of all faces at that level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Option<Vec<u32>>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Channel {
    pub name: String,
    pub level: usize,
    pub weight: f32,
    deltas: Layer,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    /// Named, independent displacement channel at this subdivision level.
    #[serde(default)]
    pub layer: Option<String>,
    #[serde(default)]
    pub weight: Option<f32>,
    /// Allocate or extend the stack. Lower levels never truncate existing detail.
    #[serde(default)]
    pub levels: Option<usize>,
    /// Zero is the original cage. Default to the finest available level.
    #[serde(default)]
    pub level: Option<usize>,
    /// Optional face selector restricting subdivision of newly allocated levels to a local region
    /// with seamless T-junction-free boundary stitching (M-51).
    #[serde(default)]
    pub region: Option<FaceQuery>,
    #[serde(default)]
    pub sculpt: Option<SculptOp>,
    #[serde(default)]
    pub clear_level: bool,
}

pub(crate) fn signature(mesh: &BMesh) -> u64 {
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

fn capacity_base(mesh: &BMesh, levels: usize) -> Result<()> {
    if !(1..=MAX_LEVELS).contains(&levels) || mesh.face_count() == 0 {
        return Err(ModelError::invalid(format!("multires needs a surface and 1..{MAX_LEVELS} levels")));
    }
    if mesh.edge_ids().any(|e| mesh.edge_faces(e).is_empty()) {
        return Err(ModelError::invalid("remove loose edges before multires"));
    }
    Ok(())
}

fn capacity_global(mesh: &BMesh, levels: usize) -> Result<()> {
    capacity_base(mesh, levels)?;
    let corners: usize = mesh.face_ids().map(|f| mesh.face(f).unwrap().verts.len()).sum();
    if corners.saturating_mul(4usize.saturating_pow((levels - 1) as u32)) > MAX_FACES {
        return Err(ModelError::invalid(
            "multires would exceed two million faces, reduce levels, simplify the cage, or use a local region",
        ));
    }
    Ok(())
}

fn capacity_local(mesh: &BMesh, extra_levels: usize, selected: &[FaceId]) -> Result<()> {
    if selected.is_empty() {
        return Err(ModelError::invalid("multires region selected no faces"));
    }
    let sel_corners: usize = selected.iter().filter_map(|&f| mesh.face(f)).map(|f| f.verts.len()).sum();
    let other_faces = mesh.face_count().saturating_sub(selected.len());
    let est_faces = sel_corners
        .saturating_mul(4usize.saturating_pow(extra_levels.saturating_sub(1) as u32))
        .saturating_add(other_faces);
    if est_faces > MAX_FACES {
        return Err(ModelError::invalid(
            "local multires region would exceed two million faces, narrow the region or reduce levels",
        ));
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
        if mesh.vert(id).is_none() {
            return Err(ModelError::invalid("invalid multires displacement vertex"));
        }
        let [u, v, n] = frame(mesh, id)?;
        offsets.push((id, u * x + v * y + n * z));
    }
    for (id, delta) in offsets {
        mesh.vert_mut(id).unwrap().pos += delta;
    }
    Ok(())
}

fn subdivide_step(mesh: &BMesh, region: Option<&[u32]>) -> BMesh {
    match region {
        None => catmull_clark_once(mesh, true),
        Some(ids) => {
            let set: BTreeSet<FaceId> = ids.iter().map(|&id| FaceId(id)).collect();
            catmull_clark_local(mesh, &set, true).0
        }
    }
}

impl Stack {
    fn region_at(&self, level_idx: usize) -> Option<&[u32]> {
        self.regions.get(level_idx).and_then(|r| r.as_deref())
    }

    fn has_local_regions(&self) -> bool {
        self.regions.iter().any(Option::is_some)
    }

    fn validate(&self, base: &BMesh) -> Result<()> {
        capacity_base(base, self.layers.len())?;
        if self.topology != signature(base) {
            return Err(ModelError::topology(
                "multires cage topology changed, apply the modifier before topology edits",
            ));
        }
        if self.regions.len() > self.layers.len() {
            return Err(ModelError::invalid("multires regions exceed level count"));
        }
        let mut keys = BTreeSet::new();
        if self.channels.iter().any(|c| {
            c.name.is_empty()
                || !(1..=self.layers.len()).contains(&c.level)
                || !(-4.0..=4.0).contains(&c.weight)
                || !keys.insert((c.level, c.name.as_str()))
        }) {
            return Err(ModelError::invalid("invalid multires channel"));
        }

        if !self.has_local_regions() {
            capacity_global(base, self.layers.len())?;
            let mut verts = base.vert_count();
            let mut edges = base.edge_count();
            let mut faces = base.face_count();
            let mut corners: usize = base.face_ids().map(|f| base.face(f).unwrap().verts.len()).sum();
            for (i, layer) in self.layers.iter().enumerate() {
                verts += edges + faces;
                edges = edges * 2 + corners;
                faces = corners;
                corners *= 4;
                for data in
                    std::iter::once(layer).chain(self.channels.iter().filter(|c| c.level == i + 1).map(|c| &c.deltas))
                {
                    if data.windows(2).any(|pair| pair[0].0 >= pair[1].0)
                        || data.iter().any(|(id, d)| *id as usize >= verts || !d.iter().all(|v| v.is_finite()))
                    {
                        return Err(ModelError::invalid("invalid multires displacement"));
                    }
                }
            }
            return Ok(());
        }

        // Local-region stack: validate region mask ordering and displacement finiteness/sorting.
        // Vertex ID bounds are verified against actual subdivided topology during evaluation.
        for (i, layer) in self.layers.iter().enumerate() {
            if let Some(mask) = self.region_at(i)
                && (mask.is_empty() || mask.windows(2).any(|pair| pair[0] >= pair[1]))
            {
                return Err(ModelError::invalid("invalid multires region mask"));
            }
            for data in
                std::iter::once(layer).chain(self.channels.iter().filter(|c| c.level == i + 1).map(|c| &c.deltas))
            {
                if data.windows(2).any(|pair| pair[0].0 >= pair[1].0)
                    || data.iter().any(|(_, d)| !d.iter().all(|v| v.is_finite()))
                {
                    return Err(ModelError::invalid("invalid multires displacement"));
                }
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
        for (index, layer) in self.layers[..level].iter().enumerate() {
            let region = self.region_at(index);
            if let Some(mask) = region {
                let fslots = mesh.face_slots() as u32;
                if mask.iter().any(|&id| id >= fslots || mesh.face(FaceId(id)).is_none()) {
                    return Err(ModelError::invalid("multires region face out of range"));
                }
            }
            mesh = subdivide_step(&mesh, region);
            if mesh.face_count() > MAX_FACES {
                return Err(ModelError::invalid("multires exceeded two million faces"));
            }
            let mut active = self.channels.iter().filter(|c| c.level == index + 1 && c.weight != 0.).peekable();
            if active.peek().is_none() {
                restore(&mut mesh, layer)?;
                continue;
            }
            // Add in a single unmodified tangent frame, never in the frame
            // left behind by a preceding channel.
            let mut sum = layer.iter().copied().collect::<std::collections::BTreeMap<_, _>>();
            for channel in active {
                for &(id, d) in &channel.deltas {
                    let x = sum.entry(id).or_default();
                    for k in 0..3 {
                        x[k] += d[k] * channel.weight;
                    }
                }
            }
            restore(&mut mesh, &sum.into_iter().collect())?;
        }
        Ok(mesh)
    }

    fn edit_level(
        &mut self,
        base: &BMesh,
        level: usize,
        channel: Option<usize>,
        edit: impl FnOnce(&mut BMesh) -> Result<usize>,
    ) -> Result<usize> {
        let parent = self.evaluate(base, level - 1)?;
        let mut mesh = subdivide_step(&parent, self.region_at(level - 1));
        drop(parent);

        // Save only reference positions (12 bytes/vert) instead of cloning the full BMesh.
        let ref_pos: Vec<Vec3> =
            (0..mesh.vert_slots()).map(|i| mesh.vert(VertId(i as u32)).map_or(Vec3::ZERO, |v| v.pos)).collect();

        let target = if let Some(i) = channel { &mut self.channels[i].deltas } else { &mut self.layers[level - 1] };
        restore(&mut mesh, target)?;
        let moved = edit(&mut mesh)?;

        let mut diffs: Vec<(VertId, Vec3)> = Vec::new();
        for id in mesh.vert_ids() {
            let d = mesh.pos(id) - ref_pos[id.0 as usize];
            if !d.length().is_finite() {
                return Err(ModelError::invalid("non-finite multires edit"));
            }
            if d.length() > 1e-8 {
                diffs.push((id, d));
            }
        }

        // Restore reference positions in place so tangent frames are computed on the unedited surface
        // and only for vertices that actually have non-zero displacements.
        for id in mesh.vert_ids().collect::<Vec<_>>() {
            mesh.vert_mut(id).unwrap().pos = ref_pos[id.0 as usize];
        }

        let mut layer = Layer::with_capacity(diffs.len());
        for (id, d) in diffs {
            layer.push((id.0, frame(&mesh, id)?.map(|axis| axis.dot(d))));
        }
        *target = layer;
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
    stack.edit_level(&part.mesh, level, None, edit)
}

pub fn apply(part: &mut ModelPart, op: &Edit) -> Result<(usize, usize, usize)> {
    let previous = stack(part);
    let prev_len = previous.map_or(0, |s| s.layers.len());
    let count = op.levels.or_else(|| previous.map(|s| s.layers.len())).unwrap_or(0);
    capacity_base(&part.mesh, count)?;
    let level = op.level.unwrap_or(count);
    if level > count || prev_len > count {
        return Err(ModelError::invalid("cannot truncate multires layers or edit a missing level"));
    }
    if op.clear_level && (level == 0 || op.sculpt.is_some()) {
        return Err(ModelError::invalid("clear_level requires a detail level without a sculpt operation"));
    }

    let mut next = previous.cloned().unwrap_or_else(|| Stack {
        topology: signature(&part.mesh),
        layers: Vec::new(),
        channels: Vec::new(),
        regions: Vec::new(),
    });

    if count > prev_len {
        let extra = count - prev_len;
        if let Some(query) = &op.region {
            // Evaluate parent surface at `prev_len`, select region faces, and propagate child face IDs
            // across all newly allocated levels so only the selected region is subdivided.
            let mut cur_mesh = if prev_len == 0 { part.mesh.clone() } else { next.evaluate(&part.mesh, prev_len)? };
            let selected = select::select_faces(&cur_mesh, query)?;
            capacity_local(&cur_mesh, extra, &selected)?;

            if next.regions.len() < prev_len {
                next.regions.resize(prev_len, None);
            }
            let mut cur_ids: Vec<u32> = selected.iter().map(|f| f.0).collect();
            cur_ids.sort_unstable();
            cur_ids.dedup();
            for step_i in 0..extra {
                next.regions.push(Some(cur_ids.clone()));
                if step_i + 1 < extra {
                    let set: BTreeSet<FaceId> = cur_ids.iter().map(|&id| FaceId(id)).collect();
                    let (sub, children) = catmull_clark_local(&cur_mesh, &set, true);
                    if sub.face_count() > MAX_FACES {
                        return Err(ModelError::invalid(
                            "local multires region exceeded two million faces, narrow the region or reduce levels",
                        ));
                    }
                    cur_mesh = sub;
                    cur_ids = children;
                }
            }
        } else if next.has_local_regions() {
            // Extending a local-region stack without a new query subdivides all faces at the new level
            // (or stays within MAX_FACES); keep `regions` aligned with `layers`.
            next.regions.resize(count, None);
        } else {
            capacity_global(&part.mesh, count)?;
        }
        next.layers.resize_with(count, Layer::new);
    }

    if !next.has_local_regions() {
        next.regions.clear();
    }

    next.validate(&part.mesh)?;
    if op.sculpt.as_ref().is_some_and(SculptOp::changes_topology) {
        return Err(ModelError::topology("dynamic topology requires a mesh without multires"));
    }
    let channel = if let Some(name) = &op.layer {
        if level == 0 || name.trim().is_empty() || op.weight.is_some_and(|x| !(-4.0..=4.0).contains(&x)) {
            return Err(ModelError::invalid("use a non-empty layer at level >= 1 with weight in -4..4"));
        }
        let idx = if let Some(i) = next.channels.iter().position(|c| c.level == level && c.name == *name) {
            i
        } else {
            if op.sculpt.is_none() {
                return Err(ModelError::not_found("unknown multires layer"));
            }
            next.channels.push(Channel { name: name.clone(), level, weight: 1., deltas: Vec::new() });
            next.channels.len() - 1
        };
        if let Some(weight) = op.weight {
            next.channels[idx].weight = weight;
        }
        Some(idx)
    } else {
        if op.weight.is_some() {
            return Err(ModelError::invalid("weight requires a named layer"));
        }
        None
    };
    let moved = if op.clear_level {
        if let Some(i) = channel {
            next.channels.remove(i).deltas.len()
        } else {
            let count = next.channels.iter().filter(|c| c.level == level).map(|c| c.deltas.len()).sum::<usize>();
            next.channels.retain(|c| c.level != level);
            count + std::mem::take(&mut next.layers[level - 1]).len()
        }
    } else if let Some(brush) = &op.sculpt {
        if level == 0 {
            edit_positions(part, 0, |m| apply_sculpt(m, brush))?
        } else {
            if matches!(brush, SculptOp::Warp { morph: Some(_), .. }) {
                return Err(ModelError::invalid("create morph targets on the base cage (level 0)"));
            }
            next.edit_level(&part.mesh, level, channel, |m| apply_sculpt(m, brush))?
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
