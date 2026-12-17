//! Camera-registered silhouette edits. A gesture evaluates against the original
//! positions at pointer-down, so sampling frequency never changes the result.
use crate::recipe::RecipeStep;
use crate::reference::{self, Comparison, Mask};
use crate::render_sheet::{Camera, PreviewCache, SheetOpts, resolve_view};
use crate::screen::Frame;
use crate::{BMesh, ModelDocument, ModelError, PartRole, Result, VertId};
use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::{Aabb, Vec3};

fn snap() -> f32 {
    12.
}
fn tolerance() -> f32 {
    1.5
}
fn strength() -> f32 {
    1.
}
fn vec([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}
fn xyz(v: Vec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}
fn smooth(t: f32) -> f32 {
    let a = 1. - t.clamp(0., 1.);
    a * a * (3. - 2. * a)
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Drag {
    pub part: String,
    pub frame: Frame,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub radius: f32,
    #[serde(default = "snap")]
    pub snap_px: f32,
    #[serde(default)]
    pub protect: Vec<String>,
    /// Dense vertex ordinals in file order. Persisting the matches makes a
    /// replay independent of the original reference image.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<usize>,
    /// Include internal polygon edges when adjusting a crease.
    #[serde(default)]
    pub all_edges: bool,
}

fn pins(mesh: &BMesh, names: &[String]) -> Result<BTreeSet<VertId>> {
    let mut ids = BTreeSet::new();
    for tag in names {
        ids.extend(
            mesh.vert_tags.get(tag).ok_or_else(|| ModelError::selection(format!("unknown protection tag '{tag}'")))?,
        );
    }
    Ok(ids)
}

struct Influence {
    id: VertId,
    start: Vec3,
    dx: Vec3,
    dy: Vec3,
    weight: f32,
}
struct Gesture {
    anchor: [f32; 2],
    input: Drag,
    points: Vec<Influence>,
}
impl Gesture {
    fn move_to(&mut self, doc: &mut ModelDocument, to: [f32; 2]) -> Result<()> {
        if to.iter().any(|a| !a.is_finite()) {
            return Err(ModelError::invalid("invalid drag target"));
        }
        let m = &mut doc.part_or_default_mut(Some(&self.input.part))?.mesh;
        let x = to[0] - self.input.from[0];
        let y = to[1] - self.input.from[1];
        let position = |p: &Influence| p.start + (p.dx * x + p.dy * y) * p.weight;
        if self.points.iter().any(|p| !position(p).length().is_finite()) {
            return Err(ModelError::invalid("non-finite drag displacement"));
        }
        for p in &self.points {
            m.vert_mut(p.id).unwrap().pos = position(p);
        }
        self.input.to = to;
        Ok(())
    }
}

impl Drag {
    fn prepare(&self, doc: &ModelDocument) -> Result<Gesture> {
        if !(0.01..=4096.).contains(&self.radius)
            || !(0.01..=4096.).contains(&self.snap_px)
            || self.from.iter().chain(&self.to).any(|x| !x.is_finite())
        {
            return Err(ModelError::invalid("use finite drag endpoints and radius, snap_px in 0.01..4096"));
        }
        let proj = self.frame.prepare(doc, &self.part)?;
        let m = &doc.part_or_default(Some(&self.part))?.mesh;
        let fixed = pins(m, &self.protect)?;
        let lock = self.locked.iter().copied().collect::<BTreeSet<_>>();
        if lock.last().is_some_and(|&i| i >= m.vert_count()) {
            return Err(ModelError::invalid("locked vertex out of range"));
        }
        let cam = &proj.cam;
        let eye = proj.world.inverse().transform_point(cam.eye);
        let back = proj.world.inverse().transform_dir(-cam.forward);
        let mut nearest = None;
        let mut limit = self.snap_px;
        for id in m.edge_ids() {
            let [a, b] = m.edge(id).unwrap().verts;
            let faces = m.edge_faces(id);
            if !self.all_edges && faces.len() == 2 {
                let view = if cam.ortho { back } else { eye - m.pos(a) };
                let sa = m.face_normal(faces[0]).dot(view);
                let sb = m.face_normal(faces[1]).dot(view);
                if sa * sb > 0. || (sa == 0. && sb == 0.) {
                    continue;
                }
            }
            let project = |v| cam.project(proj.world.transform_point(m.pos(v)), proj.size);
            let (Some([x, y, za]), Some([u, v, zb])) = (project(a), project(b)) else { continue };
            let (dx, dy) = (u - x, v - y);
            let length2 = dx * dx + dy * dy;
            if length2 < 1e-8 {
                continue;
            }
            let [fx, fy] = self.from;
            let t = (((fx - x) * dx + (fy - y) * dy) / length2).clamp(0., 1.);
            let anchor = [x + t * dx, y + t * dy];
            let d = (anchor[0] - fx).hypot(anchor[1] - fy);
            if d > limit {
                continue;
            }
            let s = if cam.ortho { t } else { t * za / ((1. - t) * zb + t * za) };
            if proj.project(m.pos(a) + (m.pos(b) - m.pos(a)) * s).is_none() {
                continue;
            }
            limit = d;
            nearest = Some((anchor, a, b, s));
        }
        let (anchor, a, b, s) = nearest.ok_or_else(|| ModelError::selection("no visible contour in snapping range"))?;
        let mut points = Vec::new();
        let inv = proj.world.inverse();
        // Grow the brush around the visible rim, including its far-facing
        // neighbours. A hard visibility cut here would leave a ridge on the
        // reverse side. Disconnected components cannot enter the footprint.
        let center = proj.world.transform_point(m.pos(a).lerp(m.pos(b), s));
        let z = (center - cam.eye).dot(cam.forward);
        let radius = self.radius * 2. * (if cam.ortho { cam.half_extent } else { z * cam.fov_tan }) / proj.size;
        let mut weights = vec![0.0; m.vert_slots()];
        let mut queue = vec![a, b];
        while let Some(id) = queue.pop() {
            if weights[id.0 as usize] > 0. {
                continue;
            }
            let d = (proj.world.transform_point(m.pos(id)) - center).length();
            let w = if id == a || id == b { 1. } else { smooth(d / radius) };
            if w <= 0. {
                continue;
            }
            weights[id.0 as usize] = w;
            queue.extend(m.vert_neighbors(id));
        }
        for (i, id) in m.vert_ids().enumerate() {
            if fixed.contains(&id) || lock.contains(&i) {
                continue;
            }
            let start = m.pos(id);
            let Some([_, _, z]) = cam.project(proj.world.transform_point(start), proj.size) else { continue };
            let weight = weights[id.0 as usize];
            if weight <= 0. {
                continue;
            }
            let Some((_, alpha)) = proj.select(start, false) else { continue };
            let scale = 2. * (if cam.ortho { cam.half_extent } else { z * cam.fov_tan }) / proj.size;
            points.push(Influence {
                id,
                start,
                dx: inv.transform_dir(cam.right * scale),
                dy: inv.transform_dir(-cam.up * scale),
                weight: weight * alpha,
            });
        }
        if points.is_empty() || !points.iter().any(|p| p.id == a || p.id == b) {
            return Err(ModelError::selection("contour is protected or occluded"));
        }
        Ok(Gesture { anchor, input: self.clone(), points })
    }
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut drag = self.prepare(doc)?;
        drag.move_to(doc, self.to)?;
        Ok(drag.points.len())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Observation {
    pub vertex: usize,
    pub target: [f32; 2],
    #[serde(default = "strength")]
    pub weight: f32,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FitView {
    pub frame: Frame,
    pub landmarks: Vec<Observation>,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Fit {
    pub part: String,
    pub views: Vec<FitView>,
    /// World-space support of a handle.
    pub radius: f32,
    #[serde(default = "tolerance")]
    pub tolerance_px: f32,
    #[serde(default)]
    pub protect: Vec<String>,
    #[serde(default)]
    pub lock_radius: f32,
    /// Dense ordinals captured by the interactive reference lock.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<usize>,
    #[serde(default = "strength")]
    pub strength: f32,
}

// Solve the three normal equations for weighted point-to-line distances.
// A pivoted solve avoids the slow convergence of alternating projections when
// two views are almost parallel. Coincident rays leave depth at rest.
fn fit_lines(lines: &[(Vec3, Vec3, f32, bool)]) -> Vec3 {
    let mut system = [[0f64; 4]; 3];
    let sum = lines.iter().map(|l| f64::from(l.2)).sum::<f64>();
    for &(offset, dir, w, _) in lines {
        let v = xyz(dir).map(f64::from);
        let q = xyz(offset).map(f64::from);
        let len2 = v.iter().map(|x| x * x).sum::<f64>();
        for (i, row) in system.iter_mut().enumerate() {
            for j in 0..3 {
                let a = (f64::from(u8::from(i == j)) - v[i] * v[j] / len2) * (f64::from(w) / sum);
                row[j] += a;
                row[3] += a * q[j];
            }
        }
    }
    let planar = system.map(|row| row[3] as f32);
    for k in 0..3 {
        let pivot = (k..3).max_by(|&i, &j| system[i][k].abs().total_cmp(&system[j][k].abs())).unwrap();
        if system[pivot][k].abs() < 1e-10 {
            return vec(planar);
        }
        system.swap(k, pivot);
        let row = system[k].map(|n| n / system[k][k]);
        system[k] = row;
        for (i, r) in system.iter_mut().enumerate() {
            if i == k {
                continue;
            }
            let scale = r[k];
            for (dst, value) in r.iter_mut().zip(row) {
                *dst -= scale * value;
            }
        }
    }
    vec(system.map(|row| row[3] as f32))
}

impl Fit {
    fn displacements(&self, doc: &ModelDocument) -> Result<Vec<(VertId, Vec3)>> {
        if self.views.is_empty()
            || self.views.len() > 32
            || !(0.0..=1.).contains(&self.strength)
            || !self.radius.is_finite()
            || self.radius <= 0.
            || !(0.0..self.radius).contains(&self.lock_radius)
            || !(0.0..=4096.).contains(&self.tolerance_px)
        {
            return Err(ModelError::invalid("invalid fitting views, tolerance, support, lock radius or strength"));
        }
        let part = doc.part_or_default(Some(&self.part))?;
        let mesh = &part.mesh;
        let mut fixed = pins(mesh, &self.protect)?;
        let ids = mesh.vert_ids().collect::<Vec<_>>();
        for &index in &self.locked {
            fixed.insert(*ids.get(index).ok_or_else(|| ModelError::selection("locked vertex out of range"))?);
        }
        let world = doc.world_transform(part).0;
        let inv = world.inverse();
        let mut handles = BTreeMap::<VertId, Vec<_>>::new();
        for view in &self.views {
            let p = view.frame.prepare(doc, &self.part)?;
            for obs in &view.landmarks {
                let &id = ids.get(obs.vertex).ok_or_else(|| ModelError::selection("landmark vertex out of range"))?;
                if !obs.weight.is_finite() || obs.weight <= 0. || obs.target.iter().any(|x| !x.is_finite()) {
                    return Err(ModelError::invalid("invalid landmark weight or target"));
                }
                let pos = world.transform_point(mesh.pos(id));
                let [x, y, _] =
                    p.cam.project(pos, p.size).ok_or_else(|| ModelError::selection("landmark behind camera"))?;
                let [u, v] = obs.target;
                let locked = (x - u).hypot(y - v) <= self.tolerance_px;
                let [u, v] = if locked { [x, y] } else { obs.target };
                // Each pixel defines an orthographic line or a perspective
                // ray. Minimise weighted squared distance to all those lines.
                let a = 2. * u / p.size - 1.;
                let b = 1. - 2. * v / p.size;
                let s = p.cam.right * a + p.cam.up * b;
                let (origin, dir) = if p.cam.ortho {
                    (p.cam.target + s * p.cam.half_extent, p.cam.forward)
                } else {
                    (p.cam.eye, (p.cam.forward + s * p.cam.fov_tan).normalize())
                };
                handles.entry(id).or_default().push((origin - pos, dir, obs.weight, locked));
            }
        }
        if handles.is_empty() || ids.len().saturating_mul(handles.len()) > 100_000_000 {
            return Err(ModelError::invalid("fit needs handles and at most 100M vertex/handle pairs"));
        }
        let mut controls = Vec::new();
        for (id, lines) in handles {
            let locked = fixed.contains(&id) || lines.iter().all(|l| l.3);
            let delta = if locked { Vec3::ZERO } else { fit_lines(&lines) };
            controls.push((world.transform_point(mesh.pos(id)), delta, locked));
        }
        let mut moves = Vec::new();
        for id in ids {
            if fixed.contains(&id) {
                continue;
            }
            let pos = world.transform_point(mesh.pos(id));
            let (mut value, mut total, mut influence) = (Vec3::ZERO, 0., 0.0_f32);
            for &(center, d, locked) in &controls {
                let dist = (pos - center).length();
                if locked && dist <= self.lock_radius {
                    influence = 0.;
                    break;
                }
                let a = smooth(dist / self.radius);
                if a <= 0. {
                    continue;
                }
                let w = a / (dist / self.radius).max(1e-6).powi(2);
                total += w;
                value += d * w;
                influence = influence.max(a);
            }
            if influence > 0. {
                let d = inv.transform_dir(value * (self.strength * influence / total));
                if !d.length().is_finite() {
                    return Err(ModelError::invalid("singular fitting transform"));
                }
                if d.length() > 1e-8 {
                    moves.push((id, d));
                }
            }
        }
        Ok(moves)
    }

    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let moves = self.displacements(doc)?;
        let m = &mut doc.part_or_default_mut(Some(&self.part))?.mesh;
        for &(id, d) in &moves {
            m.vert_mut(id).unwrap().pos += d;
        }
        Ok(moves.len())
    }
}

struct View {
    camera: Camera,
    reference: Option<(Mask, [u32; 4], Vec<f32>)>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Pick {
    pub vertex: usize,
    pub projections: Vec<Option<[f32; 2]>>,
    /// Convert the pixel brush radius at this point to a distance in the model.
    pub metres_per_pixel: f32,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Targets {
    pub part: String,
    /// Per-tile observations in viewport order, empty on unmarked tiles.
    pub views: Vec<Vec<Observation>>,
    pub radius: f32,
    #[serde(default)]
    pub protect: Vec<String>,
    #[serde(default)]
    pub match_px: Option<f32>,
}

struct Change {
    part: String,
    step: RecipeStep,
    positions: Vec<(VertId, Vec3, Vec3)>,
}

/// An isolated local history of contour gestures and landmark fits. The underlying document
/// cannot be edited behind the session's back while a gesture is in flight.
pub struct Session {
    doc: ModelDocument,
    scene: PreviewCache,
    opts: SheetOpts,
    views: Vec<View>,
    current: Option<Gesture>,
    undo: Vec<Change>,
    redo: Vec<Change>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pointer {
    pub part: String,
    pub view: usize,
    pub at: [f32; 2],
    pub radius: f32,
    #[serde(default = "snap")]
    pub snap_px: f32,
    #[serde(default)]
    pub all_edges: bool,
    #[serde(default)]
    pub protect: Vec<String>,
    /// None disables automatic locks.
    #[serde(default)]
    pub match_px: Option<f32>,
}

impl Session {
    pub fn new(doc: ModelDocument, mut opts: SheetOpts) -> Result<Self> {
        if !(128..=2048).contains(&opts.tile_size)
            || !(1..=8).contains(&opts.views.len())
            || opts.refs.len() > opts.views.len()
            || !opts.pose.is_empty()
            || opts.clip.is_some()
            || !opts.controls.is_empty()
            || !opts.morph_weights.is_empty()
            || !opts.ik.is_empty()
            || opts.level.is_some()
        {
            return Err(ModelError::invalid("use 1..8 unposed raw views, optional references and 128..2048 tiles"));
        }
        let mut bb = Aabb::default();
        for part in doc.parts.iter().filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly)) {
            let world = doc.world_transform(part).0;
            for i in part.mesh.vert_ids() {
                bb.encapsulate_point(world.transform_point(part.mesh.pos(i)));
            }
        }
        if !(bb.max - bb.min).length().is_finite() || bb.min.x > bb.max.x {
            return Err(ModelError::invalid("no visible mesh"));
        }
        if let Some((a, b)) = opts.focus {
            bb = Aabb { min: vec(a), max: vec(b) };
            if !(bb.max - bb.min).length().is_finite() || (0..3).any(|i| a[i] > b[i]) {
                return Err(ModelError::invalid("invalid focus"));
            }
        }
        opts.focus = Some((xyz(bb.min), xyz(bb.max)));
        opts.evaluated = false;
        let size = opts.tile_size;
        let scene = PreviewCache::new(&doc);
        let mut views = Vec::new();
        let fallback = Comparison {
            crops: Vec::new(),
            background: None,
            tolerance: 16,
            alpha: false,
            regions: Vec::new(),
            overlay: 0.4,
        };
        let cmp = opts.compare.as_ref().unwrap_or(&fallback);
        for (i, spec) in opts.views.iter().enumerate() {
            let camera = resolve_view(spec, &bb);
            let reference = if let Some(path) = opts.refs.get(i) {
                let img = image::open(path).map_err(|e| ModelError::io(format!("{}: {e}", path.display())))?;
                let mask = cmp.mask(img, i)?;
                let (mut tile, z) = scene.preview(&camera, size, false);
                let bounds = reference::bounds(&z.iter().map(|d| d.is_finite()).collect::<Vec<_>>(), size)?;
                let aligned = mask.overlay(&mut tile, bounds, 0.);
                let edge = reference::outline(&aligned, size as usize);
                Some((mask, bounds, reference::distances(&edge, size as usize)))
            } else {
                None
            };
            views.push(View { camera, reference });
        }
        Ok(Self { doc, scene, opts, views, current: None, undo: Vec::new(), redo: Vec::new() })
    }

    pub fn document(&self) -> &ModelDocument {
        &self.doc
    }

    fn matched(&self, part: &str, tolerance: f32) -> Result<Vec<usize>> {
        if !(0.0..=64.).contains(&tolerance) {
            return Err(ModelError::invalid("match_px must be in 0..64"));
        }
        let p = self.doc.part_or_default(Some(part))?;
        let world = self.doc.world_transform(p).0;
        let size = self.opts.tile_size;
        let mut locked = BTreeSet::new();
        let scene = &self.scene;
        for view in &self.views {
            let Some((_, _, target)) = &view.reference else { continue };
            let (_, z) = scene.preview(&view.camera, size, false);
            let edge = reference::outline(&z.iter().map(|v| v.is_finite()).collect::<Vec<_>>(), size as usize);
            let delta = view.camera.half_extent * 6. / size as f32;
            for (index, id) in p.mesh.vert_ids().enumerate() {
                let Some([x, y, depth]) = view.camera.project(world.transform_point(p.mesh.pos(id)), size as f32)
                else {
                    continue;
                };
                let mut close = false;
                for u in x.floor() as i32 - 1..=x.floor() as i32 + 1 {
                    for v in y.floor() as i32 - 1..=y.floor() as i32 + 1 {
                        if u >= 0 && v >= 0 && u < size as i32 && v < size as i32 {
                            let k = (v as u32 * size + u as u32) as usize;
                            close |= edge[k] && target[k] <= tolerance && depth <= z[k] + delta;
                        }
                    }
                }
                if close {
                    locked.insert(index);
                }
            }
        }
        Ok(locked.into_iter().collect())
    }

    fn frame(&self, index: usize) -> Result<Frame> {
        let view = self.opts.views.get(index).ok_or_else(|| ModelError::invalid("unknown view index"))?;
        Ok(Frame {
            view: view.clone(),
            tile_size: self.opts.tile_size,
            focus: self.opts.focus,
            through: false,
            lasso: Vec::new(),
            stencil: None,
        })
    }

    /// Pick one visible vertex in the selected tile, then show its identity in
    /// every other projection, including the normally occluded side.
    pub fn pick(&self, part: &str, view: usize, at: [f32; 2]) -> Result<Pick> {
        if self.current.is_some() || !at.iter().all(|x| x.is_finite()) {
            return Err(ModelError::invalid("finish the current gesture before picking a landmark"));
        }
        let p = self.frame(view)?.prepare(&self.doc, part)?;
        let mesh = &self.doc.part_or_default(Some(part))?.mesh;
        let mut nearest = None;
        let mut limit = snap();
        for (index, id) in mesh.vert_ids().enumerate() {
            let position = p.world.transform_point(mesh.pos(id));
            let Some([x, y, z]) = p.cam.project(position, p.size) else { continue };
            let distance = (at[0] - x).hypot(at[1] - y);
            if distance <= limit && p.project(mesh.pos(id)).is_some() {
                nearest = Some((index, position, z));
                limit = distance;
            }
        }
        let (vertex, pos, z) = nearest.ok_or_else(|| ModelError::selection("no visible vertex in range"))?;
        let projections = self.views.iter().map(|v| v.camera.project(pos, p.size).map(|[x, y, _]| [x, y])).collect();
        let metres_per_pixel = 2. * (if p.cam.ortho { p.cam.half_extent } else { z * p.cam.fov_tan }) / p.size;
        Ok(Pick { vertex, projections, metres_per_pixel })
    }

    /// Apply a group of landmarks as one undoable change. The compact recipe
    /// stores actual cameras, target pixels and locked ordinals for replay.
    pub fn fit(&mut self, targets: Targets) -> Result<usize> {
        self.finish(false);
        let views = targets
            .views
            .into_iter()
            .enumerate()
            .filter(|(_, landmarks)| !landmarks.is_empty())
            .map(|(i, landmarks)| Ok(FitView { frame: self.frame(i)?, landmarks }))
            .collect::<Result<_>>()?;
        let locked = if let Some(px) = targets.match_px { self.matched(&targets.part, px)? } else { Vec::new() };
        let op = Fit {
            part: targets.part,
            views,
            radius: targets.radius,
            protect: targets.protect,
            locked,
            tolerance_px: tolerance(),
            strength: 1.,
            lock_radius: targets.radius * 0.1,
        };
        let deltas = op.displacements(&self.doc)?;
        if deltas.is_empty() {
            return Ok(0);
        }
        let n = deltas.len();
        let m = &self.doc.part_or_default(Some(&op.part))?.mesh;
        let positions = deltas.into_iter().map(|(id, d)| (id, m.pos(id), m.pos(id) + d)).collect();
        let change = Change { part: op.part.clone(), step: RecipeStep::FitLandmarks(Box::new(op)), positions };
        self.restore(&change, true);
        self.redo.clear();
        self.record(change);
        Ok(n)
    }

    /// The gesture stays provisional until finish(true). Preview tiles show the
    /// exact weights and snapped anchor without modifying tags or materials.
    pub fn begin(&mut self, pointer: Pointer) -> Result<[f32; 2]> {
        self.finish(false);
        let frame = self.frame(pointer.view)?;
        let locked = if let Some(t) = pointer.match_px { self.matched(&pointer.part, t)? } else { Vec::new() };
        let op = Drag {
            part: pointer.part,
            frame,
            from: pointer.at,
            to: pointer.at,
            radius: pointer.radius,
            snap_px: pointer.snap_px,
            all_edges: pointer.all_edges,
            protect: pointer.protect,
            locked,
        };
        let gesture = op.prepare(&self.doc)?;
        let anchor = gesture.anchor;
        self.current = Some(gesture);
        Ok(anchor)
    }
    pub fn drag(&mut self, to: [f32; 2]) -> Result<()> {
        let g = self.current.as_mut().ok_or_else(|| ModelError::invalid("no active drag"))?;
        g.move_to(&mut self.doc, to)?;
        self.scene.refit(&self.doc, &g.input.part, g.points.iter().map(|p| p.id));
        Ok(())
    }
    pub fn finish(&mut self, commit: bool) {
        let Some(mut gesture) = self.current.take() else { return };
        if !commit || gesture.input.to == gesture.input.from {
            gesture.move_to(&mut self.doc, gesture.input.from).expect("known gesture origin");
            self.scene.refit(&self.doc, &gesture.input.part, gesture.points.iter().map(|p| p.id));
            return;
        }
        let part = gesture.input.part.clone();
        let mesh = &self.doc.part(&part).expect("known gesture part").mesh;
        let positions = gesture.points.iter().map(|p| (p.id, p.start, mesh.pos(p.id))).collect();
        self.redo.clear();
        self.record(Change { part, step: RecipeStep::ContourDrag(Box::new(gesture.input)), positions });
    }
    fn restore(&mut self, change: &Change, forward: bool) {
        let mesh = &mut self.doc.part_or_default_mut(Some(&change.part)).expect("known edit part").mesh;
        for &(id, before, after) in &change.positions {
            mesh.vert_mut(id).unwrap().pos = if forward { after } else { before };
        }
        self.scene.refit(&self.doc, &change.part, change.positions.iter().map(|p| p.0));
    }
    fn record(&mut self, change: Change) {
        if let Some(r) = &mut self.doc.recipe {
            r.steps.push(change.step.clone());
        }
        self.undo.push(change);
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
    }
    pub fn undo(&mut self) -> bool {
        self.finish(false);
        let Some(g) = self.undo.pop() else { return false };
        self.restore(&g, false);
        if let Some(r) = &mut self.doc.recipe {
            r.steps.pop();
        }
        self.redo.push(g);
        true
    }
    pub fn redo(&mut self) -> bool {
        self.finish(false);
        let Some(g) = self.redo.pop() else { return false };
        self.restore(&g, true);
        self.record(g);
        true
    }

    pub fn tiles(&self, opacity: f32, wire: bool) -> Result<Vec<RgbImage>> {
        if !(0.0..=1.).contains(&opacity) {
            return Err(ModelError::invalid("opacity must be in 0..1"));
        }
        let scene = &self.scene;
        let size = self.opts.tile_size;
        let render = |v: &View| -> Result<RgbImage> {
            let (mut tile, depth) = scene.preview(&v.camera, size, wire);
            if let Some((mask, m, _)) = &v.reference {
                mask.overlay(&mut tile, *m, opacity);
            }
            if let Some(g) = &self.current {
                let part = self.doc.part_or_default(Some(&g.input.part))?;
                let world = self.doc.world_transform(part).0;
                for p in &g.points {
                    if let Some([x, y, z]) = v.camera.project(world.transform_point(part.mesh.pos(p.id)), size as f32) {
                        let c = Rgb([255, (214. - 132. * p.weight) as u8, 55]);
                        for a in -2..=2 {
                            for b in -2..=2 {
                                let (i, j) = (x as i32 + a, y as i32 + b);
                                if a * a + b * b <= 4
                                    && i >= 0
                                    && j >= 0
                                    && i < size as i32
                                    && j < size as i32
                                    && z <= depth[(j as u32 * size + i as u32) as usize]
                                        + v.camera.half_extent * 8. / size as f32
                                {
                                    tile.put_pixel(i as u32, j as u32, c);
                                }
                            }
                        }
                    }
                }
            }
            Ok(tile)
        };
        if self.views.len() == 1 || cfg!(target_os = "emscripten") {
            return self.views.iter().map(render).collect();
        }
        std::thread::scope(|scope| {
            let workers = self.views.iter().map(|view| scope.spawn(|| render(view))).collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|worker| worker.join().map_err(|_| ModelError::invalid("preview worker failed"))?)
                .collect()
        })
    }
}
