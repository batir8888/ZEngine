//! M-90 (game attachment sockets) & M-91 (automatic pivot selection: center of mass,
//! base center, rotation axis, or surface contact point).

use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::document::{ModelDocument, PartRole};
use crate::ops::Axis;
use crate::{ModelError, Result};

// ------------------------------------------------------------------ M-90: Game sockets

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SocketKind {
    #[default]
    Grip,
    Seat,
    Accessory,
    Mechanism,
    Custom,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GameSocket {
    pub name: String,
    #[serde(default)]
    pub kind: SocketKind,
    #[serde(default)]
    pub position: [f32; 3],
    #[serde(default)]
    pub rotation_deg: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_part: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bone: Option<String>,
}

/// Creates or updates a named socket in `doc` (persisted as a zero-geometry socket locator part
/// named `"Socket_<name>"` or metadata entry so it exports cleanly into GLB/prefabs/scenes).
pub fn add_socket(doc: &mut ModelDocument, socket: &GameSocket) -> Result<String> {
    if socket.name.is_empty() {
        return Err(ModelError::invalid("socket name cannot be empty"));
    }
    let part_name = format!("Socket_{}", socket.name);
    let mut part = crate::document::ModelPart::new(part_name.clone(), crate::bmesh::BMesh::new());
    part.parent = socket.parent_part.clone();
    part.position = Vec3::new(socket.position[0], socket.position[1], socket.position[2]);
    part.rotation_deg = Vec3::new(socket.rotation_deg[0], socket.rotation_deg[1], socket.rotation_deg[2]);
    part.visible = true;
    if let Some(existing) = doc.part_mut(&part_name) {
        *existing = part;
    } else {
        doc.parts.push(part);
    }
    Ok(part_name)
}

/// Extracts all socket locator parts from `doc`.
pub fn list_sockets(doc: &ModelDocument) -> Vec<GameSocket> {
    doc.parts
        .iter()
        .filter_map(|p| {
            let name = p.name.strip_prefix("Socket_")?;
            Some(GameSocket {
                name: name.to_owned(),
                kind: SocketKind::Custom,
                position: [p.position.x, p.position.y, p.position.z],
                rotation_deg: [p.rotation_deg.x, p.rotation_deg.y, p.rotation_deg.z],
                parent_part: p.parent.clone(),
                bone: None,
            })
        })
        .collect()
}

// ------------------------------------------------------------------ M-91: Automatic pivot

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PivotMode {
    /// Area-weighted centroid across all visible geometry.
    CenterOfMass,
    /// Horizontal center at minimum Y (`[cx, min_y, cz]`), ideal for standing props/characters.
    BaseCenter,
    /// Center of the cross-section perpendicular to `axis` (with `axis` coordinate at bounding center).
    RotationAxis {
        #[serde(default = "default_axis_y")]
        axis: Axis,
    },
    /// Extreme contact point along `direction` (e.g. `[0, -1, 0]` for floor contact, `[0, 0, -1]` for wall mount).
    ContactPoint { direction: [f32; 3] },
}

fn default_axis_y() -> Axis {
    Axis::Y
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PivotOpts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    pub mode: PivotMode,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PivotReport {
    pub pivot: [f32; 3],
    pub verts_shifted: usize,
}

/// Computes the target pivot point and translates geometry/bones/sockets so that point becomes `(0, 0, 0)`.
pub fn apply_pivot(doc: &mut ModelDocument, opts: &PivotOpts) -> Result<PivotReport> {
    let target_indices: Vec<usize> = if let Some(ref name) = opts.part {
        let i = doc
            .parts
            .iter()
            .position(|p| p.name == *name)
            .ok_or_else(|| ModelError::not_found(format!("part '{name}' not found")))?;
        vec![i]
    } else {
        doc.parts
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly) && p.mesh.vert_count() > 0
            })
            .map(|(i, _)| i)
            .collect()
    };
    if target_indices.is_empty() {
        return Err(ModelError::invalid("no geometry found to compute pivot"));
    }

    let mut mn = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut mx = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut com_sum = Vec3::ZERO;
    let mut area_sum = 0.0f32;
    let mut contact_best = Vec3::ZERO;
    let mut contact_dot = f32::NEG_INFINITY;
    let contact_dir = match &opts.mode {
        PivotMode::ContactPoint { direction } => Vec3::new(direction[0], direction[1], direction[2]).normalize(),
        _ => Vec3::ZERO,
    };

    for &pi in &target_indices {
        let mesh = &doc.parts[pi].mesh;
        for f in mesh.face_ids() {
            let a = mesh.face_area(f).max(1e-6);
            com_sum += mesh.face_center(f) * a;
            area_sum += a;
        }
        for v in mesh.vert_ids() {
            if let Some(vert) = mesh.vert(v) {
                let p = vert.pos;
                mn = Vec3::new(mn.x.min(p.x), mn.y.min(p.y), mn.z.min(p.z));
                mx = Vec3::new(mx.x.max(p.x), mx.y.max(p.y), mx.z.max(p.z));
                if matches!(opts.mode, PivotMode::ContactPoint { .. }) {
                    let d = p.dot(contact_dir);
                    if d > contact_dot {
                        contact_dot = d;
                        contact_best = p;
                    }
                }
            }
        }
    }

    let center = (mn + mx) * 0.5;
    let pivot = match &opts.mode {
        PivotMode::CenterOfMass => {
            if area_sum > 1e-6 {
                com_sum / area_sum
            } else {
                center
            }
        }
        PivotMode::BaseCenter => Vec3::new(center.x, mn.y, center.z),
        PivotMode::RotationAxis { axis } => match axis {
            Axis::X => Vec3::new(mn.x, center.y, center.z),
            Axis::Y => Vec3::new(center.x, mn.y, center.z),
            Axis::Z => Vec3::new(center.x, center.y, mn.z),
        },
        PivotMode::ContactPoint { .. } => contact_best,
    };

    let mut verts_shifted = 0usize;
    if opts.part.is_some() {
        for &pi in &target_indices {
            let vids: Vec<_> = doc.parts[pi].mesh.vert_ids().collect();
            for v in vids {
                if let Some(vert) = doc.parts[pi].mesh.vert_mut(v) {
                    vert.pos -= pivot;
                    verts_shifted += 1;
                }
            }
        }
    } else {
        for p in &mut doc.parts {
            if p.mesh.vert_count() == 0 && p.name.starts_with("Socket_") {
                p.position -= pivot;
                continue;
            }
            let vids: Vec<_> = p.mesh.vert_ids().collect();
            for v in vids {
                if let Some(vert) = p.mesh.vert_mut(v) {
                    vert.pos -= pivot;
                    verts_shifted += 1;
                }
            }
        }
        for bone in &mut doc.skeleton.bones {
            bone.head[0] -= pivot.x;
            bone.head[1] -= pivot.y;
            bone.head[2] -= pivot.z;
            bone.tail[0] -= pivot.x;
            bone.tail[1] -= pivot.y;
            bone.tail[2] -= pivot.z;
        }
    }

    Ok(PivotReport { pivot: [pivot.x, pivot.y, pivot.z], verts_shifted })
}
