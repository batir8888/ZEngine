//! Deterministic guide bundles, hair cards and arc-length arrays.
use crate::{
    BMesh, ModelDocument, ModelError, Result,
    bmesh_bvh::TriBvh,
    primitives::CapMode,
    surface_tools::{grid, insert, v, xyz},
    sweep::{Section, Sweep},
};
use serde::{Deserialize, Serialize};
use zengine_math::{Quat, Vec3};
fn one() -> usize {
    1
}
fn flatness() -> f32 {
    0.35
}
fn tip() -> f32 {
    0.035
}
fn sides() -> usize {
    8
}
fn spans() -> usize {
    5
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Groom {
    pub name: String,
    #[serde(default)]
    pub guides: Vec<Vec<[f32; 3]>>,
    #[serde(default)]
    pub fur: Option<Fur>,
    pub radius: f32,
    #[serde(default = "one")]
    pub count: usize,
    #[serde(default = "flatness")]
    pub flatness: f32,
    #[serde(default = "tip")]
    pub tip: f32,
    #[serde(default)]
    pub spread: f32,
    #[serde(default)]
    pub clump: f32,
    #[serde(default)]
    pub curl: f32,
    #[serde(default)]
    pub turns: f32,
    #[serde(default)]
    pub twist_deg: f32,
    #[serde(default)]
    pub comb: [f32; 3],
    #[serde(default = "sides")]
    pub segments: usize,
    #[serde(default = "spans")]
    pub steps: usize,
    #[serde(default)]
    pub cards: bool,
    #[serde(default)]
    pub scalp: Option<String>,
    #[serde(default)]
    pub material: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fur {
    pub roots: usize,
    pub length: f32,
    #[serde(default)]
    pub seed: u32,
    #[serde(default)]
    pub mask: Option<String>,
    #[serde(default)]
    pub variation: f32,
}
impl Fur {
    fn scatter(&self, doc: &ModelDocument, name: &str) -> Result<Vec<Vec<[f32; 3]>>> {
        if !(1..=50000).contains(&self.roots)
            || !self.length.is_finite()
            || self.length <= 0.
            || !(0.0..=0.95).contains(&self.variation)
        {
            return Err(ModelError::invalid("use 1..50000 roots, positive length, variation 0..0.95"));
        }
        let mesh = doc.world_mesh(doc.part_or_default(Some(name))?, true);
        let mask = self
            .mask
            .as_ref()
            .map(|t| mesh.face_tags.get(t).ok_or_else(|| ModelError::selection("unknown fur face tag")))
            .transpose()?;
        let tree = TriBvh::build(&mesh);
        let mut sum = 0.;
        let mut tris = Vec::new();
        for tri in &tree.tris {
            if mask.is_some_and(|s| !s.contains(&tri.face)) {
                continue;
            }
            let area = (tri.p1 - tri.p0).cross(tri.p2 - tri.p0).length();
            if area <= 0. {
                continue;
            }
            sum += area;
            tris.push((sum, tri));
        }
        if tris.is_empty() {
            return Err(ModelError::selection("empty fur area"));
        }
        let mut state = self.seed;
        let mut rand = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) as f32 / 16777216.
        };
        let mut guides = Vec::with_capacity(self.roots);
        for i in 0..self.roots {
            let needle = (i as f32 + rand()) / self.roots as f32 * sum;
            let index = tris.partition_point(|(w, _)| *w < needle).min(tris.len() - 1);
            let f = tris[index].1;
            let s = rand().sqrt();
            let a = 1. - s;
            let b = s * rand();
            let c = s - b;
            let p = f.p0 * a + f.p1 * b + f.p2 * c;
            let n = (f.n0 * a + f.n1 * b + f.n2 * c).normalize();
            let tip = p + n * (self.length * (1. + self.variation * (rand() * 2. - 1.)));
            guides.push(vec![xyz(p), xyz(tip)]);
        }
        Ok(guides)
    }
}
fn frame(t: Vec3) -> (Vec3, Vec3) {
    let axis = if t.x.abs() < 0.94 { Vec3::RIGHT } else { Vec3::UP };
    let u = (axis - t * t.dot(axis)).normalize();
    (u, t.cross(u))
}
fn sample(points: &[[f32; 3]], t: f32) -> Vec3 {
    let f = (points.len() - 1) as f32 * t;
    let i = (f as usize).min(points.len() - 2);
    let s = f - i as f32;
    let a = v(points[i]);
    let b = v(points[i + 1]);
    let d0 = (b - v(points[i.saturating_sub(1)])) * 0.5;
    let d1 = (v(points[(i + 2).min(points.len() - 1)]) - a) * 0.5;
    a + (b - a) * (s * s * (3. - 2. * s)) + d0 * (s * (1. - s) * (1. - s)) + d1 * (s * s * (s - 1.))
}
impl Groom {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        if let Some(fur) = &self.fur {
            let name = self.scalp.as_deref().ok_or_else(|| ModelError::invalid("fur needs a scalp part"))?;
            let mut groom = self.clone();
            groom.guides.extend(fur.scatter(doc, name)?);
            groom.fur = None;
            return groom.build(doc);
        }
        if self.guides.is_empty()
            || !(1..=4096).contains(&self.count)
            || !(1..=64).contains(&self.steps)
            || !(3..=128).contains(&self.segments)
            || !(0.0..=1.0).contains(&self.clump)
            || self.radius <= 0.
            || self.tip <= 0.
            || self.flatness <= 0.
            || self.spread < 0.
            || self.guides.iter().any(|g| g.len() < 2 || g.windows(2).any(|p| (v(p[0]) - v(p[1])).length() < 1e-7))
            || self.guides.iter().map(Vec::len).sum::<usize>()
                > 500_000 / (self.count * self.steps * if self.cards { 2 } else { self.segments })
        {
            return Err(ModelError::invalid("invalid guides, profile or groom exceeds 500k points"));
        }
        let scalp = self
            .scalp
            .as_ref()
            .map(|name| doc.part_or_default(Some(name)).map(|p| TriBvh::build(&doc.world_mesh(p, true))))
            .transpose()?;
        if scalp.as_ref().is_some_and(TriBvh::is_empty) {
            return Err(ModelError::invalid("empty scalp"));
        }
        let mut mesh = BMesh::new();
        let count = self.guides.len() * self.count;
        let cols = (count as f32).sqrt().ceil() as usize;
        for (index, g) in self.guides.iter().enumerate() {
            let (u, w) = frame((v(g[1]) - v(g[0])).normalize());
            for k in 0..self.count {
                let id = index * self.count + k;
                let angle = 2.3999631 * k as f32;
                let base = (u * angle.cos() + w * angle.sin()) * (self.spread * (k as f32 / self.count as f32).sqrt());
                let n = (g.len() - 1) * self.steps;
                let mut sections = Vec::new();
                for j in 0..=n {
                    let t = j as f32 / n as f32;
                    let a = angle + t * self.turns * std::f32::consts::TAU;
                    let wave = (u * a.cos() + w * a.sin()) * (self.curl * t);
                    let mut p = sample(g, t) + base * (1. - self.clump * t) + wave + v(self.comb) * (t * t);
                    let r = self.radius * (1. - (1. - self.tip) * t.powi(2));
                    if let Some(tree) = &scalp
                        && let Some(h) = tree.closest_point(p)
                    {
                        let hgt = (p - h.position).dot(h.normal);
                        if j == 0 || hgt < r * self.flatness {
                            p = h.position + h.normal * (r * self.flatness)
                        }
                    }
                    sections.push(Section {
                        center: xyz(p),
                        radii: [r, r * self.flatness],
                        exponent: 2.,
                        twist_deg: self.twist_deg * t,
                        tag: (j == 0).then(|| "roots".to_string()),
                    })
                }
                let mut lock = if self.cards {
                    let mut last = u;
                    let mut coords = Vec::new();
                    for j in 0..=n {
                        let tangent =
                            (v(sections[(j + 1).min(n)].center) - v(sections[j.saturating_sub(1)].center)).normalize();
                        last = (last - tangent * last.dot(tangent)).normalize();
                        if last == Vec3::ZERO {
                            last = frame(tangent).0
                        }
                        let r = &sections[j];
                        coords.push((v(r.center), Quat::angle_axis(r.twist_deg, tangent).rotate(last) * r.radii[0]));
                    }
                    let mut card = grid([1, n], false, self.material, |x, y| {
                        let (c, dir) = coords[(y * n as f32).round() as usize];
                        c + dir * (2. * x - 1.)
                    })?;
                    card.tag_verts("roots", &[crate::VertId(0), crate::VertId(1)]);
                    card
                } else {
                    Sweep {
                        sections,
                        segments: self.segments,
                        steps: 1,
                        width_axis: None,
                        cap_start: CapMode::Fan,
                        cap_end: CapMode::Fan,
                    }
                    .build()?
                };
                let faces = lock.face_ids().collect::<Vec<_>>();
                lock.tag_faces(&format!("lock_{id}"), &faces);
                for f in faces {
                    let face = lock.face_mut(f).unwrap();
                    face.material = self.material;
                    for l in &mut face.loops {
                        l.uv.x = (0.01 + 0.98 * l.uv.x + (id % cols) as f32) / cols as f32;
                        l.uv.y = (0.01 + 0.98 * l.uv.y + (id / cols) as f32) / cols as f32;
                    }
                }
                mesh.append(&lock, 0);
            }
        }
        insert(doc, &self.name, mesh)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PathArray {
    pub name: String,
    pub source: String,
    pub path: Vec<[f32; 3]>,
    pub count: usize,
    #[serde(default)]
    pub align: bool,
    #[serde(default)]
    pub roll_deg: f32,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub hide_source: bool,
}
impl PathArray {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let src = doc.part_or_default(Some(&self.source))?;
        let original = doc.evaluate_part_mesh(src);
        if self.path.len() < 2
            || self.count < 2
            || self.count > 10000
            || original.vert_count() > 500_000 / self.count
            || original.vert_ids().any(|id| !original.vert(id).unwrap().weights.is_empty())
            || !original.morphs.is_empty()
        {
            return Err(ModelError::invalid(
                "array requires a static mesh, two path points, 2..10000 copies and <=500k vertices",
            ));
        }
        let mut path = self.path.clone();
        if self.closed {
            path.push(path[0])
        }
        let mut dist = vec![0.];
        for pair in path.windows(2) {
            let d = (v(pair[1]) - v(pair[0])).length();
            if d < 1e-7 || !d.is_finite() {
                return Err(ModelError::invalid("invalid path segment"));
            }
            dist.push(dist.last().unwrap() + d)
        }
        let mut mesh = BMesh::new();
        let mut j = 0;
        for i in 0..self.count {
            let s = dist.last().unwrap() * (i as f32 / (self.count - usize::from(!self.closed)) as f32);
            while j + 2 < path.len() && dist[j + 1] < s {
                j += 1
            }
            let dir = (v(path[j + 1]) - v(path[j])).normalize();
            let origin = v(path[j]) + dir * (s - dist[j]);
            let (x, y) = frame(dir);
            let rot = if self.align { Quat::from_basis(x, y, dir) } else { Quat::IDENTITY }
                * Quat::angle_axis(self.roll_deg * i as f32, Vec3::FORWARD);
            let mut item = original.clone();
            for id in original.vert_ids() {
                item.vert_mut(id).unwrap().pos = origin + rot.rotate(original.pos(id))
            }
            item.tag_faces(&format!("copy_{i}"), &original.face_ids().collect::<Vec<_>>());
            mesh.append(&item, 0);
        }
        let count = insert(doc, &self.name, mesh)?;
        if self.hide_source {
            doc.part_or_default_mut(Some(&self.source))?.visible = false
        }
        Ok(count)
    }
}
