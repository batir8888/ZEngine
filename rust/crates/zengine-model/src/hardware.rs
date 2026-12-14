//! Non-destructive Boolean stacks and closed section-based mechanical parts.
use crate::{
    BMesh, ModelDocument, ModelError, Result, VertId,
    bmesh::LoopData,
    boolean::{BoolOp, boolean},
    surface_tools::{insert, v},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_math::{Quat, Vec2, Vec3};
fn yes() -> bool {
    true
}
fn scale() -> [f32; 3] {
    [1.; 3]
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cutter {
    pub part: String,
    pub mode: BoolOp,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default = "scale")]
    pub scale: [f32; 3],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stack {
    pub name: String,
    pub base: String,
    pub cutters: Vec<Cutter>,
    #[serde(default)]
    pub quadrangulate: bool,
    #[serde(default = "yes")]
    pub hide_inputs: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditStack {
    pub part: String,
    #[serde(default)]
    pub cutters: Option<Vec<Cutter>>,
    #[serde(default)]
    pub quadrangulate: Option<bool>,
}
fn source(doc: &ModelDocument, name: &str) -> Result<BMesh> {
    let part = doc.part_or_default(Some(name))?;
    let mesh = doc.world_mesh(part, true);
    if mesh.face_count() == 0
        || mesh.edge_ids().any(|e| mesh.edge_faces(e).len() != 2)
        || !mesh.morphs.is_empty()
        || mesh.vert_ids().any(|i| !mesh.vert(i).unwrap().weights.is_empty())
    {
        return Err(ModelError::topology(format!("Boolean input '{name}' must be a closed static mesh")));
    }
    Ok(mesh)
}
impl Stack {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mesh = self.evaluate(doc)?;
        let n = insert(doc, &self.name, mesh)?;
        self.save(doc);
        Ok(n)
    }
    fn save(&self, doc: &mut ModelDocument) {
        if self.hide_inputs {
            for name in std::iter::once(&self.base).chain(self.cutters.iter().map(|c| &c.part)) {
                if let Some(part) = doc.part_mut(name) {
                    part.visible = false;
                }
            }
        }
        doc.designs.stacks.insert(self.name.clone(), self.clone());
    }
    fn evaluate(&self, doc: &ModelDocument) -> Result<BMesh> {
        if self.cutters.len() > 64 {
            return Err(ModelError::invalid("use up to 64 Boolean cutters"));
        }
        let mut pending = vec![&self.base];
        pending.extend(self.cutters.iter().map(|c| &c.part));
        let mut seen = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if name == &self.name {
                return Err(ModelError::invalid("cyclic Boolean stack dependency"));
            }
            if !seen.insert(name) {
                continue;
            }
            doc.part_or_default(Some(name))?;
            if let Some(child) = doc.designs.stacks.get(name) {
                pending.push(&child.base);
                pending.extend(child.cutters.iter().map(|c| &c.part));
            }
        }
        let mut mesh = source(doc, &self.base)?;
        for cutter in self.cutters.iter().filter(|c| c.enabled) {
            if cutter.scale.iter().any(|x| *x <= 0. || !x.is_finite())
                || !v(cutter.rotation_deg).length().is_finite()
                || !v(cutter.offset).length().is_finite()
            {
                return Err(ModelError::invalid("cutters need finite transforms and positive scale"));
            }
            let mut other = source(doc, &cutter.part)?;
            let center = doc.world_transform(doc.part_or_default(Some(&cutter.part))?).0.transform_point(Vec3::ZERO);
            let rot = Quat::euler(v(cutter.rotation_deg));
            let [x, y, z] = cutter.scale;
            for id in other.vert_ids().collect::<Vec<_>>() {
                let p = other.pos(id) - center;
                other.vert_mut(id).unwrap().pos =
                    center + rot.rotate(Vec3::new(p.x * x, p.y * y, p.z * z)) + v(cutter.offset);
            }
            mesh = boolean(&mesh, &other, cutter.mode, false)?;
            if mesh.face_count() == 0 {
                return Err(ModelError::topology(format!("empty result after '{}'", cutter.part)));
            }
            if mesh.face_count() > 500000 {
                return Err(ModelError::invalid("Boolean result exceeds 500k faces"));
            }
            close_junctions(&mut mesh)?;
        }
        if self.quadrangulate {
            crate::ops::quadrangulate_faces(&mut mesh, 1.5);
        }
        Ok(mesh)
    }
}
impl EditStack {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut stack =
            doc.designs.stacks.get(&self.part).ok_or_else(|| ModelError::not_found("missing Boolean stack"))?.clone();
        if let Some(c) = &self.cutters {
            stack.cutters = c.clone();
        }
        if let Some(q) = self.quadrangulate {
            stack.quadrangulate = q;
        }
        let mesh = stack.evaluate(doc)?;
        let count = mesh.face_count();
        let target = doc.part_or_default_mut(Some(&self.part))?;
        if !target.mesh.morphs.is_empty()
            || target.mesh.vert_ids().any(|i| !target.mesh.vert(i).unwrap().weights.is_empty())
            || crate::multires::stack(target).is_some()
        {
            return Err(ModelError::topology("edit Boolean tools before adding multires, skin or morphs"));
        }
        target.mesh = mesh;
        stack.save(doc);
        Ok(count)
    }
}

// Clipping a triangle with the adjacent solid may subdivide one side of
// an edge more finely than its neighbour. Insert the same parameters on
// the opposite half-edge before passing the solid to the next Boolean.
fn close_junctions(mesh: &mut BMesh) -> Result<()> {
    let boundary = mesh.edge_ids().filter(|&e| mesh.is_boundary_edge(e)).collect::<Vec<_>>();
    let candidates = boundary.iter().flat_map(|&e| mesh.edge(e).unwrap().verts).collect::<BTreeSet<_>>();
    let mut sorted: Vec<_> = candidates.into_iter().collect();
    sorted.sort_by(|&a, &b| mesh.pos(a).x.total_cmp(&mesh.pos(b).x));
    let mut split = BTreeMap::new();
    for id in boundary {
        let [a, b] = mesh.edge(id).unwrap().verts;
        let (p, q) = (mesh.pos(a), mesh.pos(b));
        let d = q - p;
        let start = sorted.partition_point(|&i| mesh.pos(i).x < p.x.min(q.x) - 1e-5);
        let mut samples = Vec::new();
        for &i in &sorted[start..] {
            let at = mesh.pos(i);
            if at.x > p.x.max(q.x) + 1e-5 {
                break;
            }
            if a == i || b == i {
                continue;
            }
            let t = (at - p).dot(d) / d.dot(d);
            if t > 0. && t < 1. && (at - p - d * t).length() < 1e-5 {
                samples.push((t, i));
            }
        }
        if !samples.is_empty() {
            samples.sort_by(|a, b| a.0.total_cmp(&b.0));
            split.insert((b, a), samples.iter().rev().map(|&(t, i)| (1. - t, i)).collect::<Vec<_>>());
            split.insert((a, b), samples);
        }
    }
    if split.is_empty() {
        return Ok(());
    }
    for f in mesh.face_ids().collect::<Vec<_>>() {
        let face = mesh.face(f).unwrap();
        let mut ring = Vec::new();
        let mut loops = Vec::new();
        for (i, &a) in face.verts.iter().enumerate() {
            let j = (i + 1) % face.verts.len();
            ring.push(a);
            loops.push(face.loops[i]);
            if let Some(samples) = split.get(&(a, face.verts[j])) {
                for &(t, id) in samples {
                    if face.verts.contains(&id) || ring.contains(&id) {
                        continue;
                    }
                    ring.push(id);
                    let (l, r) = (face.loops[i], face.loops[j]);
                    loops.push(LoopData { uv: l.uv + (r.uv - l.uv) * t, uv1: l.uv1 + (r.uv1 - l.uv1) * t });
                }
            }
        }
        if ring.len() != face.verts.len() {
            let material = face.material;
            let smooth = face.smooth;
            mesh.remove_face(f);
            mesh.add_face(&ring, Some(&loops), material, smooth)?;
        }
    }
    mesh.cleanup_loose();
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Bolt,
    Screw,
    Rivet,
    Nut,
    Washer,
    Spacer,
    Bushing,
    Pin,
    Gear,
    Flange,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Drive {
    #[default]
    Hex,
    Slot,
    Cross,
    Star,
}
fn segments() -> usize {
    48
}
fn teeth() -> usize {
    16
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hardware {
    pub name: String,
    pub item: Item,
    /// Nominal shank radius for a fastener, outer radius for a stock part.
    pub radius: f32,
    pub length: f32,
    #[serde(default)]
    pub bore: Option<f32>,
    #[serde(default)]
    pub pitch: Option<f32>,
    #[serde(default)]
    pub drive: Drive,
    #[serde(default = "segments")]
    pub segments: usize,
    #[serde(default = "teeth")]
    pub teeth: usize,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
}
impl Hardware {
    pub fn build(&self, doc: &mut ModelDocument) -> Result<usize> {
        use Item::*;
        use std::f32::consts::{FRAC_PI_6, TAU};
        let (r, h) = (self.radius, self.length);
        let bore = self.bore.unwrap_or(r * 0.54);
        if !(1e-5..=1000.).contains(&r)
            || !(1e-5..=1000.).contains(&h)
            || !(6..=384).contains(&self.segments)
            || !(4..=128).contains(&self.teeth)
            || !(r * 0.02..=r * 0.82).contains(&bore)
            || !v(self.position).length().is_finite()
            || !v(self.rotation_deg).length().is_finite()
        {
            return Err(ModelError::invalid(
                "use positive dimensions, bore 2..82% of radius, 6..384 segments, 4..128 teeth",
            ));
        }
        let pitch = self.pitch.unwrap_or(r * 0.42);
        if self.pitch.is_some() && !matches!(self.item, Nut | Bolt | Screw)
            || !pitch.is_finite()
            || pitch < 0.
            || (pitch > 0. && h / pitch > 256.)
        {
            return Err(ModelError::invalid("use at most 256 turns, zero pitch for a smooth fastener"));
        }
        let n = match self.item {
            Gear => self.teeth * 8,
            Bolt | Nut | Screw => self.segments.div_ceil(12) * 12,
            _ => self.segments,
        };
        let hole = matches!(self.item, Nut | Washer | Spacer | Bushing | Gear | Flange);
        let mut mesh = BMesh::new();
        let mut rings: Vec<(Vec<VertId>, &str, bool)> = Vec::new();
        let mut ring = |tag: &'static str, y: f32, radius: f32, shape: &dyn Fn(f32) -> f32, smooth: bool| {
            let mut ids = Vec::new();
            for i in 0..n {
                let u = i as f32 / n as f32;
                let (s, c) = (u * TAU).sin_cos();
                let rad = radius * shape(u);
                ids.push(mesh.add_vert(Vec3::new(rad * c, y, rad * s)));
            }
            mesh.tag_verts(tag, &ids);
            rings.push((ids, tag, smooth));
        };
        let circle = |_: f32| 1.;
        let hex = |u: f32| FRAC_PI_6.cos() / (((u * 6.).fract() - 0.5) * 2. * FRAC_PI_6).cos();
        let gear = |u: f32| 0.89 + 0.11 * ((0.375 - ((u * self.teeth as f32).fract() - 0.5).abs()) * 8.).clamp(0., 1.);
        let socket = |u: f32| {
            let (s, c) = (u * TAU).sin_cos();
            let slot = |x: f32, y: f32| (0.9 / x.abs().max(1e-4)).min(0.17 / y.abs().max(1e-4));
            match self.drive {
                Drive::Hex => hex(u),
                Drive::Star => 0.81 + 0.19 * (6. * TAU * u).cos(),
                Drive::Slot => slot(c, s),
                Drive::Cross => slot(c, s).max(slot(s, c)),
            }
        };
        let chamfer = (0.065 * r).min(h * 0.15);
        let threaded = matches!(self.item, Bolt | Screw | Nut) && pitch > 0.;
        let turns = if threaded { (h / pitch * 8.).ceil().max(8.) as usize } else { 1 };
        if n * (turns + 22) > 500000 {
            return Err(ModelError::invalid("use fewer segments or turns"));
        }
        let thread = |u: f32, y: f32| {
            let phase = (y / pitch - u).rem_euclid(1.);
            1. - (2. * phase - 1.).abs()
        };
        match self.item {
            Pin | Rivet | Screw | Bolt => {
                ring("tip", 0., r * 0.79, &circle, false);
                for i in 0..=turns {
                    let t = i as f32 / turns as f32;
                    let y = chamfer + (h - 2. * chamfer) * t;
                    let surface = |u: f32| if threaded { 0.87 + 0.13 * thread(u, y) } else { 1. };
                    ring(if threaded { "thread" } else { "shaft" }, y, r, &surface, true);
                }
                if self.item == Pin {
                    ring("tip", h, r * 0.84, &circle, false);
                } else {
                    ring("shoulder", h, r, &circle, false);
                    match self.item {
                        Bolt => {
                            for (y, width) in [(0., 1.62), (0.14, 1.81), (1.05, 1.81), (1.21, 1.62)] {
                                ring("head", h + y * r, r * width, &hex, false);
                            }
                        }
                        Rivet => {
                            for i in 0..=8 {
                                let a = i as f32 * 0.18;
                                ring("head", h + a.sin() * r, r * 1.82 * a.cos(), &circle, true);
                            }
                        }
                        Screw => {
                            ring("head", h, r * 1.5, &circle, false);
                            ring("head", h + 1.23 * r, r * 1.5, &circle, true);
                            ring("head", h + 1.36 * r, r * 1.37, &circle, false);
                            ring("drive", h + 1.36 * r, r * 1.03, &socket, false);
                            ring("drive", h + 0.76 * r, r * 0.94, &socket, false);
                        }
                        _ => unreachable!(),
                    }
                }
            }
            Nut | Washer | Spacer | Bushing | Gear | Flange => {
                let shape: &dyn Fn(f32) -> f32 = match self.item {
                    Nut => &hex,
                    Gear => &gear,
                    _ => &circle,
                };
                let smooth = !matches!(self.item, Nut | Gear);
                let shoulder = matches!(self.item, Flange | Bushing);
                let cylinder = if shoulder { (bore + 0.07 * r).max(r * 0.7) } else { r };
                let bevel = chamfer.min((cylinder - bore) * 0.38);
                ring("rim", 0., cylinder - bevel, shape, false);
                ring("outer", bevel, cylinder, shape, smooth);
                if shoulder {
                    let lip = if self.item == Flange { 0.34 * h } else { 0.16 * h };
                    ring("outer", h - lip, cylinder, &circle, true);
                    ring("lip", h - lip, r, &circle, false);
                }
                ring("outer", h - bevel, r, shape, smooth);
                ring("rim", h, r - bevel, shape, false);
                ring("rim", h, bore + bevel, &circle, false);
                for i in 0..=turns {
                    let y = h - bevel - (h - bevel * 2.) * i as f32 / turns as f32;
                    let surface = |u: f32| if threaded { 1. - 0.08 * thread(u, y) } else { 1. };
                    ring(if threaded { "thread" } else { "bore" }, y, bore, &surface, true);
                }
                ring("rim", 0., bore + bevel, &circle, false);
            }
        }
        let bands = rings.len() - usize::from(!hole);
        let vspan = if hole { 0.96 } else { 0.68 };
        let uv = |x, y| LoopData { uv: Vec2::new(x, y), ..Default::default() };
        for k in 0..bands {
            let (a, tag, smooth) = &rings[k];
            let (b, _, next) = &rings[(k + 1) % rings.len()];
            let start = 0.02 + vspan * k as f32 / bands as f32;
            let end = 0.02 + vspan * (k + 1) as f32 / bands as f32;
            for i in 0..n {
                let j = (i + 1) % n;
                let l = 0.02 + 0.96 * i as f32 / n as f32;
                let r = 0.02 + 0.96 * (i + 1) as f32 / n as f32;
                let face = mesh.add_face(
                    &[a[i], b[i], b[j], a[j]],
                    Some(&[uv(l, start), uv(l, end), uv(r, end), uv(r, start)]),
                    self.material,
                    *smooth && *next,
                )?;
                mesh.tag_faces(tag, &[face]);
            }
            let e = mesh.edge_between(a[0], b[0]).unwrap();
            mesh.edge_mut(e).unwrap().seam = true;
        }
        if !hole {
            for (index, normal, x) in [(0, -Vec3::UP, 0.25), (rings.len() - 1, Vec3::UP, 0.75)] {
                let (verts, tag, _) = &rings[index];
                let width = verts
                    .iter()
                    .map(|&i| {
                        let p = mesh.pos(i);
                        p.x.hypot(p.z)
                    })
                    .fold(0., f32::max);
                let chart = verts
                    .iter()
                    .map(|&i| {
                        let p = mesh.pos(i);
                        uv(x + p.x * 0.125 / width, 0.85 + p.z * 0.125 / width)
                    })
                    .collect::<Vec<_>>();
                let f = crate::primitives::add_oriented_face(&mut mesh, verts, &chart, normal, self.material, false)?;
                mesh.tag_faces(tag, &[f]);
            }
        }
        let count = insert(doc, &self.name, mesh)?;
        let part = doc.parts.last_mut().unwrap();
        part.position = v(self.position);
        part.rotation_deg = v(self.rotation_deg);
        Ok(count)
    }
}
