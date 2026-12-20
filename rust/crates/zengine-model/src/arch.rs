//! M-58: Procedural architecture — floorplan walls, multi-story facades, door/window openings,
//! staircases with railings, and flat/gable/hip/shed roofs.

use serde::{Deserialize, Serialize};
use zengine_math::{Mat4, Quat, Vec3};

use crate::bmesh::BMesh;
use crate::document::{ModelDocument, ModelPart};
use crate::primitives;
use crate::{ModelError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OpeningKind {
    Door,
    Window,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WallOpening {
    /// Wall edge index in `footprint` (`0..footprint.len()`).
    pub wall_index: usize,
    #[serde(default)]
    pub floor: u32,
    pub kind: OpeningKind,
    /// Horizontal center offset along the wall in `[0, 1]`.
    #[serde(default = "default_half")]
    pub position_t: f32,
    #[serde(default = "default_opening_w")]
    pub width: f32,
    #[serde(default = "default_opening_h")]
    pub height: f32,
    /// Height of sill above floor slab (ignored for doors, which start at 0).
    #[serde(default = "default_sill")]
    pub sill_height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "style", rename_all = "snake_case")]
pub enum RoofStyle {
    Flat {
        #[serde(default = "default_parapet")]
        parapet_height: f32,
    },
    Gable {
        #[serde(default = "default_pitch")]
        pitch_deg: f32,
        #[serde(default = "default_overhang")]
        overhang: f32,
    },
    Hip {
        #[serde(default = "default_pitch")]
        pitch_deg: f32,
        #[serde(default = "default_overhang")]
        overhang: f32,
    },
    Shed {
        #[serde(default = "default_shed_pitch")]
        pitch_deg: f32,
        #[serde(default = "default_overhang")]
        overhang: f32,
    },
}

impl Default for RoofStyle {
    fn default() -> Self {
        Self::Gable { pitch_deg: 30.0, overhang: 0.3 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StairSpec {
    #[serde(default)]
    pub origin: [f32; 3],
    #[serde(default)]
    pub yaw_deg: f32,
    #[serde(default = "default_stair_w")]
    pub width: f32,
    #[serde(default = "default_floor_h")]
    pub total_rise: f32,
    #[serde(default = "default_stair_run")]
    pub total_run: f32,
    #[serde(default = "default_steps")]
    pub steps: u32,
    #[serde(default = "default_true")]
    pub railings: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ArchOpts {
    pub output_part: String,
    /// 2D floorplan polygon in XZ (`[x, z]`), counter-clockwise or clockwise. Defaults to 6x4 m rectangle.
    #[serde(default = "default_footprint")]
    pub footprint: Vec<[f32; 2]>,
    #[serde(default = "default_one_u32")]
    pub floors: u32,
    #[serde(default = "default_floor_h")]
    pub floor_height: f32,
    #[serde(default = "default_wall_t")]
    pub wall_thickness: f32,
    #[serde(default = "default_cornice")]
    pub cornice_depth: f32,
    #[serde(default)]
    pub openings: Vec<WallOpening>,
    #[serde(default)]
    pub roof: RoofStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stairs: Option<StairSpec>,
}

fn default_footprint() -> Vec<[f32; 2]> {
    vec![[-3.0, -2.0], [3.0, -2.0], [3.0, 2.0], [-3.0, 2.0]]
}
fn default_one_u32() -> u32 {
    1
}
fn default_floor_h() -> f32 {
    3.0
}
fn default_wall_t() -> f32 {
    0.25
}
fn default_cornice() -> f32 {
    0.12
}
fn default_half() -> f32 {
    0.5
}
fn default_opening_w() -> f32 {
    1.1
}
fn default_opening_h() -> f32 {
    1.4
}
fn default_sill() -> f32 {
    0.9
}
fn default_parapet() -> f32 {
    0.4
}
fn default_pitch() -> f32 {
    30.0
}
fn default_shed_pitch() -> f32 {
    15.0
}
fn default_overhang() -> f32 {
    0.3
}
fn default_stair_w() -> f32 {
    1.2
}
fn default_stair_run() -> f32 {
    3.6
}
fn default_steps() -> u32 {
    12
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ArchReport {
    pub walls: usize,
    pub floors: u32,
    pub openings: usize,
    pub faces: usize,
}

fn add_box(out: &mut BMesh, size: Vec3, center: Vec3, rot: Quat) {
    if size.x <= 1e-4 || size.y <= 1e-4 || size.z <= 1e-4 {
        return;
    }
    let mut b = primitives::cube(size, Vec3::ZERO, 1);
    let mat = Mat4::trs(center, rot, Vec3::ONE);
    for v in b.vert_ids().collect::<Vec<_>>() {
        if let Some(vert) = b.vert_mut(v) {
            vert.pos = mat.transform_point(vert.pos);
        }
    }
    out.append(&b, 0);
}

fn add_wall_segment(
    out: &mut BMesh,
    a: Vec3,
    b: Vec3,
    y0: f32,
    height: f32,
    thickness: f32,
    openings: &[&WallOpening],
) {
    let delta = b - a;
    let len = (delta.x * delta.x + delta.z * delta.z).sqrt();
    if len < 1e-4 {
        return;
    }
    let dir = Vec3::new(delta.x / len, 0.0, delta.z / len);
    let yaw_deg = (-dir.z).atan2(dir.x).to_degrees();
    let rot = Quat::angle_axis(yaw_deg, Vec3::UP);

    // Collect sorted non-overlapping horizontal spans for openings.
    let mut spans: Vec<(f32, f32, f32, f32)> = openings
        .iter()
        .map(|o| {
            let cx = o.position_t.clamp(0.05, 0.95) * len;
            let hw = (o.width * 0.5).min(len * 0.4);
            let x0 = (cx - hw).max(0.05);
            let x1 = (cx + hw).min(len - 0.05);
            let oy0 = if o.kind == OpeningKind::Door { 0.0 } else { o.sill_height.clamp(0.1, height - 0.3) };
            let oy1 = (oy0 + o.height).min(height - 0.15);
            (x0, x1, oy0, oy1)
        })
        .filter(|&(x0, x1, oy0, oy1)| x1 > x0 + 0.05 && oy1 > oy0 + 0.05)
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));

    let place_local = |out: &mut BMesh, lx0: f32, lx1: f32, ly0: f32, ly1: f32, t: f32| {
        let w = lx1 - lx0;
        let h = ly1 - ly0;
        if w <= 1e-4 || h <= 1e-4 {
            return;
        }
        let mid_x = 0.5 * (lx0 + lx1);
        let mid_y = y0 + 0.5 * (ly0 + ly1);
        let world_center = Vec3::new(a.x + dir.x * mid_x, mid_y, a.z + dir.z * mid_x);
        add_box(out, Vec3::new(w, h, t), world_center, rot);
    };

    let mut cursor = 0.0f32;
    for (x0, x1, oy0, oy1) in spans {
        let x0 = x0.max(cursor);
        if x0 > cursor + 1e-3 {
            place_local(out, cursor, x0, 0.0, height, thickness);
        }
        if x1 > x0 + 1e-3 {
            // Below opening (sill wall) and above opening (lintel wall).
            if oy0 > 1e-3 {
                place_local(out, x0, x1, 0.0, oy0, thickness);
            }
            if oy1 < height - 1e-3 {
                place_local(out, x0, x1, oy1, height, thickness);
            }
            // Frame jambs, sill, and head.
            let frame_t = thickness + 0.04;
            let frame_w = 0.06;
            place_local(out, x0, (x0 + frame_w).min(x1), oy0, oy1, frame_t);
            place_local(out, (x1 - frame_w).max(x0), x1, oy0, oy1, frame_t);
            place_local(out, x0, x1, (oy1 - frame_w).max(oy0), oy1, frame_t);
            if oy0 > 1e-3 {
                place_local(out, x0, x1, oy0, (oy0 + frame_w).min(oy1), frame_t);
            }
            cursor = x1;
        }
    }
    if len > cursor + 1e-3 {
        place_local(out, cursor, len, 0.0, height, thickness);
    }
}

fn add_stairs(out: &mut BMesh, s: &StairSpec) {
    let steps = s.steps.max(1);
    let step_rise = s.total_rise / steps as f32;
    let step_run = s.total_run / steps as f32;
    let rot = Quat::angle_axis(s.yaw_deg, Vec3::UP);
    let orig = Vec3::new(s.origin[0], s.origin[1], s.origin[2]);
    let to_world = |local: Vec3| orig + Mat4::trs(Vec3::ZERO, rot, Vec3::ONE).transform_point(local);

    for i in 0..steps {
        let h = step_rise * (i + 1) as f32;
        let z = step_run * (i as f32 + 0.5);
        add_box(out, Vec3::new(s.width, h, step_run), to_world(Vec3::new(0.0, h * 0.5, z)), rot);
    }

    if s.railings {
        let slope_len = (s.total_rise * s.total_rise + s.total_run * s.total_run).sqrt();
        let pitch_deg = (-s.total_rise).atan2(s.total_run).to_degrees();
        let rail_rot = rot * Quat::angle_axis(pitch_deg, Vec3::RIGHT);
        for side in [-0.5, 0.5] {
            let x = side * (s.width - 0.06);
            // Posts at start and end.
            add_box(out, Vec3::new(0.06, 1.0, 0.06), to_world(Vec3::new(x, 0.5, 0.05)), rot);
            add_box(
                out,
                Vec3::new(0.06, 1.0, 0.06),
                to_world(Vec3::new(x, s.total_rise + 0.5, s.total_run - 0.05)),
                rot,
            );
            // Top handrail.
            add_box(
                out,
                Vec3::new(0.06, 0.06, slope_len),
                to_world(Vec3::new(x, s.total_rise * 0.5 + 1.0, s.total_run * 0.5)),
                rail_rot,
            );
        }
    }
}

/// Generates a procedural architectural building and stores it in `opts.output_part`.
pub fn apply_architecture(doc: &mut ModelDocument, opts: &ArchOpts) -> Result<ArchReport> {
    if opts.footprint.len() < 3 {
        return Err(ModelError::invalid("architecture footprint requires at least 3 points"));
    }
    let floors = opts.floors.max(1);
    let fh = opts.floor_height.max(1.5);
    let wt = opts.wall_thickness.max(0.05);
    let mut out = BMesh::new();

    // Compute footprint AABB for floor slabs and roofs.
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
    for &[x, z] in &opts.footprint {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_z = min_z.min(z);
        max_z = max_z.max(z);
    }
    let span_x = (max_x - min_x).max(0.5);
    let span_z = (max_z - min_z).max(0.5);
    let cx = 0.5 * (min_x + max_x);
    let cz = 0.5 * (min_z + max_z);

    let wall_count = opts.footprint.len();
    for floor in 0..floors {
        let y0 = floor as f32 * fh;
        // Floor slab.
        add_box(&mut out, Vec3::new(span_x + wt, 0.15, span_z + wt), Vec3::new(cx, y0 + 0.075, cz), Quat::IDENTITY);
        // Perimeter walls.
        for wi in 0..wall_count {
            let p0 = opts.footprint[wi];
            let p1 = opts.footprint[(wi + 1) % wall_count];
            let a = Vec3::new(p0[0], 0.0, p0[1]);
            let b = Vec3::new(p1[0], 0.0, p1[1]);
            let wall_ops: Vec<&WallOpening> =
                opts.openings.iter().filter(|o| o.wall_index == wi && o.floor == floor).collect();
            add_wall_segment(&mut out, a, b, y0, fh, wt, &wall_ops);
        }
        // Facade cornice belt at top of floor.
        if opts.cornice_depth > 1e-4 {
            let cd = opts.cornice_depth;
            add_box(
                &mut out,
                Vec3::new(span_x + wt + cd * 2.0, 0.14, span_z + wt + cd * 2.0),
                Vec3::new(cx, y0 + fh - 0.07, cz),
                Quat::IDENTITY,
            );
        }
    }

    // Roof.
    let roof_y = floors as f32 * fh;
    match &opts.roof {
        RoofStyle::Flat { parapet_height } => {
            add_box(
                &mut out,
                Vec3::new(span_x + wt, 0.2, span_z + wt),
                Vec3::new(cx, roof_y + 0.1, cz),
                Quat::IDENTITY,
            );
            if *parapet_height > 0.01 {
                for wi in 0..wall_count {
                    let p0 = opts.footprint[wi];
                    let p1 = opts.footprint[(wi + 1) % wall_count];
                    add_wall_segment(
                        &mut out,
                        Vec3::new(p0[0], 0.0, p0[1]),
                        Vec3::new(p1[0], 0.0, p1[1]),
                        roof_y,
                        *parapet_height,
                        wt,
                        &[],
                    );
                }
            }
        }
        RoofStyle::Gable { pitch_deg, overhang } | RoofStyle::Hip { pitch_deg, overhang } => {
            let pitch = pitch_deg.clamp(5.0, 65.0).to_radians();
            let half_w = span_z * 0.5 + *overhang;
            let ridge_h = half_w * pitch.tan();
            let slope_len = (half_w * half_w + ridge_h * ridge_h).sqrt();
            let roof_len = span_x + wt + *overhang * 2.0;
            let thick = 0.18;
            for sign in [-1.0f32, 1.0] {
                let rot = Quat::angle_axis(sign * pitch_deg.clamp(5.0, 65.0), Vec3::RIGHT);
                let center = Vec3::new(cx, roof_y + ridge_h * 0.5, cz + sign * half_w * 0.5);
                add_box(&mut out, Vec3::new(roof_len, thick, slope_len), center, rot);
            }
            if matches!(opts.roof, RoofStyle::Hip { .. }) {
                let cap_len = (span_z + wt + *overhang * 2.0) * 0.6;
                add_box(
                    &mut out,
                    Vec3::new(roof_len * 0.7, ridge_h * 0.5, cap_len),
                    Vec3::new(cx, roof_y + ridge_h * 0.35, cz),
                    Quat::IDENTITY,
                );
            }
        }
        RoofStyle::Shed { pitch_deg, overhang } => {
            let pitch = pitch_deg.clamp(3.0, 45.0).to_radians();
            let full_z = span_z + wt + *overhang * 2.0;
            let rise = full_z * pitch.tan();
            let slope_len = (full_z * full_z + rise * rise).sqrt();
            let rot = Quat::angle_axis(pitch_deg.clamp(3.0, 45.0), Vec3::RIGHT);
            add_box(
                &mut out,
                Vec3::new(span_x + wt + *overhang * 2.0, 0.18, slope_len),
                Vec3::new(cx, roof_y + rise * 0.5, cz),
                rot,
            );
        }
    }

    if let Some(st) = &opts.stairs {
        add_stairs(&mut out, st);
    }

    let report = ArchReport {
        walls: wall_count * floors as usize,
        floors,
        openings: opts.openings.len(),
        faces: out.face_count(),
    };
    if let Some(p) = doc.part_mut(&opts.output_part) {
        p.mesh = out;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), out));
    }
    Ok(report)
}
