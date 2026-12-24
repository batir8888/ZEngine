//! Reconstruct editable assets from the runtime reader, retaining the
//! animation, texture, joint and LOD relationships used in the player.
use crate::{
    ModelDocument, ModelError, ModelMaterial, ModelPart, PartRole, Result,
    document::{AlphaMode, EmbeddedTexture, SkeletonBone, TextureSlot},
    motion::{Clip, Key, Pose},
    rig,
    surface_tools::{v, xyz},
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use zengine_anim::{ModelData, ModelNode};
use zengine_assets::Material;
use zengine_math::{Mat4, Quat, Vec3};

fn unique(used: &mut BTreeSet<String>, seed: &str, default: &str) -> String {
    let base = if seed.is_empty() { default } else { seed };
    let mut name = base.to_owned();
    for i in 1.. {
        if used.insert(name.clone()) {
            break;
        }
        name = format!("{base}_{i}");
    }
    name
}
fn textures(doc: &mut ModelDocument, model: &ModelData) -> Result<()> {
    // Encode valid embedded textures in parallel directly from borrowed RGBA slices (zero rgba clone).
    let jobs: Vec<(usize, &zengine_assets::Texture)> = model
        .textures
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let t = t.as_deref()?;
            (t.width > 0 && t.height > 0 && !t.rgba.is_empty()).then_some((i, t))
        })
        .collect();
    let encoded: Result<Vec<(usize, EmbeddedTexture)>> = jobs
        .par_iter()
        .map(|&(i, t)| {
            let image =
                image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(t.width as u32, t.height as u32, &t.rgba)
                    .ok_or_else(|| ModelError::invalid("invalid asset texture dimensions"))?;
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).map_err(|e| ModelError::io(e.to_string()))?;
            Ok((i, EmbeddedTexture { name: t.name.clone(), mime: "image/png".into(), png_bytes: png.into_inner() }))
        })
        .collect();
    let mut map = BTreeMap::new();
    for (i, tex) in encoded? {
        map.insert(i, doc.textures.len());
        doc.textures.push(tex);
    }
    let slot = |s: &str| {
        if s.is_empty() {
            return None;
        }
        if let Some((_, k)) = s.rsplit_once("#tex") {
            let id = k.parse::<usize>().ok()?;
            return map.get(&id).copied().map(TextureSlot::Embedded);
        }
        Some(TextureSlot::Path(s.to_owned()))
    };
    if !model.materials.is_empty() {
        doc.materials.clear();
    }
    for (i, material) in model.materials.iter().enumerate() {
        let Some(m) = material else {
            doc.materials.push(ModelMaterial::default());
            continue;
        };
        let [r, g, b] = Material::linear_factor(m.color);
        doc.materials.push(ModelMaterial {
            name: m.name.clone(),
            base_color: [r, g, b, m.color.a],
            style: m.style,
            alpha_mode: match m.blend_mode {
                1 => AlphaMode::Mask,
                2 => AlphaMode::Blend,
                _ => AlphaMode::Opaque,
            },
            alpha_cutoff: m.cutoff,
            normal_scale: m.normal_scale,
            occlusion_strength: m.occlusion_strength,
            metallic: m.metallic,
            roughness: m.roughness,
            emissive: Material::linear_factor(m.emission),
            double_sided: m.double_sided,
            albedo_texture: slot(&m.albedo_map),
            normal_texture: slot(&m.normal_map),
            emissive_texture: slot(&m.emission_map),
            metallic_roughness_texture: slot(&m.metallic_roughness_map),
            occlusion_texture: slot(&m.occlusion_map),
            height_texture: model
                .height_maps
                .get(i)
                .copied()
                .flatten()
                .and_then(|k| map.get(&k))
                .copied()
                .map(TextureSlot::Embedded),
            layers: None,
        });
    }
    Ok(())
}
fn order(nodes: &[ModelNode]) -> Result<Vec<usize>> {
    let mut result = Vec::new();
    let mut state = vec![0; nodes.len()];
    for i in 0..nodes.len() {
        let mut pending = Vec::new();
        let mut node = Some(i);
        while let Some(index) = node {
            if index >= nodes.len() || state[index] == 1 {
                return Err(ModelError::invalid("invalid or cyclic asset hierarchy"));
            }
            if state[index] == 2 {
                break;
            }
            pending.push(index);
            state[index] = 1;
            node = nodes[index].parent;
        }
        for index in pending.into_iter().rev() {
            state[index] = 2;
            result.push(index);
        }
    }
    Ok(result)
}
fn world(nodes: &[ModelNode], order: &[usize], local: &[Mat4]) -> Vec<Mat4> {
    let mut result = vec![Mat4::IDENTITY; nodes.len()];
    for &i in order {
        result[i] = nodes[i].parent.map_or(local[i], |p| local[i] * result[p]);
    }
    result
}
struct Hierarchy<'a> {
    model: &'a ModelData,
    order: Vec<usize>,
    rest: Vec<Mat4>,
    joints: Vec<usize>,
    remap: BTreeMap<usize, usize>,
}
impl<'a> Hierarchy<'a> {
    fn new(model: &'a ModelData) -> Result<Self> {
        let order = order(&model.nodes)?;
        let local = model.nodes.iter().map(|n| Mat4::trs(n.translation, n.rotation, n.scale)).collect::<Vec<_>>();
        let rest = world(&model.nodes, &order, &local);
        let mut remap = BTreeMap::new();
        let mut joints = Vec::new();
        for &idx in model.skins.iter().flat_map(|s| &s.joints) {
            if idx >= model.nodes.len() {
                return Err(ModelError::invalid("skin references a missing joint"));
            }
            remap.entry(idx).or_insert_with(|| {
                joints.push(idx);
                joints.len() - 1
            });
        }
        if joints.len() > 256 {
            return Err(ModelError::invalid("asset exceeds 256 distinct joints"));
        }
        // glTF joint indices need not be topologically ordered.
        joints = order.iter().copied().filter(|n| remap.contains_key(n)).collect();
        remap = joints.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        Ok(Self { model, order, rest, joints, remap })
    }
    fn skeleton(&self, doc: &mut ModelDocument) -> Result<()> {
        let mut names = BTreeSet::new();
        let mut matrices = BTreeMap::new();
        for n in &self.model.nodes {
            if let Some(skin) = n.skin.and_then(|i| self.model.skins.get(i))
                && let Some(mesh) = n.mesh.and_then(|i| self.model.meshes.get(i))
                && let Some(primitive) =
                    mesh.primitives.iter().filter_map(|p| p.mesh.as_ref()).find(|p| !p.bind_poses.is_empty())
            {
                for (&node, &bind) in skin.joints.iter().zip(&primitive.bind_poses) {
                    matrices.entry(node).or_insert(bind);
                }
            }
        }
        for &index in &self.joints {
            let n = &self.model.nodes[index];
            let mut up = n.parent;
            while let Some(p) = up {
                if self.remap.contains_key(&p) {
                    break;
                }
                up = self.model.nodes[p].parent;
            }
            let name = unique(&mut names, &n.name, "Bone");
            let parent = up.and_then(|i| self.remap.get(&i).copied());
            let rest = self.rest[index];
            let head = rest.translation();
            let tail = self
                .model
                .character
                .as_ref()
                .and_then(|c| c.joints.iter().find(|j| j.name == name))
                .map(|j| v(j.tail))
                .or_else(|| {
                    n.children
                        .iter()
                        .filter_map(|&i| self.rest.get(i))
                        .map(Mat4::translation)
                        .find(|&p| (p - head).length() > 1e-6)
                })
                .unwrap_or_else(|| head + rest.transform_dir(Vec3::UP).normalize() * 0.1);
            // Change the basis of each joint to the translation-only rest
            // convention of the modelling tools. Apply the inverse basis
            // change to its animation, preserving bind * world at every key.
            let matrix = matrices.get(&index).map(|&bind| {
                let mat = bind * rest * Mat4::from_translation(-head);
                std::array::from_fn(|i| mat.m[i / 4][i % 4])
            });
            doc.skeleton.bones.push(SkeletonBone {
                name,
                parent,
                head: xyz(head),
                tail: xyz(tail),
                roll_deg: 0.,
                inverse_bind_matrix: matrix,
            });
        }
        if let Some(character) = &self.model.character {
            doc.motion.rig = character.rig.clone();
            doc.motion.rig.validate(&crate::motion::joints(&doc.skeleton)).map_err(ModelError::invalid)?;
        }
        Ok(())
    }

    fn clips(&self, doc: &mut ModelDocument) -> Result<()> {
        if self.model.clips.iter().flatten().next().is_none() {
            return Ok(());
        }
        let nodes = &self.model.nodes;
        let mut paths = BTreeMap::new();
        let mut shapes = BTreeMap::new();
        for (i, node) in nodes.iter().enumerate() {
            let path = self.model.node_path(i);
            paths.insert(path.clone(), i);
            if let Some(mesh) = node.mesh.and_then(|idx| self.model.meshes.get(idx)) {
                for (j, p) in mesh.primitives.iter().enumerate() {
                    if let Some(prim) = &p.mesh {
                        let key = if mesh.primitives.len() > 1 && !(node.skin.is_some() && mesh.shared_skin()) {
                            format!("{path}/{}_{j}", mesh.name)
                        } else {
                            path.clone()
                        };
                        for (k, shape) in prim.blend_shapes.iter().enumerate() {
                            shapes.insert((key.clone(), format!("blendShape.{k}")), shape.name.clone());
                        }
                    }
                }
            }
        }
        let base = nodes
            .iter()
            .map(|n| {
                (
                    [n.translation.x, n.translation.y, n.translation.z],
                    [n.rotation.x, n.rotation.y, n.rotation.z, n.rotation.w],
                )
            })
            .collect::<Vec<_>>();
        let rest_local: Vec<Mat4> =
            nodes.iter().map(|n| Mat4::trs(n.translation, n.rotation.normalized(), n.scale)).collect();
        let bone_offsets: Vec<Vec3> = doc
            .skeleton
            .bones
            .iter()
            .map(|bone| v(bone.head) - bone.parent.map_or(Vec3::ZERO, |j| v(doc.skeleton.bones[j].head)))
            .collect();
        let mut is_parent_joint = vec![false; doc.skeleton.bones.len()];
        for bone in &doc.skeleton.bones {
            if let Some(p) = bone.parent {
                is_parent_joint[p] = true;
            }
        }
        let corrections = self
            .joints
            .iter()
            .map(|&n| Mat4::from_translation(self.rest[n].translation()) * self.rest[n].inverse())
            .collect::<Vec<_>>();
        let mut names = BTreeSet::new();
        for clip in self.model.clips.iter().flatten() {
            let mut times = vec![0.];
            let mut transforms = Vec::new();
            let mut weights = Vec::new();
            for binding in &clip.bindings {
                if binding.component == "Transform" {
                    let Some(&node) = paths.get(&binding.path) else { continue };
                    let Some((field, axis)) = binding.property.split_once('.') else { continue };
                    let component = match axis {
                        "x" => 0,
                        "y" => 1,
                        "z" => 2,
                        "w" if field == "localRotation" => 3,
                        _ => continue,
                    };
                    if !matches!(field, "localRotation" | "localPosition") {
                        continue;
                    }
                    transforms.push((node, field == "localRotation", component, &binding.curve));
                } else if let Some(name) = shapes.get(&(binding.path.clone(), binding.property.clone())) {
                    weights.push((name, &binding.curve));
                } else {
                    continue;
                }
                times.extend(binding.curve.keys.iter().map(|k| k.time).filter(|x| *x >= 0. && x.is_finite()));
            }
            times.sort_by(f32::total_cmp);
            times.dedup();
            if times.len() < 2 || weights.is_empty() && (transforms.is_empty() || self.joints.is_empty()) {
                continue;
            }
            if times.len() > 65536 {
                return Err(ModelError::invalid("asset animation exceeds 65536 distinct times"));
            }
            // Only recompute TRS for nodes actually touched by this clip's transform curves.
            let mut animated_nodes: Vec<usize> = transforms.iter().map(|&(n, _, _, _)| n).collect();
            animated_nodes.sort_unstable();
            animated_nodes.dedup();

            let bones = &doc.skeleton.bones;
            let eval_key = |time: f32| -> Key {
                let mut state = Pose::default();
                for &(name, curve) in &weights {
                    state.morph_weights.insert(name.clone(), curve.evaluate(time));
                }
                if !transforms.is_empty() && !self.joints.is_empty() {
                    let mut frame = base.clone();
                    for &(node, rotation, channel, curve) in &transforms {
                        if rotation {
                            frame[node].1[channel] = curve.evaluate(time);
                        } else {
                            frame[node].0[channel] = curve.evaluate(time);
                        }
                    }
                    let mut local = rest_local.clone();
                    for &node in &animated_nodes {
                        let (p, [x, y, z, w]) = frame[node];
                        local[node] = Mat4::trs(v(p), Quat::new(x, y, z, w).normalized(), nodes[node].scale);
                    }
                    let animated = world(nodes, &self.order, &local);
                    let joints: Vec<Mat4> =
                        self.joints.iter().zip(&corrections).map(|(&n, &change)| change * animated[n]).collect();
                    let joint_invs: Vec<Mat4> = joints
                        .iter()
                        .enumerate()
                        .map(|(i, m)| if is_parent_joint[i] { m.inverse() } else { Mat4::IDENTITY })
                        .collect();
                    for (i, bone) in bones.iter().enumerate() {
                        let local = bone.parent.map_or(joints[i], |j| joints[i] * joint_invs[j]);
                        let (p, r, _) = local.decompose();
                        let offset = bone_offsets[i];
                        state.pose.insert(bone.name.clone(), xyz(r.to_euler()));
                        if (p - offset).length() > 1e-6 {
                            state.translations.insert(bone.name.clone(), xyz(p - offset));
                        }
                    }
                }
                Key { time, state }
            };
            let keys: Vec<Key> = if times.len() >= 16 {
                times.par_iter().map(|&t| eval_key(t)).collect()
            } else {
                times.iter().map(|&t| eval_key(t)).collect()
            };
            let name = unique(&mut names, &clip.name, "Clip");
            let recovered = Clip { name: name.clone(), keys };
            recovered.validate(doc)?;
            doc.motion.clips.insert(name, recovered);
        }
        Ok(())
    }
}

/// Rebuild one editable part per mesh instance. Hierarchy-only GLB nodes
/// are folded into each part's transform. All skins share one joint table.
pub fn from_asset(model: &ModelData, recover_quads: bool) -> Result<ModelDocument> {
    let mut doc = ModelDocument::new(&model.name);
    textures(&mut doc, model)?;
    let hierarchy = Hierarchy::new(model)?;
    hierarchy.skeleton(&mut doc)?;
    let mut names = BTreeSet::new();
    let mut node_parts = BTreeMap::new();
    let mut instances = Vec::new();
    let mut referenced = BTreeSet::new();
    for (i, node) in model.nodes.iter().enumerate() {
        if let Some(mi) = node.mesh {
            referenced.insert(mi);
            instances.push((Some(i), mi));
        }
    }
    for i in 0..model.meshes.len() {
        if !referenced.contains(&i) {
            instances.push((None, i));
        }
    }
    for (node_id, index) in instances {
        let Some(mesh) = model.meshes.get(index) else { continue };
        let node = node_id.map(|i| &model.nodes[i]);
        let skin = node.and_then(|n| n.skin).and_then(|i| model.skins.get(i));
        let mut primitives = Vec::new();
        for p in &mesh.primitives {
            if let Some(part) = p.mesh.as_deref() {
                let id = p.material.unwrap_or(0);
                if id >= doc.materials.len() || id > u16::MAX as usize {
                    return Err(ModelError::invalid("invalid primitive material"));
                }
                primitives.push((id as u16, part));
            }
        }
        if primitives.is_empty() {
            continue;
        }
        let seed = node.filter(|n| !n.name.is_empty()).map_or(mesh.name.as_str(), |n| &n.name);
        let name = unique(&mut names, seed, &format!("Part_{index}"));
        let mut bm = rig::bmesh_from_render_meshes(&primitives, 1e-6, recover_quads);
        if let Some(skin) = skin {
            for id in bm.vert_ids().collect::<Vec<_>>() {
                for (j, _) in &mut bm.vert_mut(id).unwrap().weights {
                    let n = skin.joints.get(*j as usize).ok_or_else(|| ModelError::invalid("invalid vertex joint"))?;
                    *j = hierarchy.remap[n] as u16;
                }
            }
        }
        let mut part = ModelPart::new(name, bm);
        if let Some(id) = node_id {
            node_parts.insert(id, doc.parts.len());
            if skin.is_none() {
                let (t, r, s) = hierarchy.rest[id].decompose();
                part.position = t;
                part.rotation_deg = r.to_euler();
                part.scale = s;
            }
            for (m, &weight) in part.mesh.morphs.iter_mut().zip(&model.nodes[id].weights) {
                m.default_weight = weight;
            }
        }
        doc.parts.push(part);
    }
    if doc.parts.is_empty() {
        return Err(ModelError::invalid("asset has no mesh primitives"));
    }
    for family in &model.lod_groups {
        let ids = family
            .nodes
            .iter()
            .map(|n| node_parts.get(n).copied().ok_or_else(|| ModelError::invalid("missing LOD part")))
            .collect::<Result<Vec<_>>>()?;
        let base = doc.parts[ids[0]].name.clone();
        for (i, &id) in ids.iter().enumerate().skip(1) {
            let name = format!("{base}_LOD{i}");
            if name != doc.parts[id].name && names.contains(&name) {
                return Err(ModelError::invalid("ambiguous LOD names"));
            }
            let p = &mut doc.parts[id];
            p.name = name;
            p.visible = false;
            p.role = PartRole::Lod(i as u8);
        }
        doc.designs.lod_heights.insert(base, family.heights.clone());
    }
    doc.designs.dynamics = model.dynamics.clone();
    hierarchy.clips(&mut doc)?;
    Ok(doc)
}
