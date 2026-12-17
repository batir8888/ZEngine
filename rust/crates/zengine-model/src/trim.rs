//! Arc-length garment details. A closed rail has an integer number of repeats
//! and one shared column of vertices at its UV cut.
use crate::{
    BMesh, LoopData, ModelDocument, ModelError, Result, VertId,
    bmesh_bvh::TriBvh,
    garment::{self, Profile},
    primitives::{CapMode, cap_ring},
    surface_tools::{grid, insert, resample, v},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;
use zengine_math::{Quat, Vec2, Vec3};

fn axis() -> [f32; 3] {
    [0., 0., -1.]
}
fn divisions() -> usize {
    8
}
fn one() -> f32 {
    1.
}
fn pitch() -> f32 {
    0.03
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Trim {
    pub name: String,
    #[serde(default)]
    pub path: Vec<[f32; 3]>,
    #[serde(default)]
    pub edge: Option<(String, String)>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default = "axis")]
    pub normal: [f32; 3],
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub gap: f32,
    /// Existing cords to cross over. The surface normal defines "above".
    #[serde(default)]
    pub over: Vec<String>,
    #[serde(default)]
    pub material: u16,
    #[serde(default = "pitch")]
    pub pitch: f32,
    #[serde(default = "divisions")]
    pub segments: usize,
    #[serde(default)]
    pub transfer: bool,
    #[serde(flatten)]
    pub style: Style,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Style {
    Embroidery {
        radius: f32,
        /// One repeat, [length / pitch, lateral distance in metres].
        #[serde(default)]
        motif: Vec<[f32; 2]>,
    },
    Ruffle {
        width: f32,
        amplitude: f32,
        #[serde(default = "one")]
        gather: f32,
        #[serde(default)]
        profile: Profile,
        /// Positive relative frequencies from root to tip.
        #[serde(default)]
        density: Vec<f32>,
    },
    Lace {
        width: f32,
        /// '#' is solid. Rows start at the attached edge.
        #[serde(default)]
        pattern: Vec<String>,
        #[serde(default)]
        scallop: f32,
    },
    Cord {
        radius: f32,
        #[serde(default = "one")]
        flatness: f32,
        #[serde(default)]
        section: Vec<[f32; 2]>,
        #[serde(default)]
        turns: f32,
    },
    Braid {
        radius: f32,
        width: f32,
        /// One value per crossing, naming the strand that passes above.
        #[serde(default)]
        order: Vec<usize>,
    },
}

#[derive(Clone, Copy)]
struct Sample {
    p: Vec3,
    side: Vec3,
    n: Vec3,
}
struct Rail {
    points: Vec<Vec3>,
    distances: Vec<f32>,
    length: f32,
    axis: Vec3,
    closed: bool,
    surface: Option<TriBvh>,
    gap: f32,
}
impl Rail {
    fn new(doc: &ModelDocument, op: &Trim) -> Result<Self> {
        let surface = op
            .surface
            .as_deref()
            .map(|name| {
                let tree = TriBvh::build(&doc.world_mesh(doc.part_or_default(Some(name))?, true));
                if tree.is_empty() {
                    return Err(ModelError::selection("empty projection target"));
                }
                Ok(tree)
            })
            .transpose()?;
        let mut points = if let Some((part, tag)) = &op.edge {
            if !op.path.is_empty() {
                return Err(ModelError::invalid("use edge or path"));
            }
            let world = doc.world_mesh(doc.part_or_default(Some(part))?, true);
            garment::chain(&world, tag, op.closed)?.iter().map(|&i| world.pos(i)).collect()
        } else {
            op.path.iter().copied().map(v).collect::<Vec<_>>()
        };
        if points.len() < 2 + usize::from(op.closed)
            || points.len() > 16384
            || !op.gap.is_finite()
            || !(3..=128).contains(&op.segments)
            || op.pitch < 1e-6
            || !op.pitch.is_finite()
        {
            return Err(ModelError::invalid("invalid rail, pitch, gap or segment count"));
        }
        if op.closed {
            points.push(points[0]);
        }
        if let Some(tree) = &surface {
            // Trace before measuring arc length. Projecting two endpoints
            // alone would underestimate distance over a curved garment.
            let mut projected = Vec::new();
            for pair in points.windows(2) {
                let steps = (((pair[1] - pair[0]).length() / op.pitch * 4.).ceil() as usize).clamp(1, 1024);
                if projected.len() + steps > 100_000 {
                    return Err(ModelError::invalid("projection rail too long"));
                }
                for j in 0..steps {
                    projected.push(pair[0].lerp(pair[1], j as f32 / steps as f32));
                }
            }
            projected.push(*points.last().unwrap());
            points.clear();
            for p in projected {
                let h = tree.closest_point(p).ok_or_else(|| ModelError::selection("rail misses target"))?;
                if points.last().is_none_or(|&q| (h.position - q).length() > 1e-7) {
                    points.push(h.position);
                }
            }
        }
        let mut distances = vec![0.];
        let mut length = 0.;
        for ab in points.windows(2) {
            let d = (ab[1] - ab[0]).length();
            if !d.is_finite() || d < 1e-7 {
                return Err(ModelError::invalid("repeated or invalid rail positions"));
            }
            length += d;
            distances.push(length);
        }
        let axis = v(op.normal).normalize();
        if axis == Vec3::ZERO || !length.is_finite() || length < 1e-6 || length / op.pitch > 4096. {
            return Err(ModelError::invalid("use a nonzero normal and a rail of at most 4096 repeats"));
        }
        Ok(Self { points, distances, length, axis, closed: op.closed, surface, gap: op.gap })
    }
    fn position(&self, s: f32) -> Vec3 {
        let s = if self.closed { s.rem_euclid(self.length) } else { s.clamp(0., self.length) };
        let j = self.distances.partition_point(|&d| d < s).clamp(1, self.distances.len() - 1);
        let t = (s - self.distances[j - 1]) / (self.distances[j] - self.distances[j - 1]);
        self.points[j - 1].lerp(self.points[j], t)
    }
    fn sample(&self, s: f32) -> Sample {
        let eps = self.length * 0.0001;
        let t = (self.position(s + eps) - self.position(s - eps)).normalize();
        let p = self.position(s);
        let (p, axis) =
            self.surface.as_ref().and_then(|b| b.closest_point(p)).map_or((p, self.axis), |h| (h.position, h.normal));
        let side = axis.cross(t).normalize();
        let side = if side == Vec3::ZERO {
            t.cross(if t.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP }).normalize()
        } else {
            side
        };
        let n = t.cross(side).normalize();
        Sample { p: p + axis * self.gap, side, n }
    }
    fn offset(&self, s: f32, offset: f32, lift: f32) -> Sample {
        let mut f = self.sample(s);
        f.p += f.side * offset;
        if let Some(tree) = &self.surface
            && let Some(h) = tree.closest_point(f.p)
        {
            f.n = h.normal;
            f.p = h.position + h.normal * (self.gap + lift);
        } else {
            f.p += f.n * lift;
        }
        f
    }
}

fn tube(path: &[Sample], section: &[[f32; 2]], closed: bool, turns: f32) -> Result<BMesh> {
    let n = section.len();
    let m = path.len();
    if !(3..=128).contains(&n)
        || m < 2 + usize::from(closed)
        || n * m > 500_000
        || !turns.is_finite()
        || closed && turns.fract().abs() > 1e-6
    {
        return Err(ModelError::invalid("invalid tube profile, resolution or non-integer turns on a closed path"));
    }
    let intervals = m - usize::from(!closed);
    let tangent = |j: usize| {
        let prev = if j == 0 { if closed { m - 1 } else { 0 } } else { j - 1 };
        let next = if j + 1 == m { if closed { 0 } else { j } } else { j + 1 };
        (path[next].p - path[prev].p).normalize()
    };
    let mut mesh = BMesh::new();
    for (j, p) in path.iter().enumerate() {
        let t = tangent(j);
        let mut width = p.n.cross(t).normalize();
        if width == Vec3::ZERO {
            width = (p.side - t * p.side.dot(t)).normalize();
        }
        if width == Vec3::ZERO || t == Vec3::ZERO {
            return Err(ModelError::invalid("tube path reverses or collapses"));
        }
        width = Quat::angle_axis(360. * turns * j as f32 / intervals as f32, t).rotate(width);
        let height = t.cross(width);
        for &[x, y] in section {
            mesh.add_vert(p.p + width * x + height * y);
        }
    }
    let id = |i: usize, j: usize| VertId(((j % m) * n + i % n) as u32);
    let uv = |x: usize, y: usize| LoopData {
        uv: Vec2::new(0.01 + 0.98 * x as f32 / n as f32, 0.01 + 0.80 * y as f32 / intervals as f32),
        ..Default::default()
    };
    for j in 0..intervals {
        for i in 0..n {
            mesh.add_face(
                &[id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1)],
                Some(&[uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1)]),
                0,
                true,
            )?;
        }
        let seam = mesh.edge_between(id(0, j), id(0, j + 1)).unwrap();
        mesh.edge_mut(seam).unwrap().seam = true;
    }
    for (j, tag) in [(0, "start"), (m - 1, "end")] {
        let ring = (0..n).map(|i| id(i, j)).collect::<Vec<_>>();
        mesh.tag_verts(tag, &ring);
        if !closed {
            let faces =
                cap_ring(&mut mesh, &ring, CapMode::Fan, tangent(j) * (if j == 0 { -1. } else { 1. }), path[j].p)?;
            let bound = section.iter().map(|&[a, b]| a.hypot(b)).fold(0., f32::max);
            for f in faces {
                for l in &mut mesh.face_mut(f).unwrap().loops {
                    l.uv = (l.uv - Vec2::new(0.5, 0.5)) * (0.075 / bound)
                        + Vec2::new(if j == 0 { 0.25 } else { 0.75 }, 0.90);
                }
            }
        }
    }
    if closed {
        for i in 0..n {
            let e = mesh.edge_between(id(i, 0), id(i + 1, 0)).unwrap();
            mesh.edge_mut(e).unwrap().seam = true;
        }
    }
    Ok(mesh)
}
fn circle(n: usize, radius: f32, flatness: f32) -> Result<Vec<[f32; 2]>> {
    if !radius.is_finite() || radius <= 0. || !flatness.is_finite() || flatness <= 0. {
        return Err(ModelError::invalid("positive width and radius required"));
    }
    Ok((0..n)
        .map(|i| {
            let a = TAU * i as f32 / n as f32;
            [a.cos() * radius, a.sin() * radius * flatness]
        })
        .collect())
}
fn put(mesh: &mut BMesh, mut piece: BMesh, id: usize, count: usize, material: u16) {
    let faces = piece.face_ids().collect::<Vec<_>>();
    piece.tag_faces(&format!("thread_{id}"), &faces);
    for f in faces {
        let face = piece.face_mut(f).unwrap();
        face.material = material;
        for l in &mut face.loops {
            l.uv.y = (l.uv.y + id as f32) / count as f32;
        }
    }
    mesh.append(&piece, 0);
}

impl Trim {
    fn generate(&self, doc: &ModelDocument) -> Result<(BMesh, usize)> {
        if !self.over.is_empty() && (!matches!(self.style, Style::Cord { .. }) || self.over.len() > 64) {
            return Err(ModelError::invalid("use over on a cord, with at most 64 earlier parts"));
        }
        let rail = Rail::new(doc, self)?;
        let repeats = (rail.length / self.pitch).round().max(1.) as usize;
        let mut mesh = BMesh::new();
        let intervals = |k: usize| k + usize::from(!self.closed);
        match &self.style {
            Style::Embroidery { radius, motif } => {
                let default = [[0.05, 0.], [0.95, 0.]];
                let pattern = if motif.is_empty() { &default[..] } else { motif.as_slice() };
                let (count, step) = if self.closed {
                    (repeats, rail.length / repeats as f32)
                } else {
                    ((rail.length / self.pitch).floor().max(1.) as usize, self.pitch.min(rail.length))
                };
                if pattern.len() < 2
                    || pattern.iter().any(|&[u, v]| !(0.0..=1.).contains(&u) || !v.is_finite())
                    || pattern.len().saturating_mul(count * self.segments) > 120_000
                {
                    return Err(ModelError::invalid("invalid motif or too many embroidery samples"));
                }
                let section = circle(self.segments, *radius, 1.)?;
                let start = (rail.length - count as f32 * step) * 0.5;
                for i in 0..count {
                    let mut path = Vec::new();
                    for pair in pattern.windows(2) {
                        for k in 0..4 {
                            let t = k as f32 / 4.;
                            let [u, x] = pair[0];
                            let [v, y] = pair[1];
                            let s = start + step * (i as f32 + u + (v - u) * t);
                            path.push(rail.offset(s, x + (y - x) * t, *radius));
                        }
                    }
                    let [u, x] = *pattern.last().unwrap();
                    path.push(rail.offset(start + step * (i as f32 + u), x, *radius));
                    put(&mut mesh, tube(&path, &section, false, 0.)?, i, count, self.material);
                }
                self.transfer_to(doc, &mut mesh)?;
                return Ok((mesh, count));
            }
            Style::Ruffle { width, amplitude, gather, profile, density } => {
                if *width <= 0.
                    || !width.is_finite()
                    || !amplitude.is_finite()
                    || !(0.1..=16.).contains(gather)
                    || density.iter().any(|d| !(0.05..=20.).contains(d))
                    || density.len() > 4096
                {
                    return Err(ModelError::invalid("invalid ruffle profile or density"));
                }
                let cycles = (repeats as f32 * gather).round().max(1.) as usize;
                let n = (cycles * self.segments.max(6)).max(rail.points.len() - 1);
                if n > 4096 {
                    return Err(ModelError::invalid("ruffle exceeds 4096 columns"));
                }
                let mut phase = vec![0.];
                for i in 0..n {
                    let s = (i as f32 + 0.5) / n as f32 * density.len().saturating_sub(1) as f32;
                    let a = density.get(s as usize).copied().unwrap_or(1.);
                    let b = density.get(s as usize + 1).copied().unwrap_or(a);
                    phase.push(phase[i] + a + (b - a) * s.fract());
                }
                let samples = (0..=n).map(|i| rail.sample(rail.length * i as f32 / n as f32)).collect::<Vec<_>>();
                mesh = grid([n, 6], self.closed, self.material, |u, t| {
                    let i = (u * n as f32).round() as usize;
                    let f = samples[i];
                    f.p + f.side * (*width * t)
                        + f.n * (*amplitude * profile.sample(phase[i] / phase[n] * cycles as f32) * t * t)
                })?;
                let attach = mesh.vert_tags["start"].clone();
                mesh.tag_verts("attachment", &attach.into_iter().collect::<Vec<_>>());
                self.transfer_to(doc, &mut mesh)?;
                return Ok((mesh, cycles));
            }
            Style::Lace { width, pattern, scallop } => {
                let default =
                    ["######".to_string(), "##..##".into(), "#....#".into(), "##..##".into(), "######".into()];
                let rows = if pattern.is_empty() { &default[..] } else { pattern.as_slice() };
                let cols = rows[0].len();
                if !width.is_finite()
                    || *width <= 0.
                    || !scallop.is_finite()
                    || *scallop < 0.
                    || !(3..=128).contains(&cols)
                    || rows.len() < 3
                    || rows.len() > 128
                    || rows.iter().any(|r| r.len() != cols || !r.bytes().all(|c| matches!(c, b'#' | b'.')))
                    || rows[0].contains('.')
                    || !rows.iter().any(|r| r.contains('.'))
                {
                    return Err(ModelError::invalid(
                        "use rectangular lace rows of # and . with a solid attachment row and holes",
                    ));
                }
                let (u, v) = (cols * repeats, rows.len());
                mesh = grid([u, v], self.closed, self.material, |x, y| {
                    let f = rail.sample(rail.length * x);
                    let wave = 0.5 - 0.5 * (TAU * x * repeats as f32).cos();
                    f.p + f.side * (width * y + scallop * y * y * wave)
                })?;
                let mut rim = BTreeSet::new();
                for f in mesh.face_ids().collect::<Vec<_>>() {
                    let i = f.0 as usize;
                    if rows[i / u].as_bytes()[i % cols] == b'.' {
                        rim.extend(mesh.face(f).unwrap().verts.iter().copied());
                        mesh.remove_face(f);
                    }
                }
                mesh.cleanup_loose();
                mesh.tag_verts("eyelets", &rim.into_iter().filter(|&v| mesh.vert(v).is_some()).collect::<Vec<_>>());
                mesh.compact();
            }
            Style::Cord { radius, flatness, section, turns } => {
                if *radius <= 0. || !radius.is_finite() || *flatness <= 0. || !flatness.is_finite() {
                    return Err(ModelError::invalid("invalid cord radius or flatness"));
                }
                let profile = if section.is_empty() {
                    circle(self.segments, *radius, *flatness)?
                } else {
                    if section.len() < 3 || section.len() > 128 {
                        return Err(ModelError::invalid("use 3..128 cord profile points"));
                    }
                    section.iter().map(|[a, b]| [a * radius, b * radius * flatness]).collect()
                };
                let mut n = (rail.points.len() - 1).max(repeats * 4).max(4);
                let lift = profile.iter().map(|[x, y]| x.hypot(*y)).fold(0., f32::max);
                if !self.over.is_empty() {
                    n = n.max((2. * rail.length / lift).ceil() as usize);
                    if n >= 500_000 / profile.len() {
                        return Err(ModelError::invalid("crossing requires too many cord samples"));
                    }
                }
                let mut path = (0..intervals(n))
                    .map(|i| rail.offset(rail.length * i as f32 / n as f32, 0., lift))
                    .collect::<Vec<_>>();
                if !self.over.is_empty() {
                    self.crossings(doc, &mut path, lift, rail.length / n as f32)?;
                }
                put(&mut mesh, tube(&path, &profile, self.closed, *turns)?, 0, 1, self.material);
            }
            Style::Braid { radius, width, order } => {
                if !width.is_finite()
                    || *width < 4. * radius
                    || !order.len().is_multiple_of(2)
                    || order.iter().any(|&s| s >= 3)
                {
                    return Err(ModelError::invalid(
                        "braid width >= four radii, even crossing order with strand IDs 0..2",
                    ));
                }
                let section = circle(self.segments, *radius, 1.)?;
                let count = repeats * 6;
                let steps = 6;
                if count * steps * self.segments > 160_000
                    || (!order.is_empty() && self.closed && !count.is_multiple_of(order.len()))
                {
                    return Err(ModelError::invalid("oversized or nonperiodic braid"));
                }
                let mut strands = [Vec::new(), Vec::new(), Vec::new()];
                let mut slots = [0, 1, 2];
                for i in 0..count {
                    let a = i % 2;
                    let b = a + 1;
                    let top = if order.is_empty() { slots[if a == 0 { a } else { b }] } else { order[i % order.len()] };
                    if ![slots[a], slots[b]].contains(&top) {
                        return Err(ModelError::invalid("over strand must take part in the crossing"));
                    }
                    for k in 0..steps {
                        let t = k as f32 / steps as f32;
                        let s = rail.length * (i as f32 + t) / count as f32;
                        for (slot, &strand) in slots.iter().enumerate() {
                            let d = if slot == a {
                                1.
                            } else if slot == b {
                                -1.
                            } else {
                                0.
                            };
                            let x = slot as f32 - 1. + d * (0.5 - 0.5 * (std::f32::consts::PI * t).cos());
                            let lift = if d == 0. {
                                0.
                            } else if top == strand {
                                1.
                            } else {
                                -1.
                            };
                            let z = radius * (2.2 + 1.15 * lift * (std::f32::consts::PI * t).sin());
                            strands[strand].push(rail.offset(s, x * width * 0.5, z));
                        }
                    }
                    slots.swap(a, b);
                }
                for (i, p) in strands.iter_mut().enumerate() {
                    if !self.closed {
                        p.push(rail.offset(rail.length, (i as f32 - 1.) * width * 0.5, radius * 2.2));
                    }
                    put(&mut mesh, tube(p, &section, self.closed, 0.)?, i, 3, self.material);
                }
            }
        }
        self.transfer_to(doc, &mut mesh)?;
        Ok((mesh, repeats))
    }
    fn crossings(&self, doc: &ModelDocument, path: &mut [Sample], radius: f32, spacing: f32) -> Result<()> {
        let mut heights = vec![0.0f32; path.len()];
        for name in &self.over {
            let lower = doc.part_or_default(Some(name))?;
            let mesh = doc.world_mesh(lower, true);
            let tree = TriBvh::build(&mesh);
            if tree.is_empty() {
                return Err(ModelError::selection("empty crossing partner"));
            }
            let bounds = tree.bounds();
            for (p, h) in path.iter().zip(&mut heights) {
                // Probe the complete footprint, not just its centre line.
                let start = (bounds.center() - p.p).dot(p.n) + bounds.extents().length() + radius;
                if start < -radius {
                    continue;
                }
                for side in [-1., -0.5, 0., 0.5, 1.] {
                    let from = p.p + p.n * start + p.side * (side * radius);
                    if let Some(hit) = tree.raycast(from, -p.n, 0., start + 2. * radius, None) {
                        *h = h.max(start - hit.t + radius * 1.12 + self.gap.max(0.));
                    }
                }
            }
        }
        // A Lipschitz envelope and conservative smoothing give each bridge a
        // ramp on both sides, including crossings straddling a closed seam.
        let n = path.len();
        let turns = if self.closed { 2 } else { 1 };
        for i in 1..n * turns {
            heights[i % n] = heights[i % n].max(heights[(i - 1) % n] - spacing * 0.52);
            let j = n - 1 - i % n;
            heights[j] = heights[j].max(heights[(j + 1) % n] - spacing * 0.52);
        }
        for _ in 0..4 {
            let last = heights.clone();
            for i in 0..n {
                let l = if i == 0 && !self.closed { 0 } else { (i + n - 1) % n };
                let r = if i + 1 == n && !self.closed { i } else { (i + 1) % n };
                heights[i] = last[i].max((last[l] + last[r]) * 0.5);
            }
        }
        for (p, h) in path.iter_mut().zip(heights) {
            p.p += p.n * h;
        }
        Ok(())
    }

    fn transfer_to(&self, doc: &ModelDocument, m: &mut BMesh) -> Result<()> {
        if self.transfer {
            let part = self
                .surface
                .as_ref()
                .or_else(|| self.edge.as_ref().map(|e| &e.0))
                .ok_or_else(|| ModelError::invalid("transfer requires surface or edge"))?;
            let src = doc.world_mesh(doc.part_or_default(Some(part))?, true);
            resample(&src, m, None, true, true, None)?;
        }
        Ok(())
    }
    pub fn build(&self, doc: &mut ModelDocument) -> Result<BTreeMap<String, usize>> {
        let (mesh, repeats) = self.generate(doc)?;
        let faces = insert(doc, &self.name, mesh)?;
        doc.designs.trims.insert(self.name.clone(), self.clone());
        Ok(BTreeMap::from([("faces".into(), faces), ("repeats".into(), repeats)]))
    }
}

pub(crate) fn rebuild(doc: &mut ModelDocument, source: &str) -> Result<usize> {
    // A trim can depend on both a panel and a cord already attached to it.
    // Rebuild all affected inputs before their consumers, regardless of name.
    let mut todo = BTreeSet::from([source.to_owned()]);
    loop {
        let before = todo.len();
        for t in doc.designs.trims.values() {
            if t.inputs().any(|name| todo.contains(name)) {
                todo.insert(t.name.clone());
            }
        }
        if before == todo.len() {
            break;
        }
    }
    todo.remove(source);
    let count = todo.len();
    while !todo.is_empty() {
        let next = todo
            .iter()
            .find(|name| doc.designs.trims[*name].inputs().all(|n| !todo.contains(n)))
            .ok_or_else(|| ModelError::invalid("cyclic trim dependencies"))?
            .clone();
        let (mesh, _) = doc.designs.trims[&next].generate(doc)?;
        if mesh.vert_ids().any(|v| !mesh.pos(v).length().is_finite())
            || mesh.face_ids().any(|id| mesh.face_area(id) <= 0.)
        {
            return Err(ModelError::topology("trim became degenerate after resizing the pattern"));
        }
        let transfer = doc.designs.trims[&next].transfer;
        let target = doc.part_or_default_mut(Some(&next))?;
        if !target.modifiers.is_empty()
            || (!transfer
                && (!target.mesh.morphs.is_empty()
                    || target.mesh.vert_ids().any(|i| !target.mesh.vert(i).unwrap().weights.is_empty())))
        {
            return Err(ModelError::topology(
                "resize before adding modifiers, custom weights or shapes to dependent trims",
            ));
        }
        target.mesh = mesh;
        todo.remove(&next);
    }
    Ok(count)
}
impl Trim {
    fn inputs(&self) -> impl Iterator<Item = &String> {
        self.edge.iter().map(|e| &e.0).chain(&self.surface).chain(&self.over)
    }
}
