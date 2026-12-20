//! A continuous brush footprint shared by geometry relief and UV texture paint.
use crate::bmesh_bvh::TriBvh;
use crate::ops::{Axis, Falloff};
use crate::{BMesh, EdgeId, FaceId, VertId};
use crate::{ModelError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BinaryHeap;
use zengine_core::FastMap;
use zengine_math::Vec3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Distance {
    #[default]
    Spatial,
    #[serde(alias = "geodesic")]
    Surface,
}

/// Radial (rotational) symmetry for 3D brushes (M-106).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RadialSymmetry {
    pub axis: Axis,
    pub count: u32,
    #[serde(default)]
    pub center: [f32; 3],
}

impl RadialSymmetry {
    pub fn rotate(&self, p: Vec3, step: u32) -> Vec3 {
        if self.count <= 1 || step == 0 {
            return p;
        }
        let c = Vec3::new(self.center[0], self.center[1], self.center[2]);
        let d = p - c;
        let angle = std::f32::consts::TAU * (step as f32 / self.count as f32);
        let (s, cs) = angle.sin_cos();
        let r = match self.axis {
            Axis::X => Vec3::new(d.x, d.y * cs - d.z * s, d.y * s + d.z * cs),
            Axis::Y => Vec3::new(d.x * cs + d.z * s, d.y, -d.x * s + d.z * cs),
            Axis::Z => Vec3::new(d.x * cs - d.y * s, d.x * s + d.y * cs, d.z),
        };
        c + r
    }

    pub fn rotate_dir(&self, d: Vec3, step: u32) -> Vec3 {
        if self.count <= 1 || step == 0 {
            return d;
        }
        let angle = std::f32::consts::TAU * (step as f32 / self.count as f32);
        let (s, cs) = angle.sin_cos();
        match self.axis {
            Axis::X => Vec3::new(d.x, d.y * cs - d.z * s, d.y * s + d.z * cs),
            Axis::Y => Vec3::new(d.x * cs + d.z * s, d.y, -d.x * s + d.z * cs),
            Axis::Z => Vec3::new(d.x * cs - d.y * s, d.x * s + d.y * cs, d.z),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BrushPath {
    #[serde(default)]
    pub distance: Distance,
    /// Local positions in metres. A single point makes a dab.
    pub points: Vec<[f32; 3]>,
    pub radius: f32,
    /// Optional per-point radii in metres, interpolated along each segment.
    #[serde(default)]
    pub radii: Vec<f32>,
    #[serde(default)]
    pub pressure: Vec<f32>,
    #[serde(default)]
    pub hardness: f32,
    #[serde(default)]
    pub falloff: Falloff,
    #[serde(default)]
    pub symmetry: Option<Axis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radial_symmetry: Option<RadialSymmetry>,
    /// Reject opposing normals, e.g. the far wall of a thin shell.
    #[serde(default)]
    pub facing: Option<[f32; 3]>,
}

fn v([x, y, z]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

impl BrushPath {
    pub fn validate(&self) -> Result<()> {
        if self.points.is_empty() || !self.points.iter().flatten().all(|n| n.is_finite()) {
            return Err(ModelError::invalid("brush requires at least one finite point"));
        }
        if [&self.radii, &self.pressure].iter().any(|a| !a.is_empty() && a.len() != self.points.len()) {
            return Err(ModelError::invalid("radii and pressure must be empty or match points"));
        }
        if self.radii.iter().chain([&self.radius]).any(|&r| !r.is_finite() || r <= 0.0)
            || self.pressure.iter().chain([&self.hardness]).any(|n| !(0.0..=1.0).contains(n))
        {
            return Err(ModelError::invalid("positive brush radius required, hardness and pressure in 0..1"));
        }
        if self.facing.is_some_and(|a| !a.iter().all(|n| n.is_finite()) || v(a).length() < 1e-8) {
            return Err(ModelError::invalid("facing must be a non-zero direction"));
        }
        if let Some(rs) = self.radial_symmetry
            && !(2..=64).contains(&rs.count)
        {
            return Err(ModelError::invalid("radial_symmetry count must be in 2..=64"));
        }
        Ok(())
    }

    pub fn sample(&self, p: Vec3, normal: Vec3) -> f32 {
        let mut w = self.weight(p, normal);
        if let Some(axis) = self.symmetry {
            w = w.max(self.weight(axis.mirror(p), axis.mirror(normal)));
        }
        if let Some(rs) = self.radial_symmetry {
            for k in 1..rs.count {
                let rp = rs.rotate(p, k);
                let rn = rs.rotate_dir(normal, k);
                w = w.max(self.weight(rp, rn));
                if let Some(axis) = self.symmetry {
                    w = w.max(self.weight(axis.mirror(rp), axis.mirror(rn)));
                }
            }
        }
        w
    }

    fn weight(&self, p: Vec3, normal: Vec3) -> f32 {
        if self.facing.is_some_and(|d| v(d).dot(normal) <= 0.0) {
            return 0.0;
        }
        let mut best = 1.0;
        let mut pressure = 0.0;
        for i in 0..self.points.len().saturating_sub(1).max(1) {
            let j = (i + 1).min(self.points.len() - 1);
            let a = v(self.points[i]);
            let delta = v(self.points[j]) - a;
            let t = ((p - a).dot(delta) / delta.dot(delta).max(1e-18)).clamp(0.0, 1.0);
            let interpolate = |values: &[f32], default| {
                if values.is_empty() { default } else { values[i] + (values[j] - values[i]) * t }
            };
            let radius = interpolate(&self.radii, self.radius);
            let offset = p - (a + delta * t);
            let d2 = offset.dot(offset) / (radius * radius);
            if d2 < best {
                best = d2;
                pressure = interpolate(&self.pressure, 1.0);
            }
        }
        self.strength(best, pressure)
    }

    fn strength(&self, best: f32, pressure: f32) -> f32 {
        if best >= 1.0 {
            return 0.0;
        }
        if best <= self.hardness * self.hardness {
            return pressure;
        }
        self.falloff.weight(best.sqrt() - self.hardness, 1.0 - self.hardness) * pressure
    }
}

#[derive(Clone, Copy)]
struct Source {
    point: Vec3,
    radius: f32,
    pressure: f32,
    facing: Option<Vec3>,
}

#[derive(Clone, Copy)]
struct Arrival {
    source: Source,
    distance: f32,
}

impl Arrival {
    fn relative(self) -> f32 {
        self.distance / self.source.radius
    }
    fn weight(self, path: &BrushPath, n: Vec3) -> f32 {
        if self.source.facing.is_some_and(|axis| axis.dot(n) <= 0.0) {
            return 0.0;
        }
        path.strength(self.relative().powi(2), self.source.pressure)
    }
}

struct Patch {
    source: Source,
    traveled: f32,
    edge: Option<(Vec3, Vec3)>,
}

impl Patch {
    fn distance(&self, p: Vec3) -> f32 {
        let Some((a, b)) = self.edge else { return self.traveled + (p - self.source.point).length() };
        // Unfold a pair of faces about the shared edge and intersect the shortest
        // path with that edge. This also handles dabs smaller than a polygon.
        let axis = (b - a).normalize();
        let project = |q: Vec3| {
            let d = q - a;
            let t = d.dot(axis);
            (t, (d - axis * t).length())
        };
        let (s, ds) = project(self.source.point);
        let (t, dt) = project(p);
        if ds + dt < 1e-10 {
            return (s - t).abs();
        }
        let hit = a + axis * ((s * dt + t * ds) / (ds + dt)).clamp(0.0, (b - a).length());
        (self.source.point - hit).length() + (p - hit).length()
    }
}

/// One bounded multi-source shortest-path field per stroke. Vertex IDs and
/// face adjacency, never UV coordinates or spatial proximity, connect patches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Node {
    Vertex(VertId),
    Edge(EdgeId, u8),
}

#[derive(Default)]
struct Field {
    arrivals: FastMap<Node, Arrival>,
    patches: FastMap<FaceId, Vec<Patch>>,
    step: f32,
    paint: bool,
}

type Queue = BinaryHeap<std::cmp::Reverse<(u32, Node)>>;
impl Field {
    fn relax(&mut self, q: &mut Queue, id: Node, arrival: Arrival) {
        let cost = arrival.relative();
        if cost < 1.0 && self.arrivals.get(&id).is_none_or(|old| cost < old.relative()) {
            self.arrivals.insert(id, arrival);
            // Unsigned bit order is numeric order for nonnegative finite distances.
            q.push(std::cmp::Reverse((cost.to_bits(), id)));
        }
    }

    // Let paths cross polygon edges between vertices. A vertex-only graph gives
    // visibly diamond-shaped strokes on quads and misses narrow strokes on long edges.
    fn cross_face(&mut self, mesh: &BMesh, face: FaceId, start: Arrival, q: &mut Queue) {
        if self.paint {
            self.patches.entry(face).or_default().push(Patch {
                source: start.source,
                traveled: start.distance,
                edge: None,
            });
        }
        let step = self.step;
        let mut visit = |node, point: Vec3| {
            let distance = start.distance + (point - start.source.point).length();
            self.relax(q, node, Arrival { distance, source: Source { point, ..start.source } });
        };
        for &id in &mesh.face(face).unwrap().verts {
            visit(Node::Vertex(id), mesh.pos(id));
        }
        for edge in mesh.face_edges(face) {
            if mesh.edge_faces(edge).len() < 2 {
                continue;
            }
            let [a, b] = mesh.edge(edge).unwrap().verts.map(|id| mesh.pos(id));
            let count = (((b - a).length() / step).ceil() as u8).clamp(1, 24);
            for i in 1..count {
                visit(Node::Edge(edge, i), a.lerp(b, i as f32 / count as f32));
            }
        }
    }

    fn build(mesh: &BMesh, bvh: &TriBvh, path: &BrushPath, paint: bool) -> Result<Self> {
        let mut field =
            Self { step: path.radii.iter().copied().fold(path.radius, f32::min) * 0.12, paint, ..Default::default() };
        let mut q = Queue::new();
        let mut dabs = 0usize;
        for i in 0..path.points.len().saturating_sub(1).max(1) {
            let j = (i + 1).min(path.points.len() - 1);
            let a = v(path.points[i]);
            let b = v(path.points[j]);
            let radius = |k| path.radii.get(k).copied().unwrap_or(path.radius);
            let pressure = |k| path.pressure.get(k).copied().unwrap_or(1.0);
            let steps = ((b - a).length() / (0.18 * radius(i).min(radius(j)))).ceil() as usize;
            dabs = dabs.saturating_add(steps.saturating_add(1));
            if dabs > 65536 {
                return Err(ModelError::invalid("surface stroke too long for this radius, split the path"));
            }
            for k in usize::from(i > 0)..=steps {
                let t = k as f32 / steps.max(1) as f32;
                let r = radius(i) + (radius(j) - radius(i)) * t;
                let p = a.lerp(b, t);
                for sym in [None, path.symmetry].into_iter().take(if path.symmetry.is_some() { 2 } else { 1 }) {
                    let reflect = |p| sym.map_or(p, |ax| ax.mirror(p));
                    let Some(hit) = bvh.closest_point_within(reflect(p), r) else { continue };
                    let source = Source {
                        point: hit.position,
                        radius: r,
                        pressure: pressure(i) + (pressure(j) - pressure(i)) * t,
                        facing: path.facing.map(v).map(reflect),
                    };
                    if source.facing.is_some_and(|f| f.dot(hit.normal) <= 0.0) {
                        continue;
                    }
                    field.cross_face(mesh, hit.face, Arrival { source, distance: 0.0 }, &mut q);
                    if !paint {
                        continue;
                    }
                    for edge in mesh.face_edges(hit.face) {
                        let [a, b] = mesh.edge(edge).unwrap().verts.map(|id| mesh.pos(id));
                        for &other in mesh.edge_faces(edge) {
                            if other != hit.face {
                                field.patches.entry(other).or_default().push(Patch {
                                    source,
                                    traveled: 0.0,
                                    edge: Some((a, b)),
                                });
                            }
                        }
                    }
                }
            }
        }
        while let Some(std::cmp::Reverse((key, id))) = q.pop() {
            let arrival = field.arrivals[&id];
            if key != arrival.relative().to_bits() {
                continue;
            }
            let incident = match id {
                Node::Vertex(v) => mesh.vert_faces(v),
                Node::Edge(e, _) => mesh.edge_faces(e),
            };
            for &face in incident {
                field.cross_face(mesh, face, arrival, &mut q);
            }
        }
        if paint {
            field.arrivals = FastMap::default();
        }
        Ok(field)
    }
}

pub(crate) struct Footprint<'a> {
    path: &'a BrushPath,
    field: Option<Field>,
}

impl<'a> Footprint<'a> {
    pub fn new(path: &'a BrushPath, mesh: &BMesh, bvh: &mut Option<TriBvh>, paint: bool) -> Result<Self> {
        path.validate()?;
        let field = if path.distance == Distance::Surface {
            Some(Field::build(mesh, bvh.get_or_insert_with(|| TriBvh::build(mesh)), path, paint)?)
        } else {
            None
        };
        Ok(Self { path, field })
    }

    pub fn vertex(&self, id: VertId, p: Vec3, n: Vec3) -> f32 {
        match &self.field {
            Some(field) => field.arrivals.get(&Node::Vertex(id)).map_or(0.0, |a| a.weight(self.path, n)),
            None => self.path.sample(p, n),
        }
    }

    pub fn texel(&self, point: &Texel) -> f32 {
        let Some(field) = &self.field else { return self.path.sample(point.p, point.n) };
        let mut weight = 0.0f32;
        if let Some(patches) = field.patches.get(&point.face) {
            for patch in patches {
                let hit = Arrival { source: patch.source, distance: patch.distance(point.p) };
                weight = weight.max(hit.weight(self.path, point.n));
            }
        }
        weight
    }
}

pub(crate) struct Texel {
    pub face: FaceId,
    pub p: Vec3,
    pub n: Vec3,
}
