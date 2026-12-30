//! Parametric sculpt brushes (`grab`, `inflate`, `smooth` Taubin/Laplacian, `flatten`, `scrape`,
//! `crease`, `pinch`, `clay`, polyline strokes) with axis symmetry and tag masks, plus `shrinkwrap`
//! surface projection for retopology and layered clothing.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use zengine_core::FastMap;
use zengine_math::Vec3;

use crate::bmesh::{BMesh, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::ops::{Axis, Falloff};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "brush", rename_all = "snake_case")]
pub enum SculptOp {
    Detail(Box<crate::detail::Detail>),
    Shape {
        kind: ShapeKind,
        #[serde(flatten)]
        path: crate::stroke::BrushPath,
        #[serde(default = "default_one")]
        strength: f32,
        #[serde(default)]
        direction: [f32; 3],
        #[serde(default)]
        mask_tag: Option<String>,
        #[serde(default)]
        lock_boundary: bool,
    },
    /// Smoothly fit local landmarks and optionally store the deformation as a named blend shape.
    Warp {
        controls: Vec<crate::warp::Control>,
        radius: f32,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
        #[serde(default)]
        morph: Option<String>,
    },
    /// Continuous, pressure-sensitive raised or incised relief. Each vertex is displaced once.
    Relief {
        #[serde(flatten)]
        path: crate::stroke::BrushPath,
        height: f32,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Grab {
        center: [f32; 3],
        radius: f32,
        offset: [f32; 3],
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Inflate {
        center: [f32; 3],
        radius: f32,
        amount: f32,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Smooth {
        center: [f32; 3],
        radius: f32,
        #[serde(default = "default_half")]
        strength: f32,
        #[serde(default = "default_three")]
        iterations: u32,
        /// Uses Taubin lambda/mu filter to smooth surface noise without shrinking volume.
        #[serde(default = "default_true")]
        preserve_volume: bool,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Flatten {
        center: [f32; 3],
        radius: f32,
        #[serde(default = "default_one")]
        strength: f32,
        #[serde(default)]
        plane_normal: Option<[f32; 3]>,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Scrape {
        center: [f32; 3],
        radius: f32,
        #[serde(default = "default_one")]
        strength: f32,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Crease {
        center: [f32; 3],
        radius: f32,
        depth: f32,
        #[serde(default = "default_half")]
        pinch: f32,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Pinch {
        center: [f32; 3],
        radius: f32,
        #[serde(default = "default_half")]
        strength: f32,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    Clay {
        center: [f32; 3],
        radius: f32,
        height: f32,
        #[serde(default = "default_half")]
        strength: f32,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
    /// Applies a brush continuously along a 3D stroke path (e.g. brow ridge, jaw, crease, fold).
    Stroke {
        kind: StrokeBrushKind,
        points: Vec<[f32; 3]>,
        radius: f32,
        amount: f32,
        #[serde(default = "default_quarter")]
        spacing: f32,
        #[serde(default)]
        falloff: Falloff,
        #[serde(default)]
        symmetry: Option<Axis>,
        #[serde(default)]
        mask_tag: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeBrushKind {
    Inflate,
    Crease,
    Smooth,
    Flatten,
    Clay,
    Pinch,
}

fn default_half() -> f32 {
    0.5
}
fn default_quarter() -> f32 {
    0.25
}
fn default_one() -> f32 {
    1.0
}
fn default_three() -> u32 {
    3
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Elastic,
    SnakeHook,
    Smear,
    Boundary,
    Pose,
    SlideRelax,
    DrawSharp,
    ClayStrips,
    Layer,
}

impl SculptOp {
    pub fn changes_topology(&self) -> bool {
        matches!(self,Self::Detail(brush) if brush.max_edge.is_some())
    }
}

pub fn sculpt_part(part: &mut crate::ModelPart, op: &SculptOp) -> Result<usize> {
    if op.changes_topology() && crate::multires::stack(part).is_some() {
        return Err(ModelError::topology("apply multires before dynamic topology"));
    }
    apply_sculpt(&mut part.mesh, op)
}

/// Applies a sculpt brush operation, returning the number of displaced vertices.
pub fn apply_sculpt(mesh: &mut BMesh, op: &SculptOp) -> Result<usize> {
    match op {
        SculptOp::Detail(brush) => brush.apply(mesh),
        SculptOp::Shape { kind, path, strength, direction, mask_tag, lock_boundary } => {
            if !strength.is_finite() || !v3(*direction).length().is_finite() {
                return Err(ModelError::invalid("non-finite brush settings"));
            }
            let footprint = crate::stroke::Footprint::new(path, mesh, &mut None, false)?;
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let center = v3(path.points[0]);
            let mut deltas = Vec::new();
            for id in mesh.vert_ids() {
                if mask.as_ref().is_some_and(|s| !s.contains(&id)) || (*lock_boundary && mesh.is_boundary_vert(id)) {
                    continue;
                }
                let p = mesh.pos(id);
                let normal = mesh.vert_normal(id);
                let w = footprint.vertex(id, p, normal);
                if w <= 0. {
                    continue;
                }
                let mut d = v3(*direction);
                let mut pivot = center;
                if let Some(axis) = path.symmetry
                    && (axis.mirror(center) - p).length() < (center - p).length()
                {
                    d = axis.mirror(d);
                    pivot = axis.mirror(center)
                }
                let tangent = |v: Vec3| v - normal * v.dot(normal);
                let delta = match kind {
                    ShapeKind::Elastic => d * (w * w * (3. - 2. * w)),
                    ShapeKind::SnakeHook => d * w.sqrt(),
                    ShapeKind::Smear => tangent(d) * w,
                    ShapeKind::Boundary => {
                        if mesh.is_boundary_vert(id) {
                            d * w
                        } else {
                            continue;
                        }
                    }
                    ShapeKind::Pose => {
                        let r = d.length();
                        if r < 1e-8 {
                            continue;
                        }
                        zengine_math::Quat::angle_axis(r * w, d / r).rotate(p - pivot) - (p - pivot)
                    }
                    ShapeKind::SlideRelax => {
                        let neighbors = mesh.vert_neighbors(id);
                        if neighbors.is_empty() {
                            continue;
                        }
                        let sum = neighbors.iter().fold(Vec3::ZERO, |a, &v| a + mesh.pos(v));
                        tangent(sum / neighbors.len() as f32 - p) * w
                    }
                    ShapeKind::DrawSharp => normal * (w * w * w * path.radius),
                    ShapeKind::ClayStrips => normal * (w * 4.).min(1.) * path.radius,
                    ShapeKind::Layer => {
                        let axis = d.normalize();
                        if axis == Vec3::ZERO {
                            return Err(ModelError::invalid("layer requires a nonzero offset"));
                        }
                        axis * ((d.length() - (p - pivot).dot(axis)).max(0.) * w)
                    }
                };
                if delta != Vec3::ZERO {
                    deltas.push((id, delta * *strength))
                }
            }
            if deltas.is_empty() {
                return Err(ModelError::selection("empty shape brush footprint or zero displacement"));
            }
            for &(id, d) in &deltas {
                mesh.vert_mut(id).unwrap().pos += d
            }
            Ok(deltas.len())
        }
        SculptOp::Warp { controls, radius, symmetry, mask_tag, morph } => {
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            crate::warp::warp(mesh, controls, *radius, *symmetry, mask.as_ref(), morph.as_deref())
        }
        SculptOp::Relief { path, height, mask_tag } => {
            let footprint = crate::stroke::Footprint::new(path, mesh, &mut None, false)?;
            if !height.is_finite() {
                return Err(ModelError::invalid("relief height must be finite"));
            }
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            if mask.as_ref().is_some_and(BTreeSet::is_empty) {
                return Err(ModelError::selection("empty relief mask"));
            }
            // Freeze positions and normals for the duration of a stroke. This avoids
            // dependence on vertex iteration order and double hits across the mirror plane.
            let mut displacements = Vec::new();
            for id in mesh.vert_ids() {
                if mask.as_ref().is_some_and(|set| !set.contains(&id)) {
                    continue;
                }
                let normal = mesh.vert_normal(id);
                let amount = footprint.vertex(id, mesh.pos(id), normal) * height;
                if amount != 0.0 && normal != Vec3::ZERO {
                    displacements.push((id, normal * amount));
                }
            }
            for &(id, delta) in &displacements {
                mesh.vert_mut(id).unwrap().pos += delta;
            }
            Ok(displacements.len())
        }
        SculptOp::Grab { center, radius, offset, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let o = v3(*offset);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_grab(mesh, c, *radius, o, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_grab(mesh, ax.mirror(c), *radius, ax.mirror(o), *falloff, &mask);
            }
            Ok(n)
        }
        SculptOp::Inflate { center, radius, amount, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_inflate(mesh, c, *radius, *amount, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_inflate(mesh, ax.mirror(c), *radius, *amount, *falloff, &mask);
            }
            Ok(n)
        }
        SculptOp::Smooth { center, radius, strength, iterations, preserve_volume, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_smooth(mesh, c, *radius, *strength, *iterations, *preserve_volume, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_smooth(
                    mesh,
                    ax.mirror(c),
                    *radius,
                    *strength,
                    *iterations,
                    *preserve_volume,
                    *falloff,
                    &mask,
                );
            }
            Ok(n)
        }
        SculptOp::Flatten { center, radius, strength, plane_normal, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let pn = plane_normal.map(v3);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_flatten(mesh, c, *radius, *strength, pn, false, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_flatten(
                    mesh,
                    ax.mirror(c),
                    *radius,
                    *strength,
                    pn.map(|v| ax.mirror(v)),
                    false,
                    *falloff,
                    &mask,
                );
            }
            Ok(n)
        }
        SculptOp::Scrape { center, radius, strength, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_flatten(mesh, c, *radius, *strength, None, true, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_flatten(mesh, ax.mirror(c), *radius, *strength, None, true, *falloff, &mask);
            }
            Ok(n)
        }
        SculptOp::Crease { center, radius, depth, pinch, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_crease(mesh, c, *radius, *depth, *pinch, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_crease(mesh, ax.mirror(c), *radius, *depth, *pinch, *falloff, &mask);
            }
            Ok(n)
        }
        SculptOp::Pinch { center, radius, strength, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_pinch(mesh, c, *radius, *strength, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_pinch(mesh, ax.mirror(c), *radius, *strength, *falloff, &mask);
            }
            Ok(n)
        }
        SculptOp::Clay { center, radius, height, strength, falloff, symmetry, mask_tag } => {
            let c = v3(*center);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            let mut n = apply_clay(mesh, c, *radius, *height, *strength, *falloff, &mask);
            if let Some(ax) = *symmetry
                && ax.coord(c).abs() > 1e-4
            {
                n += apply_clay(mesh, ax.mirror(c), *radius, *height, *strength, *falloff, &mask);
            }
            Ok(n)
        }
        SculptOp::Stroke { kind, points, radius, amount, spacing, falloff, symmetry, mask_tag } => {
            if points.is_empty() {
                return Err(ModelError::invalid("sculpt stroke requires at least 1 point"));
            }
            let step_len = (radius * spacing.clamp(0.05, 1.0)).max(1e-4);
            let dabs = sample_stroke_points(points, step_len);
            let mask = resolve_mask(mesh, mask_tag.as_deref());
            // Build a single uniform spatial hash grid over mesh vertices for all dabs in this stroke
            // so each dab only visits vertices within its 3x3x3 neighborhood instead of scanning the entire mesh.
            let mut grid = (*radius > 0.0).then(|| VertGrid::build(mesh, *radius));
            let mut total = 0;
            for p in dabs {
                let c = v3(p);
                let mut run_dab = |center: Vec3| -> usize {
                    match kind {
                        StrokeBrushKind::Inflate => {
                            apply_inflate_grid(mesh, center, *radius, *amount * 0.35, *falloff, &mask, grid.as_mut())
                        }
                        StrokeBrushKind::Crease => apply_crease_grid(
                            mesh,
                            center,
                            *radius,
                            *amount * 0.35,
                            0.4,
                            *falloff,
                            &mask,
                            grid.as_mut(),
                        ),
                        StrokeBrushKind::Smooth => apply_smooth_grid(
                            mesh,
                            center,
                            *radius,
                            amount.clamp(0.05, 1.0),
                            2,
                            true,
                            *falloff,
                            &mask,
                            grid.as_mut(),
                        ),
                        StrokeBrushKind::Flatten => apply_flatten_grid(
                            mesh,
                            center,
                            *radius,
                            amount.clamp(0.05, 1.0),
                            None,
                            false,
                            *falloff,
                            &mask,
                            grid.as_mut(),
                        ),
                        StrokeBrushKind::Clay => {
                            apply_clay_grid(mesh, center, *radius, *amount, 0.5, *falloff, &mask, grid.as_mut())
                        }
                        StrokeBrushKind::Pinch => apply_pinch_grid(
                            mesh,
                            center,
                            *radius,
                            amount.clamp(0.05, 1.0) * 0.35,
                            *falloff,
                            &mask,
                            grid.as_mut(),
                        ),
                    }
                };
                total += run_dab(c);
                if let Some(ax) = *symmetry
                    && ax.coord(c).abs() > 1e-4
                {
                    total += run_dab(ax.mirror(c));
                }
            }
            Ok(total)
        }
    }
}

fn v3(a: [f32; 3]) -> Vec3 {
    Vec3::new(a[0], a[1], a[2])
}

fn resolve_mask(mesh: &BMesh, mask_tag: Option<&str>) -> Option<BTreeSet<VertId>> {
    let tag = mask_tag?;
    let mut set = BTreeSet::new();
    if let Some(vs) = mesh.vert_tags.get(tag) {
        set.extend(vs.iter().copied());
    }
    if let Some(fs) = mesh.face_tags.get(tag) {
        for &f in fs {
            if let Some(face) = mesh.face(f) {
                set.extend(face.verts.iter().copied());
            }
        }
    }
    Some(set)
}

fn allowed(vid: VertId, mask: &Option<BTreeSet<VertId>>) -> bool {
    mask.as_ref().is_none_or(|m| m.contains(&vid))
}

/// Uniform spatial hash grid over mesh vertices for O(k) dab queries during sculpt strokes.
struct VertGrid {
    inv_cell: f32,
    cells: FastMap<(i32, i32, i32), Vec<VertId>>,
    vert_cell: Vec<(i32, i32, i32)>,
}

impl VertGrid {
    fn build(mesh: &BMesh, radius: f32) -> Self {
        let inv_cell = 1.0 / radius.max(1e-4);
        let mut cells: FastMap<(i32, i32, i32), Vec<VertId>> = FastMap::default();
        let mut vert_cell = vec![(0, 0, 0); mesh.vert_slots()];
        for vid in mesh.vert_ids() {
            let key = Self::cell_of(mesh.pos(vid), inv_cell);
            vert_cell[vid.0 as usize] = key;
            cells.entry(key).or_default().push(vid);
        }
        Self { inv_cell, cells, vert_cell }
    }

    #[inline]
    fn cell_of(p: Vec3, inv_cell: f32) -> (i32, i32, i32) {
        ((p.x * inv_cell).floor() as i32, (p.y * inv_cell).floor() as i32, (p.z * inv_cell).floor() as i32)
    }

    fn query_radius(&self, center: Vec3, radius: f32, out: &mut Vec<VertId>) {
        out.clear();
        let r = (radius * self.inv_cell).ceil().max(1.0) as i32;
        let (cx, cy, cz) = Self::cell_of(center, self.inv_cell);
        for dz in -r..=r {
            for dy in -r..=r {
                for dx in -r..=r {
                    if let Some(bucket) = self.cells.get(&(cx + dx, cy + dy, cz + dz)) {
                        out.extend_from_slice(bucket);
                    }
                }
            }
        }
    }

    #[inline]
    fn update_vert(&mut self, vid: VertId, new_pos: Vec3) {
        let vi = vid.0 as usize;
        let old_key = self.vert_cell[vi];
        let new_key = Self::cell_of(new_pos, self.inv_cell);
        if old_key == new_key {
            return;
        }
        if let Some(bucket) = self.cells.get_mut(&old_key)
            && let Some(pos) = bucket.iter().position(|&v| v == vid)
        {
            bucket.swap_remove(pos);
        }
        self.vert_cell[vi] = new_key;
        self.cells.entry(new_key).or_default().push(vid);
    }
}

#[inline]
fn within_radius_dist(p: Vec3, center: Vec3, radius: f32) -> Option<f32> {
    let d = p - center;
    if d.x.abs() > radius || d.y.abs() > radius || d.z.abs() > radius {
        return None;
    }
    let dsq = d.dot(d);
    if dsq > radius * radius {
        return None;
    }
    Some(dsq.sqrt())
}

fn collect_dab_weights(
    mesh: &BMesh,
    center: Vec3,
    radius: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    grid: Option<&VertGrid>,
) -> Vec<(VertId, f32)> {
    let mut out = Vec::new();
    if radius <= 0.0 {
        for vid in mesh.vert_ids() {
            if allowed(vid, mask) {
                out.push((vid, 1.0));
            }
        }
        return out;
    }
    if let Some(g) = grid {
        let mut cands = Vec::new();
        g.query_radius(center, radius, &mut cands);
        for vid in cands {
            if !allowed(vid, mask) {
                continue;
            }
            if let Some(d) = within_radius_dist(mesh.pos(vid), center, radius) {
                let w = falloff.weight(d, radius);
                if w > 1e-5 {
                    out.push((vid, w));
                }
            }
        }
    } else {
        for vid in mesh.vert_ids() {
            if !allowed(vid, mask) {
                continue;
            }
            if let Some(d) = within_radius_dist(mesh.pos(vid), center, radius) {
                let w = falloff.weight(d, radius);
                if w > 1e-5 {
                    out.push((vid, w));
                }
            }
        }
    }
    out
}

fn apply_grab(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    offset: Vec3,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    let affected = collect_dab_weights(mesh, center, radius, falloff, mask, None);
    let count = affected.len();
    for (vid, w) in affected {
        mesh.vert_mut(vid).unwrap().pos += offset * w;
    }
    count
}

fn apply_inflate(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    amount: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    apply_inflate_grid(mesh, center, radius, amount, falloff, mask, None)
}

fn apply_inflate_grid(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    amount: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    mut grid: Option<&mut VertGrid>,
) -> usize {
    let affected = collect_dab_weights(mesh, center, radius, falloff, mask, grid.as_deref());
    let mut updates = Vec::with_capacity(affected.len());
    for (vid, w) in affected {
        let n = mesh.vert_normal(vid);
        if n.length() > 1e-6 {
            updates.push((vid, n * (amount * w)));
        }
    }
    let count = updates.len();
    for (v, delta) in updates {
        let np = {
            let vert = mesh.vert_mut(v).unwrap();
            vert.pos += delta;
            vert.pos
        };
        if let Some(g) = grid.as_deref_mut() {
            g.update_vert(v, np);
        }
    }
    count
}

/// Taubin smoothing (`preserve_volume = true`) alternates `+lambda` and `-mu` Laplacian passes to
/// eliminate high-frequency noise without shrinking the mesh's volume.
#[allow(clippy::too_many_arguments)]
fn apply_smooth(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    strength: f32,
    iterations: u32,
    preserve_volume: bool,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    apply_smooth_grid(mesh, center, radius, strength, iterations, preserve_volume, falloff, mask, None)
}

#[allow(clippy::too_many_arguments)]
fn apply_smooth_grid(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    strength: f32,
    iterations: u32,
    preserve_volume: bool,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    grid: Option<&mut VertGrid>,
) -> usize {
    let weights = collect_dab_weights(mesh, center, radius, falloff, mask, grid.as_deref());
    if weights.is_empty() {
        return 0;
    }

    let lambda = strength.clamp(0.01, 0.9) * 0.5;
    let mu = -(lambda / (1.0 - 0.1 * lambda)).min(0.53);
    let mut scratch = Vec::with_capacity(weights.len());

    for _ in 0..iterations.max(1) {
        laplacian_step(mesh, &weights, lambda, &mut scratch);
        if preserve_volume {
            laplacian_step(mesh, &weights, mu, &mut scratch);
        }
    }
    if let Some(g) = grid {
        for &(v, _) in &weights {
            g.update_vert(v, mesh.pos(v));
        }
    }
    weights.len()
}

fn laplacian_step(mesh: &mut BMesh, weights: &[(VertId, f32)], factor: f32, next_pos: &mut Vec<(VertId, Vec3)>) {
    next_pos.clear();
    for &(vid, w) in weights {
        let nbs = mesh.vert_neighbors(vid);
        if nbs.is_empty() {
            continue;
        }
        let mut avg = Vec3::ZERO;
        for &nb in &nbs {
            avg += mesh.pos(nb);
        }
        avg = avg / nbs.len() as f32;
        let p = mesh.pos(vid);
        next_pos.push((vid, p + (avg - p) * (factor * w)));
    }
    for &(v, np) in next_pos.iter() {
        mesh.vert_mut(v).unwrap().pos = np;
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_flatten(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    strength: f32,
    plane_normal: Option<Vec3>,
    scrape_only_above: bool,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    apply_flatten_grid(mesh, center, radius, strength, plane_normal, scrape_only_above, falloff, mask, None)
}

#[allow(clippy::too_many_arguments)]
fn apply_flatten_grid(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    strength: f32,
    plane_normal: Option<Vec3>,
    scrape_only_above: bool,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    mut grid: Option<&mut VertGrid>,
) -> usize {
    let affected = collect_dab_weights(mesh, center, radius, falloff, mask, grid.as_deref());
    let mut avg_p = Vec3::ZERO;
    let mut avg_n = Vec3::ZERO;
    let mut wsum = 0.0f32;

    for &(vid, w) in &affected {
        avg_p += mesh.pos(vid) * w;
        avg_n += mesh.vert_normal(vid) * w;
        wsum += w;
    }
    if affected.is_empty() || wsum <= 1e-8 {
        return 0;
    }
    let plane_pt = avg_p / wsum;
    let n = plane_normal.map(Vec3::normalize).unwrap_or_else(|| avg_n.normalize());
    if n.length() < 1e-6 {
        return 0;
    }

    let mut moved = 0;
    for (vid, w) in affected {
        let p = mesh.pos(vid);
        let signed = (p - plane_pt).dot(n);
        if scrape_only_above && signed <= 0.0 {
            continue;
        }
        let np = p - n * (signed * (strength * w).clamp(0.0, 1.0));
        mesh.vert_mut(vid).unwrap().pos = np;
        if let Some(g) = grid.as_deref_mut() {
            g.update_vert(vid, np);
        }
        moved += 1;
    }
    moved
}

fn apply_crease(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    depth: f32,
    pinch: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    apply_crease_grid(mesh, center, radius, depth, pinch, falloff, mask, None)
}

#[allow(clippy::too_many_arguments)]
fn apply_crease_grid(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    depth: f32,
    pinch: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    mut grid: Option<&mut VertGrid>,
) -> usize {
    let affected = collect_dab_weights(mesh, center, radius, falloff, mask, grid.as_deref());
    let mut updates = Vec::with_capacity(affected.len());
    for (vid, w) in affected {
        let p = mesh.pos(vid);
        let n = mesh.vert_normal(vid);
        let to_c = center - p;
        let tang = to_c - n * to_c.dot(n);
        let delta = -n * (depth * w) + tang * (pinch * w * 0.5);
        updates.push((vid, delta));
    }
    let count = updates.len();
    for (v, d) in updates {
        let np = {
            let vert = mesh.vert_mut(v).unwrap();
            vert.pos += d;
            vert.pos
        };
        if let Some(g) = grid.as_deref_mut() {
            g.update_vert(v, np);
        }
    }
    count
}

fn apply_pinch(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    strength: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    apply_pinch_grid(mesh, center, radius, strength, falloff, mask, None)
}

fn apply_pinch_grid(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    strength: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    mut grid: Option<&mut VertGrid>,
) -> usize {
    let affected = collect_dab_weights(mesh, center, radius, falloff, mask, grid.as_deref());
    let count = affected.len();
    for (vid, w) in affected {
        let p = mesh.pos(vid);
        let np = p + (center - p) * (strength * w).clamp(-0.9, 0.9);
        mesh.vert_mut(vid).unwrap().pos = np;
        if let Some(g) = grid.as_deref_mut() {
            g.update_vert(vid, np);
        }
    }
    count
}

fn apply_clay(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    height: f32,
    strength: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
) -> usize {
    apply_clay_grid(mesh, center, radius, height, strength, falloff, mask, None)
}

#[allow(clippy::too_many_arguments)]
fn apply_clay_grid(
    mesh: &mut BMesh,
    center: Vec3,
    radius: f32,
    height: f32,
    strength: f32,
    falloff: Falloff,
    mask: &Option<BTreeSet<VertId>>,
    mut grid: Option<&mut VertGrid>,
) -> usize {
    // Estimate local surface plane, offset it outward by `height`, and pull vertices toward it.
    let affected = collect_dab_weights(mesh, center, radius, falloff, mask, grid.as_deref());
    let mut avg_p = Vec3::ZERO;
    let mut avg_n = Vec3::ZERO;
    let mut wsum = 0.0f32;
    for &(vid, w) in &affected {
        avg_p += mesh.pos(vid) * w;
        avg_n += mesh.vert_normal(vid) * w;
        wsum += w;
    }
    if affected.is_empty() || wsum <= 1e-8 {
        return 0;
    }
    let n = avg_n.normalize();
    if n.length() < 1e-6 {
        return 0;
    }
    let target_plane = (avg_p / wsum) + n * height;
    let mut moved = 0;
    for (vid, w) in affected {
        let p = mesh.pos(vid);
        let signed = (target_plane - p).dot(n);
        if (height >= 0.0 && signed > 0.0) || (height < 0.0 && signed < 0.0) {
            let np = p + n * (signed * (strength * w).clamp(0.0, 1.0));
            mesh.vert_mut(vid).unwrap().pos = np;
            if let Some(g) = grid.as_deref_mut() {
                g.update_vert(vid, np);
            }
            moved += 1;
        }
    }
    moved
}

fn sample_stroke_points(points: &[[f32; 3]], step_len: f32) -> Vec<[f32; 3]> {
    if points.len() == 1 {
        return points.to_vec();
    }
    let mut out = vec![points[0]];
    for &[p0, p1] in points.array_windows() {
        let a = v3(p0);
        let b = v3(p1);
        let len = (b - a).length();
        let steps = (len / step_len).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let p = a + (b - a) * t;
            out.push([p.x, p.y, p.z]);
        }
    }
    out
}

// ------------------------------------------------------------------ shrinkwrap

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShrinkwrapMode {
    #[default]
    NearestSurface,
    ProjectNormal,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ShrinkwrapOpts {
    #[serde(default)]
    pub mode: ShrinkwrapMode,
    /// Constant outward offset along target normal (positive = floats outside target, e.g. layered cloth/armor).
    #[serde(default)]
    pub offset: f32,
    /// Interpolation factor `0..=1` (1 = full snap onto target).
    #[serde(default = "default_one")]
    pub blend: f32,
    #[serde(default)]
    pub mask_tag: Option<String>,
}

impl Default for ShrinkwrapOpts {
    fn default() -> Self {
        Self { mode: ShrinkwrapMode::NearestSurface, offset: 0.0, blend: 1.0, mask_tag: None }
    }
}

/// Projects vertices of `mesh` onto `target` highpoly mesh surface (for retopology and conforming garments).
pub fn shrinkwrap(mesh: &mut BMesh, target: &TriBvh, opts: &ShrinkwrapOpts) -> usize {
    if target.is_empty() {
        return 0;
    }
    let mask = resolve_mask(mesh, opts.mask_tag.as_deref());
    let blend = opts.blend.clamp(0.0, 1.0);
    let mut moved = 0;

    let verts: Vec<(VertId, Vec3, Vec3)> =
        mesh.vert_ids().filter(|&v| allowed(v, &mask)).map(|v| (v, mesh.pos(v), mesh.vert_normal(v))).collect();

    for (vid, p, vn) in verts {
        let hit_pos_n = match opts.mode {
            ShrinkwrapMode::NearestSurface => target.closest_point(p).map(|h| (h.position, h.normal)),
            ShrinkwrapMode::ProjectNormal => {
                if vn.length() > 1e-6 {
                    // Try both outward and inward along vertex normal, pick closer hit; fallback to nearest surface.
                    let h_pos = target.raycast(p, vn, 0.0, f32::INFINITY, None);
                    let h_neg = target.raycast(p, -vn, 0.0, f32::INFINITY, None);
                    match (h_pos, h_neg) {
                        (Some(a), Some(b)) => {
                            if a.t <= b.t {
                                Some((a.position, a.normal))
                            } else {
                                Some((b.position, b.normal))
                            }
                        }
                        (Some(a), None) => Some((a.position, a.normal)),
                        (None, Some(b)) => Some((b.position, b.normal)),
                        (None, None) => target.closest_point(p).map(|h| (h.position, h.normal)),
                    }
                } else {
                    target.closest_point(p).map(|h| (h.position, h.normal))
                }
            }
        };
        if let Some((hp, hn)) = hit_pos_n {
            let desired = hp + hn * opts.offset;
            mesh.vert_mut(vid).unwrap().pos = p + (desired - p) * blend;
            moved += 1;
        }
    }
    moved
}
