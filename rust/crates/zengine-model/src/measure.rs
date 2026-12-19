//! Assembly-space measurements and declarative acceptance criteria.
//! A measurement always includes its unit and the points that witness it.
use crate::{
    BMesh, FaceId, ModelDocument, ModelError, Result, VertId,
    bmesh_bvh::{BvhTri, TriBvh},
    check::{CheckIssue, Severity},
    ops::Axis,
    select::{FaceQuery, select_faces},
    surface_tools::{v, xyz},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zengine_math::{Aabb, Quat, Vec3};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Point {
    Position([f32; 3]),
    Mount { mount: String },
    Vertex { part: String, vertex: VertId },
    Face { part: String, face: FaceId },
    Origin { part: String },
}

impl Point {
    pub(crate) fn resolve(&self, doc: &ModelDocument) -> Result<Vec3> {
        let name = match self {
            Self::Position(p) => return Ok(v(*p)),
            Self::Mount { mount } => return Ok(crate::assembly::frame(doc, mount)?.origin),
            Self::Vertex { part, .. } | Self::Face { part, .. } | Self::Origin { part } => part,
        };
        let part = doc.part_or_default(Some(name))?;
        let p = match self {
            Self::Vertex { vertex, .. } => {
                part.mesh
                    .vert(*vertex)
                    .ok_or_else(|| ModelError::selection(format!("unknown vertex {} on {name}", vertex.0)))?
                    .pos
            }
            Self::Face { face, .. } => {
                if part.mesh.face(*face).is_none() {
                    return Err(ModelError::selection(format!("unknown face {} on {name}", face.0)));
                }
                part.mesh.face_center(*face)
            }
            _ => Vec3::ZERO,
        };
        Ok(doc.world_transform(part).0.transform_point(p))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AxisRef {
    #[serde(default)]
    part: String,
    #[serde(default)]
    mount: Option<String>,
    #[serde(default)]
    axis: Option<Axis>,
    #[serde(default)]
    rings: Option<[String; 2]>,
    #[serde(default)]
    cutter: Option<usize>,
    #[serde(default)]
    origin: Option<[f32; 3]>,
}

impl AxisRef {
    pub(crate) fn for_mount(part: &str, axis: Option<Axis>, rings: Option<[String; 2]>, cutter: Option<usize>) -> Self {
        Self { part: part.into(), mount: None, axis, rings, cutter, origin: None }
    }
    pub(crate) fn resolve(&self, doc: &ModelDocument) -> Result<(Vec3, Vec3)> {
        if let Some(name) = &self.mount {
            if !self.part.is_empty()
                || self.rings.is_some()
                || self.origin.is_some()
                || self.axis.is_some()
                || self.cutter.is_some()
            {
                return Err(ModelError::invalid("use a named mount alone as a measurement axis"));
            }
            let frame = crate::assembly::frame(doc, name)?;
            return Ok((frame.origin, frame.z));
        }
        let part = doc.part_or_default(Some(&self.part))?;
        let world = doc.world_transform(part).0;
        let origin = v(self.origin.unwrap_or_default());
        let mut points = [origin, origin + self.axis.unwrap_or(Axis::Y).unit()];
        let axes = self.axis.is_some() || self.origin.is_some() || self.cutter.is_some();
        if self.rings.is_some() && axes {
            return Err(ModelError::invalid("use rings alone or a local axis with optional cutter"));
        }
        // Moving all cage vertices does not move the part transform. Prefer
        // the actual shaft centreline on hardware that has both section tags.
        let center =
            |name: &str| -> Result<Vec3> {
                let ids =
                    part.mesh.vert_tags.get(name).filter(|s| s.len() >= 3).ok_or_else(|| {
                        ModelError::selection(format!("missing vertex ring '{name}' on {}", self.part))
                    })?;
                Ok(ids.iter().fold(Vec3::ZERO, |c, &i| c + part.mesh.pos(i)) / ids.len() as f32)
            };
        if let Some([a, b]) = &self.rings {
            points = [center(a)?, center(b)?];
        } else if !axes && part.mesh.vert_tags.contains_key("tip") && part.mesh.vert_tags.contains_key("shoulder") {
            points = [center("tip")?, center("shoulder")?];
        }
        if let Some(i) = self.cutter {
            let cutter = doc
                .designs
                .stacks
                .get(&self.part)
                .and_then(|s| s.cutters.get(i))
                .filter(|c| c.enabled)
                .ok_or_else(|| ModelError::selection(format!("missing or disabled cutter {i} on {}", self.part)))?;
            let src = doc.world_transform(doc.part_or_default(Some(&cutter.part))?).0;
            let center = src.transform_point(Vec3::ZERO);
            let rot = Quat::euler(v(cutter.rotation_deg));
            let [x, y, z] = cutter.scale;
            points = points.map(|p| {
                let d = src.transform_point(p) - center;
                center + rot.rotate(Vec3::new(d.x * x, d.y * y, d.z * z)) + v(cutter.offset)
            });
        }
        let [a, b] = points.map(|p| world.transform_point(p));
        let axis = (b - a).normalize();
        if axis == Vec3::ZERO {
            return Err(ModelError::invalid("collapsed measurement axis"));
        }
        Ok((a, axis))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Measurement {
    Distance {
        points: [Point; 2],
    },
    Angle {
        points: [Point; 3],
    },
    Radius {
        points: [Point; 3],
    },
    Area {
        part: String,
        #[serde(default)]
        faces: FaceQuery,
    },
    Volume {
        part: String,
    },
    Thickness {
        part: String,
        #[serde(default)]
        faces: FaceQuery,
    },
    Gap {
        part: String,
        other: String,
    },
    Symmetry {
        part: String,
        axis: Axis,
        #[serde(default)]
        offset: f32,
    },
    Proportion {
        part: String,
        axes: [Axis; 2],
    },
    Coaxial {
        a: AxisRef,
        b: AxisRef,
        #[serde(default)]
        span_m: Option<f32>,
    },
    Triangles {
        part: String,
    },
}

#[derive(Debug, Serialize)]
pub struct Reading {
    pub kind: &'static str,
    pub value: f64,
    pub unit: &'static str,
    pub locations: Vec<[f32; 3]>,
}

fn reading(kind: &'static str, value: impl Into<f64>, unit: &'static str, points: &[Vec3]) -> Result<Reading> {
    let value = value.into();
    if !value.is_finite() || points.iter().any(|p| !p.length().is_finite()) {
        return Err(ModelError::invalid(format!("undefined {kind} measurement")));
    }
    Ok(Reading { kind, value, unit, locations: points.iter().copied().map(xyz).collect() })
}

impl Measurement {
    pub fn run(&self, doc: &ModelDocument, evaluated: bool) -> Result<Reading> {
        let mesh = |name: &str| -> Result<BMesh> {
            let m = doc.world_mesh(doc.part_or_default(Some(name))?, evaluated);
            if m.face_count() == 0 {
                return Err(ModelError::selection(format!("empty part {name}")));
            }
            Ok(m)
        };
        match self {
            Self::Distance { points: [a, b] } => {
                let (a, b) = (a.resolve(doc)?, b.resolve(doc)?);
                reading("distance", (a - b).length(), "m", &[a, b])
            }
            Self::Angle { points: [a, b, c] } | Self::Radius { points: [a, b, c] } => {
                let (a, b, c) = (a.resolve(doc)?, b.resolve(doc)?, c.resolve(doc)?);
                let (u, w) = (a - b, c - b);
                let area = u.cross(w).length();
                if u.length() < 1e-8 || w.length() < 1e-8 {
                    return Err(ModelError::invalid("use distinct points"));
                }
                if matches!(self, Self::Angle { .. }) {
                    reading("angle", area.atan2(u.dot(w)).to_degrees(), "deg", &[a, b, c])
                } else {
                    if area <= 1e-7 * u.length() * w.length() {
                        return Err(ModelError::invalid("radius needs three non-collinear points"));
                    }
                    reading("radius", u.length() * w.length() * (a - c).length() / (2. * area), "m", &[a, b, c])
                }
            }
            Self::Area { part, faces } | Self::Thickness { part, faces } => {
                let m = mesh(part)?;
                let selected: BTreeSet<_> = select_faces(&m, faces)?.into_iter().collect();
                if selected.is_empty() {
                    return Err(ModelError::selection("no matching measurement faces"));
                }
                let tree = TriBvh::build(&m);
                let tris = tree.tris.iter().filter(|t| selected.contains(&t.face));
                if matches!(self, Self::Area { .. }) {
                    let area = tris.map(|t| (t.p1 - t.p0).cross(t.p2 - t.p0).length() as f64 * 0.5).sum::<f64>();
                    return reading("area", area, "m2", &[m.face_center(*selected.first().unwrap())]);
                }
                let mut best = f32::INFINITY;
                let mut points = [Vec3::ZERO; 2];
                for t in tris {
                    let hit = tree.raycast(t.centroid, -t.face_normal, 1e-7, f32::INFINITY, Some(t.face)).ok_or_else(
                        || ModelError::selection(format!("no opposite wall at face {} on {part}", t.face.0)),
                    )?;
                    if hit.t < best {
                        best = hit.t;
                        points = [t.centroid, hit.position];
                    }
                }
                reading("thickness", best, "m", &points)
            }
            Self::Volume { part } => {
                let m = mesh(part)?;
                if m.edge_ids().any(|id| m.edge_faces(id).len() != 2) {
                    return Err(ModelError::topology("volume needs a closed manifold"));
                }
                let center = m.bounds().center();
                let sum = TriBvh::build(&m)
                    .tris
                    .iter()
                    .map(|t| {
                        let [a, b, c] = [t.p0, t.p1, t.p2].map(|p| p - center);
                        a.dot(b.cross(c)) as f64
                    })
                    .sum::<f64>();
                reading("volume", sum.abs() / 6., "m3", &[center])
            }
            Self::Gap { part, other } => {
                if part == other {
                    return Err(ModelError::invalid("gap needs two different parts"));
                }
                gap(&TriBvh::build(&mesh(part)?), &TriBvh::build(&mesh(other)?))
            }
            Self::Symmetry { part, axis, offset } => {
                let m = mesh(part)?;
                let tree = TriBvh::build(&m);
                let mut worst = -1.;
                let mut points = [Vec3::ZERO; 2];
                for id in m.vert_ids() {
                    let p = m.pos(id);
                    let reflected = axis.mirror(p) + axis.unit() * (2. * offset);
                    let hit = tree
                        .closest_point(reflected)
                        .ok_or_else(|| ModelError::selection("missing symmetry surface"))?;
                    if hit.dist_sq > worst {
                        worst = hit.dist_sq;
                        points = [reflected, hit.position];
                    }
                }
                reading("symmetry", worst.sqrt(), "m", &points)
            }
            Self::Proportion { part, axes: [a, b] } => {
                let bb = mesh(part)?.bounds();
                let size = bb.max - bb.min;
                reading("proportion", a.coord(size) / b.coord(size), "ratio", &[bb.min, bb.max])
            }
            Self::Coaxial { a, b, span_m } => {
                let (p, u) = a.resolve(doc)?;
                let (q, w) = b.resolve(doc)?;
                let span = span_m.unwrap_or(1.);
                if !span.is_finite() || span <= 0. {
                    return Err(ModelError::invalid("coaxial span_m must be positive"));
                }
                // Test both ends so a tilted screw crossing the hole centre fails too.
                let pairs = [-0.5, 0.5].map(|k| {
                    let x = p + u * (k * span);
                    let y = q + w * (x - q).dot(w);
                    ((x - y).length(), [x, y])
                });
                let (error, points) = if pairs[0].0 > pairs[1].0 { pairs[0] } else { pairs[1] };
                reading("coaxial", error, "m", &points)
            }
            Self::Triangles { part } => {
                reading("triangles", mesh(part)?.describe().estimated_tris as f64, "triangles", &[])
            }
        }
    }
}

fn gap(a: &TriBvh, b: &TriBvh) -> Result<Reading> {
    let (a, b) = if a.tris.len() > b.tris.len() { (b, a) } else { (a, b) };
    let tri = |t: &BvhTri| [t.p0, t.p1, t.p2];
    let start = a.tris.first().ok_or_else(|| ModelError::selection("missing gap surface"))?.p0;
    let hit = b.closest_point(start).ok_or_else(|| ModelError::selection("missing gap surface"))?;
    let mut best = hit.dist_sq.sqrt();
    let mut points = [start, hit.position];
    for t in &a.tris {
        if best == 0. {
            break;
        }
        let r = Vec3::new(best, best, best);
        let bounds = Aabb { min: t.bounds.min - r, max: t.bounds.max + r };
        b.query_aabb(&bounds, |i| {
            let (distance, pair) = crate::collision::closest_pair(tri(t), tri(&b.tris[i]));
            if distance < best {
                best = distance;
                points = pair;
            }
        });
    }
    reading("gap", best, "m", &points)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub name: String,
    pub measure: Measurement,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
}

impl Condition {
    pub(crate) fn check(&self, doc: &ModelDocument, evaluated: bool) -> Option<CheckIssue> {
        let invalid = |message: String| CheckIssue {
            severity: Severity::Fail,
            code: "invalid_condition".into(),
            message: format!("[{}] {message}", self.name),
            count: 1,
            locations: vec![],
        };
        let lo = self.min.unwrap_or(f64::NEG_INFINITY);
        let hi = self.max.unwrap_or(f64::INFINITY);
        if self.name.trim().is_empty() || self.min.is_none() && self.max.is_none() || lo > hi {
            return Some(invalid("provide a name and a valid min or max".into()));
        }
        let result = match self.measure.run(doc, evaluated) {
            Ok(r) => r,
            Err(e) => return Some(invalid(e.message)),
        };
        if (lo..=hi).contains(&result.value) {
            return None;
        }
        let bound = if result.value < lo { format!("minimum {lo}") } else { format!("maximum {hi}") };
        Some(CheckIssue {
            severity: Severity::Fail,
            code: format!("condition_{}", result.kind),
            message: format!("[{}] {} {} exceeds allowed range ({bound})", self.name, result.value, result.unit),
            count: 1,
            locations: result.locations,
        })
    }
}
