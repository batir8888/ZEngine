//! Parametric 2D sketches with construction points. Damped least squares
//! resolves simultaneous constraints, leaving free coordinates near their
//! seed. A failed or contradictory design never replaces the previous solid.
use crate::{
    BMesh, ModelDocument, ModelError, Result,
    bmesh::LoopData,
    primitives::add_oriented_face,
    surface_tools::{insert, v},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zengine_math::{Vec2, Vec3};

type Pair = [usize; 2];
type Point = [f64; 2];
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Dimension {
    Constant(f64),
    Named(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Constraint {
    Fixed { point: usize, at: Point },
    Coincident { points: Pair },
    Horizontal { points: Pair },
    Vertical { points: Pair },
    Distance { points: Pair, value: Dimension },
    Equal { a: Pair, b: Pair },
    Parallel { a: Pair, b: Pair },
    Perpendicular { a: Pair, b: Pair },
    Angle { a: Pair, b: Pair, value: Dimension },
    OnLine { point: usize, line: Pair },
    Midpoint { point: usize, line: Pair },
}
fn tol() -> f64 {
    1e-6
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Sketch {
    pub name: String,
    pub points: Vec<Point>,
    /// Unlisted points are construction geometry. The last edge closes the loop.
    #[serde(default)]
    pub boundary: Vec<usize>,
    #[serde(default)]
    pub dimensions: BTreeMap<String, f64>,
    #[serde(default)]
    pub constraints: Vec<Constraint>,
    #[serde(default = "tol")]
    pub tolerance: f64,
    pub depth: Dimension,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    pub part: String,
    #[serde(default)]
    pub dimensions: BTreeMap<String, f64>,
    #[serde(default)]
    pub constraints: Option<Vec<Constraint>>,
    #[serde(default)]
    pub points: Option<Vec<Point>>,
    #[serde(default)]
    pub depth: Option<Dimension>,
}
fn diff(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn length([a, b]: Point) -> f64 {
    a.hypot(b)
}
fn angle([x, y]: Point, [a, b]: Point) -> f64 {
    (x * b - y * a).atan2(x * a + y * b)
}
fn wrapped(x: f64) -> f64 {
    x.sin().atan2(x.cos())
}
impl Sketch {
    fn number(&self, value: &Dimension) -> Result<f64> {
        let x = match value {
            Dimension::Constant(v) => *v,
            Dimension::Named(k) => *self
                .dimensions
                .get(k)
                .ok_or_else(|| ModelError::not_found(format!("missing sketch dimension '{k}'")))?,
        };
        if !x.is_finite() {
            return Err(ModelError::invalid("non-finite dimension"));
        }
        Ok(x)
    }
    fn residuals(&self, x: &[f64]) -> Result<Vec<f64>> {
        let p = |i: usize| -> Result<Point> {
            if i >= x.len() / 2 {
                return Err(ModelError::selection("unknown sketch point"));
            }
            Ok([x[2 * i], x[2 * i + 1]])
        };
        let line = |[i, j]: Pair| -> Result<Point> { Ok(diff(p(j)?, p(i)?)) };
        let axis = |pair: Pair| -> Result<Point> {
            let v = line(pair)?;
            if length(v) < 1e-12 {
                return Err(ModelError::invalid("undefined direction of coincident points"));
            }
            Ok(v)
        };
        let mut r = Vec::new();
        for c in &self.constraints {
            match c {
                Constraint::Fixed { point, at } => r.extend(diff(p(*point)?, *at)),
                Constraint::Coincident { points } => r.extend(line(*points)?),
                Constraint::Horizontal { points } => r.push(line(*points)?[1]),
                Constraint::Vertical { points } => r.push(line(*points)?[0]),
                Constraint::Distance { points, value } => {
                    let d = self.number(value)?;
                    if d < 0. {
                        return Err(ModelError::invalid("negative distance"));
                    }
                    r.push(length(line(*points)?) - d);
                }
                Constraint::Equal { a, b } => r.push(length(line(*a)?) - length(line(*b)?)),
                Constraint::Parallel { a, b } => r.push(wrapped(angle(axis(*a)?, axis(*b)?) * 2.) * 0.5),
                Constraint::Perpendicular { a, b } => {
                    r.push(wrapped(angle(axis(*a)?, axis(*b)?) * 2. - std::f64::consts::PI) * 0.5)
                }
                Constraint::Angle { a, b, value } => {
                    r.push(wrapped(angle(axis(*a)?, axis(*b)?) - self.number(value)?.to_radians()))
                }
                Constraint::OnLine { point, line: seg } => {
                    let [u, v] = axis(*seg)?;
                    let [a, b] = diff(p(*point)?, p(seg[0])?);
                    r.push((u * b - v * a) / length([u, v]));
                }
                Constraint::Midpoint { point, line: [i, j] } => {
                    let a = p(*i)?;
                    let b = p(*j)?;
                    r.extend(diff(p(*point)?, [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]));
                }
            }
        }
        if r.iter().any(|x| !x.is_finite()) {
            return Err(ModelError::invalid("non-finite constraint"));
        }
        Ok(r)
    }
    pub fn solve(&self) -> Result<Vec<Point>> {
        if !(3..=128).contains(&self.points.len())
            || self.constraints.len() > 512
            || !(1e-10..=0.01).contains(&self.tolerance)
            || self.points.iter().flatten().chain(self.dimensions.values()).any(|x| !x.is_finite())
        {
            return Err(ModelError::invalid(
                "use 3..128 sketch points, up to 512 constraints and tolerance 1e-10..0.01",
            ));
        }
        let mut x = self.points.iter().flatten().copied().collect::<Vec<_>>();
        let mut r = self.residuals(&x)?;
        let n = x.len();
        let cost = |r: &[f64]| r.iter().map(|x| x * x).sum::<f64>();
        let mut damping = 1e-4;
        for _ in 0..96 {
            if r.iter().all(|v| v.abs() <= self.tolerance) {
                return Ok(x.as_chunks::<2>().0.to_vec());
            }
            // A row normally touches just two points. Form only the nonzero
            // products of the Jacobian, using f64 even for very small fillets.
            let mut j = vec![Vec::<(usize, f64)>::new(); r.len()];
            for i in 0..n {
                let base = x[i];
                let delta = 1e-7 * base.abs().max(1.);
                x[i] = base + delta;
                let sample = self.residuals(&x)?;
                x[i] = base;
                for (k, &a) in sample.iter().enumerate() {
                    let d = (a - r[k]) / delta;
                    if d.abs() > 1e-14 {
                        j[k].push((i, d));
                    }
                }
            }
            let mut normal = vec![vec![0.; n + 1]; n];
            for (row, &value) in j.iter().zip(&r) {
                for &(i, a) in row {
                    for &(k, b) in row {
                        normal[i][k] += a * b;
                    }
                    normal[i][n] -= a * value;
                }
            }
            let mut accepted = false;
            for _ in 0..12 {
                let mut a = normal.clone();
                for (i, row) in a.iter_mut().enumerate() {
                    row[i] += damping;
                }
                // Positive diagonal damping makes the normal equations
                // invertible even for free translation or redundant constraints.
                for i in 0..n {
                    let (solved, below) = a.split_at_mut(i + 1);
                    let pivot = &solved[i];
                    for row in below {
                        if row[i] == 0. {
                            continue;
                        }
                        let k = row[i] / pivot[i];
                        for c in i..=n {
                            row[c] -= k * pivot[c];
                        }
                    }
                }
                let mut dx = vec![0.; n];
                for (i, row) in a.iter().enumerate().rev() {
                    dx[i] = (row[n] - (i + 1..n).map(|k| row[k] * dx[k]).sum::<f64>()) / row[i];
                }
                let trial = x.iter().zip(dx).map(|(&a, b)| a + b).collect::<Vec<_>>();
                if let Ok(e) = self.residuals(&trial)
                    && cost(&e) < cost(&r)
                {
                    x = trial;
                    r = e;
                    damping = (damping * 0.3).max(1e-10);
                    accepted = true;
                    break;
                }
                damping *= 10.;
            }
            if !accepted {
                break;
            }
        }
        let residual = r.iter().map(|v| v.abs()).fold(0., f64::max);
        Err(ModelError::invalid(format!("inconsistent or singular sketch, max residual {residual:.3e}")))
    }
    fn solid(&self) -> Result<(BMesh, Vec<Point>)> {
        let solved = self.solve()?;
        let depth = self.number(&self.depth)? as f32;
        let ids = if self.boundary.is_empty() { (0..solved.len()).collect::<Vec<_>>() } else { self.boundary.clone() };
        if !depth.is_finite()
            || depth <= 1e-7
            || !(3..=solved.len()).contains(&ids.len())
            || ids.iter().any(|&i| i >= solved.len())
            || !v(self.position).length().is_finite()
            || !v(self.rotation_deg).length().is_finite()
        {
            return Err(ModelError::invalid("invalid boundary, depth or sketch transform"));
        }
        let mut outline =
            ids.into_iter().map(|i| Vec3::new(solved[i][0] as f32, solved[i][1] as f32, 0.)).collect::<Vec<_>>();
        if crate::garment::check_polygon(&outline)? < 0. {
            outline.reverse();
        }
        let mut mesh = BMesh::new();
        let mut bounds = zengine_math::Aabb::default();
        for &p in &outline {
            bounds.encapsulate_point(p);
        }
        let mut rings = Vec::new();
        let uv = |x, y| LoopData { uv: Vec2::new(x, y), ..Default::default() };
        for (dir, tag, u) in [(-1., "front", 0.02), (1., "back", 0.52)] {
            let ring =
                outline.iter().map(|&p| mesh.add_vert(p + Vec3::FORWARD * (depth * 0.5 * dir))).collect::<Vec<_>>();
            let loops = outline
                .iter()
                .map(|&p| {
                    let d = bounds.max - bounds.min;
                    uv(u + (p.x - bounds.min.x) * 0.46 / d.x, 0.02 + (p.y - bounds.min.y) * 0.46 / d.y)
                })
                .collect::<Vec<_>>();
            let face = add_oriented_face(&mut mesh, &ring, &loops, Vec3::FORWARD * dir, self.material, false)?;
            mesh.tag_faces(tag, &[face]);
            mesh.tag_verts(tag, &ring);
            rings.push(ring);
        }
        let n = outline.len();
        for i in 0..n {
            let j = (i + 1) % n;
            let x = 0.02 + 0.96 * i as f32 / n as f32;
            let y = 0.02 + 0.96 * (i + 1) as f32 / n as f32;
            let face = mesh.add_face(
                &[rings[0][i], rings[0][j], rings[1][j], rings[1][i]],
                Some(&[uv(x, 0.52), uv(y, 0.52), uv(y, 0.98), uv(x, 0.98)]),
                self.material,
                false,
            )?;
            mesh.tag_faces("walls", &[face]);
            mesh.tag_faces(&format!("wall_{i}"), &[face]);
            for ring in &rings {
                let e = mesh.edge_between(ring[i], ring[j]).unwrap();
                mesh.edge_mut(e).unwrap().seam = true;
                mesh.tag_edges("rim", &[e]);
            }
        }
        let seam = mesh.edge_between(rings[0][0], rings[1][0]).unwrap();
        mesh.edge_mut(seam).unwrap().seam = true;
        Ok((mesh, solved))
    }
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let (mesh, points) = self.solid()?;
        let count = insert(doc, &self.name, mesh)?;
        let part = doc.parts.last_mut().unwrap();
        part.position = v(self.position);
        part.rotation_deg = v(self.rotation_deg);
        doc.designs.sketches.insert(self.name.clone(), Sketch { points, ..self.clone() });
        Ok(count)
    }
}
impl Edit {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut sketch =
            doc.designs.sketches.get(&self.part).ok_or_else(|| ModelError::not_found("missing sketch design"))?.clone();
        for (name, &value) in &self.dimensions {
            *sketch
                .dimensions
                .get_mut(name)
                .ok_or_else(|| ModelError::not_found(format!("unknown dimension '{name}'")))? = value;
        }
        if let Some(c) = &self.constraints {
            sketch.constraints = c.clone();
        }
        if let Some(p) = &self.points {
            sketch.points = p.clone();
        }
        if let Some(d) = &self.depth {
            sketch.depth = d.clone();
        }
        let (mesh, points) = sketch.solid()?;
        let count = mesh.face_count();
        let target = doc.part_or_default_mut(Some(&self.part))?;
        if !target.modifiers.is_empty()
            || !target.mesh.morphs.is_empty()
            || target.mesh.vert_ids().any(|i| !target.mesh.vert(i).unwrap().weights.is_empty())
        {
            return Err(ModelError::topology("edit dimensions before rigging or modifying the solid"));
        }
        target.mesh = mesh;
        sketch.points = points;
        doc.designs.sketches.insert(self.part.clone(), sketch);
        Ok(count)
    }
}
