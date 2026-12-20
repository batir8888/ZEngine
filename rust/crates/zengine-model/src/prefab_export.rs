//! M-92 (automatic prefab assembly from a `.zmodel` with hierarchy, materials, colliders, LODs,
//! and game sockets) & M-93 (modular kit grid alignment and connector compatibility validation).

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use zengine_math::Vec3;

use crate::colliders::{ColliderGenKind, ColliderGenOpts, GeneratedCollider, generate_colliders};
use crate::document::{ModelDocument, PartRole};
use crate::sockets::{GameSocket, list_sockets};
use crate::{ModelError, Result};

// ------------------------------------------------------------------ M-92: Prefab from model

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PrefabBuildOpts {
    /// Model asset reference (GUID or project path) used for `#m{i}.0` / `#mat{m}` sub-asset refs.
    pub model_ref: String,
    #[serde(default = "default_collider")]
    pub collider: ColliderGenKind,
    #[serde(default = "default_true")]
    pub include_lods: bool,
    #[serde(default = "default_true")]
    pub include_sockets: bool,
    #[serde(default)]
    pub extra_sockets: Vec<GameSocket>,
}

fn default_collider() -> ColliderGenKind {
    ColliderGenKind::Box
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrefabBuildReport {
    pub prefab_json: Json,
    pub object_count: usize,
    pub collider_count: usize,
    pub lod_count: usize,
    pub socket_count: usize,
}

/// Builds a ZEngine `.prefab` JSON document from `doc` with hierarchy, materials, colliders, LODs, and sockets (`M-92`).
pub fn build_model_prefab(doc: &ModelDocument, opts: &PrefabBuildOpts) -> Result<PrefabBuildReport> {
    let mut objects: Vec<Json> = Vec::new();
    let mut next_id = 1u64;
    let root_id = next_id;
    next_id += 1;

    let mut root_components: Vec<Json> = Vec::new();
    let mut lod_entries: Vec<Json> = Vec::new();
    let mut lod_count = 0usize;

    let visible_parts: Vec<_> =
        doc.parts.iter().enumerate().filter(|(_, p)| p.visible && p.mesh.face_count() > 0).collect();

    for (mesh_idx, (_, part)) in visible_parts.iter().enumerate() {
        let oid = next_id;
        next_id += 1;
        let mat_idx = part.mesh.face_ids().next().and_then(|f| part.mesh.face(f).map(|fc| fc.material)).unwrap_or(0);
        let mesh_ref = format!("{}#m{mesh_idx}.0", opts.model_ref);
        let mat_ref = format!("{}#mat{mat_idx}", opts.model_ref);

        objects.push(json!({
            "id": oid,
            "name": part.name,
            "parent": root_id,
            "transform": {
                "localPosition": [part.position.x, part.position.y, part.position.z],
                "localRotation": [part.rotation_deg.x, part.rotation_deg.y, part.rotation_deg.z],
                "localScale": [part.scale.x, part.scale.y, part.scale.z],
            },
            "components": [
                {
                    "type": "MeshRenderer",
                    "mesh": mesh_ref,
                    "material": mat_ref,
                }
            ]
        }));

        if opts.include_lods {
            let lod_h = match part.role {
                PartRole::Main => Some(0.45f32),
                PartRole::Lod(1) => Some(0.20f32),
                PartRole::Lod(2) => Some(0.08f32),
                PartRole::Lod(n) => Some((0.08f32 / n.max(1) as f32).max(0.01)),
                _ => None,
            };
            if let Some(height) = lod_h {
                lod_entries.push(json!({ "height": height, "renderers": [{ "$ref": oid }] }));
                lod_count += 1;
            }
        }
    }

    if opts.include_lods && lod_entries.len() > 1 {
        root_components.push(json!({
            "type": "LodGroup",
            "lods": lod_entries,
        }));
    }

    // Physics colliders (M-89).
    let coll_rep = generate_colliders(doc, &ColliderGenOpts { part: None, kind: opts.collider.clone() })?;
    let collider_count = coll_rep.colliders.len();
    for c in &coll_rep.colliders {
        match c {
            GeneratedCollider::Box { center, size, .. } => {
                root_components.push(json!({
                    "type": "BoxCollider",
                    "center": center,
                    "size": size,
                }));
            }
            GeneratedCollider::Capsule { center, radius, height, axis, .. } => {
                root_components.push(json!({
                    "type": "CapsuleCollider",
                    "center": center,
                    "radius": radius,
                    "height": height,
                    "direction": axis,
                }));
            }
            GeneratedCollider::ConvexHull { name, vertices, triangles } => {
                root_components.push(json!({
                    "type": "MeshCollider",
                    "convex": true,
                    "hullName": name,
                    "vertexCount": vertices.len(),
                    "triangleCount": triangles.len(),
                }));
            }
        }
    }

    // Game sockets (M-90).
    let mut socket_count = 0usize;
    if opts.include_sockets {
        let mut all_sockets = list_sockets(doc);
        all_sockets.extend(opts.extra_sockets.iter().cloned());
        for s in all_sockets {
            let sid = next_id;
            next_id += 1;
            objects.push(json!({
                "id": sid,
                "name": format!("Socket_{}", s.name),
                "parent": root_id,
                "tag": format!("{:?}", s.kind),
                "transform": {
                    "localPosition": s.position,
                    "localRotation": s.rotation_deg,
                    "localScale": [1.0, 1.0, 1.0],
                },
                "components": []
            }));
            socket_count += 1;
        }
    }

    let mut all_objects = vec![json!({
        "id": root_id,
        "name": doc.name,
        "parent": null,
        "transform": {
            "localPosition": [0.0, 0.0, 0.0],
            "localRotation": [0.0, 0.0, 0.0],
            "localScale": [1.0, 1.0, 1.0],
        },
        "components": root_components,
    })];
    all_objects.extend(objects);

    let object_count = all_objects.len();
    let prefab_json = json!({
        "version": 1,
        "modelRef": opts.model_ref,
        "objects": all_objects,
    });

    Ok(PrefabBuildReport { prefab_json, object_count, collider_count, lod_count, socket_count })
}

// ------------------------------------------------------------------ M-93: Modular kits

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModularConnector {
    pub part: String,
    pub name: String,
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ModularKitOpts {
    #[serde(default = "default_grid")]
    pub grid_size: f32,
    #[serde(default = "default_tol")]
    pub tolerance: f32,
    #[serde(default)]
    pub connectors: Vec<ModularConnector>,
}

fn default_grid() -> f32 {
    1.0
}
fn default_tol() -> f32 {
    0.01
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModularKitReport {
    pub parts_checked: usize,
    pub off_grid_parts: Vec<String>,
    pub compatible_pairs: Vec<(String, String)>,
    pub incompatible_pairs: Vec<String>,
    pub passed: bool,
}

/// Validates a modular kit's grid alignment and connector profile/orientation compatibility (`M-93`).
pub fn check_modular_kit(doc: &ModelDocument, opts: &ModularKitOpts) -> Result<ModularKitReport> {
    let grid = opts.grid_size.max(1e-3);
    let tol = opts.tolerance.max(1e-4);
    let mut parts_checked = 0usize;
    let mut off_grid_parts = Vec::new();

    for p in &doc.parts {
        if !p.visible || p.mesh.vert_count() == 0 {
            continue;
        }
        parts_checked += 1;
        let b = p.mesh.bounds();
        let size = b.max - b.min;
        let rem_x = (size.x / grid - (size.x / grid).round()).abs() * grid;
        let rem_y = (size.y / grid - (size.y / grid).round()).abs() * grid;
        let rem_z = (size.z / grid - (size.z / grid).round()).abs() * grid;
        if rem_x > tol || rem_y > tol || rem_z > tol {
            off_grid_parts.push(format!("{} (size {:.3}x{:.3}x{:.3})", p.name, size.x, size.y, size.z));
        }
    }

    let mut compatible_pairs = Vec::new();
    let mut incompatible_pairs = Vec::new();
    for i in 0..opts.connectors.len() {
        for j in (i + 1)..opts.connectors.len() {
            let a = &opts.connectors[i];
            let b = &opts.connectors[j];
            if a.part == b.part {
                continue;
            }
            let pa = Vec3::new(a.position[0], a.position[1], a.position[2]);
            let pb = Vec3::new(b.position[0], b.position[1], b.position[2]);
            let na = Vec3::new(a.normal[0], a.normal[1], a.normal[2]).normalize();
            let nb = Vec3::new(b.normal[0], b.normal[1], b.normal[2]).normalize();
            let dist = (pa - pb).length();
            let facing = na.dot(nb);
            let w_diff = (a.width - b.width).abs();
            let h_diff = (a.height - b.height).abs();

            if dist <= tol * 2.0 {
                if facing < -0.95 && w_diff <= tol && h_diff <= tol {
                    compatible_pairs.push((format!("{}:{}", a.part, a.name), format!("{}:{}", b.part, b.name)));
                } else {
                    incompatible_pairs.push(format!(
                        "{}:{} <-> {}:{} (dot={facing:.2}, dw={w_diff:.3}, dh={h_diff:.3})",
                        a.part, a.name, b.part, b.name
                    ));
                }
            }
        }
    }

    if parts_checked == 0 {
        return Err(ModelError::invalid("modular kit check found no visible parts"));
    }
    let passed = off_grid_parts.is_empty() && incompatible_pairs.is_empty();
    Ok(ModularKitReport { parts_checked, off_grid_parts, compatible_pairs, incompatible_pairs, passed })
}
