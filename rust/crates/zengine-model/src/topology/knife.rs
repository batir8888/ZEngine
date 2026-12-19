//! Project a polyline onto the original surface. Solve each cut in the
//! triangle's barycentric chart, and share edge intersections with all
//! incident faces, including unselected or edge-on neighbours.
use crate::{
    BMesh, FaceId, LoopData, ModelDocument, ModelError, Result, VertId,
    bmesh::{edge_key, triangulate_polygon_indices},
    screen::{Frame, Projector},
    select::{self, FaceQuery},
};
use serde::{Deserialize, Serialize};
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::Vec3;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KnifeProject {
    pub part: String,
    frame: Frame,
    #[serde(default)]
    contour: Vec<[f32; 2]>,
    #[serde(default = "closed")]
    closed: bool,
    #[serde(default)]
    faces: Option<FaceQuery>,
    #[serde(default)]
    tag_edges: Option<String>,
    #[serde(default)]
    tag_inside: Option<String>,
    #[serde(default)]
    material_inside: Option<u16>,
    #[serde(default)]
    seam: bool,
    #[serde(default)]
    sharp: bool,
}

fn closed() -> bool {
    true
}

type Bary = [f64; 3];
type Pixel = [f64; 2];
type Edge = (VertId, VertId);
type Cut = [Bary; 2];

const EPS: f64 = 1e-6;

fn sub(a: Pixel, b: Pixel) -> Pixel {
    [a[0] - b[0], a[1] - b[1]]
}
fn cross(a: Pixel, b: Pixel) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

struct Projection {
    xy: [Pixel; 3],
    inv_z: [f64; 3],
    area: f64,
}

impl Projection {
    fn new(frame: &Projector, points: [Vec3; 3]) -> Option<Self> {
        let [a, b, c] = points.map(|p| frame.cam.project(frame.world.transform_point(p), frame.size));
        let projected = [a?, b?, c?];
        let xy = projected.map(|[x, y, _]| [x as f64, y as f64]);
        let inv_z = projected.map(|[_, _, z]| if frame.cam.ortho { 1. } else { 1. / z as f64 });
        let area = cross(sub(xy[1], xy[0]), sub(xy[2], xy[0]));
        (area.abs() > 1e-7 && area.is_finite()).then_some(Self { xy, inv_z, area })
    }

    fn coordinates(&self, p: Pixel) -> Bary {
        let [a, b, c] = self.xy;
        let x = cross(sub(b, p), sub(c, p)) / self.area;
        let y = cross(sub(c, p), sub(a, p)) / self.area;
        [x, y, 1. - x - y]
    }

    fn clip(&self, line: [Pixel; 2]) -> Option<Cut> {
        let [a, b] = line.map(|p| self.coordinates(p));
        let (mut lo, mut hi) = (0f64, 1f64);
        for (u, w) in a.into_iter().zip(b) {
            if u < -EPS && w < -EPS {
                return None;
            }
            if u < -EPS {
                lo = lo.max(u / (u - w));
            }
            if w < -EPS {
                hi = hi.min(u / (u - w));
            }
        }
        if hi - lo < 1e-8 {
            return None;
        }
        let point = |fraction: f64| {
            let mut p: Bary = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * fraction);
            for v in &mut p {
                if *v < EPS {
                    *v = 0.;
                }
            }
            let total = p.iter().sum::<f64>();
            p.map(|x| x / total)
        };
        Some([point(lo), point(hi)])
    }

    fn correct(&self, b: Bary) -> Bary {
        let weights: Bary = std::array::from_fn(|i| b[i] * self.inv_z[i]);
        let total = weights.iter().sum::<f64>();
        weights.map(|w| w / total)
    }
    fn pixel(&self, w: Bary) -> Pixel {
        std::array::from_fn(|j| (0..3).map(|i| self.xy[i][j] * w[i]).sum())
    }
}

/// A large triangle can be visible on both sides of a narrow foreground
/// object. Classifying only its midpoint would either lose both cuts or
/// project right through the object. Bracket transitions at pixel spacing.
fn visible_intervals(
    frame: &Projector,
    projection: &Projection,
    points: [Vec3; 3],
    cut: Cut,
    budget: &mut usize,
) -> Result<Vec<Cut>> {
    let [a, b] = cut;
    let at = |t: f64| projection.correct(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t));
    if frame.occlusion_disabled() {
        return Ok(vec![[at(0.), at(1.)]]);
    }
    let [du, dv] = sub(projection.pixel(a), projection.pixel(b));
    let samples = (du.hypot(dv).ceil() as usize).max(1);
    *budget =
        budget.checked_sub(samples).ok_or_else(|| ModelError::invalid("knife visibility sample limit exceeded"))?;
    let visible = |t: f64| {
        let [u, v, w] = at(t).map(|x| x as f32);
        frame.project(points[0] * u + points[1] * v + points[2] * w).is_some()
    };
    let mut result = Vec::new();
    let mut previous = 0.;
    let mut inside = visible(0.);
    let mut start = 0.;
    for i in 1..=samples {
        let end = i as f64 / samples as f64;
        let next = visible(end);
        if next != inside {
            let (mut left, mut right) = (previous, end);
            for _ in 0..15 {
                let mid = (left + right) * 0.5;
                if visible(mid) == inside {
                    left = mid;
                } else {
                    right = mid;
                }
            }
            if inside {
                result.push([at(start), at(left)]);
            }
            if next {
                start = right;
            }
            inside = next;
        }
        previous = end;
    }
    if inside {
        result.push([at(start), at(1.)]);
    }
    Ok(result)
}

fn within(contour: &[Pixel], point: Vec3) -> bool {
    let (x, y) = (point.x as f64, point.y as f64);
    let mut a = *contour.last().unwrap();
    let mut odd = false;
    for &b in contour {
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            odd = !odd;
        }
        a = b;
    }
    odd
}

#[derive(Default)]
struct Splits {
    // One position per edge and parameter, in ascending vertex-ID order.
    edges: BTreeMap<Edge, Vec<(f64, VertId)>>,
}

fn interpolate(mesh: &mut BMesh, sources: &[(VertId, f32)]) -> VertId {
    let id = mesh.add_interpolated_vert(sources);
    for set in mesh.vert_tags.values_mut() {
        if sources.iter().all(|(v, w)| *w < 1e-6 || set.contains(v)) {
            set.insert(id);
        }
    }
    id
}

fn boundary_site(ids: [VertId; 3], p: Bary) -> Option<(Edge, f64)> {
    let k = p.iter().position(|&w| w < EPS)?;
    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
    let (a, b) = (ids[i], ids[j]);
    let key = edge_key(a, b);
    let t = if key.0 == a { p[j] } else { p[i] } / (p[i] + p[j]);
    Some((key, t))
}

impl Splits {
    fn register(&mut self, mesh: &mut BMesh, ids: [VertId; 3], point: Bary) {
        let Some((key, t)) = boundary_site(ids, point) else {
            return;
        };
        if t <= EPS || t >= 1. - EPS {
            return;
        }
        let list = self.edges.entry(key).or_default();
        if list.iter().any(|(s, _)| (s - t).abs() <= EPS) {
            return;
        }
        let w = t as f32;
        let id = interpolate(mesh, &[(key.0, 1. - w), (key.1, w)]);
        list.push((t, id));
    }

    fn inherit(&mut self, source: &BMesh, dest: &mut BMesh) -> Result<()> {
        for (&(a, b), list) in &mut self.edges {
            let Some(original) = source.edge_between(a, b) else {
                continue;
            };
            let edge = source.edge(original).unwrap();
            list.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut prev = a;
            for next in list.iter().map(|p| p.1).chain([b]) {
                let e = dest.edge_between(prev, next).ok_or_else(|| ModelError::topology("incomplete knife split"))?;
                let split = dest.edge_mut(e).unwrap();
                split.crease = edge.crease;
                split.sharp = edge.sharp;
                split.seam = edge.seam;
                for (name, tags) in &source.edge_tags {
                    if tags.contains(&original) {
                        dest.tag_edges(name, &[e]);
                    }
                }
                prev = next;
            }
        }
        Ok(())
    }
}

struct Piece {
    ids: [VertId; 3],
    loops: [LoopData; 3],
    cuts: Vec<Cut>,
}

impl Piece {
    fn split(&self, edges: &Splits) -> bool {
        !self.cuts.is_empty() || (0..3).any(|i| edges.edges.contains_key(&edge_key(self.ids[i], self.ids[(i + 1) % 3])))
    }
    fn uv(&self, weights: Bary) -> LoopData {
        let mut sample = LoopData::default();
        for (corner, w) in self.loops.iter().zip(weights) {
            sample.uv = sample.uv + corner.uv * w as f32;
            sample.uv1 = sample.uv1 + corner.uv1 * w as f32;
        }
        sample
    }
}

// A power-of-two chart keeps the hypotenuse exactly collinear. Without
// this, a boundary split can introduce a nearly flat extra hull triangle.
const SCALE: f64 = 67_108_864.;
fn chart(b: Bary) -> Point2<f64> {
    Point2::new((b[1] * SCALE).round(), (b[2] * SCALE).round())
}
fn bary(p: Point2<f64>) -> Bary {
    let (u, w) = (p.x / SCALE, p.y / SCALE);
    [1. - u - w, u, w]
}

type Cdt = ConstrainedDelaunayTriangulation<Point2<f64>>;
type Handle = spade::handles::FixedVertexHandle;
fn insert(cdt: &mut Cdt, p: Bary) -> Result<Handle> {
    cdt.insert(chart(p)).map_err(|_| ModelError::topology("invalid projected knife position"))
}

impl Piece {
    fn polygons(
        &self,
        mesh: &mut BMesh,
        splits: &Splits,
        knives: &mut BTreeSet<Edge>,
    ) -> Result<Vec<([VertId; 3], [LoopData; 3])>> {
        if !self.split(splits) {
            return Ok(vec![(self.ids, self.loops)]);
        }
        let mut cdt = Cdt::new();
        let mut known = BTreeMap::new();
        for (i, &id) in self.ids.iter().enumerate() {
            let mut at = [0.; 3];
            at[i] = 1.;
            known.insert(id, insert(&mut cdt, at)?);
            let j = (i + 1) % 3;
            let key = edge_key(id, self.ids[j]);
            if let Some(list) = splits.edges.get(&key) {
                for &(s, v) in list {
                    let t = if id == key.0 { s } else { 1. - s };
                    let mut at = [0.; 3];
                    at[i] = 1. - t;
                    at[j] = t;
                    known.insert(v, insert(&mut cdt, at)?);
                }
            }
        }
        let mut endpoint = |p: Bary| -> Result<Handle> {
            if let Some(i) = p.iter().position(|&w| w >= 1. - EPS) {
                return Ok(known[&self.ids[i]]);
            }
            if let Some((key, t)) = boundary_site(self.ids, p) {
                if t <= EPS {
                    return Ok(known[&key.0]);
                }
                if t >= 1. - EPS {
                    return Ok(known[&key.1]);
                }
                let point = splits
                    .edges
                    .get(&key)
                    .and_then(|list| list.iter().find(|(s, _)| (s - t).abs() <= EPS))
                    .ok_or_else(|| ModelError::topology("knife endpoint missing from shared edge"))?;
                return Ok(known[&point.1]);
            }
            insert(&mut cdt, p)
        };
        let mut segments = Vec::new();
        for &[a, b] in &self.cuts {
            let (u, v) = (endpoint(a)?, endpoint(b)?);
            if u != v {
                segments.push((u, v));
            }
        }
        for (u, v) in segments {
            cdt.add_constraint_and_split(u, v, |p| p);
            if cdt.num_vertices() > 65_536 {
                return Err(ModelError::invalid("too many intersecting knife segments on one triangle"));
            }
        }
        let mut sites = vec![None; cdt.num_vertices()];
        for (vertex, handle) in known {
            if sites[handle.index()].replace(vertex).is_some() {
                return Err(ModelError::topology("distinct knife sites collapse in the triangle chart"));
            }
        }
        let mut corners = vec![LoopData::default(); sites.len()];
        for site in cdt.vertices() {
            let p = bary(site.position());
            let k = site.index();
            corners[k] = self.uv(p);
            if sites[k].is_none() {
                let src = std::array::from_fn::<_, 3, _>(|i| (self.ids[i], p[i] as f32));
                sites[k] = Some(interpolate(mesh, &src));
            }
        }
        for edge in cdt.undirected_edges().filter(|e| e.is_constraint_edge()) {
            let [a, b] = edge.vertices().map(|h| sites[h.index()].unwrap());
            knives.insert(edge_key(a, b));
        }
        let [a, b, c] = self.ids.map(|v| mesh.pos(v));
        let original = (b - a).cross(c - a);
        let mut polys = Vec::new();
        for f in cdt.inner_faces() {
            let ids = f.vertices().map(|v| sites[v.index()].unwrap());
            let data = f.vertices().map(|v| corners[v.index()]);
            let [u, v, w] = ids.map(|id| mesh.pos(id));
            let area = (v - u).cross(w - u);
            if !area.length().is_finite() || area.dot(original) <= 0. {
                return Err(ModelError::topology(
                    "knife produced a collapsed triangle; move the contour away from a corner",
                ));
            }
            polys.push((ids, data));
        }
        Ok(polys)
    }
}

impl KnifeProject {
    fn prepare(&self, doc: &ModelDocument) -> Result<(Projector, Vec<Pixel>)> {
        let mut frame = self.frame.clone();
        if frame.stencil.is_some() || !self.contour.is_empty() && !frame.lasso.is_empty() {
            return Err(ModelError::invalid("knife uses either contour or frame.lasso, without a stencil"));
        }
        let mut path = if self.contour.is_empty() { std::mem::take(&mut frame.lasso) } else { self.contour.clone() };
        if self.closed && path.len() > 1 && path.last() == path.first() {
            path.pop();
        }
        if !self.closed && (self.tag_inside.is_some() || self.material_inside.is_some()) {
            return Err(ModelError::invalid("inside selection requires a closed knife contour"));
        }
        if self.material_inside.is_some_and(|id| id as usize >= doc.materials.len()) {
            return Err(ModelError::invalid("unknown material inside projected cut"));
        }
        let projector = frame.prepare(doc, &self.part)?;
        let required = if self.closed { 3 } else { 2 };
        if !(required..=2048).contains(&path.len())
            || path.iter().flatten().any(|&v| !(0.0..=projector.size).contains(&v))
            || path.windows(2).any(|p| p[0] == p[1])
        {
            return Err(ModelError::invalid("knife needs a nondegenerate path in the camera tile, up to 2048 points"));
        }
        Ok((projector, path.into_iter().map(|p| p.map(f64::from)).collect()))
    }

    pub fn apply(&self, doc: &mut ModelDocument) -> Result<(usize, usize)> {
        let part = doc.part_or_default(Some(&self.part))?;
        if crate::multires::stack(part).is_some() {
            return Err(ModelError::topology("apply multires before cutting the cage"));
        }
        let (projector, contour) = self.prepare(doc)?;
        let source = &part.mesh;
        let targets = self
            .faces
            .as_ref()
            .map(|q| select::select_faces(source, q))
            .transpose()?
            .map(|f| f.into_iter().collect::<BTreeSet<_>>());
        let mut segments = contour.windows(2).map(|p| [p[0], p[1]]).collect::<Vec<_>>();
        if self.closed {
            segments.push([*contour.last().unwrap(), contour[0]]);
        }
        let mut splits = Splits::default();
        let mut mesh = source.clone();
        let mut pieces = BTreeMap::new();
        let mut budget = 4_000_000;
        let mut tests = 80_000_000usize;
        let mut cut_count = 0;
        for fid in source.face_ids() {
            let selected = targets.as_ref().is_none_or(|ids| ids.contains(&fid));
            let face = source.face(fid).unwrap();
            let corners = triangulate_polygon_indices(source, &face.verts, source.face_normal(fid));
            let mut list = Vec::new();
            for tri in corners {
                let ids = tri.map(|k| face.verts[k]);
                let loops = tri.map(|k| face.loops[k]);
                let mut piece = Piece { ids, loops, cuts: Vec::new() };
                let p = ids.map(|id| source.pos(id));
                if selected && let Some(view) = Projection::new(&projector, p) {
                    tests = tests
                        .checked_sub(segments.len())
                        .ok_or_else(|| ModelError::invalid("narrow the knife face selection or simplify the path"))?;
                    for &line in &segments {
                        let Some(span) = view.clip(line) else {
                            continue;
                        };
                        for cut in visible_intervals(&projector, &view, p, span, &mut budget)? {
                            if cut[0].iter().zip(cut[1]).all(|(a, b)| (a - b).abs() <= EPS) {
                                continue;
                            }
                            for site in cut {
                                splits.register(&mut mesh, ids, site);
                            }
                            piece.cuts.push(cut);
                            cut_count += 1;
                            if cut_count > 262_144 {
                                return Err(ModelError::invalid("too many projected knife segments"));
                            }
                        }
                    }
                }
                list.push(piece);
            }
            pieces.insert(fid, list);
        }

        let mut edges = BTreeSet::new();
        let mut inside = Vec::new();
        let mark_inside = self.tag_inside.is_some() || self.material_inside.is_some();
        let is_inside =
            |m: &BMesh, f: FaceId| projector.project(m.face_center(f)).is_some_and(|p| within(&contour, p.0));
        for (fid, pieces) in pieces {
            let tagged = mark_inside && targets.as_ref().is_none_or(|ids| ids.contains(&fid));
            if !pieces.iter().any(|p| p.split(&splits)) {
                if tagged && is_inside(&mesh, fid) {
                    inside.push(fid);
                }
                continue;
            }
            let old = source.face(fid).unwrap();
            let tags = source.tags_of_face(fid);
            mesh.remove_face(fid);
            for piece in pieces {
                for (verts, loops) in piece.polygons(&mut mesh, &splits, &mut edges)? {
                    let f = mesh.add_face(&verts, Some(&loops), old.material, old.smooth)?;
                    for tag in &tags {
                        mesh.tag_faces(tag, &[f]);
                    }
                    if tagged && is_inside(&mesh, f) {
                        inside.push(f);
                    }
                }
            }
            if mesh.vert_slots().saturating_sub(source.vert_slots()) > 500_000 {
                return Err(ModelError::invalid("knife exceeds the new vertex budget"));
            }
        }
        if edges.is_empty() {
            return Err(ModelError::selection("no projected cuts on the selected surface"));
        }
        splits.inherit(source, &mut mesh)?;
        for &(a, b) in splits.edges.keys() {
            if let Some(e) = mesh.edge_between(a, b)
                && mesh.edge_faces(e).is_empty()
            {
                mesh.remove_edge(e);
            }
        }
        let mut cut_edges = Vec::with_capacity(edges.len());
        for (a, b) in edges {
            let id = mesh.edge_between(a, b).ok_or_else(|| ModelError::topology("missing projected cut edge"))?;
            let edge = mesh.edge_mut(id).unwrap();
            edge.sharp |= self.sharp;
            edge.seam |= self.seam;
            cut_edges.push(id);
        }
        mesh.tag_edges(self.tag_edges.as_deref().unwrap_or("knife"), &cut_edges);
        if let Some(tag) = &self.tag_inside {
            mesh.tag_faces(tag, &inside);
        }
        if let Some(material) = self.material_inside {
            for &f in &inside {
                mesh.face_mut(f).unwrap().material = material;
            }
        }
        doc.part_or_default_mut(Some(&self.part))?.mesh = mesh;
        Ok((cut_edges.len(), inside.len()))
    }
}
