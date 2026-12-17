//! Editable planar pattern panels. A shared subdivision of the triangulated
//! outline gives corresponding seam samples independent of cut length. Store
//! the original 2D design so editing a hem never stretches an old simulation.
use crate::{
    BMesh, LoopData, ModelDocument, ModelError, Result, VertId,
    bmesh::triangulate_polygon_indices,
    surface_tools::{insert, v},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::{Quat, Vec2, Vec3};

fn one() -> f32 {
    1.
}
fn yes() -> bool {
    true
}
fn default_subdivisions() -> usize {
    8
}
fn xy([x, y]: [f32; 2]) -> Vec3 {
    Vec3::new(x, y, 0.)
}
fn perp(p: Vec3) -> Vec3 {
    Vec3::new(-p.y, p.x, 0.)
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    #[default]
    Wave,
    Knife,
    Box,
}
impl Profile {
    pub(crate) fn sample(self, t: f32) -> f32 {
        let f = t.rem_euclid(1.);
        match self {
            Self::Wave => (f * std::f32::consts::TAU).sin(),
            Self::Knife => {
                if f < 0.8 {
                    f * 2.5 - 1.
                } else {
                    1. - (f - 0.8) * 10.
                }
            }
            Self::Box => ((f * std::f32::consts::TAU).sin() * 3.).clamp(-1., 1.),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Pleats {
    pub pitch: f32,
    pub amplitude: f32,
    #[serde(default)]
    pub angle_deg: f32,
    #[serde(default)]
    pub profile: Profile,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Panel {
    pub name: String,
    /// Angle from the cutting table's X axis, before gather, folds and draping.
    #[serde(default)]
    pub fiber_deg: Option<f32>,
    pub outline: Vec<[f32; 2]>,
    #[serde(default)]
    pub allowance: f32,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub pleats: Option<Pleats>,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Seam {
    /// [panel name, outline edge index]. The first edge drives the second.
    pub a: (String, usize),
    pub b: (String, usize),
    #[serde(default = "one")]
    pub gather: f32,
    #[serde(default = "one")]
    pub tension: f32,
    #[serde(default = "yes")]
    pub reverse: bool,
    #[serde(default)]
    pub pitch: Option<f32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Pattern {
    pub name: String,
    pub panels: Vec<Panel>,
    #[serde(default)]
    pub seams: Vec<Seam>,
    #[serde(default = "default_subdivisions")]
    pub subdivisions: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Alter {
    pub part: String,
    pub panel: String,
    #[serde(default)]
    pub points: BTreeMap<String, [f32; 2]>,
    #[serde(default)]
    pub lengths: Vec<(usize, f32)>,
    #[serde(default)]
    pub allowance: Option<f32>,
    #[serde(default)]
    pub pleats: Option<Pleats>,
    #[serde(default)]
    pub seams: Option<Vec<Seam>>,
}
impl Alter {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut pattern =
            doc.designs.patterns.get(&self.part).ok_or_else(|| ModelError::not_found("unknown pattern"))?.clone();
        let panel = pattern
            .panels
            .iter_mut()
            .find(|p| p.name == self.panel)
            .ok_or_else(|| ModelError::not_found("unknown panel"))?;
        for (key, &p) in &self.points {
            let idx = key
                .parse::<usize>()
                .map_err(|_| ModelError::invalid("pattern point key must be a nonnegative index"))?;
            *panel.outline.get_mut(idx).ok_or_else(|| ModelError::invalid("invalid pattern point"))? = p;
        }
        for &(i, length) in &self.lengths {
            let mut pts = panel.outline.iter().copied().map(xy).collect::<Vec<_>>();
            resize(&mut pts, i, length)?;
            panel.outline = pts.iter().map(|p| [p.x, p.y]).collect();
        }
        if let Some(a) = self.allowance {
            panel.allowance = a;
        }
        if let Some(p) = &self.pleats {
            panel.pleats = Some(p.clone());
        }
        if let Some(s) = &self.seams {
            pattern.seams = s.clone();
        }
        let mut staged = doc.clone();
        let mesh = pattern.generate()?;
        let source = staged.part_or_default_mut(Some(&self.part))?;
        if !source.modifiers.is_empty()
            || !source.mesh.morphs.is_empty()
            || source.mesh.vert_ids().any(|id| !source.mesh.vert(id).unwrap().weights.is_empty())
        {
            return Err(ModelError::topology("edit the pattern before modifiers, binding and morphs"));
        }
        source.mesh = mesh;
        staged.designs.patterns.insert(self.part.clone(), pattern);
        let rebuilt = crate::trim::rebuild(&mut staged, &self.part)?;
        *doc = staged;
        Ok(1 + rebuilt)
    }
}

fn edge(points: &[Vec3], i: usize) -> Result<(Vec3, Vec3)> {
    if i >= points.len() {
        return Err(ModelError::invalid("outline edge out of range"));
    }
    let a = points[i];
    let d = points[(i + 1) % points.len()] - a;
    if d.length() < 1e-6 || !d.length().is_finite() {
        return Err(ModelError::invalid("zero or invalid edge"));
    }
    Ok((a, d))
}
fn resize(points: &mut [Vec3], i: usize, length: f32) -> Result<()> {
    if !length.is_finite() || length <= 0. {
        return Err(ModelError::invalid("positive edge length required"));
    }
    let (a, d) = edge(points, i)?;
    let dir = d.normalize();
    let ratio = length / d.length();
    for p in points {
        *p += dir * ((ratio - 1.) * (*p - a).dot(dir));
    }
    Ok(())
}
pub(crate) fn check_polygon(points: &[Vec3]) -> Result<f32> {
    let mut area = 0.;
    let n = points.len();
    for i in 0..n {
        let (a, u) = edge(points, i)?;
        area += a.cross(u).z;
        for j in i + 1..n {
            if j == i + 1 || i == 0 && j == n - 1 {
                continue;
            }
            let (b, v) = edge(points, j)?;
            let det = u.cross(v).z;
            let w = b - a;
            let crossing = if det.abs() > 1e-10 {
                (0.0..=1.).contains(&(w.cross(v).z / det)) && (0.0..=1.).contains(&(w.cross(u).z / det))
            } else {
                let (x, y) = (w.dot(u), (w + v).dot(u));
                w.cross(u).z.abs() < 1e-9 && x.min(y) <= u.dot(u) && x.max(y) >= 0.
            };
            if crossing {
                return Err(ModelError::topology("self-intersecting pattern outline or allowance"));
            }
        }
    }
    if area.abs() < 1e-9 {
        return Err(ModelError::topology("empty pattern area"));
    }
    Ok(area.signum())
}
fn allowance(points: &[Vec3], amount: f32, sign: f32) -> Result<Vec<Vec3>> {
    if amount == 0. {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for (i, &p) in points.iter().enumerate() {
        let a = edge(points, (i + points.len() - 1) % points.len())?.1.normalize();
        let b = edge(points, i)?.1.normalize();
        let n = perp(a + b) * (-sign);
        let denom = 1. + a.dot(b);
        if denom < 0.01 {
            return Err(ModelError::topology("allowance at a reversing corner"));
        }
        result.push(p + n * (amount / denom));
    }
    if check_polygon(&result)? != sign {
        return Err(ModelError::topology("inverted allowance"));
    }
    Ok(result)
}

struct Gather {
    edge: usize,
    ratio: f32,
    cycles: usize,
}
fn tag((panel, edge): &(String, usize)) -> String {
    format!("{panel}.{edge}")
}
fn corner(name: &str, i: usize) -> String {
    format!("{name}.corner{i}")
}

/// Follow tagged edges, rather than relying on allocation order, which can
/// change after compaction and triangulation.
pub(crate) fn chain(m: &BMesh, tag: &str, closed: bool) -> Result<Vec<VertId>> {
    let ids = m
        .vert_tags
        .get(tag)
        .filter(|s| s.len() >= 2)
        .ok_or_else(|| ModelError::selection(format!("unknown or short edge '{tag}'")))?;
    let mut endpoints = Vec::new();
    let adjacent = |id| m.vert_neighbors(id).into_iter().filter(|v| ids.contains(v)).collect::<Vec<_>>();
    for &i in ids {
        match adjacent(i).len() {
            1 => endpoints.push(i),
            2 => {}
            _ => return Err(ModelError::selection("branched or disconnected edge tag")),
        }
    }
    if closed && !endpoints.is_empty() || !closed && endpoints.len() != 2 {
        return Err(ModelError::selection("edge closure mismatch"));
    }
    let mut first = endpoints.first().copied().unwrap_or(*ids.first().unwrap());
    if let Some((p, i)) = tag.rsplit_once('.')
        && let Ok(i) = i.parse::<usize>()
        && let Some(&v) = m.vert_tags.get(&corner(p, i)).and_then(|s| s.first())
        && endpoints.contains(&v)
    {
        first = v;
    }
    let mut out = vec![first];
    let mut prev = None;
    while out.len() < ids.len() {
        let current = *out.last().unwrap();
        let next = adjacent(current)
            .into_iter()
            .find(|&v| Some(v) != prev && v != first)
            .ok_or_else(|| ModelError::selection("disconnected edge tag"))?;
        prev = Some(current);
        out.push(next);
    }
    Ok(out)
}

impl Pattern {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mesh = self.generate()?;
        let count = insert(doc, &self.name, mesh)?;
        doc.designs.patterns.insert(self.name.clone(), self.clone());
        Ok(count)
    }
    pub(crate) fn stitches(&self, m: &BMesh) -> Result<Vec<(VertId, VertId, f32)>> {
        let mut out = Vec::new();
        for s in &self.seams {
            let a = chain(m, &tag(&s.a), false)?;
            let mut b = chain(m, &tag(&s.b), false)?;
            if a.len() != b.len() {
                return Err(ModelError::topology("pattern seam no longer matches the original topology"));
            }
            if s.reverse {
                b.reverse();
            }
            out.extend(a.into_iter().zip(b).map(|(i, j)| (i, j, s.tension)));
        }
        Ok(out)
    }
    fn generate(&self) -> Result<BMesh> {
        if self.panels.is_empty()
            || self.panels.len() > 128
            || !(1..=256).contains(&self.subdivisions)
            || self.seams.len() > 512
        {
            return Err(ModelError::invalid("pattern requires 1..128 panels, 1..256 subdivisions, <=512 seams"));
        }
        let mut outlines = BTreeMap::new();
        let mut gather = BTreeMap::new();
        for p in &self.panels {
            if p.name.trim().is_empty()
                || outlines.contains_key(&p.name)
                || !(3..=512).contains(&p.outline.len())
                || p.allowance < 0.
                || !p.allowance.is_finite()
                || p.pleats.as_ref().is_some_and(|s| !s.pitch.is_finite() || s.pitch <= 0. || !s.amplitude.is_finite())
            {
                return Err(ModelError::invalid("invalid panel, allowance or pleat parameters"));
            }
            outlines.insert(p.name.clone(), p.outline.iter().copied().map(xy).collect::<Vec<_>>());
        }
        let mut n = self.subdivisions;
        for seam in &self.seams {
            let ((a, i), (b, j)) = (&seam.a, &seam.b);
            if seam.a == seam.b
                || !(1.0..=10.).contains(&seam.gather)
                || !(0.0..=1.).contains(&seam.tension)
                || seam.pitch.is_some_and(|v| v <= 0. || !v.is_finite())
            {
                return Err(ModelError::invalid("invalid seam, gather ratio or tension"));
            }
            let len =
                edge(outlines.get(a).ok_or_else(|| ModelError::not_found("missing master panel"))?, *i)?.1.length();
            let follower = outlines.get_mut(b).ok_or_else(|| ModelError::not_found("missing sewn panel"))?;
            resize(follower, *j, len)?;
            if seam.gather > 1. {
                let cycles = seam.pitch.map_or(4, |p| (len / p).round().max(1.) as usize);
                n = n.max(cycles.saturating_mul(8));
                if gather.insert(b.clone(), Gather { edge: *j, ratio: seam.gather, cycles }).is_some() {
                    return Err(ModelError::invalid("one gathered axis per panel"));
                }
            }
        }
        for seam in &self.seams {
            let len = |e: &(String, usize)| edge(&outlines[&e.0], e.1).map(|x| x.1.length());
            if (len(&seam.a)? - len(&seam.b)?).abs() > 1e-5 {
                return Err(ModelError::topology("incompatible seam dimensions, order masters before followers"));
            }
        }
        for panel in &self.panels {
            if let Some(pleat) = &panel.pleats {
                let angle = pleat.angle_deg.to_radians();
                let d = Vec3::new(angle.cos(), angle.sin(), 0.);
                let mut span = (f32::MAX, f32::MIN);
                for p in &outlines[&panel.name] {
                    span = (span.0.min(p.dot(d)), span.1.max(p.dot(d)));
                }
                n = n.max(((span.1 - span.0) / pleat.pitch * 8.).ceil() as usize);
            }
        }
        let edges = self.panels.iter().map(|p| p.outline.len()).sum::<usize>();
        if n > 256 || edges * (n + 1) * (n + 1) > 1_000_000 {
            return Err(ModelError::invalid("pattern too dense, reduce subdivisions or increase fold pitch"));
        }
        let mut mesh = BMesh::new();
        let cols = (self.panels.len() as f32).sqrt().ceil() as usize;
        for (i, panel) in self.panels.iter().enumerate() {
            let part = panel.generate(&outlines[&panel.name], gather.get(&panel.name), n, i, cols)?;
            mesh.append(&part, 0);
        }
        self.stitches(&mesh)?;
        Ok(mesh)
    }
}

impl Panel {
    fn generate(&self, pts: &[Vec3], gather: Option<&Gather>, n: usize, index: usize, cols: usize) -> Result<BMesh> {
        let sign = check_polygon(pts)?;
        let outer = allowance(pts, self.allowance, sign)?;
        let mut mesh = BMesh::new();
        let corners = pts.iter().map(|&p| mesh.add_vert(p)).collect::<Vec<_>>();
        let triangles = triangulate_polygon_indices(&mesh, &corners, Vec3::FORWARD * sign);
        let mut edges = BTreeMap::new();
        for [a, b, c] in triangles {
            if (pts[b] - pts[a]).cross(pts[c] - pts[a]).z * sign <= 1e-12 {
                return Err(ModelError::topology("degenerate panel triangulation, remove redundant corners"));
            }
            // Intern boundary samples across adjacent triangles. Intermediate
            // vertices of an internal diagonal must be shared, too.
            let mut rows: Vec<Vec<VertId>> = Vec::new();
            for j in 0..=n {
                let mut row = Vec::new();
                for i in 0..=n - j {
                    let mix = [(a, n - i - j), (b, i), (c, j)];
                    let p = (pts[a] * (n - i - j) as f32 + pts[b] * i as f32 + pts[c] * j as f32) / n as f32;
                    let id = if let Some(&(k, _)) = mix.iter().find(|(_, w)| *w == n) {
                        corners[k]
                    } else if let Some(k) = mix.iter().position(|&(_, w)| w == 0) {
                        let (x, s) = mix[(k + 1) % 3];
                        let (y, t) = mix[(k + 2) % 3];
                        let key = if x < y { (x, y, t) } else { (y, x, s) };
                        *edges.entry(key).or_insert_with(|| mesh.add_vert(p))
                    } else {
                        mesh.add_vert(p)
                    };
                    row.push(id);
                }
                if let Some(prev) = rows.last() {
                    for i in 0..row.len() {
                        mesh.add_face(&[prev[i], prev[i + 1], row[i]], None, self.material, true)?;
                        if i + 1 < row.len() {
                            mesh.add_face(&[prev[i + 1], row[i + 1], row[i]], None, self.material, true)?;
                        }
                    }
                }
                rows.push(row);
            }
        }
        let outside = outer.iter().map(|&p| mesh.add_vert(p)).collect::<Vec<_>>();
        let mut stitches = BTreeSet::new();
        for i in 0..pts.len() {
            let j = (i + 1) % pts.len();
            let mut line = vec![corners[i]];
            for k in 1..n {
                let key = if i < j { (i, j, k) } else { (j, i, n - k) };
                line.push(*edges.get(&key).ok_or_else(|| ModelError::topology("missing boundary edge"))?);
            }
            line.push(corners[j]);
            let label = tag(&(self.name.clone(), i));
            mesh.tag_verts(&label, &line);
            mesh.tag_verts(&corner(&self.name, i), &[corners[i]]);
            stitches.extend(line.iter().copied());
            for pair in line.windows(2) {
                let id =
                    mesh.edge_between(pair[0], pair[1]).ok_or_else(|| ModelError::topology("missing stitch edge"))?;
                mesh.tag_edges(&label, &[id]);
                let faces = mesh.edge_faces(id).to_vec();
                mesh.tag_faces(&label, &faces);
            }
            if !outside.is_empty() {
                let mut border = vec![outside[i]];
                for k in 1..n {
                    border.push(mesh.add_vert(outer[i].lerp(outer[j], k as f32 / n as f32)));
                }
                border.push(outside[j]);
                for k in 0..n {
                    let id =
                        mesh.add_face(&[line[k + 1], line[k], border[k], border[k + 1]], None, self.material, true)?;
                    mesh.tag_faces("allowance", &[id]);
                    mesh.tag_faces(&label, &[id]);
                }
                mesh.tag_verts(&format!("{label}.cut"), &border);
            }
        }
        mesh.tag_verts("seams", &stitches.into_iter().collect::<Vec<_>>());
        let all = mesh.face_ids().collect::<Vec<_>>();
        mesh.tag_faces(&self.name, &all);
        let ids = mesh.vert_ids().collect::<Vec<_>>();
        mesh.tag_verts(&self.name, &ids);
        let rot = Quat::euler(v(self.rotation_deg));
        let transform = |p| v(self.position) + rot.rotate(p);
        let mut cut = Vec::with_capacity(ids.len());
        let mut bounds = zengine_math::Aabb::default();
        for id in ids {
            let mut p = mesh.pos(id);
            let mut flat = p;
            if let Some(g) = gather {
                let (a, d) = edge(pts, g.edge)?;
                let s = (p - a).dot(d) / d.dot(d);
                let pitch = d.length() / g.cycles as f32;
                // The four straight sides of a triangular fold have total
                // arc length pitch * ratio; the 2D chart stores the cut width.
                flat += d * (s * (g.ratio - 1.));
                let wave = 1. - 4. * ((s * g.cycles as f32 + 0.25).rem_euclid(1.) - 0.5).abs();
                p.z += wave * pitch * 0.25 * (g.ratio * g.ratio - 1.).sqrt();
            }
            if let Some(pleat) = &self.pleats {
                let (s, c) = pleat.angle_deg.to_radians().sin_cos();
                p.z += pleat.amplitude * pleat.profile.sample((p.x * c + p.y * s) / pleat.pitch);
            }
            bounds.encapsulate_point(flat);
            cut.push(flat);
            mesh.vert_mut(id).unwrap().pos = transform(p);
        }
        let dims = bounds.max - bounds.min;
        let scale = 0.94 / dims.x.max(dims.y);
        if self.fiber_deg.is_some_and(|x| !x.is_finite()) {
            return Err(ModelError::invalid("invalid grain angle"));
        }
        for id in all {
            if sign > 0. {
                mesh.flip_face(id);
            }
            let f = mesh.face_mut(id).unwrap();
            for (slot, &vid) in f.loops.iter_mut().zip(&f.verts) {
                let p = (cut[vid.0 as usize] - bounds.min) * scale;
                *slot = LoopData {
                    uv: Vec2::new(
                        (0.03 + p.x + (index % cols) as f32) / cols as f32,
                        (0.97 - p.y + (index / cols) as f32) / cols as f32,
                    ),
                    uv1: self
                        .fiber_deg
                        .map_or_else(Vec2::default, |angle| crate::fiber::rotate(Vec2::new(p.x, p.y), angle)),
                };
            }
            if mesh.face_area(id) <= 1e-12 || !mesh.face_area(id).is_finite() {
                return Err(ModelError::topology("invalid panel area"));
            }
        }
        Ok(mesh)
    }
}
