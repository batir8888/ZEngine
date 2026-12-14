//! Standard glTF 2.0 binary (`.glb`) exporter matching ZEngine's exact coordinate conversion
//! (`zengine_anim::model::{flip_pos, flip_rot, flip_matrix}`):
//! ZEngine LH Y-up CW -> glTF RH Y-up CCW by mirroring X and swapping triangle winding `(a, b, c) -> (a, c, b)`.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};
use zengine_assets::Mesh;
use zengine_math::{Mat4, Quat, Vec3};

use crate::document::{ModelDocument, PartRole, TextureSlot};
use crate::{ModelError, Result};

#[inline]
fn flip_pos(v: Vec3) -> [f32; 3] {
    [-v.x, v.y, v.z]
}

#[inline]
fn flip_rot(q: Quat) -> [f32; 4] {
    [q.x, -q.y, -q.z, q.w]
}

#[inline]
fn flip_matrix_to_col_major(m: &Mat4) -> [f32; 16] {
    let f = [-1.0f32, 1.0, 1.0, 1.0];
    let mut out = [0.0f32; 16];
    for i in 0..4 {
        for j in 0..4 {
            out[i * 4 + j] = m.m[i][j] * f[i] * f[j];
        }
    }
    out
}

struct BinBuilder {
    bytes: Vec<u8>,
    buffer_views: Vec<Value>,
    accessors: Vec<Value>,
}

impl BinBuilder {
    fn new() -> Self {
        Self { bytes: Vec::new(), buffer_views: Vec::new(), accessors: Vec::new() }
    }

    fn align4(&mut self) {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
    }

    fn push_raw(&mut self, data: &[u8], target: Option<u32>) -> usize {
        self.align4();
        let offset = self.bytes.len();
        self.bytes.extend_from_slice(data);
        let mut bv = json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": data.len(),
        });
        if let Some(t) = target {
            bv["target"] = json!(t);
        }
        let idx = self.buffer_views.len();
        self.buffer_views.push(bv);
        idx
    }

    fn push_vec3(&mut self, data: &[[f32; 3]], with_bounds: bool) -> usize {
        let mut raw = Vec::with_capacity(data.len() * 12);
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for v in data {
            for k in 0..3 {
                raw.extend_from_slice(&v[k].to_le_bytes());
                mn[k] = mn[k].min(v[k]);
                mx[k] = mx[k].max(v[k]);
            }
        }
        let bv = self.push_raw(&raw, Some(34962));
        let mut acc = json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": data.len(),
            "type": "VEC3",
        });
        if with_bounds && !data.is_empty() {
            acc["min"] = json!(mn);
            acc["max"] = json!(mx);
        }
        let idx = self.accessors.len();
        self.accessors.push(acc);
        idx
    }

    fn push_vec2(&mut self, data: &[[f32; 2]]) -> usize {
        let mut raw = Vec::with_capacity(data.len() * 8);
        for v in data {
            raw.extend_from_slice(&v[0].to_le_bytes());
            raw.extend_from_slice(&v[1].to_le_bytes());
        }
        let bv = self.push_raw(&raw, Some(34962));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": data.len(),
            "type": "VEC2",
        }));
        idx
    }

    fn push_vec4_f32(&mut self, data: &[[f32; 4]]) -> usize {
        let mut raw = Vec::with_capacity(data.len() * 16);
        for v in data {
            for c in v {
                raw.extend_from_slice(&c.to_le_bytes());
            }
        }
        let bv = self.push_raw(&raw, Some(34962));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": data.len(),
            "type": "VEC4",
        }));
        idx
    }

    fn push_vec4_u8(&mut self, data: &[[u8; 4]]) -> usize {
        let mut raw = Vec::with_capacity(data.len() * 4);
        for v in data {
            raw.extend_from_slice(v);
        }
        let bv = self.push_raw(&raw, Some(34962));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5121,
            "count": data.len(),
            "type": "VEC4",
        }));
        idx
    }

    fn push_indices_u32(&mut self, data: &[u32]) -> usize {
        let mut raw = Vec::with_capacity(data.len() * 4);
        for &i in data {
            raw.extend_from_slice(&i.to_le_bytes());
        }
        let bv = self.push_raw(&raw, Some(34963));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5125,
            "count": data.len(),
            "type": "SCALAR",
        }));
        idx
    }

    fn push_mat4(&mut self, mats: &[[f32; 16]]) -> usize {
        let mut raw = Vec::with_capacity(mats.len() * 64);
        for m in mats {
            for c in m {
                raw.extend_from_slice(&c.to_le_bytes());
            }
        }
        let bv = self.push_raw(&raw, None);
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": mats.len(),
            "type": "MAT4",
        }));
        idx
    }
}

/// Exports a `ModelDocument` into a glTF 2.0 binary (`.glb`) byte vector.
pub fn export_glb_bytes(doc: &ModelDocument) -> Result<Vec<u8>> {
    let mut bin = BinBuilder::new();

    // 1. Embedded textures -> glTF images & textures
    let mut gltf_images = Vec::new();
    let mut gltf_textures = Vec::new();
    for tex in &doc.textures {
        let bv = bin.push_raw(&tex.png_bytes, None);
        let img_idx = gltf_images.len();
        gltf_images.push(json!({
            "name": tex.name,
            "mimeType": tex.mime,
            "bufferView": bv,
        }));
        gltf_textures.push(json!({
            "name": tex.name,
            "source": img_idx,
        }));
    }

    // 2. Materials
    let mut gltf_materials = Vec::new();
    for mat in &doc.materials {
        let mut pbr = json!({
            "baseColorFactor": mat.base_color,
            "metallicFactor": mat.metallic,
            "roughnessFactor": mat.roughness,
        });
        if let Some(TextureSlot::Embedded(idx)) = &mat.albedo_texture
            && *idx < gltf_textures.len()
        {
            pbr["baseColorTexture"] = json!({ "index": idx });
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.metallic_roughness_texture
            && *idx < gltf_textures.len()
        {
            pbr["metallicRoughnessTexture"] = json!({ "index": idx });
        }
        let mut m = json!({
            "name": mat.name,
            "pbrMetallicRoughness": pbr,
            "doubleSided": mat.double_sided,
        });
        if mat.emissive != [0.0, 0.0, 0.0] {
            m["emissiveFactor"] = json!(mat.emissive);
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.normal_texture
            && *idx < gltf_textures.len()
        {
            m["normalTexture"] = json!({ "index": idx });
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.occlusion_texture
            && *idx < gltf_textures.len()
        {
            m["occlusionTexture"] = json!({ "index": idx });
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.height_texture
            && *idx < gltf_textures.len()
        {
            m["extras"] = json!({"zengineHeightTexture": {"index":idx}});
        }
        gltf_materials.push(m);
    }

    // 3. Nodes, meshes & optional skin
    let mut gltf_nodes: Vec<Value> = Vec::new();
    let mut gltf_meshes: Vec<Value> = Vec::new();
    let mut gltf_skins: Vec<Value> = Vec::new();
    let mut scene_roots: Vec<usize> = Vec::new();

    // Emit skeleton nodes first if present.
    let mut joint_node_indices: Vec<usize> = Vec::new();
    let mut skin_index: Option<usize> = None;
    if !doc.skeleton.is_empty() {
        let base = gltf_nodes.len();
        let mut bone_children: Vec<Vec<usize>> = vec![Vec::new(); doc.skeleton.bones.len()];
        for (i, b) in doc.skeleton.bones.iter().enumerate() {
            if let Some(p) = b.parent
                && p < bone_children.len()
            {
                bone_children[p].push(base + i);
            }
        }
        for (i, b) in doc.skeleton.bones.iter().enumerate() {
            let local_pos = if let Some(p) = b.parent {
                let ph = doc.skeleton.bones[p].head;
                Vec3::new(b.head[0] - ph[0], b.head[1] - ph[1], b.head[2] - ph[2])
            } else {
                Vec3::new(b.head[0], b.head[1], b.head[2])
            };
            let mut node = json!({
                "name": b.name,
                "translation": flip_pos(local_pos),
            });
            if !bone_children[i].is_empty() {
                node["children"] = json!(bone_children[i]);
            }
            let ni = gltf_nodes.len();
            gltf_nodes.push(node);
            joint_node_indices.push(ni);
            if b.parent.is_none() {
                scene_roots.push(ni);
            }
        }
        let ibms: Vec<[f32; 16]> = doc.skeleton.bind_poses().iter().map(flip_matrix_to_col_major).collect();
        let ibm_acc = bin.push_mat4(&ibms);
        skin_index = Some(gltf_skins.len());
        gltf_skins.push(json!({
            "name": format!("{}_Skin", doc.name),
            "joints": joint_node_indices,
            "inverseBindMatrices": ibm_acc,
        }));
    }

    // Export visible Main / Lowpoly parts.
    let bind_poses = doc.skeleton.bind_poses();
    let mut part_node_map: HashMap<String, usize> = HashMap::new();
    let mut part_parents: Vec<(usize, Option<String>)> = Vec::new();

    for part in &doc.parts {
        if !part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly) {
            continue;
        }
        let eval = doc.evaluate_part_mesh(part);
        let sub_meshes = eval.to_render_meshes(&part.name, doc.auto_smooth_deg, &bind_poses);
        if sub_meshes.is_empty() {
            continue;
        }

        let mut primitives = Vec::new();
        let mut target_names: Vec<String> = Vec::new();
        let mut default_weights: Vec<f32> = Vec::new();
        let mut any_skinned = false;

        for (mat_slot, mesh) in &sub_meshes {
            if mesh.is_skinned() {
                any_skinned = true;
            }
            if target_names.is_empty() && !mesh.blend_shapes.is_empty() {
                target_names = mesh.blend_shapes.iter().map(|b| b.name.clone()).collect();
                default_weights = mesh.blend_shapes.iter().map(|b| b.default_weight).collect();
            }
            primitives.push(emit_primitive(
                &mut bin,
                mesh,
                (*mat_slot as usize).min(gltf_materials.len().saturating_sub(1)),
            ));
        }

        let mesh_idx = gltf_meshes.len();
        let mut gm = json!({
            "name": part.name,
            "primitives": primitives,
        });
        if !target_names.is_empty() {
            gm["weights"] = json!(default_weights);
            gm["extras"] = json!({ "targetNames": target_names });
        }
        gltf_meshes.push(gm);

        let mut node = json!({
            "name": part.name,
            "mesh": mesh_idx,
        });
        if part.position != Vec3::ZERO {
            node["translation"] = json!(flip_pos(part.position));
        }
        if part.rotation_deg != Vec3::ZERO {
            node["rotation"] = json!(flip_rot(part.rotation_quat()));
        }
        if part.scale != Vec3::ONE {
            node["scale"] = json!([part.scale.x, part.scale.y, part.scale.z]);
        }
        if any_skinned && let Some(si) = skin_index {
            node["skin"] = json!(si);
        }
        let ni = gltf_nodes.len();
        gltf_nodes.push(node);
        part_node_map.insert(part.name.clone(), ni);
        part_parents.push((ni, part.parent.clone()));
    }

    // Wire part parent-child links.
    let mut children_map: HashMap<usize, Vec<usize>> = HashMap::new();
    for (ni, parent) in part_parents {
        if let Some(pname) = parent
            && let Some(&pni) = part_node_map.get(&pname)
        {
            children_map.entry(pni).or_default().push(ni);
            continue;
        }
        scene_roots.push(ni);
    }
    for (pni, ch) in children_map {
        gltf_nodes[pni]["children"] = json!(ch);
    }

    bin.align4();
    let bin_len = bin.bytes.len();

    let mut root = json!({
        "asset": {
            "version": "2.0",
            "generator": format!("ZEngine zengine-model {}", env!("CARGO_PKG_VERSION")),
        },
        "scene": 0,
        "scenes": [{ "name": doc.name, "nodes": scene_roots }],
        "nodes": gltf_nodes,
        "meshes": gltf_meshes,
        "materials": gltf_materials,
        "buffers": [{ "byteLength": bin_len }],
        "bufferViews": bin.buffer_views,
        "accessors": bin.accessors,
    });
    if !gltf_skins.is_empty() {
        root["skins"] = json!(gltf_skins);
    }
    if !gltf_images.is_empty() {
        root["images"] = json!(gltf_images);
        root["textures"] = json!(gltf_textures);
    }

    let mut json_bytes = serde_json::to_vec(&root).map_err(|e| ModelError::io(e.to_string()))?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let total_len = 12 + 8 + json_bytes.len() + if bin_len > 0 { 8 + bin_len } else { 0 };
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    // JSON chunk
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    // BIN chunk
    if bin_len > 0 {
        glb.extend_from_slice(&(bin_len as u32).to_le_bytes());
        glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
        glb.extend_from_slice(&bin.bytes);
    }
    Ok(glb)
}

pub fn export_glb_file(doc: &ModelDocument, path: &Path) -> Result<()> {
    let bytes = export_glb_bytes(doc)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| ModelError::io(e.to_string()))?;
    }
    std::fs::write(path, bytes).map_err(|e| ModelError::io(e.to_string()))
}

fn emit_primitive(bin: &mut BinBuilder, mesh: &Mesh, material_idx: usize) -> Value {
    let positions: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| flip_pos(v.position)).collect();
    let normals: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| flip_pos(v.normal)).collect();
    let uvs: Vec<[f32; 2]> = mesh.vertices.iter().map(|v| [v.uv.x, v.uv.y]).collect();

    // Reverse triangle winding when flipping X so RH glTF stays outward CCW.
    let mut indices = Vec::with_capacity(mesh.indices.len());
    for tri in mesh.indices.as_chunks::<3>().0 {
        indices.push(tri[0]);
        indices.push(tri[2]);
        indices.push(tri[1]);
    }

    let pos_acc = bin.push_vec3(&positions, true);
    let nrm_acc = bin.push_vec3(&normals, false);
    let uv0_acc = bin.push_vec2(&uvs);
    let idx_acc = bin.push_indices_u32(&indices);

    let mut attrs = json!({
        "POSITION": pos_acc,
        "NORMAL": nrm_acc,
        "TEXCOORD_0": uv0_acc,
    });

    if mesh.uv1.len() == mesh.vertices.len() {
        let uv1s: Vec<[f32; 2]> = mesh.uv1.iter().map(|u| [u.x, u.y]).collect();
        attrs["TEXCOORD_1"] = json!(bin.push_vec2(&uv1s));
    }
    if mesh.skin.len() == mesh.vertices.len() {
        let joints: Vec<[u8; 4]> = mesh.skin.iter().map(|s| s.joints).collect();
        let weights: Vec<[f32; 4]> = mesh.skin.iter().map(|s| s.weights).collect();
        attrs["JOINTS_0"] = json!(bin.push_vec4_u8(&joints));
        attrs["WEIGHTS_0"] = json!(bin.push_vec4_f32(&weights));
    }

    let mut prim = json!({
        "attributes": attrs,
        "indices": idx_acc,
        "material": material_idx,
    });

    if !mesh.blend_shapes.is_empty() {
        let mut targets = Vec::with_capacity(mesh.blend_shapes.len());
        for bs in &mesh.blend_shapes {
            let mut deltas = vec![[0.0f32; 3]; mesh.vertices.len()];
            for (k, &vi) in bs.vertices.iter().enumerate() {
                if (vi as usize) < deltas.len() {
                    deltas[vi as usize] = flip_pos(bs.positions[k]);
                }
            }
            let d_acc = bin.push_vec3(&deltas, true);
            targets.push(json!({ "POSITION": d_acc }));
        }
        prim["targets"] = json!(targets);
    }
    prim
}
