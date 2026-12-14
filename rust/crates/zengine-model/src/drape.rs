//! Offline position-based cloth and static contact repair. Positions, clearance and
//! acceleration are in world space. Only commit the solved positions after validation.
use crate::{BMesh, ModelDocument, ModelError, Result, VertId, bmesh_bvh::TriBvh, surface_tools::v};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;
fn iterations() -> u32 {
    6
}
fn frames() -> u32 {
    30
}
fn gravity() -> [f32; 3] {
    [0., -9.81, 0.]
}
fn step() -> f32 {
    1. / 60.
}
fn damping() -> f32 {
    0.04
}
fn margin() -> f32 {
    0.002
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Fabric {
    Silk,
    #[default]
    Cotton,
    Leather,
    Velvet,
    Lace,
    Satin,
    Rubber,
    Corset,
}
impl Fabric {
    fn properties(self) -> [f32; 3] {
        match self {
            Self::Silk => [0.87, 0.24, 0.02],
            Self::Cotton => [0.94, 0.43, 0.1],
            Self::Leather => [0.98, 0.7, 0.52],
            Self::Velvet => [0.91, 0.55, 0.22],
            Self::Lace => [0.7, 0.22, 0.035],
            Self::Satin => [0.88, 0.32, 0.07],
            Self::Rubber => [0.33, 0.15, 0.08],
            Self::Corset => [1., 0.9, 0.85],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Contacts {
    pub part: String,
    #[serde(default)]
    pub colliders: Vec<String>,
    /// For an oriented open surface use the side indicated by its face normal.
    #[serde(default)]
    pub open: bool,
    #[serde(default = "margin")]
    pub gap: f32,
    #[serde(default)]
    pub pins: Vec<String>,
    #[serde(default)]
    pub self_gap: Option<f32>,
    #[serde(default = "iterations")]
    pub iterations: u32,
    #[serde(default)]
    pub floor: Option<f32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Drape {
    #[serde(flatten)]
    pub contacts: Contacts,
    #[serde(default)]
    pub fabric: Fabric,
    #[serde(default = "frames")]
    pub frames: u32,
    #[serde(default = "gravity")]
    pub gravity: [f32; 3],
    #[serde(default = "step")]
    pub dt: f32,
    #[serde(default = "damping")]
    pub damping: f32,
    #[serde(default)]
    pub friction: f32,
    /// Pairs of vertex IDs. A zero rest length brings the cloth edges together.
    #[serde(default)]
    pub seams: Vec<[u32; 2]>,
    #[serde(default)]
    pub sew: Vec<[String; 2]>,
    #[serde(default)]
    pub constraints: Option<[f32; 3]>,
}
struct Link(usize, usize, f32, f32);
fn links(mesh: &BMesh, d: &Drape) -> Result<Vec<Link>> {
    let [stretch, shear, bend] = d.constraints.unwrap_or_else(|| d.fabric.properties());
    if [stretch, shear, bend, d.damping, d.friction].iter().any(|x| !(0.0..=1.0).contains(x))
        || !(0.00001..=0.1).contains(&d.dt)
        || !v(d.gravity).length().is_finite()
    {
        return Err(ModelError::invalid(
            "cloth constraints and damping in 0..1, dt in 1e-5..0.1, finite gravity required",
        ));
    }
    let mut out = Vec::new();
    let mut link = |a: VertId, b: VertId, k: f32| {
        if k > 0. {
            out.push(Link(a.0 as usize, b.0 as usize, (mesh.pos(a) - mesh.pos(b)).length(), k))
        }
    };
    for edge in mesh.edge_ids() {
        let [a, b] = mesh.edge(edge).unwrap().verts;
        link(a, b, stretch);
        if let &[f, g] = mesh.edge_faces(edge) {
            // Pair opposite corners across an interior edge for bending resistance.
            for &i in &mesh.face(f).unwrap().verts {
                if i == a || i == b {
                    continue;
                }
                let pivot = if mesh.edge_between(i, a).is_some() { a } else { b };
                if let Some(&j) = mesh
                    .face(g)
                    .unwrap()
                    .verts
                    .iter()
                    .find(|&&j| j != a && j != b && mesh.edge_between(pivot, j).is_some())
                {
                    link(i, j, bend)
                }
            }
        }
    }
    for f in mesh.face_ids() {
        if let &[a, b, c, d] = mesh.face(f).unwrap().verts.as_slice() {
            link(a, c, shear);
            link(b, d, shear)
        }
    }
    for &[a, b] in &d.seams {
        if a == b || mesh.vert(VertId(a)).is_none() || mesh.vert(VertId(b)).is_none() {
            return Err(ModelError::invalid("invalid seam pair"));
        }
        out.push(Link(a as usize, b as usize, 0., 1.))
    }
    for [a, b] in &d.sew {
        let get = |tag: &String| mesh.vert_tags.get(tag).ok_or_else(|| ModelError::selection("unknown seam tag"));
        let (x, y) = (get(a)?, get(b)?);
        if x.is_empty() || x.len() != y.len() || a == b {
            return Err(ModelError::invalid("sewn edges need distinct tags with equal nonzero lengths"));
        }
        for (i, j) in x.iter().zip(y) {
            out.push(Link(i.0 as usize, j.0 as usize, 0., 1.))
        }
    }
    Ok(out)
}

fn constrain(p: &mut [Vec3], mobile: &[bool], Link(i, j, rest, k): Link) {
    let delta = p[j] - p[i];
    let length = delta.length();
    let count = mobile[i] as u8 + mobile[j] as u8;
    if count == 0 {
        return;
    }
    let correction =
        if length < 1e-9 { Vec3::RIGHT * (-rest) } else { delta * ((length - rest) / length) } * (k / count as f32);
    if mobile[i] {
        p[i] += correction
    }
    if mobile[j] {
        p[j] -= correction
    }
}
fn self_contact(
    m: &BMesh,
    p: &mut [Vec3],
    mobile: &[bool],
    gap: f32,
    skip: &BTreeSet<(usize, usize)>,
) -> Result<usize> {
    let mut cells = std::collections::HashMap::<[i32; 3], Vec<usize>>::new();
    let mut count = 0;
    for id in m.vert_ids() {
        let i = id.0 as usize;
        let key = [p[i].x, p[i].y, p[i].z].map(|x| (x / gap).floor() as i32);
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    let neighbour = [key[0].saturating_add(x), key[1].saturating_add(y), key[2].saturating_add(z)];
                    if let Some(ids) = cells.get(&neighbour) {
                        for &j in ids {
                            if (p[i] - p[j]).length() < gap
                                && !skip.contains(&(j, i))
                                && m.edge_between(id, VertId(j as u32)).is_none()
                            {
                                constrain(p, mobile, Link(i, j, gap, 1.));
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
        let bucket = cells.entry(key).or_default();
        if bucket.len() > 2048 {
            return Err(ModelError::invalid("self_gap too large for mesh density"));
        }
        bucket.push(i);
    }
    Ok(count)
}
fn correction(tree: &TriBvh, p: Vec3, opts: &Contacts) -> Option<Vec3> {
    let hit = tree.closest_point(p)?;
    let delta = p - hit.position;
    let dist = hit.dist_sq.sqrt();
    let normal = if hit.normal == Vec3::ZERO { hit.face_normal } else { hit.normal };
    if opts.open {
        let h = delta.dot(hit.face_normal);
        if h < opts.gap && (delta - hit.face_normal * h).length() <= opts.gap + 1e-6 {
            return Some(hit.face_normal * (opts.gap - h));
        }
        return None;
    }
    let inside = tree.ray_parity_inside(p, Vec3::new(0.73121, 0.48917, 0.47531).normalize());
    if !inside && dist >= opts.gap - 1e-7 {
        return None;
    }
    let outward = if dist < 1e-7 {
        normal
    } else if inside {
        -delta / dist
    } else {
        delta / dist
    };
    Some(hit.position + outward * opts.gap - p)
}
impl Contacts {
    pub fn solve(&self, doc: &mut ModelDocument, cloth: Option<&Drape>) -> Result<BTreeMap<String, usize>> {
        let frames = cloth.map_or(1, |c| c.frames);
        if !(1..=600).contains(&frames)
            || !(1..=64).contains(&self.iterations)
            || !(0.0..=1000.).contains(&self.gap)
            || self.self_gap.is_some_and(|x| !x.is_finite() || x <= 0.)
            || self.floor.is_some_and(|x| !x.is_finite())
            || (cloth.is_none() && self.floor.is_none() && self.colliders.is_empty() && self.self_gap.is_none())
        {
            return Err(ModelError::invalid("invalid contact or time parameters, or missing collider"));
        }
        let target = doc.part_or_default(Some(&self.part))?;
        let (world, sign) = doc.world_transform(target);
        if sign == 0. {
            return Err(ModelError::invalid("singular transform"));
        }
        let inv = world.inverse();
        let m = doc.world_mesh(target, false);
        if m.vert_count() as u64 * frames as u64 * self.iterations as u64 > 100_000_000 {
            return Err(ModelError::invalid("cloth solve exceeds 100M vertex iterations"));
        }
        let mut trees = Vec::new();
        for name in &self.colliders {
            if name == &self.part {
                return Err(ModelError::invalid("use self_gap for self collisions"));
            }
            let src = doc.world_mesh(doc.part_or_default(Some(name))?, true);
            if !self.open && src.edge_ids().any(|e| src.edge_faces(e).len() != 2) {
                return Err(ModelError::topology("use open=true for a sheet collider"));
            }
            let tree = TriBvh::build(&src);
            if tree.is_empty() {
                return Err(ModelError::invalid("empty collider"));
            }
            trees.push(tree)
        }
        let mut mobile = vec![true; m.vert_slots()];
        for tag in &self.pins {
            for id in m.vert_tags.get(tag).ok_or_else(|| ModelError::selection(format!("unknown pin tag {tag}")))? {
                mobile[id.0 as usize] = false
            }
        }
        let constraints = cloth.map(|c| links(&m, c)).transpose()?.unwrap_or_default();
        let skip = constraints.iter().filter(|l| l.2 == 0.).map(|l| (l.0.min(l.1), l.0.max(l.1))).collect();
        let mut p = vec![Vec3::ZERO; m.vert_slots()];
        for id in m.vert_ids() {
            p[id.0 as usize] = m.pos(id)
        }
        let mut old = p.clone();
        let mut count = 0;
        for _ in 0..frames {
            if let Some(d) = cloth {
                for i in 0..p.len() {
                    if mobile[i] {
                        let current = p[i];
                        p[i] += (current - old[i]) * (1. - d.damping) + v(d.gravity) * (d.dt * d.dt);
                        // Sweep the full integration segment. Thin collision surfaces
                        // can lie entirely between the old and predicted positions.
                        let travel = p[i] - current;
                        let length = travel.length();
                        let mut best = length;
                        if length > 1e-7 {
                            let dir = travel / length;
                            for tree in &trees {
                                if let Some(hit) = tree.raycast(current, dir, 1e-7, best, None)
                                    && (!self.open || hit.face_normal.dot(dir) < 0.)
                                {
                                    let n =
                                        if hit.face_normal.dot(dir) > 0. { -hit.face_normal } else { hit.face_normal };
                                    p[i] = hit.position + n * self.gap;
                                    best = hit.t;
                                    count += 1;
                                }
                            }
                        }
                        old[i] = current;
                    }
                }
            }
            for _ in 0..self.iterations {
                for &Link(i, j, r, k) in &constraints {
                    constrain(&mut p, &mobile, Link(i, j, r, k))
                }
                if let Some(g) = self.self_gap {
                    count += self_contact(&m, &mut p, &mobile, g, &skip)?
                }
                for id in m.vert_ids() {
                    let i = id.0 as usize;
                    if !mobile[i] {
                        continue;
                    }
                    let mut normal = Vec3::ZERO;
                    for tree in &trees {
                        if let Some(d) = correction(tree, p[i], self) {
                            p[i] += d;
                            normal += d.normalize();
                            count += 1
                        }
                    }
                    if let Some(f) = self.floor
                        && p[i].y < f + self.gap
                    {
                        p[i].y = f + self.gap;
                        normal += Vec3::UP;
                        count += 1
                    }
                    if let Some(d) = cloth
                        && normal != Vec3::ZERO
                    {
                        let n = normal.normalize();
                        let velocity = p[i] - old[i];
                        let tangential = velocity - n * velocity.dot(n);
                        old[i] = p[i] - tangential * (1. - d.friction) - n * velocity.dot(n).max(0.);
                    }
                    if !p[i].length().is_finite() {
                        return Err(ModelError::invalid("unstable solve"));
                    }
                }
            }
        }
        let mut moved = 0;
        let mut remaining = 0;
        let dst = &mut doc.part_or_default_mut(Some(&self.part))?.mesh;
        for id in m.vert_ids() {
            let q = p[id.0 as usize];
            if trees.iter().any(|tree| correction(tree, q, self).is_some_and(|d| d.length() > 1e-6))
                || self.floor.is_some_and(|f| q.y < f + self.gap - 1e-6)
            {
                remaining += 1
            }
            if q != m.pos(id) {
                dst.vert_mut(id).unwrap().pos = inv.transform_point(q);
                moved += 1
            }
        }
        Ok(BTreeMap::from([
            ("moved".into(), moved),
            ("corrections".into(), count),
            ("remaining_collider_vertices".into(), remaining),
            ("constraints".into(), constraints.len()),
        ]))
    }
}
