//! Fit a reflection plane in part-local space. Completing a missing half
//! shares only cut vertices, so nearby seams on the kept side remain separate.
use crate::{BMesh, ModelDocument, ModelError, Result, VertId, bmesh_bvh::TriBvh, select::DirSpec, surface_tools::xyz};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Query {
    normal: Option<DirSpec>,
    offset_m: Option<f32>,
    protect: Vec<String>,
    /// Pin individual vertices even during completion of the other half.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pin: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Symmetrize {
    pub part: String,
    #[serde(default)]
    plane: Query,
    mode: Mode,
    #[serde(default)]
    keep_positive: Option<bool>,
    #[serde(default)]
    strength: Option<f32>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Balance,
    Complete,
}

#[derive(Clone, Copy)]
struct Plane {
    normal: Vec3,
    offset: f32,
}
impl Plane {
    fn at(normal: Vec3, center: Vec3) -> Self {
        Self { normal, offset: normal.dot(center) }
    }
    fn distance(self, p: Vec3) -> f32 {
        self.normal.dot(p) - self.offset
    }
    fn reflect(self, p: Vec3) -> Vec3 {
        p - self.normal * (2. * self.distance(p))
    }
}

/// Jacobi diagonalization in an orthonormal basis. Use all three directions
/// as candidates since the longest dimension need not be the symmetry axis.
fn axes(points: &[Vec3], center: Vec3) -> [Vec3; 3] {
    let mut basis = [Vec3::RIGHT, Vec3::UP, Vec3::FORWARD];
    for _ in 0..10 {
        let mut rotated = false;
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            let (a, b) = (basis[i], basis[j]);
            let (mut aa, mut ab, mut bb) = (0f64, 0f64, 0f64);
            for &p in points {
                let p = p - center;
                let (u, w) = (a.dot(p) as f64, b.dot(p) as f64);
                aa += u * u;
                ab += u * w;
                bb += w * w;
            }
            if ab.abs() <= (aa + bb) * 1e-8 {
                continue;
            }
            let (sin, cos) = (0.5 * (2. * ab).atan2(aa - bb) as f32).sin_cos();
            basis[i] = (a * cos + b * sin).normalize();
            basis[j] = (b * cos - a * sin).normalize();
            rotated = true;
        }
        if !rotated {
            break;
        }
    }
    basis
}

fn canonical(normal: Vec3) -> Vec3 {
    let largest = xyz(normal).into_iter().max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap();
    if largest < 0. { -normal } else { normal }
}

fn edge_plane(mesh: &BMesh, excluded: &BTreeSet<VertId>, points: &[Vec3], eps: f32) -> Option<Plane> {
    let mut boundary = BTreeSet::new();
    for e in mesh.edge_ids().filter(|&e| mesh.is_boundary_edge(e)) {
        boundary.extend(mesh.edge(e)?.verts.into_iter().filter(|v| !excluded.contains(v)));
    }
    let verts = boundary.into_iter().map(|id| mesh.pos(id)).collect::<Vec<_>>();
    let &a = verts.first()?;
    let furthest = |direction: Option<Vec3>| {
        verts
            .iter()
            .map(|&p| {
                let d = p - a;
                direction.map_or(d, |u| u.cross(d))
            })
            .max_by(|u, w| u.dot(*u).total_cmp(&w.dot(*w)))
    };
    let edge = furthest(None)?;
    if edge.length() <= eps {
        return None;
    }
    let normal = furthest(Some(edge.normalize()))?;
    if normal.length() <= eps {
        return None;
    }
    let mut plane = Plane::at(normal.normalize(), a);
    if verts.iter().any(|&p| plane.distance(p).abs() > eps) {
        return None;
    }
    let positive = points.iter().any(|&p| plane.distance(p) > eps);
    let negative = points.iter().any(|&p| plane.distance(p) < -eps);
    if positive == negative {
        return None;
    }
    if negative {
        plane = Plane::at(-plane.normal, a);
    }
    Some(plane)
}

struct Estimate {
    plane: Plane,
    source: &'static str,
    scale: f32,
    eps: f32,
    rms: f32,
    positive: usize,
    negative: usize,
    on_plane: usize,
}
impl Estimate {
    fn report(&self) -> Value {
        json!({"normal":xyz(self.plane.normal),"offset_m":self.plane.offset,"source":self.source,
            "positive":self.positive,"negative":self.negative,"on_plane":self.on_plane,
            "reflected_rms_m":self.rms,"relative_rms":self.rms/self.scale})
    }
}

fn score(plane: Plane, sample: &[Vec3], bvh: &TriBvh, trim: bool) -> f32 {
    let mut residuals = sample
        .iter()
        .map(|&p| bvh.closest_point(plane.reflect(p)).map_or(f32::INFINITY, |h| h.dist_sq))
        .collect::<Vec<_>>();
    let n = if trim { residuals.len() - residuals.len() / 10 } else { residuals.len() };
    if n < residuals.len() {
        residuals.select_nth_unstable_by(n, f32::total_cmp);
    }
    (residuals[..n].iter().sum::<f32>() / n as f32).sqrt()
}

fn fit(points: &[Vec3], sample: &[Vec3], center: Vec3, scale: f32, bvh: &TriBvh, normal: Option<Vec3>) -> Plane {
    let mut candidates = if let Some(n) = normal {
        vec![n]
    } else {
        let mut axes_list = vec![Vec3::RIGHT, Vec3::UP, Vec3::FORWARD];
        axes_list.extend(axes(points, center).map(canonical));
        axes_list
    };
    let mut best = Plane::at(candidates[0], center);
    let mut error = f32::INFINITY;
    for n in candidates.drain(..) {
        let middle = Plane::at(n, center);
        let (lo, hi) = points.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), &p| {
            let d = n.dot(p);
            (a.min(d), b.max(d))
        });
        if hi - lo < scale * 1e-5 {
            continue;
        }
        for offset in [middle.offset, 0.5 * (lo + hi)] {
            let mut plane = Plane { normal: n, offset };
            let mut value = score(plane, sample, bvh, true);
            let mut step = 0.1;
            for _ in 0..15 {
                if value <= scale * 1e-7 {
                    break;
                }
                let current = plane;
                let offset = current.offset - current.normal.dot(center);
                let mut test = |axis: Vec3, d: f32| {
                    let mut trial = Plane::at(axis, center);
                    trial.offset += d;
                    let r = score(trial, sample, bvh, true);
                    if r < value {
                        plane = trial;
                        value = r;
                    }
                };
                for sign in [-1., 1.] {
                    test(current.normal, offset + step * sign * scale);
                    if normal.is_none() {
                        let side = if current.normal.x.abs() < 0.8 { Vec3::RIGHT } else { Vec3::UP };
                        let u = side.cross(current.normal).normalize();
                        for v in [u, current.normal.cross(u)] {
                            test((current.normal + v * (step * sign)).normalize(), offset);
                        }
                    }
                }
                step *= 0.5;
            }
            if value < error {
                error = value;
                best = plane;
            }
        }
    }
    best
}

impl Query {
    fn tagged(mesh: &BMesh, tags: &[String]) -> Result<BTreeSet<VertId>> {
        let mut out = BTreeSet::new();
        for tag in tags {
            let vertices = mesh
                .vert_tags
                .get(tag)
                .ok_or_else(|| ModelError::selection(format!("unknown asymmetric vertex tag '{tag}'")))?;
            out.extend(vertices.iter().copied());
        }
        Ok(out)
    }

    fn estimate(&self, mesh: &BMesh, protected: &BTreeSet<VertId>) -> Result<Estimate> {
        if self.offset_m.is_some_and(|o| !o.is_finite() || self.normal.is_none()) {
            return Err(ModelError::invalid("offset_m requires a plane normal and a finite offset"));
        }
        let points = mesh.vert_ids().filter(|id| !protected.contains(id)).map(|id| mesh.pos(id)).collect::<Vec<_>>();
        let bvh = TriBvh::build(mesh);
        if points.len() < 3 || bvh.is_empty() {
            return Err(ModelError::selection("no usable geometry for a symmetry plane"));
        }
        let first = points[0];
        let center = first + points.iter().fold(Vec3::ZERO, |s, &p| s + (p - first)) / points.len() as f32;
        let scale = points.iter().map(|&p| (p - center).length()).fold(0., f32::max);
        if !scale.is_finite() || scale < 1e-7 {
            return Err(ModelError::selection("degenerate symmetry target"));
        }
        let eps = scale * 2e-6 + center.length() * f32::EPSILON * 4.;
        let normal = self.normal.as_ref().map(DirSpec::to_vec3).transpose()?;
        let sample = points.iter().copied().step_by(points.len().div_ceil(256)).collect::<Vec<_>>();
        let (plane, source) = if let (Some(n), Some(offset)) = (normal, self.offset_m) {
            (Plane { normal: n, offset }, "specified")
        } else if let Some(p) = edge_plane(mesh, protected, &points, eps)
            && normal.is_none_or(|n| n.dot(p.normal).abs() >= 1. - 1e-6)
        {
            (normal.map_or(p, |n| Plane::at(n, p.normal * p.offset)), "boundary")
        } else {
            (fit(&points, &sample, center, scale, &bvh, normal), "surface")
        };
        let positive = points.iter().filter(|&&p| plane.distance(p) > eps).count();
        let negative = points.iter().filter(|&&p| plane.distance(p) < -eps).count();
        if positive + negative == 0 {
            return Err(ModelError::selection("all vertices lie in the symmetry plane"));
        }
        let rms = score(plane, &sample, &bvh, false);
        if !rms.is_finite() {
            return Err(ModelError::invalid("symmetry reflection outside the supported coordinate range"));
        }
        Ok(Estimate {
            plane,
            source,
            eps,
            scale,
            positive,
            negative,
            on_plane: points.len() - positive - negative,
            rms,
        })
    }
    pub fn inspect(&self, mesh: &BMesh) -> Result<Value> {
        let mut fixed = Self::tagged(mesh, &self.protect)?;
        fixed.extend(Self::tagged(mesh, &self.pin)?);
        Ok(self.estimate(mesh, &fixed)?.report())
    }
}

/// Keep entire connected components out of the half-space clip. Protecting
/// just a few vertices in a clipped polygon would leave a hole at the join.
fn split_islands(mesh: &mut BMesh, protected: &mut BTreeSet<VertId>) -> Result<Option<BMesh>> {
    if protected.is_empty() {
        return Ok(None);
    }
    let mut pending = protected.iter().copied().collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        for n in mesh.vert_neighbors(id) {
            if protected.insert(n) {
                pending.push(n);
            }
        }
    }
    let mut saved = mesh.clone();
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        if protected.contains(&mesh.face(fid).unwrap().verts[0]) {
            mesh.remove_face(fid);
        } else {
            saved.remove_face(fid);
        }
    }
    mesh.cleanup_loose();
    saved.cleanup_loose();
    if mesh.face_count() == 0 {
        return Err(ModelError::selection("all islands protected; use balance for individual vertex protection"));
    }
    Ok(Some(saved))
}

fn complete(mesh: &mut BMesh, estimate: &Estimate, positive: bool) -> Result<usize> {
    let plane = estimate.plane;
    let eps = estimate.eps;
    crate::ops::slice_plane_with_epsilon(
        mesh,
        plane.normal * plane.offset,
        plane.normal,
        false,
        positive,
        !positive,
        eps,
    )?;
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        if mesh.face(fid).unwrap().verts.iter().all(|&id| plane.distance(mesh.pos(id)).abs() <= eps) {
            mesh.remove_face(fid);
        }
    }
    mesh.cleanup_loose();
    if mesh.face_count() == 0 {
        return Err(ModelError::selection("empty source side for symmetry completion"));
    }
    let mut vertices = BTreeMap::new();
    let mut added = 0;
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        let p = mesh.pos(id);
        let distance = plane.distance(p);
        if distance.abs() <= eps {
            mesh.vert_mut(id).unwrap().pos = p - plane.normal * distance;
            vertices.insert(id, id);
            for morph in &mut mesh.morphs {
                if let Some(delta) = morph.deltas.get_mut(&id) {
                    *delta -= plane.normal * delta.dot(plane.normal);
                }
            }
        } else {
            let mirrored = mesh.clone_vert(id, plane.reflect(p));
            vertices.insert(id, mirrored);
            for morph in &mut mesh.morphs {
                if let Some(delta) = morph.deltas.get_mut(&mirrored) {
                    *delta -= plane.normal * (2. * delta.dot(plane.normal));
                }
            }
            added += 1;
        }
    }
    for ids in mesh.vert_tags.values_mut() {
        let next = ids.iter().filter_map(|v| vertices.get(v).copied()).collect::<Vec<_>>();
        ids.extend(next);
    }
    let original_edges = mesh.edge_ids().collect::<Vec<_>>();
    for fid in mesh.face_ids().collect::<Vec<_>>() {
        let face = mesh.face(fid).unwrap();
        let indices = face.verts.iter().rev().map(|v| vertices[v]).collect::<Vec<_>>();
        let data = face.loops.iter().rev().copied().collect::<Vec<_>>();
        let new_id = mesh.add_face(&indices, Some(&data), face.material, face.smooth)?;
        for tag in mesh.tags_of_face(fid) {
            mesh.tag_faces(&tag, &[new_id]);
        }
    }
    for eid in original_edges {
        let edge = mesh.edge(eid).unwrap().clone();
        let [a, b] = edge.verts.map(|v| vertices[&v]);
        let target = mesh.edge_between(a, b).ok_or_else(|| ModelError::topology("missing mirrored edge"))?;
        if eid == target {
            if mesh.edge_faces(eid).len() != 2 {
                return Err(ModelError::topology("non-manifold symmetry join"));
            }
            continue;
        }
        let other = mesh.edge_mut(target).unwrap();
        other.sharp = edge.sharp;
        other.seam = edge.seam;
        other.crease = edge.crease;
        for tag in mesh.edge_tags.values_mut() {
            if tag.contains(&eid) {
                tag.insert(target);
            }
        }
    }
    Ok(added)
}

// A pin on the discarded side belongs to the nearest replacement corner.
// Ambiguous many-to-one matches and reversals invalidate the entire edit.
fn restore_pins(
    mesh: &mut BMesh,
    old: &BMesh,
    tags: &[String],
    pins: &BTreeSet<VertId>,
    estimate: &Estimate,
) -> Result<()> {
    if pins.is_empty() {
        return Ok(());
    }
    let bvh = TriBvh::build(mesh);
    let mut mapped = BTreeMap::new();
    let mut occupied = BTreeSet::new();
    for &id in pins {
        let p = old.pos(id);
        let target = if mesh.vert(id).is_some() {
            id
        } else {
            let hit = bvh.closest_point(p).ok_or_else(|| ModelError::selection("no surface for symmetry pin"))?;
            let plane = estimate.plane;
            bvh.tris[hit.tri_index]
                .vertices
                .into_iter()
                .filter(|&v| plane.distance(mesh.pos(v)) * plane.distance(p) > estimate.eps * estimate.eps)
                .min_by(|&a, &b| (mesh.pos(a) - p).length().total_cmp(&(mesh.pos(b) - p).length()))
                .ok_or_else(|| ModelError::selection("no matching vertex for symmetry pin"))?
        };
        if !occupied.insert(target) {
            return Err(ModelError::selection("multiple symmetry pins match one vertex"));
        }
        mapped.insert(id, target);
    }
    for tag in tags {
        mesh.vert_tags.insert(tag.clone(), old.vert_tags[tag].iter().filter_map(|v| mapped.get(v).copied()).collect());
    }
    for (from, to) in mapped {
        *mesh.vert_mut(to).unwrap() = old.vert(from).unwrap().clone();
        for (next, prior) in mesh.morphs.iter_mut().zip(&old.morphs) {
            if let Some(&d) = prior.deltas.get(&from) {
                next.deltas.insert(to, d);
            } else {
                next.deltas.remove(&to);
            }
        }
    }
    if !bvh.preserves_winding(mesh) {
        return Err(ModelError::topology("symmetry pin would flip a face"));
    }
    Ok(())
}

fn balance(mesh: &mut BMesh, estimate: &Estimate, protected: &BTreeSet<VertId>, strength: f32) -> Result<usize> {
    if estimate.positive == 0 || estimate.negative == 0 {
        return Err(ModelError::selection("balance requires both sides of the plane; use complete for a missing half"));
    }
    let plane = estimate.plane;
    let before = TriBvh::build(mesh);
    let mut moved = 0;
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        if protected.contains(&id) {
            continue;
        }
        let p = mesh.pos(id);
        let d = plane.distance(p);
        let target = if d.abs() <= estimate.eps {
            p - plane.normal * d
        } else {
            let hit = before
                .closest_point(plane.reflect(p))
                .ok_or_else(|| ModelError::selection("no matching reflected surface"))?;
            let tri = before.tris[hit.tri_index];
            if d * plane.distance(hit.position) >= 0. || tri.vertices.iter().any(|v| protected.contains(v)) {
                continue;
            }
            p.lerp(plane.reflect(hit.position), 0.5 * strength)
        };
        if (target - p).length() > estimate.eps * 0.05 {
            mesh.vert_mut(id).unwrap().pos = target;
            moved += 1;
        }
    }
    if !before.preserves_winding(mesh) {
        return Err(ModelError::topology("symmetry correction flips a face; reduce strength"));
    }
    Ok(moved)
}

impl Symmetrize {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let part = doc.part_or_default_mut(Some(&self.part))?;
        let mut mesh = part.mesh.clone();
        let mut protect = Query::tagged(&mesh, &self.plane.protect)?;
        let mut pins = Query::tagged(&mesh, &self.plane.pin)?;
        let changed = match self.mode {
            Mode::Balance => {
                let strength = self.strength.unwrap_or(1.);
                if self.keep_positive.is_some() || !(0.0..=1.).contains(&strength) {
                    return Err(ModelError::invalid("balance uses strength 0..1 without keep_positive"));
                }
                protect.extend(pins);
                let estimate = self.plane.estimate(&mesh, &protect)?;
                balance(&mut mesh, &estimate, &protect, strength)?
            }
            Mode::Complete => {
                if self.strength.is_some() {
                    return Err(ModelError::invalid("complete has no strength; use keep_positive"));
                }
                if crate::multires::stack(part).is_some() {
                    return Err(ModelError::topology("apply multires before changing cage topology"));
                }
                let saved = split_islands(&mut mesh, &mut protect)?;
                pins.retain(|v| !protect.contains(v));
                let estimate = self.plane.estimate(&mesh, &pins)?;
                let positive = self.keep_positive.unwrap_or(estimate.positive >= estimate.negative);
                let added = complete(&mut mesh, &estimate, positive)?;
                restore_pins(&mut mesh, &part.mesh, &self.plane.pin, &pins, &estimate)?;
                if let Some(islands) = saved {
                    mesh.append(&islands, 0);
                }
                added
            }
        };
        part.mesh = mesh;
        Ok(changed)
    }
}
