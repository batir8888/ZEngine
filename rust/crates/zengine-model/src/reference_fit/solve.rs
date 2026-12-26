use super::{
    PartEdit, PixelLength, Position, Request, Target,
    display::Sheet,
    field::{Observation, View},
    xyz,
};
use crate::{BMesh, ModelDocument, ModelError, Result, VertId, bmesh::triangulate_polygon_indices, bmesh_bvh::TriBvh};
use serde_json::{Value, json};
use std::path::Path;
use zengine_math::{Vec2, Vec3};

struct State {
    views: Vec<Observation>,
    error: f32,
}
impl State {
    fn evaluate(mesh: &BMesh, views: &[View]) -> Result<Self> {
        let mut triangles = Vec::new();
        for fid in mesh.face_ids() {
            let face = mesh.face(fid).unwrap();
            let normal = mesh.face_normal(fid);
            if normal.length() < 1e-8 {
                continue;
            }
            for tri in triangulate_polygon_indices(mesh, &face.verts, normal) {
                triangles.push(tri.map(|index| face.verts[index]));
            }
        }
        let mut error = 0.;
        let mut weight = 0.;
        let mut observations = Vec::new();
        for view in views {
            let observation = view.compare(mesh, &triangles)?;
            error += view.weight * observation.loss;
            weight += view.weight;
            observations.push(observation);
        }
        Ok(Self { views: observations, error: error / weight })
    }

    // Do not chase isolated quantization errors once the requested
    // tolerance is met. A distant local outlier still deserves a correction.
    fn satisfied(&self, tolerance: f32) -> bool {
        self.views.iter().all(|v| {
            v.loss <= tolerance
                && v.landmarks.iter().all(|m| m.shift.length() <= tolerance)
                && v.contour.iter().all(|m| m.shift.length() <= tolerance + 1.)
        })
    }

    fn improves(&self, previous: &State, tolerance: f32) -> bool {
        if self.error + 1e-5 >= previous.error {
            return false;
        }
        self.views.iter().zip(&previous.views).all(|(new, old)| {
            // Preserve a camera or a landmark that already matches its reference.
            (old.loss > tolerance || new.loss <= tolerance + 1e-4)
                && new
                    .landmarks
                    .iter()
                    .zip(&old.landmarks)
                    .all(|(a, b)| b.shift.length() > tolerance || a.shift.length() <= tolerance + 1e-4)
        })
    }
}

#[derive(Clone, Copy, Default)]
struct Force {
    displacement: Vec3,
    weight: f32,
}

impl Force {
    fn add(&mut self, delta: Vec3, weight: f32) {
        self.displacement += delta * weight;
        self.weight += weight;
    }
    fn value(self) -> Vec3 {
        if self.weight > 0. { self.displacement / self.weight } else { Vec3::ZERO }
    }
}

fn shift(view: &View, world: Vec3, delta: Vec2, req: &Request) -> Vec3 {
    let distance = delta.length();
    if distance <= req.tolerance_px {
        return Vec3::ZERO;
    }
    let cam = &view.cam;
    let extent = if cam.ortho { cam.half_extent } else { (world - cam.eye).dot(cam.forward) * cam.fov_tan };
    if !cam.lens.standard() {
        let Some([x, y, _]) = cam.project(world, 1.) else {
            return Vec3::ZERO;
        };
        let from = Vec2::new(x, y);
        let to = from + delta * (req.max_step_px.min(distance - req.tolerance_px * 0.6) / distance / view.size as f32);
        let (Some(a), Some(b)) = (cam.lens.unproject(from), cam.lens.unproject(to)) else {
            return Vec3::ZERO;
        };
        return (cam.right * (b.x - a.x) + cam.up * (b.y - a.y)) * extent;
    }
    let px = 2. * extent / view.size as f32;
    (cam.right * delta.x - cam.up * delta.y) * (px * req.max_step_px.min(distance - req.tolerance_px * 0.6) / distance)
}

pub(super) struct Motion {
    pub field: Vec<Vec3>,
    pub evidence: Vec<u16>,
    visible: Vec<u16>,
}

impl Motion {
    fn report(&self, ids: &[VertId], mesh: &BMesh) -> Value {
        let mut observed = 0;
        let mut multiview = 0;
        let mut unseen = 0;
        let mut corrections = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            let k = id.0 as usize;
            let views = self.evidence[k].count_ones();
            if self.visible[k] == 0 {
                unseen += 1;
            }
            if views == 0 {
                continue;
            }
            observed += 1;
            multiview += usize::from(views > 1);
            let d = self.field[k];
            if d.length() > 1e-9 {
                corrections.push((index, d.length(), views, d));
            }
        }
        corrections.sort_by(|a, b| b.1.total_cmp(&a.1));
        let corrections=corrections.into_iter().take(32).map(|(index,length,count,delta)|{
            json!({"vertex":index,"position_m":xyz(mesh.pos(ids[index])),"world_delta_m":xyz(delta),"views":count,"length_m":length})
        }).collect::<Vec<_>>();
        json!({"observed":observed,"multi_view":multiview,"unobserved":ids.len()-observed,
            "not_visible":unseen,"corrections":corrections})
    }
}

fn motion(req: &Request, mesh: &BMesh, views: &[View], state: &State, fixed: &[bool]) -> Motion {
    let mut total = vec![Force::default(); mesh.vert_slots()];
    let mut evidence = vec![0u16; total.len()];
    let mut visible = vec![0u16; total.len()];
    let mut agreed = vec![0u16; total.len()];
    for (index, (view, observed)) in views.iter().zip(&state.views).enumerate() {
        let bit = 1 << index;
        for (flags, &seen) in visible.iter_mut().zip(&observed.visible) {
            if seen {
                *flags |= bit;
            }
        }
        let mut contributions = vec![Force::default(); total.len()];
        for (mark, hit) in observed.contour.iter().zip(&observed.contacts) {
            let [a, b, c] = hit.vertices.map(|id| mesh.pos(id));
            let [u, w, t] = hit.bary;
            let delta = shift(view, a * u + b * w + c * t, mark.shift, req);
            for (id, weight) in hit.vertices.into_iter().zip(hit.bary) {
                if weight > 0.001 {
                    contributions[id.0 as usize].add(delta, weight);
                    evidence[id.0 as usize] |= bit;
                }
            }
        }
        // Normalize before combining views: a long silhouette must not
        // overwhelm a shorter one or independently weighted landmarks.
        for (i, (sum, c)) in total.iter_mut().zip(contributions).enumerate() {
            if c.weight > 0. {
                if c.weight >= 1. && c.displacement == Vec3::ZERO {
                    agreed[i] |= bit;
                }
                sum.add(c.value(), view.weight);
            }
        }
        for (mark, observed) in view.marks.iter().zip(&observed.landmarks) {
            let delta = shift(view, mesh.pos(mark.vertex), observed.shift, req);
            total[mark.vertex.0 as usize].add(delta, observed.weight * view.weight * 4.);
            evidence[mark.vertex.0 as usize] |= bit;
            if observed.shift.length() <= req.tolerance_px {
                agreed[mark.vertex.0 as usize] |= bit;
            } else {
                agreed[mark.vertex.0 as usize] &= !bit;
            }
        }
    }

    let mut field =
        total.iter().enumerate().map(|(i, f)| if fixed[i] { Vec3::ZERO } else { f.value() }).collect::<Vec<_>>();
    let mut next = field.clone();
    for _ in 0..req.smooth_steps {
        for id in mesh.vert_ids() {
            let i = id.0 as usize;
            if fixed[i] {
                continue;
            }
            let adjacent = mesh.vert_neighbors(id);
            if adjacent.is_empty() {
                continue;
            }
            let mean = adjacent.iter().fold(Vec3::ZERO, |s, u| s + field[u.0 as usize]) / adjacent.len() as f32;
            next[i] = if total[i].weight > 0. { mean.lerp(total[i].value(), 0.8) } else { mean };
        }
        std::mem::swap(&mut field, &mut next);
    }
    // On a matched contour the remaining freedom is depth along the
    // projection ray. Two nonparallel agreements constrain all coordinates.
    for id in mesh.vert_ids() {
        let i = id.0 as usize;
        if agreed[i] == 0 || fixed[i] {
            continue;
        }
        let mut line: Option<Vec3> = None;
        for (j, view) in views.iter().enumerate() {
            if agreed[i] & (1 << j) == 0 {
                continue;
            }
            let dir = if view.cam.ortho { view.cam.forward } else { (mesh.pos(id) - view.cam.eye).normalize() };
            if line.is_some_and(|prev| prev.cross(dir).length() > 1e-4) {
                field[i] = Vec3::ZERO;
                break;
            }
            line = Some(dir);
            field[i] = dir * field[i].dot(dir);
        }
    }
    Motion { field, evidence, visible }
}

pub(super) fn run(
    req: &Request,
    doc: &ModelDocument,
    root: &Path,
    target: &Target,
    mut sheet: Option<&mut Sheet>,
    obstacles: &mut std::collections::BTreeMap<String, TriBvh>,
) -> Result<(PartEdit, Value)> {
    let part = doc.part_or_default(Some(&target.part))?;
    let ids = part.mesh.vert_ids().collect::<Vec<_>>();
    if ids.len() > 500_000 || part.mesh.face_count() == 0 {
        return Err(ModelError::invalid("reference fitting needs a nonempty cage up to 500k vertices"));
    }
    let mut fixed = vec![false; part.mesh.vert_slots()];
    for tag in &target.protect {
        let vertices = part
            .mesh
            .vert_tags
            .get(tag)
            .ok_or_else(|| ModelError::selection(format!("unknown protection tag '{tag}'")))?;
        for id in vertices {
            fixed[id.0 as usize] = true;
        }
    }
    for &i in &target.locked {
        let id = ids.get(i).ok_or_else(|| ModelError::selection("locked vertex out of range"))?;
        fixed[id.0 as usize] = true;
    }
    let views = target
        .views
        .iter()
        .map(|view| View::new(req, doc, &target.part, view, root, &ids))
        .collect::<Result<Vec<_>>>()?;
    let mut mesh = doc.world_mesh(part, false);
    let base = TriBvh::build(&mesh);
    if base.is_empty() {
        return Err(ModelError::selection("reference target has no usable faces"));
    }
    let mut state = State::evaluate(&mesh, &views)?;
    let mut trace = vec![state.error];
    let start = state.views.iter().map(|s| &s.report).collect::<Vec<_>>();
    let before = json!(start);
    if let Some(output) = sheet.as_mut() {
        output.draw(&target.part, &views, &state.views, false);
    }
    let mut accepted = 0;
    let mut blocked = 0usize;
    let guard = obstacles.remove(&target.part).is_some();
    let mut changes = motion(req, &mesh, &views, &state, &fixed);
    let mut aligned_steps = 0;
    let mut coarse = req.align && !fixed.iter().any(|b| *b);
    if coarse && let Some(field) = super::align::estimate(req, &mesh, &views, &state.views) {
        changes.field = field;
    } else {
        coarse = false;
    }
    let support = changes.report(&ids, &mesh);
    if let Some(output) = sheet.as_mut() {
        output.support(&mesh, &base, &changes, &fixed, &views);
    }
    while accepted < req.iterations && !state.satisfied(req.tolerance_px) {
        if changes.field.iter().all(|v| v.length() < 1e-9) {
            break;
        }
        let mut fraction = req.strength;
        let mut improved = false;
        for _ in 0..6 {
            let mut candidate = mesh.clone();
            for id in &ids {
                candidate.vert_mut(*id).unwrap().pos += changes.field[id.0 as usize] * fraction;
            }
            if base.preserves_winding(&candidate)
                && let Ok(next) = State::evaluate(&candidate, &views)
                && next.improves(&state, req.tolerance_px)
            {
                if obstacles.values().any(|tree| crate::collision::crosses_surface(&base, &mesh, &candidate, tree)) {
                    blocked += 1;
                    fraction *= 0.5;
                    continue;
                }
                mesh = candidate;
                state = next;
                accepted += 1;
                aligned_steps += u32::from(coarse);
                trace.push(state.error);
                improved = true;
                break;
            }
            fraction *= 0.5;
        }
        if !improved && !coarse {
            break;
        }
        if coarse
            && improved
            && accepted < req.iterations
            && let Some(field) = super::align::estimate(req, &mesh, &views, &state.views)
        {
            changes.field = field;
        } else {
            coarse = false;
            changes = motion(req, &mesh, &views, &state, &fixed);
        }
    }
    let transform = doc.world_transform(part).0;
    let inverse = transform.inverse();
    let mut positions = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        let from = part.mesh.pos(id);
        let delta = inverse.transform_dir(mesh.pos(id) - transform.transform_point(from));
        if !fixed[id.0 as usize] && delta.length() > 1e-9 {
            positions.push(Position { vertex: index, from: xyz(from), to: xyz(from + delta) });
        }
    }
    if let Some(output) = sheet {
        output.draw(&target.part, &views, &state.views, true);
    }
    if guard {
        // Subsequent targets must see the latest accepted pose.
        let mut next = part.clone();
        for p in &positions {
            next.mesh.vert_mut(ids[p.vertex]).unwrap().pos = crate::surface_tools::v(p.to);
        }
        obstacles.insert(target.part.clone(), TriBvh::build(&doc.world_mesh(&next, true)));
    }
    let after = state.views.iter().map(|s| &s.report).collect::<Vec<_>>();
    let info = json!({"part":target.part,"support":support,"remaining":changes.report(&ids,&mesh),"before":before,"after":after,"accepted":accepted,"blocked_steps":blocked,"aligned_steps":aligned_steps,"within_tolerance":state.satisfied(req.tolerance_px),"loss_px":trace,
        "protected":fixed.iter().filter(|&&b|b).count(),"moved":positions.len()});
    Ok((
        PartEdit {
            part: target.part.clone(),
            count: ids.len(),
            topology: format!("{:016x}", crate::multires::signature(&part.mesh)),
            positions,
        },
        info,
    ))
}
