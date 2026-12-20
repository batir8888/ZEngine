//! M-57: Surface panelization — split surfaces into panels with technological seams,
//! recessed grooves, raised/inset frames, and semantic face tags.

use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bmesh::{FaceId, LoopData};
use crate::document::ModelDocument;
use crate::select::{FaceQuery, select_faces};
use crate::{ModelError, Result};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanelizeOpts {
    pub part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces: Option<FaceQuery>,
    /// Gap/inset width of the technological seam around each panel.
    #[serde(default = "default_gap")]
    pub gap: f32,
    /// Depth of the seam groove (positive raises the panel above the seam; negative recesses the panel).
    #[serde(default = "default_groove")]
    pub groove_depth: f32,
    /// Optional inner frame width (0 = no inner frame).
    #[serde(default)]
    pub frame_width: f32,
    /// Depth offset of the inner panel center relative to the frame.
    #[serde(default)]
    pub frame_depth: f32,
    #[serde(default = "default_panel_tag")]
    pub panel_tag: String,
    #[serde(default = "default_seam_tag")]
    pub seam_tag: String,
    #[serde(default = "default_frame_tag")]
    pub frame_tag: String,
}

fn default_gap() -> f32 {
    0.02
}
fn default_groove() -> f32 {
    0.015
}
fn default_panel_tag() -> String {
    "panel".into()
}
fn default_seam_tag() -> String {
    "seam".into()
}
fn default_frame_tag() -> String {
    "frame".into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PanelizeReport {
    pub panels: usize,
    pub seam_faces: usize,
    pub frame_faces: usize,
}

fn inset_polygon(pts: &[Vec3], uvs: &[Vec2], center: Vec3, uv_center: Vec2, dist: f32) -> (Vec<Vec3>, Vec<Vec2>) {
    let mut avg_r = 0.0f32;
    for &p in pts {
        avg_r += (p - center).length();
    }
    avg_r = (avg_r / pts.len().max(1) as f32).max(1e-5);
    let t = (dist / avg_r).clamp(0.0, 0.85);
    let out_p = pts.iter().map(|&p| p + (center - p) * t).collect();
    let out_uv =
        uvs.iter().map(|&uv| Vec2::new(uv.x + (uv_center.x - uv.x) * t, uv.y + (uv_center.y - uv.y) * t)).collect();
    (out_p, out_uv)
}

/// Applies panelization to `opts.part` in `doc`.
pub fn apply_panelize(doc: &mut ModelDocument, opts: &PanelizeOpts) -> Result<PanelizeReport> {
    let part_idx = doc
        .parts
        .iter()
        .position(|p| p.name == opts.part)
        .ok_or_else(|| ModelError::not_found(format!("part '{}' not found", opts.part)))?;
    let mesh = &mut doc.parts[part_idx].mesh;

    let target_faces: Vec<FaceId> = match &opts.faces {
        Some(q) => select_faces(mesh, q)?,
        None => mesh.face_ids().collect(),
    };
    if target_faces.is_empty() {
        return Err(ModelError::selection("panelize matched 0 faces"));
    }

    struct FaceSnapshot {
        id: FaceId,
        pts: Vec<Vec3>,
        uvs: Vec<Vec2>,
        normal: Vec3,
        material: u16,
        smooth: bool,
    }

    let mut snaps = Vec::with_capacity(target_faces.len());
    for fid in target_faces {
        let Some(f) = mesh.face(fid) else { continue };
        let pts: Vec<Vec3> = f.verts.iter().filter_map(|&v| mesh.vert(v).map(|x| x.pos)).collect();
        if pts.len() < 3 {
            continue;
        }
        let uvs: Vec<Vec2> = (0..pts.len()).map(|i| f.loops.get(i).map_or(Vec2::default(), |l| l.uv)).collect();
        snaps.push(FaceSnapshot {
            id: fid,
            pts,
            uvs,
            normal: mesh.face_normal(fid),
            material: f.material,
            smooth: f.smooth,
        });
    }

    let mut panel_faces = Vec::new();
    let mut seam_faces = Vec::new();
    let mut frame_faces = Vec::new();

    for snap in snaps {
        let n = snap.pts.len();
        let center = snap.pts.iter().copied().fold(Vec3::ZERO, |a, b| a + b) / n as f32;
        let uv_sum = snap.uvs.iter().copied().fold(Vec2::default(), |a, b| a + b);
        let uv_center = Vec2::new(uv_sum.x / n as f32, uv_sum.y / n as f32);

        mesh.remove_face(snap.id);

        // Outer ring (on original boundary).
        let outer_v: Vec<_> = snap.pts.iter().map(|&p| mesh.add_vert(p)).collect();

        // Inner seam ring (inset by `gap`, at original depth).
        let (seam_pts, seam_uvs) = inset_polygon(&snap.pts, &snap.uvs, center, uv_center, opts.gap.max(1e-4));
        let seam_v: Vec<_> = seam_pts.iter().map(|&p| mesh.add_vert(p)).collect();

        // Raised/recessed panel perimeter ring.
        let raised_pts: Vec<Vec3> = seam_pts.iter().map(|&p| p + snap.normal * opts.groove_depth).collect();
        let raised_v: Vec<_> = raised_pts.iter().map(|&p| mesh.add_vert(p)).collect();

        // Connect outer -> seam (bezel/gap) and seam -> raised (groove walls).
        for i in 0..n {
            let j = (i + 1) % n;
            let l_gap = [
                LoopData { uv: snap.uvs[i], ..Default::default() },
                LoopData { uv: snap.uvs[j], ..Default::default() },
                LoopData { uv: seam_uvs[j], ..Default::default() },
                LoopData { uv: seam_uvs[i], ..Default::default() },
            ];
            if let Ok(f) =
                mesh.add_face(&[outer_v[i], outer_v[j], seam_v[j], seam_v[i]], Some(&l_gap), snap.material, false)
            {
                seam_faces.push(f);
            }
            let l_wall = [
                LoopData { uv: seam_uvs[i], ..Default::default() },
                LoopData { uv: seam_uvs[j], ..Default::default() },
                LoopData { uv: seam_uvs[j], ..Default::default() },
                LoopData { uv: seam_uvs[i], ..Default::default() },
            ];
            if let Ok(f) =
                mesh.add_face(&[seam_v[i], seam_v[j], raised_v[j], raised_v[i]], Some(&l_wall), snap.material, false)
            {
                seam_faces.push(f);
            }
        }

        if opts.frame_width > 1e-5 {
            let (inner_pts_flat, inner_uvs) = inset_polygon(
                &raised_pts,
                &seam_uvs,
                center + snap.normal * opts.groove_depth,
                uv_center,
                opts.frame_width,
            );
            let inner_v_top: Vec<_> = inner_pts_flat.iter().map(|&p| mesh.add_vert(p)).collect();
            let inner_pts_depth: Vec<Vec3> =
                inner_pts_flat.iter().map(|&p| p + snap.normal * opts.frame_depth).collect();
            let inner_v_bot: Vec<_> = inner_pts_depth.iter().map(|&p| mesh.add_vert(p)).collect();

            for i in 0..n {
                let j = (i + 1) % n;
                let l_frame = [
                    LoopData { uv: seam_uvs[i], ..Default::default() },
                    LoopData { uv: seam_uvs[j], ..Default::default() },
                    LoopData { uv: inner_uvs[j], ..Default::default() },
                    LoopData { uv: inner_uvs[i], ..Default::default() },
                ];
                if let Ok(f) = mesh.add_face(
                    &[raised_v[i], raised_v[j], inner_v_top[j], inner_v_top[i]],
                    Some(&l_frame),
                    snap.material,
                    false,
                ) {
                    frame_faces.push(f);
                }
                if opts.frame_depth.abs() > 1e-5 {
                    let l_step = [
                        LoopData { uv: inner_uvs[i], ..Default::default() },
                        LoopData { uv: inner_uvs[j], ..Default::default() },
                        LoopData { uv: inner_uvs[j], ..Default::default() },
                        LoopData { uv: inner_uvs[i], ..Default::default() },
                    ];
                    if let Ok(f) = mesh.add_face(
                        &[inner_v_top[i], inner_v_top[j], inner_v_bot[j], inner_v_bot[i]],
                        Some(&l_step),
                        snap.material,
                        false,
                    ) {
                        frame_faces.push(f);
                    }
                }
            }
            let cap_v = if opts.frame_depth.abs() > 1e-5 { &inner_v_bot } else { &inner_v_top };
            let cap_loops: Vec<_> = inner_uvs.iter().map(|&uv| LoopData { uv, ..Default::default() }).collect();
            if let Ok(f) = mesh.add_face(cap_v, Some(&cap_loops), snap.material, snap.smooth) {
                panel_faces.push(f);
            }
        } else {
            let cap_loops: Vec<_> = seam_uvs.iter().map(|&uv| LoopData { uv, ..Default::default() }).collect();
            if let Ok(f) = mesh.add_face(&raised_v, Some(&cap_loops), snap.material, snap.smooth) {
                panel_faces.push(f);
            }
        }
    }

    if !opts.panel_tag.is_empty() && !panel_faces.is_empty() {
        mesh.tag_faces(&opts.panel_tag, &panel_faces);
    }
    if !opts.seam_tag.is_empty() && !seam_faces.is_empty() {
        mesh.tag_faces(&opts.seam_tag, &seam_faces);
    }
    if !opts.frame_tag.is_empty() && !frame_faces.is_empty() {
        mesh.tag_faces(&opts.frame_tag, &frame_faces);
    }

    Ok(PanelizeReport { panels: panel_faces.len(), seam_faces: seam_faces.len(), frame_faces: frame_faces.len() })
}
