//! Source curves stay independent of mesh density. Screen picks are committed
//! in world space so a later comb operation never depends on the active view.
use super::{Groom, Section, frame, sample, v, xyz};
use crate::{ModelDocument, ModelError, Result, bmesh_bvh::TriBvh, screen::Frame};
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Drawing {
    pub frame: Frame,
    pub points: Vec<[f32; 2]>,
    #[serde(default)]
    pub lift: f32,
}
fn unit() -> f32 {
    1.
}
fn two() -> f32 {
    2.
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Profile {
    pub at: f32,
    #[serde(default = "unit")]
    pub width: f32,
    #[serde(default = "super::flatness")]
    pub flatness: f32,
    #[serde(default)]
    pub twist_deg: f32,
    #[serde(default = "two")]
    pub exponent: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LockEdit {
    pub locks: Vec<usize>,
    /// Split into two diverging locks. The new indices follow existing locks.
    #[serde(default)]
    pub split: bool,
    #[serde(default)]
    pub start: f32,
    #[serde(default)]
    pub comb: [f32; 3],
    #[serde(default)]
    pub profile: Vec<Profile>,
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edit {
    pub part: String,
    #[serde(default)]
    pub edits: Vec<LockEdit>,
    #[serde(default)]
    pub profile: Option<Vec<Profile>>,
    #[serde(default)]
    pub guides: Option<Vec<Vec<[f32; 3]>>>,
    #[serde(default)]
    pub drawings: Vec<Drawing>,
    #[serde(default)]
    pub segments: Option<usize>,
    #[serde(default)]
    pub steps: Option<usize>,
    #[serde(default)]
    pub tolerance: Option<f32>,
    #[serde(default)]
    pub simulation: Option<GuideSimulation>,
    #[serde(default)]
    pub reset: bool,
}

impl Edit {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut groom =
            doc.designs.grooms.get(&self.part).ok_or_else(|| ModelError::not_found("missing groom design"))?.clone();
        let part = doc.part_or_default(Some(&self.part))?;
        if !part.modifiers.is_empty()
            || (!groom.transfer && part.mesh.vert_ids().any(|id| !part.mesh.vert(id).unwrap().weights.is_empty()))
        {
            return Err(ModelError::topology("edit guides before adding modifiers or manual weights"));
        }
        if self.reset {
            groom.edits.clear();
            groom.simulation = None;
        }
        if let Some(p) = &self.profile {
            groom.profile = p.clone();
        }
        if let Some(p) = &self.guides {
            groom.guides = p.clone();
        }
        if let Some(k) = self.segments {
            groom.segments = k;
        }
        if let Some(k) = self.steps {
            groom.steps = k;
        }
        if let Some(k) = self.tolerance {
            groom.tolerance = k;
        }
        if let Some(s) = &self.simulation {
            groom.simulation = Some(s.clone());
        }
        if !self.drawings.is_empty() {
            groom.drawings = self.drawings.clone();
            groom.guides.extend(groom.draw(doc)?);
            groom.drawings.clear();
        }
        groom.edits.extend(self.edits.iter().cloned());
        let mesh = groom.generate(doc)?;
        if mesh.face_ids().any(|id| mesh.face_area(id) <= 0.)
            || mesh.vert_ids().any(|id| !mesh.pos(id).length().is_finite())
        {
            return Err(ModelError::topology("degenerate edited lock"));
        }
        let count = mesh.face_count();
        doc.part_or_default_mut(Some(&self.part))?.mesh = mesh;
        doc.designs.grooms.insert(self.part.clone(), groom);
        Ok(count)
    }
}
pub(super) fn weight(rows: &[Vec<u8>], uv: Vec2) -> f32 {
    if rows.is_empty() {
        return 1.;
    }
    let x = uv.x.clamp(0., 1.) * (rows[0].len() - 1) as f32;
    let y = uv.y.clamp(0., 1.) * (rows.len() - 1) as f32;
    let line = |j: usize| {
        let row = &rows[j.min(rows.len() - 1)];
        row[x as usize] as f32 * (1. - x.fract()) + row[(x as usize + 1).min(row.len() - 1)] as f32 * x.fract()
    };
    (line(y as usize) * (1. - y.fract()) + line(y as usize + 1) * y.fract()) / 255.
}

fn check_keys(keys: &[Profile]) -> Result<()> {
    if keys.len() > 128
        || keys.windows(2).any(|p| p[1].at - p[0].at < 1e-5)
        || keys.iter().any(|k| {
            !(0.0..=1.).contains(&k.at)
                || !(1.0..=32.).contains(&k.exponent)
                || !k.twist_deg.is_finite()
                || !(1e-5..=100.).contains(&k.width)
                || !(0.001..=10.).contains(&k.flatness)
        })
    {
        return Err(ModelError::invalid(
            "use increasing profile keys at 0..1 with positive width, flatness, exponent 1..32",
        ));
    }
    Ok(())
}
fn interpolate(keys: &[Profile], t: f32) -> Profile {
    let i = keys.partition_point(|k| k.at < t);
    if i == 0 {
        return keys[0];
    }
    if i == keys.len() {
        return keys[i - 1];
    }
    let (a, b) = (keys[i - 1], keys[i]);
    let lerp = |x: f32, y: f32| x + (y - x) * ((t - a.at) / (b.at - a.at));
    Profile {
        at: t,
        width: lerp(a.width, b.width),
        flatness: lerp(a.flatness, b.flatness),
        twist_deg: lerp(a.twist_deg, b.twist_deg),
        exponent: lerp(a.exponent, b.exponent),
    }
}
impl Groom {
    pub(super) fn draw(&self, doc: &ModelDocument) -> Result<Vec<Vec<[f32; 3]>>> {
        let name = self.scalp.as_deref().ok_or_else(|| ModelError::invalid("a drawn guide needs a scalp"))?;
        let scalp = doc.part_or_default(Some(name))?;
        let bvh = TriBvh::build(&doc.evaluate_part_mesh(scalp));
        let mut guides = Vec::new();
        for drawing in &self.drawings {
            if !(2..=4096).contains(&drawing.points.len()) || !drawing.lift.is_finite() {
                return Err(ModelError::invalid("use 2..4096 screen picks and a finite lift"));
            }
            let projector = drawing.frame.prepare(doc, name)?;
            let mut curve = Vec::new();
            for (j, &[x, y]) in drawing.points.iter().enumerate() {
                let hit = projector
                    .source_hit(&bvh, Vec3::new(x, y, 0.))
                    .ok_or_else(|| ModelError::selection(format!("guide point {j} missed visible scalp")))?;
                let n = projector.world.inverse().transposed().transform_dir(hit.normal).normalize();
                curve.push(xyz(projector.world.transform_point(hit.position)
                    + n * (drawing.lift * j as f32 / (drawing.points.len() - 1) as f32)));
            }
            guides.push(curve);
        }
        Ok(guides)
    }

    pub(super) fn locks(&self, scalp: Option<&TriBvh>) -> Result<Vec<Vec<Section>>> {
        check_keys(&self.profile)?;
        if self.tolerance < 0.
            || !self.tolerance.is_finite()
            || self.edits.len() > 2048
            || self.guides.iter().flatten().flatten().any(|x| !x.is_finite())
            || [self.turns, self.curl, self.radius, self.flatness, self.tip, self.twist_deg, self.spread]
                .iter()
                .chain(self.comb.iter())
                .any(|x| !x.is_finite())
        {
            return Err(ModelError::invalid("invalid groom tolerance, parameters or guide coordinates"));
        }
        // Keep edits as functions of the curve parameter, independent of tessellation.
        #[derive(Clone)]
        struct Strand<'a> {
            source: usize,
            keys: &'a [Profile],
            offsets: Vec<(f32, Vec3)>,
            scale: f32,
        }
        let mut specs: Vec<_> = (0..self.guides.len() * self.count)
            .map(|source| Strand { source, keys: &self.profile, offsets: vec![], scale: 1. })
            .collect();
        let max = 500000 / if self.cards { 2 } else { self.segments };
        let mut changes = 0usize;
        for edit in &self.edits {
            check_keys(&edit.profile)?;
            let previous = specs.len();
            let delta = v(edit.comb);
            if edit.locks.is_empty()
                || !(0.0..1.).contains(&edit.start)
                || !delta.length().is_finite()
                || edit.split && delta.length() < 1e-7
                || edit.locks.iter().copied().collect::<std::collections::BTreeSet<_>>().len() != edit.locks.len()
            {
                return Err(ModelError::invalid("select distinct locks, start in [0,1) and a comb vector for splits"));
            }
            for &id in &edit.locks {
                if id >= previous {
                    return Err(ModelError::selection(format!("unknown lock {id}")));
                }
                let s = &mut specs[id];
                if !edit.profile.is_empty() {
                    s.keys = &edit.profile;
                }
                changes += 1;
                if edit.split {
                    s.scale *= std::f32::consts::FRAC_1_SQRT_2;
                    let mut other = s.clone();
                    changes += other.offsets.len();
                    s.offsets.push((edit.start, -delta * 0.5));
                    other.offsets.push((edit.start, delta * 0.5));
                    specs.push(other);
                } else {
                    s.offsets.push((edit.start, delta));
                }
                if specs.len() > max / 2 || changes > 500000 {
                    return Err(ModelError::invalid("groom edit budget exceeded"));
                }
            }
        }
        let mut all = Vec::new();
        let mut size = 0;
        for s in specs {
            let g = &self.guides[s.source / self.count];
            let k = s.source % self.count;
            let (u, w) = frame((v(g[1]) - v(g[0])).normalize());
            let angle = 2.3999631 * k as f32;
            let base = (u * angle.cos() + w * angle.sin()) * (self.spread * (k as f32 / self.count as f32).sqrt());
            let evaluate = |t: f32| {
                let a = angle + t * self.turns * std::f32::consts::TAU;
                let wave = (u * a.cos() + w * a.sin()) * (self.curl * t);
                let mut p = sample(g, t) + base * (1. - self.clump * t) + wave + v(self.comb) * (t * t);
                for &(start, delta) in &s.offsets {
                    let f = ((t - start) / (1. - start)).max(0.);
                    p += delta * (f * f * (3. - 2. * f));
                }
                let key = if s.keys.is_empty() {
                    Profile {
                        at: t,
                        width: 1. - (1. - self.tip) * t * t,
                        flatness: self.flatness,
                        twist_deg: self.twist_deg * t,
                        exponent: 2.,
                    }
                } else {
                    interpolate(s.keys, t)
                };
                let r = self.radius * key.width * s.scale;
                if let Some(tree) = scalp
                    && let Some(h) = tree.closest_point(p)
                {
                    let gap = r * key.flatness;
                    if t == 0. || (p - h.position).dot(h.normal) < gap {
                        p = h.position + h.normal * gap;
                    }
                }
                Section {
                    center: xyz(p),
                    radii: [r, r * key.flatness],
                    twist_deg: key.twist_deg,
                    exponent: key.exponent,
                    tag: (t == 0.).then(|| "roots".into()),
                }
            };
            let n = ((g.len() - 1) * self.steps).max(if self.tolerance > 0. && self.curl != 0. {
                (self.turns.abs() * 5.).ceil() as usize
            } else {
                0
            });
            if n > max {
                return Err(ModelError::invalid("too many curl turns"));
            }
            let mut knots: Vec<_> = (0..=n).map(|i| i as f32 / n as f32).collect();
            knots.extend(s.keys.iter().map(|p| p.at));
            knots.extend(s.offsets.iter().map(|&(start, _)| start));
            knots.sort_by(f32::total_cmp);
            knots.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            let mut sections = vec![evaluate(0.)];
            for pair in knots.windows(2) {
                let mut stack = vec![(pair[0], pair[1], evaluate(pair[1]), 0)];
                while let Some((a, b, end, depth)) = stack.pop() {
                    if self.tolerance > 0. && depth < 12 {
                        let start = sections.last().unwrap();
                        let mid = evaluate((a + b) * 0.5);
                        let err = (v(mid.center) - (v(start.center) + v(end.center)) * 0.5).length();
                        let angle = (end.twist_deg - start.twist_deg).to_radians().abs();
                        if err > self.tolerance
                            || angle > 0.4
                            || (mid.radii[0] - (start.radii[0] + end.radii[0]) * 0.5).abs() > self.tolerance
                        {
                            stack.push(((a + b) * 0.5, b, end, depth + 1));
                            stack.push((a, (a + b) * 0.5, mid, depth + 1));
                            continue;
                        }
                    }
                    sections.push(end);
                    if size + sections.len() > max {
                        return Err(ModelError::invalid("groom exceeds 500k points"));
                    }
                }
            }
            size += sections.len();
            all.push(sections);
        }
        if let Some(sim) = &self.simulation {
            sim.run(&mut all, scalp)?;
        }
        Ok(all)
    }
}

fn frames() -> usize {
    8
}
fn dt() -> f32 {
    1. / 60.
}
fn damping() -> f32 {
    0.12
}
fn gravity() -> [f32; 3] {
    [0., -9.81, 0.]
}
fn stiffness() -> f32 {
    0.08
}
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GuideSimulation {
    #[serde(default = "frames")]
    pub frames: usize,
    #[serde(default = "frames")]
    pub iterations: usize,
    #[serde(default = "dt")]
    pub dt: f32,
    #[serde(default = "damping")]
    pub damping: f32,
    #[serde(default = "gravity")]
    pub gravity: [f32; 3],
    #[serde(default)]
    pub wind: [f32; 3],
    #[serde(default = "stiffness")]
    pub stiffness: f32,
    /// Fraction of each section's half-width used by strand collisions.
    #[serde(default = "unit")]
    pub thickness: f32,
    #[serde(default)]
    pub clearance: f32,
}
impl GuideSimulation {
    fn run(&self, sections: &mut [Vec<Section>], scalp: Option<&TriBvh>) -> Result<()> {
        if !(1..=600).contains(&self.frames)
            || !(1..=64).contains(&self.iterations)
            || !(1e-5..=0.1).contains(&self.dt)
            || !(0.0..=1.).contains(&self.stiffness)
            || !(0.0..=1.).contains(&self.damping)
            || !(0.0..=4.).contains(&self.thickness)
            || !(0.0..=10.).contains(&self.clearance)
            || !v(self.gravity).length().is_finite()
            || !v(self.wind).length().is_finite()
            || sections.iter().map(Vec::len).sum::<usize>() > 10_000_000 / (self.frames * self.iterations)
        {
            return Err(ModelError::invalid("invalid guide dynamics or over 10M constraint iterations"));
        }
        let rest: Vec<Vec<_>> = sections.iter().map(|curve| curve.iter().map(|s| v(s.center)).collect()).collect();
        let mut points = rest.clone();
        let mut prev = rest.clone();
        let mut budget = 30_000_000usize;
        for _ in 0..self.frames {
            for (i, p) in points.iter_mut().enumerate() {
                for (point, last) in p.iter_mut().zip(&mut prev[i]).skip(1) {
                    let dx =
                        (*point - *last) * (1. - self.damping) + (v(self.gravity) + v(self.wind)) * self.dt.powi(2);
                    *last = *point;
                    *point += dx;
                }
            }
            for _ in 0..self.iterations {
                for (i, p) in points.iter_mut().enumerate() {
                    for j in 1..p.len() {
                        let target = p[j - 1] + (rest[i][j] - rest[i][j - 1]);
                        p[j] = p[j].lerp(target, self.stiffness);
                        let d = p[j] - p[j - 1];
                        let stretch = d - d.normalize() * (rest[i][j] - rest[i][j - 1]).length();
                        if j > 1 {
                            p[j - 1] += stretch * 0.5;
                            p[j] -= stretch * 0.5;
                        } else {
                            p[j] -= stretch;
                        }
                    }
                }
                if self.thickness > 0. && points.len() > 1 {
                    self.collide(&mut points, sections, &mut budget)?;
                }
                if let Some(tree) = scalp {
                    for (i, p) in points.iter_mut().enumerate() {
                        for (j, q) in p.iter_mut().enumerate().skip(1) {
                            if let Some(hit) = tree.closest_point(*q) {
                                let gap = sections[i][j].radii[1] + self.clearance;
                                *q += hit.normal * (gap - (*q - hit.position).dot(hit.normal)).max(0.);
                            }
                        }
                    }
                }
            }
        }
        for (curve, coords) in sections.iter_mut().zip(points) {
            for (s, p) in curve.iter_mut().zip(coords) {
                s.center = xyz(p);
            }
        }
        Ok(())
    }

    fn collide(&self, points: &mut [Vec<Vec3>], sections: &[Vec<Section>], budget: &mut usize) -> Result<()> {
        // Sweep and prune capsules. Barycentric corrections leave both roots fixed.
        let mut intervals = Vec::new();
        for (i, curve) in points.iter().enumerate() {
            for (j, pair) in curve.windows(2).enumerate() {
                let r =
                    self.thickness * sections[i][j].radii[0].max(sections[i][j + 1].radii[0]) + self.clearance * 0.5;
                intervals.push((pair[0].x.min(pair[1].x) - r, pair[0].x.max(pair[1].x) + r, i, j));
            }
        }
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (index, &(_, right, i, j)) in intervals.iter().enumerate() {
            for &(left, _, k, l) in &intervals[index + 1..] {
                if left > right {
                    break;
                }
                if *budget == 0 {
                    return Err(ModelError::invalid("dense contact set: simulate fewer guides at a time"));
                }
                *budget -= 1;
                if i == k {
                    continue;
                }
                let (a, b, c, d) = (points[i][j], points[i][j + 1], points[k][l], points[k][l + 1]);
                let (s, t) = crate::collision::edge_pair(a, b, c, d);
                let r = |index: usize, edge: usize, x: f32| {
                    self.thickness
                        * (sections[index][edge].radii[0] * (1. - x) + sections[index][edge + 1].radii[0] * x)
                };
                let delta = a.lerp(b, s) - c.lerp(d, t);
                let overlap = r(i, j, s) + r(k, l, t) + self.clearance - delta.length();
                if overlap <= 0. {
                    continue;
                }
                let w = if j == 0 { 0. } else { 1. - s };
                let h = if l == 0 { 0. } else { 1. - t };
                let norm = w * w + s * s + h * h + t * t;
                if norm < 1e-4 {
                    continue;
                }
                let cross = (b - a).cross(d - c);
                let axis = if delta.length() > 1e-7 {
                    delta.normalize()
                } else if cross.length() > 1e-8 {
                    cross.normalize()
                } else {
                    frame((b - a).normalize()).0
                };
                let force = axis * (overlap / norm.max(0.25));
                points[i][j] += force * w;
                points[i][j + 1] += force * s;
                points[k][l] -= force * h;
                points[k][l + 1] -= force * t;
            }
        }
        Ok(())
    }
}
