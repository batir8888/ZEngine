//! Quad grid over a single even boundary using a discrete Coons patch.
//! Never create duplicate boundary vertices or reorient the rest of the mesh.
use crate::{BMesh, LoopData, ModelDocument, ModelError, Result, VertId, repair, select};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridFill {
    #[serde(default)]
    pub part: Option<String>,
    pub near: [f32; 3],
    #[serde(default)]
    pub radius: Option<f32>,
    /// Number of edges in a row. The second dimension follows from the perimeter.
    #[serde(default)]
    pub span: Option<usize>,
    /// A chosen starting corner, counted in boundary winding order.
    #[serde(default)]
    pub offset: Option<i32>,
    #[serde(default)]
    pub material: Option<u16>,
    #[serde(default)]
    pub smooth: bool,
    #[serde(default)]
    pub bulge_m: f32,
    #[serde(default)]
    pub relax: u32,
    #[serde(default)]
    pub tag_faces: Option<String>,
    #[serde(default)]
    pub tag_verts: Option<String>,
}

struct Layout {
    width: usize,
    height: usize,
    offset: usize,
}

impl GridFill {
    fn layout(&self, mesh: &BMesh, ring: &[VertId]) -> Result<Layout> {
        let n = ring.len();
        if n < 4 || !n.is_multiple_of(2) || n > 4096 {
            return Err(ModelError::topology("grid_fill needs one simple even loop of 4..4096 edges"));
        }
        let half = n / 2;
        if self.span.is_some_and(|s| s == 0 || s >= half) {
            return Err(ModelError::invalid("grid span must leave at least one edge in each direction"));
        }

        // A rectangle should pick its four existing corners. On a circle
        // all turns are alike, so prefer a balanced grid and a stable seam.
        let mut turns = Vec::with_capacity(n);
        for i in 0..n {
            let p = mesh.pos(ring[i]);
            let a = mesh.pos(ring[(i + n - 1) % n]) - p;
            let b = mesh.pos(ring[(i + 1) % n]) - p;
            if a.length() < 1e-8 || b.length() < 1e-8 {
                return Err(ModelError::topology("zero-length edge on grid boundary"));
            }
            turns.push(1. + a.normalize().dot(b.normalize()));
        }
        let mut best = None;
        let mut score = f32::NEG_INFINITY;
        let starts = self.offset.map_or(0..half, |d| {
            let k = d.rem_euclid(n as i32) as usize;
            k..k + 1
        });
        let widths = self.span.map_or(1..half, |s| s..s + 1);
        for start in starts {
            for w in widths.clone() {
                let h = half - w;
                let suitability =
                    turns[start] + turns[(start + w) % n] + turns[(start + half) % n] + turns[(start + half + w) % n]
                        - 0.5 * w.abs_diff(h) as f32 / half as f32;
                if suitability > score + 1e-5 {
                    score = suitability;
                    best = Some(Layout { width: w, height: h, offset: start });
                }
            }
        }
        best.ok_or_else(|| ModelError::topology("no usable grid layout"))
    }

    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let part = doc.part_or_default(self.part.as_deref())?;
        if crate::multires::stack(part).is_some() {
            return Err(ModelError::topology("apply multires before filling a grid"));
        }
        if !self.bulge_m.is_finite() || self.relax > 64 {
            return Err(ModelError::invalid("use a finite grid bulge and at most 64 relaxation steps"));
        }
        let mut mesh = part.mesh.clone();
        let ring = match self.radius {
            Some(radius) => repair::bounded_ring(&mesh, self.near, radius)?,
            None => {
                let near = crate::surface_tools::v(self.near);
                if !near.length().is_finite() {
                    return Err(ModelError::invalid("grid_fill needs a finite hole position"));
                }
                select::hole_near(&mesh, near)?
            }
        };
        let Layout { width: w, height: h, offset } = self.layout(&mesh, &ring)?;
        let (_, outward, material) = repair::boundary_frame(&mesh, &ring, self.material)?;
        if material as usize >= doc.materials.len() {
            return Err(ModelError::invalid("unknown grid material"));
        }
        if w * h > 262_144 || w * h * (self.relax as usize + 1) > 8_388_608 {
            return Err(ModelError::invalid("grid exceeds the face or relaxation budget"));
        }
        let index = |i: usize, j: usize| j * (w + 1) + i;
        let uv = |i: usize, j: usize| Vec2::new(i as f32 / w as f32, j as f32 / h as f32);
        let boundary = |i: usize| ring[(offset + i) % ring.len()];
        let mut grid = vec![VertId::default(); (w + 1) * (h + 1)];
        for i in 0..=w {
            grid[index(i, 0)] = boundary(i);
            grid[index(i, h)] = boundary(2 * w + h - i);
        }
        for j in 0..=h {
            grid[index(0, j)] = boundary(2 * (w + h) - j);
            grid[index(w, j)] = boundary(w + j);
        }
        let [p00, p10, p01, p11] = [index(0, 0), index(w, 0), index(0, h), index(w, h)].map(|k| mesh.pos(grid[k]));
        let mut created = Vec::new();
        for j in 1..h {
            for i in 1..w {
                let st = uv(i, j);
                let (s, t) = (st.x, st.y);
                let [a, b, c, d] = [index(0, j), index(w, j), index(i, 0), index(i, h)].map(|k| grid[k]);
                let horiz = mesh.pos(a).lerp(mesh.pos(b), s);
                let vert = mesh.pos(c).lerp(mesh.pos(d), t);
                let linear = p00.lerp(p10, s).lerp(p01.lerp(p11, s), t);
                let id =
                    mesh.add_interpolated_vert(&[(a, 0.5 * (1. - s)), (b, 0.5 * s), (c, 0.5 * (1. - t)), (d, 0.5 * t)]);
                mesh.vert_mut(id).unwrap().pos = horiz + vert - linear;
                grid[index(i, j)] = id;
                created.push(id);
            }
        }
        for _ in 0..self.relax {
            let mut next = Vec::with_capacity(created.len());
            for j in 1..h {
                for i in 1..w {
                    let sum = [index(i - 1, j), index(i + 1, j), index(i, j - 1), index(i, j + 1)]
                        .into_iter()
                        .fold(Vec3::ZERO, |p, k| p + mesh.pos(grid[k]));
                    next.push(sum * 0.25);
                }
            }
            for (&id, p) in created.iter().zip(next) {
                mesh.vert_mut(id).unwrap().pos = p;
            }
        }
        if self.bulge_m != 0. {
            for j in 1..h {
                for i in 1..w {
                    let st = uv(i, j);
                    let weight = 16. * st.x * (1. - st.x) * st.y * (1. - st.y);
                    mesh.vert_mut(grid[index(i, j)]).unwrap().pos += outward * (self.bulge_m * weight);
                }
            }
        }
        let mut faces = Vec::with_capacity(w * h);
        for j in 0..h {
            for i in 0..w {
                // The selected loop follows the incident faces. Run the new
                // perimeter in reverse order to maintain manifold winding.
                let cell = [(i, j), (i, j + 1), (i + 1, j + 1), (i + 1, j)];
                let ids = cell.map(|(x, y)| grid[index(x, y)]);
                let loops = cell.map(|(x, y)| LoopData { uv: uv(x, y), ..Default::default() });
                for k in 0..4 {
                    let [a, b, c] = [k, (k + 1) % 4, (k + 2) % 4].map(|idx| mesh.pos(ids[idx]));
                    let area = (b - a).cross(c - b).dot(outward);
                    if !area.is_finite() || area <= 1e-12 {
                        return Err(ModelError::topology("folded grid cell; adjust span, offset or relaxation"));
                    }
                    if let Some(edge) = mesh.edge_between(ids[k], ids[(k + 1) % 4])
                        && mesh.edge_faces(edge).len() >= 2
                    {
                        return Err(ModelError::topology("grid would create a non-manifold edge"));
                    }
                }
                faces.push(mesh.add_face(&ids, Some(&loops), material, self.smooth)?);
            }
        }
        if let Some(tag) = &self.tag_faces {
            mesh.tag_faces(tag, &faces);
        }
        if let Some(tag) = &self.tag_verts {
            mesh.tag_verts(tag, &created);
        }
        doc.part_or_default_mut(self.part.as_deref())?.mesh = mesh;
        Ok(faces.len())
    }
}
