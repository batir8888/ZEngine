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

    fn finish_view(&mut self, offset: usize, target: Option<u32>) -> usize {
        let len = self.bytes.len() - offset;
        let mut bv = json!({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": len,
        });
        if let Some(t) = target {
            bv["target"] = json!(t);
        }
        let idx = self.buffer_views.len();
        self.buffer_views.push(bv);
        idx
    }

    fn push_raw(&mut self, data: &[u8], target: Option<u32>) -> usize {
        self.align4();
        let offset = self.bytes.len();
        self.bytes.extend_from_slice(data);
        self.finish_view(offset, target)
    }

    fn push_vec3_iter(
        &mut self,
        iter: impl ExactSizeIterator<Item = [f32; 3]>,
        with_bounds: bool,
        target: Option<u32>,
    ) -> usize {
        let count = iter.len();
        self.align4();
        let offset = self.bytes.len();
        self.bytes.reserve(count * 12);
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for v in iter {
            for k in 0..3 {
                self.bytes.extend_from_slice(&v[k].to_le_bytes());
                if with_bounds {
                    mn[k] = mn[k].min(v[k]);
                    mx[k] = mx[k].max(v[k]);
                }
            }
        }
        let bv = self.finish_view(offset, target);
        let mut acc = json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": count,
            "type": "VEC3",
        });
        if with_bounds && count > 0 {
            acc["min"] = json!(mn);
            acc["max"] = json!(mx);
        }
        let idx = self.accessors.len();
        self.accessors.push(acc);
        idx
    }

    fn push_vec2_iter(&mut self, iter: impl ExactSizeIterator<Item = [f32; 2]>) -> usize {
        let count = iter.len();
        self.align4();
        let offset = self.bytes.len();
        self.bytes.reserve(count * 8);
        for v in iter {
            self.bytes.extend_from_slice(&v[0].to_le_bytes());
            self.bytes.extend_from_slice(&v[1].to_le_bytes());
        }
        let bv = self.finish_view(offset, Some(34962));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": count,
            "type": "VEC2",
        }));
        idx
    }

    fn push_vec4_f32_iter(&mut self, iter: impl ExactSizeIterator<Item = [f32; 4]>) -> usize {
        let count = iter.len();
        self.align4();
        let offset = self.bytes.len();
        self.bytes.reserve(count * 16);
        for v in iter {
            for c in v {
                self.bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        let bv = self.finish_view(offset, Some(34962));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5126,
            "count": count,
            "type": "VEC4",
        }));
        idx
    }

    fn push_vec4_u8_iter(&mut self, iter: impl ExactSizeIterator<Item = [u8; 4]>) -> usize {
        let count = iter.len();
        self.align4();
        let offset = self.bytes.len();
        self.bytes.reserve(count * 4);
        for v in iter {
            self.bytes.extend_from_slice(&v);
        }
        let bv = self.finish_view(offset, Some(34962));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5121,
            "count": count,
            "type": "VEC4",
        }));
        idx
    }

    fn push_indices_flipped(&mut self, indices: &[u32]) -> usize {
        let chunks = indices.as_chunks::<3>().0;
        let count = chunks.len() * 3;
        self.align4();
        let offset = self.bytes.len();
        self.bytes.reserve(count * 4);
        for tri in chunks {
            self.bytes.extend_from_slice(&tri[0].to_le_bytes());
            self.bytes.extend_from_slice(&tri[2].to_le_bytes());
            self.bytes.extend_from_slice(&tri[1].to_le_bytes());
        }
        let bv = self.finish_view(offset, Some(34963));
        let idx = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": bv,
            "componentType": 5125,
            "count": count,
            "type": "SCALAR",
        }));
        idx
    }

    /// Writes a morph target POSITION delta accessor using glTF 2.0 `sparse` encoding whenever
    /// sparse representation is smaller than a dense VEC3 buffer.
    fn push_morph_deltas(&mut self, vcount: usize, vertices: &[u32], positions: &[Vec3]) -> usize {
        let mut entries: Vec<(u32, [f32; 3])> = Vec::with_capacity(vertices.len());
        for (&vi, &pos) in vertices.iter().zip(positions) {
            if (vi as usize) < vcount && pos != Vec3::ZERO {
                entries.push((vi, flip_pos(pos)));
            }
        }
        entries.sort_unstable_by_key(|&(vi, _)| vi);
        // Deduplicate in case a vertex appears twice (keep last).
        let mut deduped: Vec<(u32, [f32; 3])> = Vec::with_capacity(entries.len());
        for (vi, d) in entries {
            if let Some(last) = deduped.last_mut()
                && last.0 == vi
            {
                last.1 = d;
            } else {
                deduped.push((vi, d));
            }
        }

        let sparse_count = deduped.len();
        if sparse_count == 0 {
            let mut acc = json!({
                "componentType": 5126,
                "count": vcount,
                "type": "VEC3",
            });
            if vcount > 0 {
                acc["min"] = json!([0.0f32, 0.0, 0.0]);
                acc["max"] = json!([0.0f32, 0.0, 0.0]);
            }
            let idx = self.accessors.len();
            self.accessors.push(acc);
            return idx;
        }

        let max_vi = deduped.last().map_or(0, |&(vi, _)| vi);
        let use_u16 = max_vi <= u16::MAX as u32;
        let idx_bytes = if use_u16 { 2usize } else { 4usize };

        if sparse_count * (12 + idx_bytes) < vcount * 12 {
            // Compute bounds including implicit zero entries for untouched vertices.
            let mut mn = if sparse_count < vcount { [0.0f32; 3] } else { [f32::INFINITY; 3] };
            let mut mx = if sparse_count < vcount { [0.0f32; 3] } else { [f32::NEG_INFINITY; 3] };
            for &(_, d) in &deduped {
                for k in 0..3 {
                    mn[k] = mn[k].min(d[k]);
                    mx[k] = mx[k].max(d[k]);
                }
            }

            // Sparse indices bufferView (glTF 2.0 spec: MUST NOT set `target`).
            self.align4();
            let idx_offset = self.bytes.len();
            self.bytes.reserve(sparse_count * idx_bytes);
            if use_u16 {
                for &(vi, _) in &deduped {
                    self.bytes.extend_from_slice(&(vi as u16).to_le_bytes());
                }
            } else {
                for &(vi, _) in &deduped {
                    self.bytes.extend_from_slice(&vi.to_le_bytes());
                }
            }
            let idx_bv = self.finish_view(idx_offset, None);

            // Sparse values bufferView (glTF 2.0 spec: MUST NOT set `target`).
            self.align4();
            let val_offset = self.bytes.len();
            self.bytes.reserve(sparse_count * 12);
            for &(_, d) in &deduped {
                self.bytes.extend_from_slice(&d[0].to_le_bytes());
                self.bytes.extend_from_slice(&d[1].to_le_bytes());
                self.bytes.extend_from_slice(&d[2].to_le_bytes());
            }
            let val_bv = self.finish_view(val_offset, None);

            let idx = self.accessors.len();
            self.accessors.push(json!({
                "componentType": 5126,
                "count": vcount,
                "type": "VEC3",
                "min": mn,
                "max": mx,
                "sparse": {
                    "count": sparse_count,
                    "indices": {
                        "bufferView": idx_bv,
                        "componentType": if use_u16 { 5123 } else { 5125 },
                    },
                    "values": {
                        "bufferView": val_bv,
                    },
                },
            }));
            idx
        } else {
            let mut deltas = vec![[0.0f32; 3]; vcount];
            for (vi, d) in deduped {
                deltas[vi as usize] = d;
            }
            self.push_vec3_iter(deltas.into_iter(), true, Some(34962))
        }
    }

    fn push_mat4(&mut self, mats: &[[f32; 16]]) -> usize {
        self.align4();
        let offset = self.bytes.len();
        self.bytes.reserve(mats.len() * 64);
        for m in mats {
            for c in m {
                self.bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        let bv = self.finish_view(offset, None);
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
    let slim;
    let doc = if !doc.designs.atlases.is_empty() {
        slim = crate::atlas::compact_export(doc)?;
        &slim
    } else {
        doc
    };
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
        match mat.alpha_mode {
            crate::document::AlphaMode::Opaque => {}
            crate::document::AlphaMode::Blend => m["alphaMode"] = json!("BLEND"),
            crate::document::AlphaMode::Mask => {
                m["alphaMode"] = json!("MASK");
                m["alphaCutoff"] = json!(mat.alpha_cutoff);
            }
        }
        if mat.emissive != [0.0, 0.0, 0.0] {
            let strength = mat.emissive.into_iter().fold(1., f32::max);
            m["emissiveFactor"] = json!(mat.emissive.map(|x| (x / strength).clamp(0., 1.)));
            if strength > 1. {
                m["extensions"]["KHR_materials_emissive_strength"] = json!({"emissiveStrength":strength});
            }
        }
        if let Some(TextureSlot::Embedded(idx)) = mat.emissive_texture
            && idx < gltf_textures.len()
        {
            m["emissiveTexture"] = json!({"index":idx});
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.normal_texture
            && *idx < gltf_textures.len()
        {
            m["normalTexture"] = json!({ "index": idx,"scale":mat.normal_scale });
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.occlusion_texture
            && *idx < gltf_textures.len()
        {
            m["occlusionTexture"] = json!({ "index": idx,"strength":mat.occlusion_strength });
        }
        if let Some(TextureSlot::Embedded(idx)) = &mat.height_texture
            && *idx < gltf_textures.len()
        {
            m["extras"] = json!({"zengineHeightTexture": {"index":idx}});
        }
        if let Some(style) = mat.style {
            if !style.valid() {
                return Err(ModelError::invalid(format!("invalid art style on '{}'", mat.name)));
            }
            m["extras"]["ZENGINE_style"] = json!(style);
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

    // The base scene stays usable in readers without ZEngine LOD support.
    // Lower levels are detached nodes; their common skeleton is a scene root.
    let bind_poses = doc.skeleton.bind_poses();
    let mut part_node_map: HashMap<String, usize> = HashMap::new();
    let mut part_parents: Vec<(usize, Option<String>)> = Vec::new();

    let mut families = std::collections::BTreeMap::new();
    for (name, heights) in &doc.designs.lod_heights {
        if !doc.part(name).is_some_and(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly)) {
            continue;
        }
        if !(2..=17).contains(&heights.len())
            || heights.array_windows().any(|&[a, b]| a <= b)
            || heights.iter().any(|h| !(0.0..=1.).contains(h))
        {
            return Err(ModelError::invalid("invalid LOD thresholds"));
        }
        let mut names = vec![name.clone()];
        for i in 1..heights.len() {
            let lod = format!("{name}_LOD{i}");
            let part = doc.part(&lod).ok_or_else(|| ModelError::not_found("generated LOD missing"))?;
            if part.role != PartRole::Lod(i as u8) {
                return Err(ModelError::invalid("unexpected LOD role"));
            }
            names.push(lod);
        }
        families.insert(name, (names, heights));
    }
    for part in &doc.parts {
        let lower = matches!(part.role, PartRole::Lod(_))
            && families.values().any(|(names, _)| names[1..].contains(&part.name));
        if !lower && (!part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly)) {
            continue;
        }
        let mut eval = doc.evaluate_part_mesh(part);
        // The player skins into model space with one set of inverse binds
        // for the whole family. A skinned mesh's node TRS is ignored by glTF.
        if skin_index.is_some() && eval.vert_ids().any(|id| !eval.vert(id).unwrap().weights.is_empty()) {
            eval = doc.mesh_in_model_space(part, eval);
        }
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
        if !lower {
            part_parents.push((ni, part.parent.clone()));
        }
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

    let animations = animations(doc, &part_node_map, &gltf_nodes, &gltf_meshes, &mut bin)?;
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
    if doc.materials.iter().any(|m| m.emissive.iter().any(|&v| v > 1.)) {
        root["extensionsUsed"] = json!(["KHR_materials_emissive_strength"]);
    }
    if !families.is_empty() {
        let mut groups = Vec::new();
        for (names, heights) in families.values() {
            let nodes = names
                .iter()
                .map(|name| part_node_map.get(name).copied().ok_or_else(|| ModelError::selection("empty LOD mesh")))
                .collect::<Result<Vec<_>>>()?;
            groups.push(json!({"nodes":nodes,"heights":heights}));
        }
        root["extras"]["ZENGINE_lodGroups"] = json!(groups);
    }
    if !doc.designs.impostors.is_empty() {
        let mut impostors = serde_json::Map::new();
        for (name, meta) in &doc.designs.impostors {
            let mut val = json!(meta);
            if let Some(&node) = part_node_map.get(&meta.part) {
                val["node"] = json!(node);
            }
            impostors.insert(name.clone(), val);
        }
        root["extras"]["ZENGINE_impostors"] = Value::Object(impostors);
    }
    if !doc.designs.dynamics.is_empty() {
        let names = part_node_map.keys().map(String::as_str).collect::<Vec<_>>();
        let setup = crate::dynamics::compile(doc, &doc.designs.dynamics, &names)?;
        root["extras"]["ZENGINE_dynamics"] = json!(setup);
    }
    if !animations.is_empty() {
        root["animations"] = json!(animations);
    }
    if !doc.motion.rig.is_empty() {
        let joints = crate::motion::joints(&doc.skeleton);
        doc.motion.rig.validate(&joints).map_err(ModelError::invalid)?;
        let character = crate::motion::Character { joints, rig: doc.motion.rig.clone() };
        root["extras"]["ZENGINE_character"] = json!(character);
    }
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

/// Accumulate a tangent frame after UV and normal splits. Reflection in X
/// reverses the sign of the bitangent reconstructed from cross(N,T).
fn tangents(mesh: &Mesh) -> Vec<[f32; 4]> {
    let mut tangents = vec![Vec3::ZERO; mesh.vertices.len()];
    let mut bitangents = tangents.clone();
    for indices in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = indices.map(|i| mesh.vertices[i as usize]);
        let (u, w) = (b.uv - a.uv, c.uv - a.uv);
        let det = u.x * w.y - w.x * u.y;
        if det.abs() < 1e-14 {
            continue;
        }
        let (d, e) = (b.position - a.position, c.position - a.position);
        for &id in indices {
            tangents[id as usize] += (d * w.y - e * u.y) / det;
            bitangents[id as usize] += (e * u.x - d * w.x) / det;
        }
    }
    mesh.vertices
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let n = v.normal.normalize();
            let mut tangent = (tangents[i] - n * n.dot(tangents[i])).normalize();
            if tangent == Vec3::ZERO {
                tangent = n.cross(if n.x.abs() < 0.9 { Vec3::RIGHT } else { Vec3::UP }).normalize();
            }
            if tangent == Vec3::ZERO {
                tangent = Vec3::RIGHT;
            }
            let w = if n.cross(tangent).dot(bitangents[i]) < 0. { 1. } else { -1. };
            [-tangent.x, tangent.y, tangent.z, w]
        })
        .collect()
}

fn emit_primitive(bin: &mut BinBuilder, mesh: &Mesh, material_idx: usize) -> Value {
    let pos_acc = bin.push_vec3_iter(mesh.vertices.iter().map(|v| flip_pos(v.position)), true, Some(34962));
    let nrm_acc = bin.push_vec3_iter(mesh.vertices.iter().map(|v| flip_pos(v.normal)), false, Some(34962));
    let uv0_acc = bin.push_vec2_iter(mesh.vertices.iter().map(|v| [v.uv.x, v.uv.y]));
    // Reverse triangle winding when flipping X so RH glTF stays outward CCW.
    let idx_acc = bin.push_indices_flipped(&mesh.indices);
    let tan_acc = bin.push_vec4_f32_iter(tangents(mesh).into_iter());

    let mut attrs = json!({
        "POSITION": pos_acc,
        "NORMAL": nrm_acc,
        "TANGENT": tan_acc,
        "TEXCOORD_0": uv0_acc,
    });

    if mesh.uv1.len() == mesh.vertices.len() {
        attrs["TEXCOORD_1"] = json!(bin.push_vec2_iter(mesh.uv1.iter().map(|u| [u.x, u.y])));
    }
    if mesh.skin.len() == mesh.vertices.len() {
        attrs["JOINTS_0"] = json!(bin.push_vec4_u8_iter(mesh.skin.iter().map(|s| s.joints)));
        attrs["WEIGHTS_0"] = json!(bin.push_vec4_f32_iter(mesh.skin.iter().map(|s| s.weights)));
    }

    let mut prim = json!({
        "attributes": attrs,
        "indices": idx_acc,
        "material": material_idx,
    });

    if !mesh.blend_shapes.is_empty() {
        let mut targets = Vec::with_capacity(mesh.blend_shapes.len());
        for bs in &mesh.blend_shapes {
            let d_acc = bin.push_morph_deltas(mesh.vertices.len(), &bs.vertices, &bs.positions);
            targets.push(json!({ "POSITION": d_acc }));
        }
        prim["targets"] = json!(targets);
    }
    prim
}

fn animation_data(bin: &mut BinBuilder, values: impl IntoIterator<Item = f32>, width: usize) -> usize {
    bin.align4();
    let offset = bin.bytes.len();
    for x in values {
        bin.bytes.extend_from_slice(&x.to_le_bytes());
    }
    let byte_len = bin.bytes.len() - offset;
    let view = bin.finish_view(offset, None);
    let kind = match width {
        3 => "VEC3",
        4 => "VEC4",
        _ => "SCALAR",
    };
    let i = bin.accessors.len();
    bin.accessors.push(json!({"bufferView":view,"componentType":5126,"count":byte_len/(4*width),"type":kind}));
    i
}

fn animations(
    doc: &ModelDocument,
    parts: &HashMap<String, usize>,
    nodes: &[Value],
    meshes: &[Value],
    bin: &mut BinBuilder,
) -> Result<Vec<Value>> {
    let mut animations = Vec::new();
    for clip in doc.motion.clips.values() {
        clip.validate(doc)?;
        let times = animation_data(bin, clip.keys.iter().map(|k| k.time), 1);
        bin.accessors[times]["min"] = json!([0.]);
        bin.accessors[times]["max"] = json!([clip.duration()]);
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        let mut add = |node: usize, path: &str, output: usize| {
            let sampler = samplers.len();
            samplers.push(json!({"input":times,"output":output,"interpolation":"LINEAR"}));
            channels.push(json!({"sampler":sampler,"target":{"node":node,"path":path}}));
        };
        use crate::surface_tools::v;
        for (i, bone) in doc.skeleton.bones.iter().enumerate() {
            if clip.keys.iter().any(|k| k.state.pose.contains_key(&bone.name)) {
                let mut last = [0., 0., 0., 1.];
                let keys = clip.keys.iter().flat_map(|k| {
                    let mut r = flip_rot(Quat::euler(v(k.state.pose.get(&bone.name).copied().unwrap_or_default())));
                    if (0..4).map(|i| r[i] * last[i]).sum::<f32>() < 0. {
                        r = r.map(|v| -v);
                    }
                    last = r;
                    r
                });
                add(i, "rotation", animation_data(bin, keys, 4));
            }
            if clip.keys.iter().any(|k| k.state.translations.contains_key(&bone.name)) {
                let rest = v(bone.head) - bone.parent.map_or(Vec3::ZERO, |j| v(doc.skeleton.bones[j].head));
                let keys = clip.keys.iter().flat_map(|k| {
                    flip_pos(rest + v(k.state.translations.get(&bone.name).copied().unwrap_or_default()))
                });
                add(i, "translation", animation_data(bin, keys, 3));
            }
        }
        // Every LOD has its own weight channel with the same input time
        // accessor. Keeping the clock on the common root preserves phase.
        for p in &doc.parts {
            let Some(&node) = parts.get(&p.name) else {
                continue;
            };
            let mesh = nodes[node]["mesh"].as_u64().unwrap() as usize;
            let Some(names) = meshes[mesh]["extras"]["targetNames"].as_array() else { continue };
            let names = names.iter().filter_map(Value::as_str).collect::<Vec<_>>();
            if !clip.keys.iter().any(|k| names.iter().any(|&name| k.state.morph_weights.contains_key(name))) {
                continue;
            }
            let weights = clip.keys.iter().flat_map(|k| {
                names.iter().map(move |&name| k.state.morph_weights.get(name).copied().unwrap_or_default())
            });
            add(node, "weights", animation_data(bin, weights, 1));
        }
        if channels.is_empty() {
            return Err(ModelError::selection("clip has no exported channels"));
        }
        animations.push(json!({"name":clip.name,"channels":channels,"samplers":samplers}));
    }
    Ok(animations)
}
