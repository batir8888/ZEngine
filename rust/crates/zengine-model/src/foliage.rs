//! M-59: Procedural foliage — branching trunks, roots, bending limbs, leaf clusters,
//! seasonal variants (spring/summer/autumn/winter), and automatic LOD generation.

use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, VertId};
use crate::document::{ModelDocument, ModelMaterial, ModelPart, PartRole};
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Season {
    Spring,
    #[default]
    Summer,
    Autumn,
    Winter,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FoliageOpts {
    pub output_part: String,
    #[serde(default)]
    pub seed: u64,
    #[serde(default = "default_trunk_h")]
    pub trunk_height: f32,
    #[serde(default = "default_trunk_r")]
    pub trunk_radius: f32,
    #[serde(default = "default_taper")]
    pub taper: f32,
    #[serde(default = "default_levels")]
    pub branch_levels: u32,
    #[serde(default = "default_branches")]
    pub branches_per_node: u32,
    #[serde(default = "default_angle")]
    pub branch_angle_deg: f32,
    #[serde(default = "default_droop")]
    pub droop: f32,
    #[serde(default = "default_roots")]
    pub roots: u32,
    #[serde(default = "default_leaf_size")]
    pub leaf_size: f32,
    #[serde(default)]
    pub season: Season,
    /// Number of additional simplified LOD parts (`PartRole::Lod(1..=lod_levels)`).
    #[serde(default)]
    pub lod_levels: u32,
}

fn default_trunk_h() -> f32 {
    3.5
}
fn default_trunk_r() -> f32 {
    0.22
}
fn default_taper() -> f32 {
    0.62
}
fn default_levels() -> u32 {
    2
}
fn default_branches() -> u32 {
    3
}
fn default_angle() -> f32 {
    35.0
}
fn default_droop() -> f32 {
    0.15
}
fn default_roots() -> u32 {
    4
}
fn default_leaf_size() -> f32 {
    0.45
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FoliageReport {
    pub branches: usize,
    pub leaf_cards: usize,
    pub lods_created: u32,
    pub faces: usize,
}

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0xA076_1D64_78BD_642F)
    }
    fn f32(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / 16_777_215.0
    }
}

fn ortho_basis(dir: Vec3) -> (Vec3, Vec3) {
    let d = dir.normalize();
    let ref_v = if d.y.abs() < 0.9 { Vec3::UP } else { Vec3::RIGHT };
    let t = ref_v.cross(d).normalize();
    let b = d.cross(t).normalize();
    (t, b)
}

fn add_tapered_tube(mesh: &mut BMesh, points: &[Vec3], radii: &[f32], sides: usize, material: u16) {
    if points.len() < 2 || sides < 3 {
        return;
    }
    let mut rings: Vec<Vec<VertId>> = Vec::with_capacity(points.len());
    for (ri, (&p, &r)) in points.iter().zip(radii).enumerate() {
        let tang = if ri == 0 {
            (points[1] - points[0]).normalize()
        } else if ri + 1 == points.len() {
            (points[ri] - points[ri - 1]).normalize()
        } else {
            (points[ri + 1] - points[ri - 1]).normalize()
        };
        let (u_ax, v_ax) = ortho_basis(tang);
        let mut ring = Vec::with_capacity(sides);
        for s in 0..sides {
            let a = std::f32::consts::TAU * s as f32 / sides as f32;
            let pos = p + (u_ax * a.cos() + v_ax * a.sin()) * r.max(0.004);
            ring.push(mesh.add_vert(pos));
        }
        rings.push(ring);
    }
    for ri in 0..(rings.len() - 1) {
        let v0 = ri as f32 / (rings.len() - 1) as f32;
        let v1 = (ri + 1) as f32 / (rings.len() - 1) as f32;
        for s in 0..sides {
            let s1 = (s + 1) % sides;
            let u0 = s as f32 / sides as f32;
            let u1 = (s + 1) as f32 / sides as f32;
            let loops = [
                LoopData { uv: Vec2::new(u0, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u1, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u1, v1), ..Default::default() },
                LoopData { uv: Vec2::new(u0, v1), ..Default::default() },
            ];
            let _ = mesh.add_face(
                &[rings[ri][s], rings[ri][s1], rings[ri + 1][s1], rings[ri + 1][s]],
                Some(&loops),
                material,
                true,
            );
        }
    }
}

fn add_leaf_cluster(mesh: &mut BMesh, center: Vec3, size: f32, count: usize, rng: &mut Rng, material: u16) -> usize {
    let mut cards = 0;
    for _ in 0..count {
        let dir = Vec3::new(rng.f32() * 2.0 - 1.0, rng.f32() * 1.4 - 0.3, rng.f32() * 2.0 - 1.0).normalize();
        let (u, v) = ortho_basis(dir);
        let c = center + dir * (size * 0.35);
        let hs = size * (0.4 + 0.3 * rng.f32());
        let v0 = mesh.add_vert(c - u * hs - v * hs);
        let v1 = mesh.add_vert(c + u * hs - v * hs);
        let v2 = mesh.add_vert(c + u * hs + v * hs);
        let v3 = mesh.add_vert(c - u * hs + v * hs);
        let loops = [
            LoopData { uv: Vec2::new(0.0, 0.0), ..Default::default() },
            LoopData { uv: Vec2::new(1.0, 0.0), ..Default::default() },
            LoopData { uv: Vec2::new(1.0, 1.0), ..Default::default() },
            LoopData { uv: Vec2::new(0.0, 1.0), ..Default::default() },
        ];
        if mesh.add_face(&[v0, v1, v2, v3], Some(&loops), material, false).is_ok() {
            cards += 1;
        }
    }
    cards
}

fn build_tree_mesh(
    opts: &FoliageOpts,
    bark_mat: u16,
    leaf_mat: u16,
    sides: usize,
    leaf_mult: f32,
) -> (BMesh, usize, usize) {
    let mut mesh = BMesh::new();
    let mut rng = Rng::new(opts.seed);
    let mut branch_count = 0usize;
    let mut leaf_cards = 0usize;

    // Roots flaring from trunk base.
    for r_idx in 0..opts.roots {
        let a = std::f32::consts::TAU * r_idx as f32 / opts.roots.max(1) as f32 + rng.f32() * 0.4;
        let dir = Vec3::new(a.cos(), -0.35, a.sin()).normalize();
        let len = opts.trunk_radius * 3.5;
        let pts = [
            Vec3::new(0.0, opts.trunk_radius * 1.2, 0.0),
            dir * (len * 0.5) + Vec3::new(0.0, opts.trunk_radius * 0.3, 0.0),
            Vec3::new(dir.x * len, 0.0, dir.z * len),
        ];
        let rads = [opts.trunk_radius * 0.55, opts.trunk_radius * 0.32, opts.trunk_radius * 0.1];
        add_tapered_tube(&mut mesh, &pts, &rads, sides.max(4), bark_mat);
    }

    // Recursive branch stack: (origin, direction, length, radius, depth).
    let mut stack = vec![(Vec3::ZERO, Vec3::UP, opts.trunk_height.max(0.5), opts.trunk_radius.max(0.02), 0u32)];
    let max_depth = opts.branch_levels.min(4);
    let season_leaf_factor = match opts.season {
        Season::Spring => 0.85,
        Season::Summer => 1.0,
        Season::Autumn => 0.7,
        Season::Winter => 0.0,
    };

    while let Some((orig, dir, len, rad, depth)) = stack.pop() {
        branch_count += 1;
        let segs = if depth == 0 { 5 } else { 3 };
        let mut pts = Vec::with_capacity(segs + 1);
        let mut rads = Vec::with_capacity(segs + 1);
        let mut cur = orig;
        let mut d = dir.normalize();
        let step_len = len / segs as f32;
        for s in 0..=segs {
            let t = s as f32 / segs as f32;
            pts.push(cur);
            rads.push(rad * (1.0 - t * (1.0 - opts.taper.clamp(0.2, 0.95))));
            if s < segs {
                let jitter = Vec3::new((rng.f32() - 0.5) * 0.18, -opts.droop * t, (rng.f32() - 0.5) * 0.18);
                d = (d + jitter).normalize();
                cur += d * step_len;
            }
        }
        let tip = *pts.last().unwrap_or(&orig);
        add_tapered_tube(&mut mesh, &pts, &rads, (sides.saturating_sub(depth as usize)).max(3), bark_mat);

        if depth < max_depth {
            let n_ch = opts.branches_per_node.clamp(1, 6);
            let (u_ax, v_ax) = ortho_basis(d);
            let spread = opts.branch_angle_deg.clamp(10.0, 80.0).to_radians();
            for bi in 0..n_ch {
                let az = std::f32::consts::TAU * bi as f32 / n_ch as f32 + rng.f32() * 0.5;
                let radial = u_ax * az.cos() + v_ax * az.sin();
                let child_dir = (d * spread.cos() + radial * spread.sin()).normalize();
                let start_t = 0.55 + 0.4 * (bi as f32 / n_ch.max(1) as f32);
                let start_idx = ((pts.len() - 1) as f32 * start_t).round() as usize;
                let start_pt = pts[start_idx.min(pts.len() - 1)];
                stack.push((
                    start_pt,
                    child_dir,
                    len * (0.58 + 0.15 * rng.f32()),
                    rad * opts.taper.clamp(0.3, 0.85),
                    depth + 1,
                ));
            }
        } else if season_leaf_factor > 0.0 {
            let cards_n = ((4.0 * season_leaf_factor * leaf_mult).round() as usize).max(1);
            leaf_cards += add_leaf_cluster(&mut mesh, tip, opts.leaf_size, cards_n, &mut rng, leaf_mat);
        }
    }

    (mesh, branch_count, leaf_cards)
}

fn ensure_material(doc: &mut ModelDocument, name: &str, color: [f32; 4], roughness: f32) -> u16 {
    if let Some(i) = doc.materials.iter().position(|m| m.name == name) {
        return i as u16;
    }
    let idx = doc.materials.len() as u16;
    doc.materials.push(ModelMaterial {
        name: name.into(),
        base_color: color,
        roughness,
        metallic: 0.0,
        ..Default::default()
    });
    idx
}

/// Generates procedural vegetation (trunk, roots, branches, seasonal foliage, and optional LODs).
pub fn apply_foliage(doc: &mut ModelDocument, opts: &FoliageOpts) -> Result<FoliageReport> {
    if opts.output_part.is_empty() {
        return Err(ModelError::invalid("foliage output_part cannot be empty"));
    }
    let bark_mat = ensure_material(doc, "Bark", [0.32, 0.22, 0.14, 1.0], 0.9);
    let leaf_color = match opts.season {
        Season::Spring => [0.42, 0.76, 0.28, 1.0],
        Season::Summer => [0.18, 0.52, 0.16, 1.0],
        Season::Autumn => [0.82, 0.36, 0.09, 1.0],
        Season::Winter => [0.55, 0.52, 0.48, 1.0],
    };
    let leaf_mat = ensure_material(doc, "Foliage", leaf_color, 0.75);

    let (mesh, branches, leaf_cards) = build_tree_mesh(opts, bark_mat, leaf_mat, 8, 1.0);
    let faces = mesh.face_count();
    if let Some(p) = doc.part_mut(&opts.output_part) {
        p.mesh = mesh;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), mesh));
    }

    for lod in 1..=opts.lod_levels.min(3) {
        let sides = (8usize.saturating_sub(lod as usize * 2)).max(3);
        let leaf_mult = 1.0 / (lod as f32 + 1.0);
        let (lod_mesh, _, _) = build_tree_mesh(opts, bark_mat, leaf_mat, sides, leaf_mult);
        let lod_name = format!("{}_LOD{lod}", opts.output_part);
        let mut part = ModelPart::new(lod_name.clone(), lod_mesh);
        part.role = PartRole::Lod(lod as u8);
        if let Some(p) = doc.part_mut(&lod_name) {
            *p = part;
        } else {
            doc.parts.push(part);
        }
    }

    Ok(FoliageReport { branches, leaf_cards, lods_created: opts.lod_levels.min(3), faces })
}
