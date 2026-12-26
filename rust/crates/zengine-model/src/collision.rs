//! Continuous triangle contacts for authoring and animation inspection.
//!
//! Vertices follow straight trajectories within a substep. The separating
//! plane at the closest features gives a conservative lower bound on time of
//! impact, including simultaneous motion of both surfaces. A swept BVH prunes
//! triangle pairs before the feature tests.
use crate::{
    BMesh, FaceId, ModelDocument, ModelError, Result,
    bmesh_bvh::{BvhTri, TriBvh, closest_point_on_tri},
    motion::{self, Pose},
    surface_tools::xyz,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::{Aabb, Vec3};

type Tri = [Vec3; 3];
type Bary = [f32; 3];
const EPS: f32 = 1e-6;

pub(crate) fn positions(mesh: &BMesh) -> Vec<Vec3> {
    let mut p = vec![Vec3::ZERO; mesh.vert_slots()];
    for id in mesh.vert_ids() {
        p[id.0 as usize] = mesh.pos(id);
    }
    p
}
fn indices(t: &BvhTri) -> [usize; 3] {
    t.vertices.map(|i| i.0 as usize)
}
fn tri(t: &BvhTri, positions: &[Vec3]) -> Tri {
    indices(t).map(|i| positions[i])
}
fn at(a: Tri, b: Tri, t: f32) -> Tri {
    std::array::from_fn(|i| a[i].lerp(b[i], t))
}
fn center(a: Tri) -> Vec3 {
    (a[0] + a[1] + a[2]) / 3.
}
fn normal(a: Tri) -> Vec3 {
    (a[1] - a[0]).cross(a[2] - a[0]).normalize()
}
fn point(a: Tri, w: Bary) -> Vec3 {
    a[0] * w[0] + a[1] * w[1] + a[2] * w[2]
}
fn segment(i: usize, t: f32) -> Bary {
    let mut w = [0.; 3];
    w[i] = 1. - t;
    w[(i + 1) % 3] = t;
    w
}

#[derive(Clone, Copy, Debug)]
struct Witness {
    a: Bary,
    b: Bary,
    delta: Vec3,
}

pub(crate) fn edge_pair(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> (f32, f32) {
    let u = b - a;
    let v = d - c;
    let w = a - c;
    let (aa, bb, cc, dd, ee) = (u.dot(u), u.dot(v), v.dot(v), u.dot(w), v.dot(w));
    if aa <= 1e-18 {
        return (0., (ee / cc.max(1e-18)).clamp(0., 1.));
    }
    if cc <= 1e-18 {
        return ((-dd / aa).clamp(0., 1.), 0.);
    }
    let det = aa * cc - bb * bb;
    let s = if det > 1e-7 * aa * cc { ((bb * ee - cc * dd) / det).clamp(0., 1.) } else { 0. };
    let t = (s * bb + ee) / cc;
    if t < 0. {
        ((-dd / aa).clamp(0., 1.), 0.)
    } else if t > 1. {
        (((bb - dd) / aa).clamp(0., 1.), 1.)
    } else {
        (s, t)
    }
}

// An edge crossing a triangle interior can have no near vertex OR near
// edge-edge pair. This case is needed for contacts already present at t=0.
fn pierce(a: Tri, b: Tri) -> Option<Witness> {
    let u = b[1] - b[0];
    let v = b[2] - b[0];
    let n = u.cross(v);
    let len2 = n.dot(n);
    if len2 <= 1e-24 {
        return None;
    }
    for i in 0..3 {
        let d = a[(i + 1) % 3] - a[i];
        let denom = n.dot(d);
        if denom.abs() < 1e-18 {
            continue;
        }
        let t = n.dot(b[0] - a[i]) / denom;
        if !(0.0..=1.0).contains(&t) {
            continue;
        }
        let q = a[i] + d * t - b[0];
        let s = q.cross(v).dot(n) / len2;
        let r = u.cross(q).dot(n) / len2;
        if s >= 0. && r >= 0. && s + r <= 1. {
            return Some(Witness { a: segment(i, t), b: [1. - s - r, s, r], delta: Vec3::ZERO });
        }
    }
    None
}

fn closest(a: Tri, b: Tri) -> Witness {
    if let Some(w) = pierce(a, b) {
        return w;
    }
    if let Some(w) = pierce(b, a) {
        return Witness { a: w.b, b: w.a, delta: Vec3::ZERO };
    }
    let mut best = Witness { a: segment(0, 0.), b: segment(0, 0.), delta: a[0] - b[0] };
    let mut test = |x: Bary, y: Bary, d: Vec3| {
        if d.dot(d) < best.delta.dot(best.delta) {
            best = Witness { a: x, b: y, delta: d };
        }
    };
    for i in 0..3 {
        let (p, w) = closest_point_on_tri(a[i], b[0], b[1], b[2]);
        test(segment(i, 0.), w, a[i] - p);
        let (p, w) = closest_point_on_tri(b[i], a[0], a[1], a[2]);
        test(w, segment(i, 0.), p - b[i]);
        for j in 0..3 {
            let (s, t) = edge_pair(a[i], a[(i + 1) % 3], b[j], b[(j + 1) % 3]);
            let (wa, wb) = (segment(i, s), segment(j, t));
            test(wa, wb, point(a, wa) - point(b, wb));
        }
    }
    best
}

pub(crate) fn closest_pair(a: Tri, b: Tri) -> (f32, [Vec3; 2]) {
    let w = closest(a, b);
    (w.delta.length(), [point(a, w.a), point(b, w.b)])
}

fn span(t: Tri, axis: Vec3) -> (f32, f32) {
    let a = t[0].dot(axis);
    let b = t[1].dot(axis);
    let c = t[2].dot(axis);
    (a.min(b).min(c), a.max(b).max(c))
}
/// Triangle SAT translation for initially intersecting surfaces. The signed
/// distance is the minimum translation needed to separate this pair.
fn penetration(a: Tri, b: Tri) -> (Vec3, f32) {
    let mut best = (normal(b), f32::INFINITY);
    let mut test = |axis: Vec3| {
        let axis = axis.normalize();
        if axis == Vec3::ZERO {
            return;
        }
        let (a0, a1) = span(a, axis);
        let (b0, b1) = span(b, axis);
        for (n, d) in [(axis, b1 - a0), (-axis, a1 - b0)] {
            if d < best.1 {
                best = (n, d.max(0.));
            }
        }
    };
    test(normal(b));
    test(normal(a));
    for i in 0..3 {
        for j in 0..3 {
            test((a[(i + 1) % 3] - a[i]).cross(b[(j + 1) % 3] - b[j]));
        }
    }
    if !best.1.is_finite() {
        return ((center(a) - center(b)).normalize(), 0.);
    }
    best
}
#[derive(Clone, Copy, Debug)]
struct Hit {
    t: f32,
    point: Vec3,
    n: Vec3,
    depth: f32,
    a: Bary,
    b: Bary,
}

fn sweep(a0: Tri, a1: Tri, b0: Tri, b1: Tri, gap: f32) -> Option<Hit> {
    let da: Tri = std::array::from_fn(|i| a1[i] - a0[i]);
    let db: Tri = std::array::from_fn(|i| b1[i] - b0[i]);
    let (mut t, mut previous) = (0., Vec3::ZERO);
    for _ in 0..80 {
        let (a, b) = (at(a0, a1, t), at(b0, b1, t));
        let near = closest(a, b);
        let distance = near.delta.length();
        if distance <= gap + EPS {
            let (mut n, overlap) = if distance > EPS * 0.2 {
                (near.delta / distance, 0.)
            } else if previous != Vec3::ZERO {
                (previous, 0.)
            } else {
                penetration(a, b)
            };
            if n == Vec3::ZERO {
                n = normal(b);
            }
            let final_sep = (point(a1, near.a) - point(b1, near.b)).dot(n);
            return Some(Hit {
                t,
                n,
                point: (point(a, near.a) + point(b, near.b)) * 0.5,
                depth: (gap - final_sep).max(if overlap > 0. { gap + overlap } else { 0. }),
                a: near.a,
                b: near.b,
            });
        }
        let axis = near.delta / distance;
        let (lo, _) = span(a, axis);
        let (_, hi) = span(b, axis);
        let closing = span(db, axis).1 - span(da, axis).0;
        if closing <= 0. {
            return None;
        }
        // No point of either moving triangle can close the separating
        // interval faster than the fastest pair of vertices along its normal.
        let dt = (lo - hi - gap).max(0.) / closing;
        if t + dt > 1. + EPS {
            return None;
        }
        previous = axis;
        if dt < 1e-7 {
            // Grazing degeneracy: advance by the isotropic Lipschitz bound.
            let mut speed = 0.0_f32;
            for x in da {
                for y in db {
                    speed = speed.max((x - y).length());
                }
            }
            t += (distance - gap) / speed.max(EPS);
        } else {
            t = (t + dt).min(1.);
        }
        if t > 1. {
            return None;
        }
    }
    None
}

fn bounds(a: Tri, b: Tri, gap: f32) -> Aabb {
    let mut bb = Aabb::default();
    for p in a.into_iter().chain(b) {
        bb.encapsulate_point(p);
    }
    bb.min -= Vec3::ONE * gap;
    bb.max += Vec3::ONE * gap;
    bb
}
/// Reject a move through an external surface even if both endpoints are
/// clear. Existing contacts are allowed so a touching pair can separate.
pub(crate) fn crosses_surface(source: &TriBvh, before: &BMesh, after: &BMesh, target: &TriBvh) -> bool {
    for face in &source.tris {
        let start = face.vertices.map(|id| before.pos(id));
        let end = face.vertices.map(|id| after.pos(id));
        if start == end {
            continue;
        }
        let mut blocked = false;
        target.query_aabb(&bounds(start, end, EPS), |index| {
            if !blocked {
                let t = &target.tris[index];
                let other = [t.p0, t.p1, t.p2];
                blocked = sweep(start, end, other, other, 0.).is_some_and(|hit| hit.t > 0.);
            }
        });
        if blocked {
            return true;
        }
    }
    false
}

/// First contact of two evaluated meshes when the moving mesh approaches
/// from +axis. Padding puts both endpoints strictly outside the other mesh,
/// even if the original placement overlaps it. Return a signed translation.
pub(crate) fn surface_offset(moving: &TriBvh, target: &TriBvh, axis: Vec3) -> Result<f32> {
    let vertices = |t: &BvhTri| [t.p0, t.p1, t.p2];
    let extent = |tree: &TriBvh| {
        tree.tris
            .iter()
            .map(|t| span(vertices(t), axis))
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
            .ok_or_else(|| ModelError::selection("surface mate needs two nonempty surfaces"))
    };
    let (a, b) = extent(moving)?;
    let (c, d) = extent(target)?;
    let margin = 16. * EPS * (b - a + d - c).max(1.);
    let (from, to) = (d - a + margin, c - b - margin);
    let mut first: Option<f32> = None;
    for face in &moving.tris {
        let start = vertices(face).map(|p| p + axis * from);
        let end = vertices(face).map(|p| p + axis * to);
        target.query_aabb(&bounds(start, end, EPS), |index| {
            let other = vertices(&target.tris[index]);
            if let Some(hit) = sweep(start, end, other, other, 0.) {
                first = Some(hit.t.min(first.unwrap_or(1.)));
            }
        });
    }
    first
        .map(|t| from + (to - from) * t)
        .ok_or_else(|| ModelError::selection("surface mate misses the target along its axis"))
}

fn broadphase(template: &TriBvh, start: &[Vec3], end: &[Vec3]) -> TriBvh {
    let mut tris = template.tris.clone();
    for tri_ref in &mut tris {
        tri_ref.bounds = bounds(tri(tri_ref, start), tri(tri_ref, end), 0.);
        tri_ref.centroid = (tri_ref.bounds.min + tri_ref.bounds.max) * 0.5;
    }
    TriBvh::from_tris(tris)
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Allow {
    /// Face tags on the two partners. A wildcard covers every face.
    pub tags: [String; 2],
    #[serde(default)]
    pub collider: Option<String>,
}
#[derive(Default)]
pub(crate) struct Exclusions(Vec<[Option<BTreeSet<FaceId>>; 2]>);
impl Exclusions {
    pub fn from_tags(a: &BMesh, b: &BMesh, name: &str, rules: &[Allow]) -> Result<Self> {
        let mut out = Self::default();
        for r in rules {
            if r.collider.as_ref().is_some_and(|s| s != name) {
                continue;
            }
            let mut pair = [None, None];
            for (i, m) in [a, b].iter().enumerate() {
                let tag = &r.tags[i];
                if tag != "*" {
                    let faces = m
                        .face_tags
                        .get(tag)
                        .ok_or_else(|| ModelError::selection(format!("unknown contact tag '{tag}'")))?;
                    pair[i] = Some(faces.clone());
                }
            }
            out.0.push(pair);
        }
        Ok(out)
    }
    pub fn permits(&self, a: FaceId, b: FaceId) -> bool {
        self.0
            .iter()
            .any(|[x, y]| x.as_ref().is_none_or(|s| s.contains(&a)) && y.as_ref().is_none_or(|s| s.contains(&b)))
    }
    pub fn permits_vertex(&self, mesh: &BMesh, id: crate::VertId, b: FaceId) -> bool {
        !self.0.is_empty() && mesh.vert_faces(id).iter().any(|&a| self.permits(a, b))
    }
}
pub(crate) struct Collider {
    pub tree: TriBvh,
    pub rules: Exclusions,
    pub positions: Vec<Vec3>,
}
type Pairs = BTreeSet<(usize, usize)>;
pub(crate) struct Solve<'a> {
    pub source: &'a TriBvh,
    pub start: &'a [Vec3],
    pub mobile: &'a [bool],
    pub seams: &'a Pairs,
    pub rules: &'a Exclusions,
    pub gap: f32,
    pub open: bool,
    pub external: Option<&'a Collider>,
}

impl Solve<'_> {
    pub fn project(&self, end: &mut [Vec3]) -> Result<usize> {
        let moving;
        let previous = end.to_vec();
        let (tree, before, after) = if let Some(c) = self.external {
            (&c.tree, &c.positions[..], &c.positions[..])
        } else {
            moving = broadphase(self.source, self.start, &previous);
            (&moving, self.start, &previous[..])
        };
        let same = self.external.is_none();
        let mut adjusted = 0;
        let mut tested = 0;
        for ta in &self.source.tris {
            let ids = indices(ta);
            let start = tri(ta, self.start);
            let finish = tri(ta, &previous);
            let bb = bounds(start, finish, self.gap + EPS);
            tree.query_aabb(&bb, |j| {
                let tb = &tree.tris[j];
                let other = indices(tb);
                if same
                    && (ta.face >= tb.face
                        || ids
                            .iter()
                            .any(|&u| other.iter().any(|&v| u == v || self.seams.contains(&(u.min(v), u.max(v))))))
                {
                    return;
                }
                if self.rules.permits(ta.face, tb.face) || same && self.rules.permits(tb.face, ta.face) {
                    return;
                }
                tested += 1;
                if tested > 5_000_000 {
                    return;
                }
                let (b0, b1) = (tri(tb, before), tri(tb, after));
                let Some(mut hit) = sweep(start, finish, b0, b1, self.gap) else {
                    return;
                };
                if self.open && hit.n.dot(tb.face_normal) < 0. {
                    hit.n = tb.face_normal;
                }
                if hit.n == Vec3::ZERO {
                    return;
                }
                let current_b = if same { tri(tb, end) } else { b1 };
                let delta = point(tri(ta, end), hit.a) - point(current_b, hit.b);
                let mut d = self.gap - delta.dot(hit.n);
                if hit.t == 0. && hit.depth > self.gap + EPS && (point(start, hit.a) - point(b0, hit.b)).length() < EPS
                {
                    d = d.max(hit.depth - delta.dot(hit.n));
                }
                if d <= EPS {
                    return;
                }
                let mut sum = 0.;
                for i in 0..3 {
                    if self.mobile[ids[i]] {
                        sum += hit.a[i] * hit.a[i];
                    }
                    if same && self.mobile[other[i]] {
                        sum += hit.b[i] * hit.b[i];
                    }
                }
                if sum < 1e-6 {
                    return;
                }
                let impulse = hit.n * (d / sum);
                for i in 0..3 {
                    if self.mobile[ids[i]] {
                        end[ids[i]] += impulse * hit.a[i];
                    }
                    if same && self.mobile[other[i]] {
                        end[other[i]] -= impulse * hit.b[i];
                    }
                }
                adjusted += 1;
            });
            if tested > 5_000_000 {
                return Err(ModelError::invalid("over 5M candidate pairs in a step, reduce gap or split the garment"));
            }
        }
        Ok(adjusted)
    }
}

/// Project a corrective garment onto the outside of a posed collider. Vertex
/// distances alone leave the chords between samples cutting through a knee.
/// Work in posed space and split each contact among the mobile corners of the
/// triangle in proportion to the barycentric weights of the closest feature.
pub(crate) fn fit_shell(
    mesh: &BMesh,
    goals: &mut [Vec3],
    mobile: &[bool],
    body: &TriBvh,
    settings: &motion::Clearance,
) -> Result<()> {
    let source = TriBvh::build(mesh);
    let skin = settings.surface_gap.max(4. * EPS);
    let target = settings.gap.max(skin);
    let iterations = settings.iterations;
    let rest = goals.to_vec();
    let mut previous = rest.clone();
    let mut pairs = 0usize;
    for step in 0..iterations {
        // Smooth the displacement field and pull it toward the vertex
        // projection, reducing overshoot on small triangles. Leave the last
        // two passes free to enforce contact on coarse chords.
        if step > 0 && step + 2 < iterations {
            previous.copy_from_slice(goals);
            for id in mesh.vert_ids() {
                let i = id.0 as usize;
                if !mobile[i] {
                    continue;
                }
                let neighbors = mesh.vert_neighbors(id);
                if neighbors.is_empty() {
                    continue;
                }
                let sum = neighbors
                    .iter()
                    .map(|j| previous[j.0 as usize] - rest[j.0 as usize])
                    .fold(Vec3::ZERO, |a, b| a + b);
                goals[i] = previous[i].lerp(rest[i] + sum * (0.6 / neighbors.len() as f32), 0.3);
            }
        }
        let mut changed = false;
        for face in &source.tris {
            let ids = indices(face);
            if !ids.iter().any(|&i| mobile[i]) {
                continue;
            }
            let tri0 = tri(face, goals);
            body.query_aabb(&bounds(tri0, tri0, skin), |index| {
                pairs += 1;
                if pairs > 20_000_000 {
                    return;
                }
                let other = &body.tris[index];
                let collider = [other.p0, other.p1, other.p2];
                let a = tri(face, goals);
                let witness = closest(a, collider);
                let d = witness.delta.length();
                if d >= skin - EPS {
                    return;
                }
                let n = if d > EPS && witness.delta.dot(other.face_normal) > 0. {
                    witness.delta / d
                } else {
                    other.face_normal
                };
                if n == Vec3::ZERO {
                    return;
                }
                let mut correction = target - witness.delta.dot(n);
                if d < EPS {
                    correction += penetration(a, collider).1;
                }
                let denom = ids.iter().zip(witness.a).filter(|(id, _)| mobile[**id]).map(|(_, w)| w * w).sum::<f32>();
                if denom < 1e-4 {
                    return;
                }
                let push = n * (correction / denom).min(3. * correction);
                for (id, w) in ids.into_iter().zip(witness.a) {
                    if mobile[id] {
                        goals[id] += push * w;
                    }
                }
                changed = true;
            });
            if pairs > 20_000_000 {
                return Err(ModelError::invalid("too many pose contacts, select a smaller correction region"));
            }
        }
        if !changed && (step == 0 || step + 2 >= iterations) {
            break;
        }
    }
    Ok(())
}

fn fps() -> u32 {
    30
}
fn full() -> u32 {
    u32::MAX
}
fn limit() -> usize {
    256
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Layer {
    pub part: String,
    #[serde(default = "full")]
    pub layer: u32,
    #[serde(default = "full")]
    pub mask: u32,
    /// Optional face tag defining the active surface.
    #[serde(default)]
    pub faces: Option<String>,
    /// Also test for complete containment in this closed solid.
    #[serde(default)]
    pub solid: bool,
    #[serde(default)]
    pub self_collision: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Seam {
    pub parts: [String; 2],
    pub tags: [String; 2],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Audit {
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub allow: Vec<Seam>,
    #[serde(default)]
    pub clip: Option<String>,
    /// Independent poses, never swept from one to the next.
    #[serde(default)]
    pub poses: BTreeMap<String, Pose>,
    #[serde(default = "fps")]
    pub fps: u32,
    #[serde(default)]
    pub gap: f32,
    #[serde(default = "limit")]
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Incident {
    pub name: String,
    pub time: f32,
    pub parts: [String; 2],
    pub faces: [FaceId; 2],
    pub tags: [Vec<String>; 2],
    pub depth: f32,
    pub location: [f32; 3],
    pub bounds: [[f32; 3]; 2],
    pub pairs: usize,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AuditReport {
    pub samples: usize,
    pub events: Vec<Incident>,
    pub total_events: usize,
    pub deepest: f32,
}

struct Body {
    base: BMesh,
    tree: TriBvh,
    start: Vec<Vec3>,
    end: Vec<Vec3>,
    solid: Option<TriBvh>,
    swept: TriBvh,
}

struct Region {
    first: f32,
    faces: [FaceId; 2],
    depth: f32,
    deepest: Vec3,
    bb: Aabb,
    count: usize,
}
impl Default for Region {
    fn default() -> Self {
        Self { first: 1., faces: [FaceId(0); 2], depth: 0., deepest: Vec3::ZERO, bb: Aabb::default(), count: 0 }
    }
}
impl Region {
    fn add(&mut self, faces: [FaceId; 2], p: Vec3, depth: f32, t: f32) {
        self.first = self.first.min(t);
        if depth > self.depth || self.count == 0 {
            self.depth = depth;
            self.deepest = p;
            self.faces = faces;
        }
        self.bb.encapsulate_point(p);
        self.count += 1;
    }
    fn contained(&mut self, a: &Body, b: &Body, exclude: &Exclusions, flip: bool) {
        let Some(tree) = &b.solid else {
            return;
        };
        let bb = tree.bounds();
        let mut seen = BTreeSet::new();
        for tri in &a.tree.tris {
            for id in tri.vertices {
                if !seen.insert(id) {
                    continue;
                }
                let p = a.end[id.0 as usize];
                if p.min(bb.max) != p
                    || p.max(bb.min) != p
                    || !tree.ray_parity_inside(p, Vec3::new(0.73121, 0.48917, 0.47531).normalize())
                {
                    continue;
                }
                if let Some(hit) = tree.closest_point(p) {
                    let faces = if flip { [hit.face, tri.face] } else { [tri.face, hit.face] };
                    if !exclude.permits(faces[0], faces[1]) {
                        self.add(faces, p, hit.dist_sq.sqrt(), 1.);
                    }
                }
            }
        }
    }
}

impl Audit {
    pub fn run(&self, doc: &ModelDocument) -> Result<AuditReport> {
        if self.layers.is_empty()
            || self.layers.len() > 128
            || !(1..=240).contains(&self.fps)
            || !(0.0..=10.).contains(&self.gap)
            || !(1..=65536).contains(&self.limit)
        {
            return Err(ModelError::invalid("use 1..128 layers, fps 1..240, gap 0..10m and limit 1..65536"));
        }
        let mut samples = Vec::new();
        if let Some(name) = &self.clip {
            let clip = doc.motion.clips.get(name).ok_or_else(|| ModelError::not_found("missing contact clip"))?;
            clip.validate(doc)?;
            let n = (clip.duration() * self.fps as f32).ceil() as usize;
            if n > 36000 {
                return Err(ModelError::invalid("contact clip exceeds 36000 samples"));
            }
            let mut times = (0..=n).map(|i| (i as f32 / self.fps as f32).min(clip.duration())).collect::<Vec<_>>();
            times.extend(clip.keys.iter().map(|k| k.time));
            times.sort_by(f32::total_cmp);
            times.dedup();
            for time in times {
                samples.push((name.clone(), time, clip.sample(time)?, time > 0.));
            }
        }
        for (name, pose) in &self.poses {
            samples.push((name.clone(), 0., pose.clone(), false));
        }
        if samples.is_empty() {
            samples.push(("Rest".into(), 0., Pose::default(), false));
        }
        let mut bodies = Vec::new();
        for layer in &self.layers {
            let base = doc.world_mesh(doc.part_or_default(Some(&layer.part))?, true);
            let mut tree = TriBvh::build(&base);
            if let Some(name) = &layer.faces {
                let set =
                    base.face_tags.get(name).ok_or_else(|| ModelError::selection("unknown contact face group"))?;
                tree = TriBvh::from_tris(tree.tris.into_iter().filter(|t| set.contains(&t.face)).collect());
            }
            if tree.is_empty()
                || layer.solid && (layer.faces.is_some() || base.edge_ids().any(|e| base.edge_faces(e).len() != 2))
            {
                return Err(ModelError::invalid("empty surface or non-closed solid layer"));
            }
            bodies.push(Body { base, tree, start: Vec::new(), end: Vec::new(), solid: None, swept: TriBvh::default() });
        }
        for seam in &self.allow {
            if seam.parts.iter().any(|name| !self.layers.iter().any(|l| &l.part == name)) {
                return Err(ModelError::not_found("seam references an unlisted part"));
            }
        }
        let mut pairs = Vec::new();
        for (i, a) in self.layers.iter().enumerate() {
            for (j, b) in self.layers.iter().enumerate().skip(i) {
                if (i == j && !a.self_collision) || a.layer & b.mask == 0 || b.layer & a.mask == 0 {
                    continue;
                }
                let rules = self
                    .allow
                    .iter()
                    .filter_map(|s| {
                        let [x, y] = &s.parts;
                        let mut tags = s.tags.clone();
                        if x == &b.part && y == &a.part {
                            tags.swap(0, 1);
                        } else if x != &a.part || y != &b.part {
                            return None;
                        }
                        Some(Allow { tags, collider: None })
                    })
                    .collect::<Vec<_>>();
                pairs.push((i, j, Exclusions::from_tags(&bodies[i].base, &bodies[j].base, "", &rules)?));
            }
        }
        let mut report = AuditReport::default();
        let mut last_time = 0.;
        for (name, time, state, swept) in samples {
            report.samples += 1;
            let pose = motion::solve(doc, state)?;
            for (body, layer) in bodies.iter_mut().zip(&self.layers) {
                let mut m = body.base.clone();
                motion::deform(&mut m, &doc.skeleton, &pose);
                body.start = std::mem::replace(&mut body.end, positions(&m));
                if !swept {
                    body.start.clone_from(&body.end);
                }
                body.swept = broadphase(&body.tree, &body.start, &body.end);
                if layer.solid {
                    body.solid = Some(TriBvh::build(&m));
                }
            }
            for &(i, j, ref exclude) in &pairs {
                let (a, b) = (&bodies[i], &bodies[j]);
                let same = self.layers[i].part == self.layers[j].part;
                let mut region = Region::default();
                let mut candidates = 0;
                for ta in &a.tree.tris {
                    let (a0, a1) = (tri(ta, &a.start), tri(ta, &a.end));
                    let bb = bounds(a0, a1, self.gap + EPS);
                    b.swept.query_aabb(&bb, |k| {
                        let tb = &b.swept.tris[k];
                        if (i == j && ta.face >= tb.face)
                            || same && ta.vertices.iter().any(|v| tb.vertices.contains(v))
                            || exclude.permits(ta.face, tb.face)
                            || same && exclude.permits(tb.face, ta.face)
                        {
                            return;
                        }
                        candidates += 1;
                        if candidates > 5_000_000 {
                            return;
                        }
                        let (b0, b1) = (tri(tb, &b.start), tri(tb, &b.end));
                        if let Some(hit) = sweep(a0, a1, b0, b1, self.gap) {
                            region.add([ta.face, tb.face], hit.point, hit.depth, hit.t);
                        }
                    });
                    if candidates > 5_000_000 {
                        return Err(ModelError::invalid("too many candidate triangle pairs in one interval"));
                    }
                }
                if !same {
                    region.contained(a, b, exclude, false);
                    region.contained(b, a, exclude, true);
                }
                if region.count == 0 {
                    continue;
                }
                report.total_events += 1;
                report.deepest = report.deepest.max(region.depth);
                if report.events.len() < self.limit {
                    report.events.push(Incident {
                        name: name.clone(),
                        time: if swept { last_time + (time - last_time) * region.first } else { time },
                        parts: [self.layers[i].part.clone(), self.layers[j].part.clone()],
                        faces: region.faces,
                        tags: [a.base.tags_of_face(region.faces[0]), b.base.tags_of_face(region.faces[1])],
                        depth: region.depth,
                        location: xyz(region.deepest),
                        bounds: [xyz(region.bb.min), xyz(region.bb.max)],
                        pairs: region.count,
                    });
                }
            }
            last_time = time;
        }
        Ok(report)
    }
}
