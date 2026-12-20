//! M-66: Trim sheets — atlas band descriptors and physical-size trim strip layout along paths
//! with mitered corners, end caps, and seamless closed-loop tiling.

use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{BMesh, LoopData, VertId};
use crate::document::{ModelDocument, ModelPart};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrimBand {
    pub name: String,
    /// Normalized V range `[v_min, v_max]` on the trim sheet atlas (`0..1`).
    pub v_min: f32,
    pub v_max: f32,
    /// Physical strip width in meters.
    #[serde(default = "default_width")]
    pub physical_width_m: f32,
    /// Physical repeat length along U (1.0 UV tile = `tile_length_m` meters).
    #[serde(default = "default_one")]
    pub tile_length_m: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrimSheetAtlas {
    pub name: String,
    #[serde(default = "default_one")]
    pub width_m: f32,
    #[serde(default = "default_one")]
    pub height_m: f32,
    pub bands: Vec<TrimBand>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrimCap {
    #[default]
    Flat,
    Open,
    Beveled,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TrimStripOpts {
    pub output_part: String,
    pub atlas: TrimSheetAtlas,
    pub band: String,
    pub path: Vec<[f32; 3]>,
    #[serde(default = "default_up")]
    pub normal: [f32; 3],
    #[serde(default)]
    pub thickness: f32,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub cap: TrimCap,
    #[serde(default)]
    pub material: u16,
}

fn default_width() -> f32 {
    0.15
}
fn default_one() -> f32 {
    1.0
}
fn default_up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TrimStripReport {
    pub length_m: f32,
    pub uv_repeats: f32,
    pub faces: usize,
}

/// Builds a mitered trim strip along `opts.path` mapped to the selected `TrimBand` in `opts.atlas`.
pub fn apply_trim_strip(doc: &mut ModelDocument, opts: &TrimStripOpts) -> Result<TrimStripReport> {
    if opts.path.len() < 2 {
        return Err(ModelError::invalid("trim_strip requires at least 2 path points"));
    }
    let band = opts.atlas.bands.iter().find(|b| b.name == opts.band).ok_or_else(|| {
        ModelError::not_found(format!("trim band '{}' not found in atlas '{}'", opts.band, opts.atlas.name))
    })?;

    let mut pts: Vec<Vec3> = opts.path.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect();
    let n_up = Vec3::new(opts.normal[0], opts.normal[1], opts.normal[2]).normalize();
    let half_w = band.physical_width_m.max(0.005) * 0.5;
    let thick = opts.thickness.max(0.0);

    // Compute cumulative arc length; for closed loops, snap repeat count to an integer for seamless UV.
    let seg_count = if opts.closed { pts.len() } else { pts.len() - 1 };
    let mut cum_len = vec![0.0f32; seg_count + 1];
    for i in 0..seg_count {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        cum_len[i + 1] = cum_len[i] + (b - a).length();
    }
    let total_len = *cum_len.last().unwrap_or(&0.0);
    if total_len < 1e-5 {
        return Err(ModelError::invalid("trim_strip path has zero length"));
    }
    let tile_len = band.tile_length_m.max(1e-3);
    let uv_repeats = if opts.closed { (total_len / tile_len).round().max(1.0) } else { total_len / tile_len };

    // Compute mitered side offsets at every station.
    let n_pts = pts.len();
    let mut sides: Vec<Vec3> = Vec::with_capacity(n_pts);
    for i in 0..n_pts {
        let prev_dir = if i > 0 {
            (pts[i] - pts[i - 1]).normalize()
        } else if opts.closed {
            (pts[0] - pts[n_pts - 1]).normalize()
        } else {
            (pts[1] - pts[0]).normalize()
        };
        let next_dir = if i + 1 < n_pts {
            (pts[i + 1] - pts[i]).normalize()
        } else if opts.closed {
            (pts[0] - pts[n_pts - 1]).normalize()
        } else {
            (pts[i] - pts[i - 1]).normalize()
        };
        let s0 = n_up.cross(prev_dir).normalize();
        let s1 = n_up.cross(next_dir).normalize();
        let miter = s0 + s1;
        let side = if miter.length() > 1e-4 {
            let m = miter.normalize();
            let scale = (1.0 / m.dot(s0).abs().max(0.35)).min(2.5);
            m * (half_w * scale)
        } else {
            s0 * half_w
        };
        sides.push(side);
    }

    if !opts.closed && opts.cap == TrimCap::Beveled && pts.len() >= 2 {
        // Slightly taper end widths for beveled caps.
        sides[0] *= 0.7;
        let last = sides.len() - 1;
        sides[last] *= 0.7;
        let _ = &mut pts;
    }

    let mut mesh = BMesh::new();
    // Create top (and optional bottom if thick > 0) vertex rows; duplicate final column on closed loops for UV seam.
    let col_count = seg_count + 1;
    let mut top_l: Vec<VertId> = Vec::with_capacity(col_count);
    let mut top_r: Vec<VertId> = Vec::with_capacity(col_count);
    let mut bot_l: Vec<VertId> = Vec::with_capacity(col_count);
    let mut bot_r: Vec<VertId> = Vec::with_capacity(col_count);

    for ci in 0..col_count {
        let pi = ci % n_pts;
        let p = pts[pi];
        let s = sides[pi];
        top_l.push(mesh.add_vert(p - s + n_up * thick));
        top_r.push(mesh.add_vert(p + s + n_up * thick));
        if thick > 1e-5 {
            bot_l.push(mesh.add_vert(p - s));
            bot_r.push(mesh.add_vert(p + s));
        }
    }

    let v0 = band.v_min.clamp(0.0, 1.0);
    let v1 = band.v_max.clamp(0.0, 1.0);
    for ci in 0..seg_count {
        let u0 = (cum_len[ci] / total_len) * uv_repeats;
        let u1 = (cum_len[ci + 1] / total_len) * uv_repeats;
        let loops = [
            LoopData { uv: Vec2::new(u0, v0), ..Default::default() },
            LoopData { uv: Vec2::new(u1, v0), ..Default::default() },
            LoopData { uv: Vec2::new(u1, v1), ..Default::default() },
            LoopData { uv: Vec2::new(u0, v1), ..Default::default() },
        ];
        let _ =
            mesh.add_face(&[top_l[ci], top_l[ci + 1], top_r[ci + 1], top_r[ci]], Some(&loops), opts.material, false);
        if thick > 1e-5 {
            let side_loops = [
                LoopData { uv: Vec2::new(u0, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u1, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u1, v0), ..Default::default() },
                LoopData { uv: Vec2::new(u0, v0), ..Default::default() },
            ];
            let _ = mesh.add_face(
                &[bot_l[ci], bot_l[ci + 1], top_l[ci + 1], top_l[ci]],
                Some(&side_loops),
                opts.material,
                false,
            );
            let _ = mesh.add_face(
                &[top_r[ci], top_r[ci + 1], bot_r[ci + 1], bot_r[ci]],
                Some(&side_loops),
                opts.material,
                false,
            );
        }
    }

    if !opts.closed && opts.cap != TrimCap::Open && thick > 1e-5 {
        let cap_loops = [
            LoopData { uv: Vec2::new(0.0, v0), ..Default::default() },
            LoopData { uv: Vec2::new(0.0, v1), ..Default::default() },
            LoopData { uv: Vec2::new(0.0, v1), ..Default::default() },
            LoopData { uv: Vec2::new(0.0, v0), ..Default::default() },
        ];
        let _ = mesh.add_face(&[bot_l[0], top_l[0], top_r[0], bot_r[0]], Some(&cap_loops), opts.material, false);
        let last = col_count - 1;
        let _ = mesh.add_face(
            &[bot_r[last], top_r[last], top_l[last], bot_l[last]],
            Some(&cap_loops),
            opts.material,
            false,
        );
    }

    let faces = mesh.face_count();
    if let Some(p) = doc.part_mut(&opts.output_part) {
        p.mesh = mesh;
    } else {
        doc.parts.push(ModelPart::new(opts.output_part.clone(), mesh));
    }

    Ok(TrimStripReport { length_m: total_len, uv_repeats, faces })
}
