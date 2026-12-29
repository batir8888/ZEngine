//! 3D modeling operations (`model.*`) backed by `zengine-model`: work both offline (CLI) and live
//! inside a running `zengine-editor` with immediate asset database invalidation and viewport reload.

use std::path::{Path, PathBuf};

use serde_json::{Map, json};
use zengine_core::Json;
use zengine_math::Vec3;
use zengine_model::bake::{self, BakeMapKind, BakeOpts};
use zengine_model::boolean::{self, BoolOp};
use zengine_model::brush;
use zengine_model::check::{self, CheckOpts};
use zengine_model::document::{ModelDocument, Modifier, SkeletonBone};
use zengine_model::glb;
use zengine_model::lod;
use zengine_model::modifiers;
use zengine_model::ops::{Axis, Falloff};
use zengine_model::primitives::PrimitiveSpec;
use zengine_model::recipe::{self, Recipe, RecipeStep};
use zengine_model::remesh::{self, VoxelRemeshOpts};
use zengine_model::render_sheet::{self, SheetOpts};
use zengine_model::rig::{self, AutoSkinOpts, RigTemplate};
use zengine_model::sculpt::{self, SculptOp};
use zengine_model::uv::{self, UnwrapMethod};

use super::Params;
use super::workspace::Workspace;
use crate::error::{CliError, CliResult, Kind, err};
use crate::report::Report;

fn report(data: Json, human: impl Into<String>) -> Report {
    Report::new(data).human(human)
}

fn opt_i64(p: &Params, k: &str) -> Option<i64> {
    p.get(k).and_then(Json::as_i64)
}

/// Registers the `.zmodel` source loader with `zengine-anim` (idempotent).
pub fn register_zmodel_loader() {
    zengine_anim::register_zmodel_loader(load_zmodel_into_anim);
}

fn load_zmodel_into_anim(path: &Path, guid: &str) -> Result<zengine_anim::ModelData, String> {
    let doc = ModelDocument::load_file(path).map_err(|e| e.to_string())?;
    doc_to_model_data(&doc, guid)
}

/// Computes ZEngine left-handed tangent vectors matching `glb::tangents` flipped back by `load_gltf_bytes`.
fn compute_lh_tangents(mesh: &zengine_assets::Mesh) -> Vec<[f32; 4]> {
    let mut tangents = vec![Vec3::ZERO; mesh.vertices.len()];
    let mut bitangents = vec![Vec3::ZERO; mesh.vertices.len()];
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
            let w = if n.cross(tangent).dot(bitangents[i]) < 0. { -1. } else { 1. };
            [tangent.x, tangent.y, tangent.z, w]
        })
        .collect()
}

/// Converts a `ModelDocument` directly into `zengine_anim::ModelData` in memory without serializing to GLB and
/// re-parsing through `load_gltf_bytes`.
pub fn doc_to_model_data(doc: &ModelDocument, model_ref: &str) -> Result<zengine_anim::ModelData, String> {
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::sync::Arc;
    use zengine_anim::{
        AnimationClip, KeyMode, Keyframe, ModelData, ModelLods, ModelMesh, ModelNode, ModelPrimitive, ModelSkin,
    };
    use zengine_assets::{Material, Texture};
    use zengine_math::Quat;
    use zengine_model::document::{AlphaMode, PartRole, TextureSlot};

    let slim;
    let doc = if !doc.designs.atlases.is_empty() {
        slim = zengine_model::atlas::compact_export(doc).map_err(|e| e.to_string())?;
        &slim
    } else {
        doc
    };

    let mut model = ModelData { name: doc.name.clone(), ..Default::default() };

    if !doc.motion.rig.is_empty() {
        let joints = zengine_model::motion::joints(&doc.skeleton);
        doc.motion.rig.validate(&joints).map_err(|e| e.to_string())?;
        let character = zengine_model::motion::Character { joints, rig: doc.motion.rig.clone() };
        let val = serde_json::to_value(&character).map_err(|e| e.to_string())?;
        let anim_char: zengine_anim::character::Character =
            serde_json::from_value(val).map_err(|e| format!("invalid character data: {e}"))?;
        anim_char.rig.validate(&anim_char.joints)?;
        model.character = Some(Arc::new(anim_char));
    }

    // 1. Embedded textures -> decode directly from PNG bytes without copying into a GLB binary buffer.
    for tex in &doc.textures {
        if !tex.png_bytes.is_empty()
            && let Ok((width, height, rgba)) = zengine_assets::import::decode_image_bytes(&tex.png_bytes)
            && !rgba.is_empty()
        {
            model.textures.push(Some(Arc::new(Texture {
                name: tex.name.clone(),
                width,
                height,
                rgba,
                ..Default::default()
            })));
            model.texture_sources.push(Some(Arc::from(tex.png_bytes.as_slice())));
        } else {
            model.textures.push(None);
            model.texture_sources.push(None);
        }
    }

    // 2. Materials
    let tex_ref = |slot: &Option<TextureSlot>| -> Option<String> {
        let Some(TextureSlot::Embedded(idx)) = slot else { return None };
        model.textures.get(*idx).and_then(Option::as_ref).map(|_| format!("{model_ref}#tex{idx}"))
    };
    for mat in &doc.materials {
        let mut m = Material { name: mat.name.clone(), ..Default::default() };
        if let Some(style) = mat.style {
            if !style.valid() {
                return Err(format!("invalid art style on '{}'", mat.name));
            }
            m.style = Some(style);
        }
        m.color =
            Material::from_linear_factor([mat.base_color[0], mat.base_color[1], mat.base_color[2]], mat.base_color[3]);
        m.metallic = mat.metallic.clamp(0.0, 1.0);
        m.roughness = mat.roughness.clamp(0.0, 1.0);
        if let Some(t) = tex_ref(&mat.albedo_texture) {
            m.albedo_map = t;
        }
        if let Some(t) = tex_ref(&mat.metallic_roughness_texture) {
            m.metallic_roughness_map = t;
        }
        if let Some(t) = tex_ref(&mat.normal_texture) {
            m.normal_map = t;
            m.normal_scale = mat.normal_scale;
        }
        if let Some(t) = tex_ref(&mat.occlusion_texture) {
            m.occlusion_map = t;
            m.occlusion_strength = mat.occlusion_strength.clamp(0.0, 1.0);
        }
        if mat.emissive != [0.0, 0.0, 0.0] {
            m.emission = Material::from_linear_factor(mat.emissive, 1.0);
        }
        if let Some(t) = tex_ref(&mat.emissive_texture) {
            m.emission_map = t;
        }
        m.double_sided = mat.double_sided;
        match mat.alpha_mode {
            AlphaMode::Opaque => {}
            AlphaMode::Mask => {
                m.blend_mode = 1;
                m.cutoff = mat.alpha_cutoff;
            }
            AlphaMode::Blend => m.blend_mode = 2,
        }
        let h_idx = match mat.height_texture {
            Some(TextureSlot::Embedded(idx)) if idx < doc.textures.len() => Some(idx),
            _ => None,
        };
        model.height_maps.push(h_idx);
        model.materials.push(Some(Arc::new(m)));
    }

    // 3. Skeleton nodes & skin
    let mut skin_index: Option<usize> = None;
    let bind_poses = doc.skeleton.bind_poses();
    if !doc.skeleton.is_empty() {
        let base = model.nodes.len();
        let n_bones = doc.skeleton.bones.len();
        let mut bone_children: Vec<Vec<usize>> = vec![Vec::new(); n_bones];
        for (i, b) in doc.skeleton.bones.iter().enumerate() {
            if let Some(p) = b.parent
                && p < n_bones
            {
                bone_children[p].push(base + i);
            }
        }
        let mut joints = Vec::with_capacity(n_bones);
        for (i, b) in doc.skeleton.bones.iter().enumerate() {
            let local_pos = if let Some(p) = b.parent {
                let ph = doc.skeleton.bones[p].head;
                Vec3::new(b.head[0] - ph[0], b.head[1] - ph[1], b.head[2] - ph[2])
            } else {
                Vec3::new(b.head[0], b.head[1], b.head[2])
            };
            let ni = model.nodes.len();
            model.nodes.push(ModelNode {
                name: b.name.clone(),
                parent: b.parent.filter(|&p| p < n_bones).map(|p| base + p),
                children: std::mem::take(&mut bone_children[i]),
                translation: local_pos,
                ..Default::default()
            });
            joints.push(ni);
            if b.parent.is_none() {
                model.roots.push(ni);
            }
        }
        skin_index = Some(model.skins.len());
        model.skins.push(ModelSkin { joints });
    }

    // 4. LOD families validation
    let mut families: BTreeMap<&String, (Vec<String>, &Vec<f32>)> = BTreeMap::new();
    for (name, heights) in &doc.designs.lod_heights {
        if !doc.part(name).is_some_and(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly)) {
            continue;
        }
        if !(2..=17).contains(&heights.len())
            || heights.windows(2).any(|p| p[0] <= p[1])
            || heights.iter().any(|h| !(0.0..=1.0).contains(h))
        {
            return Err("invalid LOD thresholds".into());
        }
        let mut names = vec![name.clone()];
        for i in 1..heights.len() {
            let lod = format!("{name}_LOD{i}");
            let part = doc.part(&lod).ok_or_else(|| "generated LOD missing".to_owned())?;
            if part.role != PartRole::Lod(i as u8) {
                return Err("unexpected LOD role".into());
            }
            names.push(lod);
        }
        families.insert(name, (names, heights));
    }

    // 5. Parts -> ModelMesh & ModelNode directly in ZEngine LH space
    let mut part_node_map: HashMap<String, usize> = HashMap::new();
    let mut part_parents: Vec<(usize, Option<String>)> = Vec::new();
    let mut mesh_target_names: Vec<Vec<String>> = Vec::new();

    for part in &doc.parts {
        let lower = matches!(part.role, PartRole::Lod(_))
            && families.values().any(|(names, _)| names[1..].contains(&part.name));
        if !lower && (!part.visible || !matches!(part.role, PartRole::Main | PartRole::Lowpoly)) {
            continue;
        }
        let mut eval = doc.evaluate_part_mesh(part);
        if skin_index.is_some() && eval.vert_ids().any(|id| !eval.vert(id).unwrap().weights.is_empty()) {
            eval = doc.mesh_in_model_space(part, eval);
        }
        let sub_meshes = eval.to_render_meshes(&part.name, doc.auto_smooth_deg, &bind_poses);
        if sub_meshes.is_empty() {
            continue;
        }

        let mut mm = ModelMesh { name: part.name.clone(), primitives: Vec::with_capacity(sub_meshes.len()) };
        let mut target_names: Vec<String> = Vec::new();
        let mut any_skinned = false;

        for (mat_slot, mut mesh) in sub_meshes {
            if mesh.is_skinned() {
                any_skinned = true;
                if mesh.bind_poses.is_empty() {
                    mesh.bind_poses = bind_poses.clone();
                }
            }
            if target_names.is_empty() && !mesh.blend_shapes.is_empty() {
                target_names = mesh.blend_shapes.iter().map(|b| b.name.clone()).collect();
            }
            mesh.tangents = compute_lh_tangents(&mesh);
            // Match `load_primitive` skin weight normalization.
            for sw in &mut mesh.skin {
                let sum: f32 = sw.weights.iter().sum();
                if sum > 1e-6 {
                    for w in &mut sw.weights {
                        *w /= sum;
                    }
                } else {
                    sw.weights[0] = 1.0;
                }
            }
            mesh.recalculate_bounds();
            let material = Some((mat_slot as usize).min(model.materials.len().saturating_sub(1)));
            mm.primitives.push(ModelPrimitive { mesh: Some(Arc::new(mesh)), material });
        }

        let mesh_idx = model.meshes.len();
        model.meshes.push(mm);
        mesh_target_names.push(target_names);

        let ni = model.nodes.len();
        model.nodes.push(ModelNode {
            name: part.name.clone(),
            parent: None,
            children: Vec::new(),
            translation: part.position,
            rotation: if part.rotation_deg != Vec3::ZERO { part.rotation_quat().normalized() } else { Quat::IDENTITY },
            scale: part.scale,
            mesh: Some(mesh_idx),
            skin: if any_skinned { skin_index } else { None },
            camera: None,
            light: None,
            weights: Vec::new(),
        });
        part_node_map.insert(part.name.clone(), ni);
        if !lower {
            part_parents.push((ni, part.parent.clone()));
        }
    }

    for (ni, parent) in part_parents {
        if let Some(pname) = parent
            && let Some(&pni) = part_node_map.get(&pname)
        {
            model.nodes[ni].parent = Some(pni);
            model.nodes[pni].children.push(ni);
            continue;
        }
        model.roots.push(ni);
    }

    // 6. Attach lower LODs under their base node's parent/roots (matching `load_gltf_bytes`)
    if !families.is_empty() {
        let mut used = HashSet::new();
        for (names, heights) in families.values() {
            let nodes: Vec<usize> = names
                .iter()
                .map(|name| part_node_map.get(name).copied().ok_or_else(|| "empty LOD mesh".to_owned()))
                .collect::<Result<Vec<_>, _>>()?;
            if nodes.iter().any(|&i| !used.insert(i)) {
                return Err("duplicate LOD node".into());
            }
            let base = nodes[0];
            let parent = model.nodes[base].parent;
            for &i in &nodes[1..] {
                if model.nodes[i].skin != model.nodes[base].skin {
                    return Err("a lower LOD must be a detached leaf sharing its base skin".into());
                }
                model.nodes[i].parent = parent;
                if let Some(p) = parent {
                    model.nodes[p].children.push(i);
                } else {
                    model.roots.push(i);
                }
            }
            model.lod_groups.push(ModelLods { nodes, heights: (*heights).clone() });
        }
    }

    model.unique_node_names();

    // 7. Animations directly in ZEngine LH space
    let rests = model.rest_rotations();
    let mode = KeyMode::Linear as i32;
    for clip_src in doc.motion.clips.values() {
        clip_src.validate(doc).map_err(|e| e.to_string())?;
        let mut clip = AnimationClip { name: clip_src.name.clone(), looping: true, ..Default::default() };
        let times: Vec<f32> = clip_src.keys.iter().map(|k| k.time).collect();
        let mut has_channel = false;

        if !times.is_empty() {
            for (i, bone) in doc.skeleton.bones.iter().enumerate() {
                let node_path = model.node_path(i);
                if clip_src.keys.iter().any(|k| k.state.pose.contains_key(&bone.name)) {
                    has_channel = true;
                    let mut last = Quat::IDENTITY;
                    let rots: Vec<Quat> = clip_src
                        .keys
                        .iter()
                        .map(|k| {
                            let euler = k.state.pose.get(&bone.name).copied().unwrap_or_default();
                            let mut q = Quat::euler(Vec3::new(euler[0], euler[1], euler[2]));
                            if q.x * last.x + q.y * last.y + q.z * last.z + q.w * last.w < 0.0 {
                                q = Quat::new(-q.x, -q.y, -q.z, -q.w);
                            }
                            last = q;
                            q
                        })
                        .collect();
                    for (prop, comp) in [
                        ("localRotation.x", 0usize),
                        ("localRotation.y", 1),
                        ("localRotation.z", 2),
                        ("localRotation.w", 3),
                    ] {
                        let b = clip.get_or_add(&node_path, "Transform", prop);
                        b.curve.keys = times
                            .iter()
                            .enumerate()
                            .map(|(k, &time)| {
                                let q = rots[k];
                                let value = match comp {
                                    0 => q.x,
                                    1 => q.y,
                                    2 => q.z,
                                    _ => q.w,
                                };
                                Keyframe { time, value, mode }
                            })
                            .collect();
                    }
                }
                if clip_src.keys.iter().any(|k| k.state.translations.contains_key(&bone.name)) {
                    has_channel = true;
                    let ph = bone.parent.map_or([0.0; 3], |j| doc.skeleton.bones[j].head);
                    let rest = Vec3::new(bone.head[0] - ph[0], bone.head[1] - ph[1], bone.head[2] - ph[2]);
                    let pos: Vec<Vec3> = clip_src
                        .keys
                        .iter()
                        .map(|k| {
                            let t = k.state.translations.get(&bone.name).copied().unwrap_or_default();
                            rest + Vec3::new(t[0], t[1], t[2])
                        })
                        .collect();
                    for (prop, comp) in [("localPosition.x", 0usize), ("localPosition.y", 1), ("localPosition.z", 2)] {
                        let b = clip.get_or_add(&node_path, "Transform", prop);
                        b.curve.keys = times
                            .iter()
                            .enumerate()
                            .map(|(k, &time)| {
                                let p = pos[k];
                                let value = match comp {
                                    0 => p.x,
                                    1 => p.y,
                                    _ => p.z,
                                };
                                Keyframe { time, value, mode }
                            })
                            .collect();
                    }
                }
            }

            for p in &doc.parts {
                let Some(&node) = part_node_map.get(&p.name) else { continue };
                let Some(mi) = model.nodes[node].mesh else { continue };
                let names = &mesh_target_names[mi];
                if names.is_empty()
                    || !clip_src.keys.iter().any(|k| names.iter().any(|n| k.state.morph_weights.contains_key(n)))
                {
                    continue;
                }
                has_channel = true;
                let mesh = &model.meshes[mi];
                let node_path = model.node_path(node);
                let combined = mesh.shared_skin() && model.nodes[node].skin.is_some();
                for (pi, prim) in mesh.primitives.iter().enumerate() {
                    if combined && pi > 0 {
                        break;
                    }
                    let shapes =
                        if combined { names.len() } else { prim.mesh.as_ref().map_or(0, |m| m.blend_shapes.len()) };
                    if shapes == 0 {
                        continue;
                    }
                    let target_path = if !combined && mesh.primitives.len() > 1 {
                        if node_path.is_empty() {
                            format!("{}_{pi}", mesh.name)
                        } else {
                            format!("{node_path}/{}_{pi}", mesh.name)
                        }
                    } else {
                        node_path.clone()
                    };
                    let comp = if combined
                        || (model.nodes[node].skin.is_some() && prim.mesh.as_ref().is_some_and(|m| m.is_skinned()))
                    {
                        "SkinnedMeshRenderer"
                    } else {
                        "MeshRenderer"
                    };
                    for (w, shape_name) in names.iter().take(shapes).enumerate() {
                        let b = clip.get_or_add(&target_path, comp, &format!("blendShape.{w}"));
                        b.curve.keys = times
                            .iter()
                            .enumerate()
                            .map(|(k, &time)| {
                                let value =
                                    clip_src.keys[k].state.morph_weights.get(shape_name).copied().unwrap_or(0.0);
                                Keyframe { time, value, mode }
                            })
                            .collect();
                    }
                }
            }
        }
        if !has_channel {
            return Err("clip has no exported channels".into());
        }
        clip.continuous_rotations(|path| rests.get(path).copied());
        clip.recalculate_length();
        model.clips.push(Some(Arc::new(clip)));
    }

    // 8. Dynamics
    if !doc.designs.dynamics.is_empty() {
        let names: Vec<&str> = part_node_map.keys().map(String::as_str).collect();
        let d = zengine_model::dynamics::compile(doc, &doc.designs.dynamics, &names).map_err(|e| e.to_string())?;
        let meshes: Vec<&str> = model.nodes.iter().filter(|n| n.mesh.is_some()).map(|n| n.name.as_str()).collect();
        let node_names: Vec<&str> = model.nodes.iter().map(|n| n.name.as_str()).collect();
        d.validate(&meshes, &node_names)?;
        model.dynamics = d;
    }

    Ok(model)
}

fn map_err(e: zengine_model::ModelError) -> CliError {
    let kind = match e.code {
        "NOT_FOUND" => Kind::NotFound,
        "SELECTION_MISMATCH" | "TOPOLOGY_ERROR" => Kind::ValidationFailed,
        "INVALID_ARGUMENT" => Kind::Usage,
        _ => Kind::Internal,
    };
    CliError::new(kind, e.message)
}

/// Resolves either a project-relative path (`Assets/...`), GUID, or absolute path to `(abs_path, opt_project_rel)`.
fn resolve_model_path(ws: &Workspace, raw: &str, ensure_ext: Option<&str>) -> (PathBuf, Option<String>) {
    let p = Path::new(raw);
    if p.is_absolute() {
        let mut abs = p.to_path_buf();
        if let Some(ext) = ensure_ext
            && abs.extension().is_none()
        {
            abs.set_extension(ext);
        }
        let rel = abs.strip_prefix(&ws.root).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
        return (abs, rel);
    }
    // Check if `raw` is an existing asset GUID or project asset path.
    if let Ok(rec) = ws.asset(raw)
        && !rec.is_folder
    {
        let abs = ws.absolute(&rec.path);
        return (abs, Some(rec.path));
    }
    let mut rel = ws.project_path(raw);
    if let Some(ext) = ensure_ext
        && !rel.to_ascii_lowercase().ends_with(&format!(".{ext}"))
    {
        rel = format!("{rel}.{ext}");
    }
    let abs = ws.absolute(&rel);
    (abs, Some(rel))
}

/// Refreshes the asset database and invalidates any cached `ModelData`/meshes for a modified asset path so
/// a live `zengine-editor` viewport reloads it immediately on the next frame.
fn notify_asset_changed(ws: &mut Workspace, rel: Option<&str>) -> Option<String> {
    let rel = rel?;
    ws.db.refresh();
    if let Some(rec) = ws.db.find_by_path(rel).cloned() {
        let guid = rec.guid.to_string();
        ws.db.invalidate_asset(&guid);
        return Some(guid);
    }
    None
}

fn save_and_notify(
    ws: &mut Workspace,
    doc: &ModelDocument,
    abs: &Path,
    rel: Option<&str>,
    dry: bool,
) -> CliResult<Option<String>> {
    if dry {
        return Ok(None);
    }
    doc.save_file(abs).map_err(map_err)?;
    Ok(notify_asset_changed(ws, rel))
}

fn from_json<T: serde::de::DeserializeOwned>(v: &Json, label: &str) -> CliResult<T> {
    serde_json::from_value(v.clone()).map_err(|e| CliError::new(Kind::Usage, format!("invalid {label}: {e}")))
}

/// Dispatches all `model.*` methods (`Scope::Assets`).
pub fn run(ws: &mut Workspace, method: &str, p: &Params) -> CliResult<Report> {
    zengine_model_gpu::install();
    let dry = p.bool("dryRun");
    match method {
        "model.new" => op_new(ws, p, dry),
        "model.from_asset" => op_from_asset(ws, p, dry),
        "model.build" => op_build(ws, p, dry),
        "model.brush" => op_brush(ws, p, dry),
        "model.history" => op_history(ws, p, dry),
        "model.op" => op_step(ws, p, dry),
        "model.batch" => op_batch(ws, p, dry),
        "model.modifier" => op_modifier(ws, p, dry),
        "model.sculpt" => op_sculpt(ws, p, dry),
        "model.remesh" => op_remesh(ws, p, dry),
        "model.boolean" => op_boolean(ws, p, dry),
        "model.uv" => op_uv(ws, p, dry),
        "model.bake" => op_bake(ws, p, dry),
        "model.lod" => op_lod(ws, p, dry),
        "model.rig" => op_rig(ws, p, dry),
        "model.describe" => op_describe(ws, p),
        "model.schema" => Ok(schema_report()),
        "model.validate_recipe" => Ok(validation_report(&ws.root, p.get("recipe").unwrap_or(&Json::Null))),
        "model.explain" => op_explain(ws, p),
        "model.repair" => op_repair(ws, p, dry),
        "model.calibrate" => op_calibrate(ws, p),
        "model.fit" => op_fit(ws, p, dry),
        "model.inspect" => op_inspect(ws, p),
        "model.measure" => op_measure(ws, p),
        "model.diff" => op_diff(ws, p),
        "model.preview" => op_preview(ws, p),
        "model.check" => op_check(ws, p),
        "model.sheet" => op_sheet(ws, p),
        "model.export" => op_export(ws, p, dry),
        "model.pack" => op_pack(ws, p, dry),
        "model.optimize" => op_optimize(ws, p, dry),
        _ => err(Kind::NotFound, format!("Unknown model method '{method}'")),
    }
}

fn op_new(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("path")?, Some("zmodel"));
    let name = p
        .opt_str("name")
        .map(str::to_owned)
        .unwrap_or_else(|| abs.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Model".into()));
    let prim: PrimitiveSpec = match p.get("primitive") {
        Some(v) if !v.is_null() => from_json(v, "primitive")?,
        _ => PrimitiveSpec::Cube { size: [1.0, 1.0, 1.0], center: [0.0, 0.0, 0.0], subdivisions: 1 },
    };
    let part_name = p.opt_str("part").unwrap_or("Body");
    let doc = recipe::start(&name, Some((part_name, prim))).map_err(map_err)?;
    let sum = doc.parts[0].mesh.describe();
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    let path_str = rel.unwrap_or_else(|| abs.to_string_lossy().into_owned());
    Ok(report(
        json!({ "path": path_str, "guid": guid, "name": name, "verts": sum.verts, "faces": sum.faces, "dryRun": dry }),
        format!("Created model '{path_str}' ({} verts, {} faces)", sum.verts, sum.faces),
    ))
}

fn op_from_asset(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let src_raw = p.str("src")?;
    let (src_abs, _) = resolve_model_path(ws, src_raw, None);
    let ext = src_abs.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let model_data = if ext == "fbx" {
        zengine_anim::load_fbx(&src_abs, "import")
    } else {
        zengine_anim::load_gltf(&src_abs, "import")
    }
    .map_err(|e| CliError::new(Kind::ValidationFailed, format!("failed to import '{src_raw}': {e}")))?;

    let recover_quads = p.get("quadrangulate").and_then(Json::as_bool).unwrap_or(true);

    let doc = zengine_model::import::from_asset(&model_data, recover_quads).map_err(map_err)?;
    let (dst_abs, dst_rel) = resolve_model_path(ws, p.str("dst")?, Some("zmodel"));
    let guid = save_and_notify(ws, &doc, &dst_abs, dst_rel.as_deref(), dry)?;
    let path_str = dst_rel.unwrap_or_else(|| dst_abs.to_string_lossy().into_owned());
    Ok(report(
        json!({
            "path": path_str,
            "guid": guid,
            "parts": doc.parts.len(),
            "bones": doc.skeleton.bones.len(),
            "dryRun": dry,
        }),
        format!(
            "Imported '{src_raw}' into '{path_str}' ({} parts, {} bones)",
            doc.parts.len(),
            doc.skeleton.bones.len()
        ),
    ))
}

fn op_build(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let mut raw: Json = match p.get("recipe") {
        Some(Json::String(file_str)) => {
            let (abs, _) = resolve_model_path(ws, file_str, None);
            let txt = std::fs::read_to_string(&abs)
                .map_err(|e| CliError::new(Kind::NotFound, format!("cannot read recipe '{file_str}': {e}")))?;
            serde_json::from_str(&txt).map_err(|e| CliError::new(Kind::Usage, format!("invalid recipe JSON: {e}")))?
        }
        Some(v) if v.is_object() => v.clone(),
        _ => return err(Kind::Usage, "model.build requires 'recipe' (file path or JSON object)"),
    };

    if let Some(steps) = raw.get_mut("steps") {
        brush::Resolver::new(&ws.root).steps(steps).map_err(map_err)?;
    }
    let recipe: Recipe =
        serde_json::from_value(raw).map_err(|e| CliError::new(Kind::Usage, format!("invalid recipe: {e}")))?;
    let (doc, steps) = recipe::execute_with_history(&recipe, p.bool("history")).map_err(map_err)?;
    let (out_abs, out_rel) = resolve_model_path(ws, p.str("out")?, Some("zmodel"));
    let guid = save_and_notify(ws, &doc, &out_abs, out_rel.as_deref(), dry)?;

    let mut data = Map::new();
    let path_str = out_rel.unwrap_or_else(|| out_abs.to_string_lossy().into_owned());
    data.insert("path".into(), json!(path_str));
    data.insert("guid".into(), json!(guid));
    data.insert("steps".into(), json!(steps));
    data.insert("parts".into(), json!(doc.parts.len()));

    if let Some(glb_raw) = p.opt_str("exportGlb")
        && !dry
    {
        let (glb_abs, glb_rel) = resolve_model_path(ws, glb_raw, Some("glb"));
        glb::export_glb_file(&doc, &glb_abs).map_err(map_err)?;
        notify_asset_changed(ws, glb_rel.as_deref());
        data.insert("exportedGlb".into(), json!(glb_rel.unwrap_or_else(|| glb_abs.to_string_lossy().into_owned())));
    }
    if p.bool("check") {
        let rep = check::check_assembly(&doc, &CheckOpts::default());
        data.insert("check".into(), serde_json::to_value(&rep).unwrap_or(Json::Null));
    }
    if let Some(sheet_raw) = p.opt_str("sheet")
        && !dry
    {
        let (sheet_abs, _) = resolve_model_path(ws, sheet_raw, Some("png"));
        let srep = render_sheet::render_document_sheet(&doc, &SheetOpts::default(), &sheet_abs).map_err(map_err)?;
        data.insert("sheet".into(), serde_json::to_value(&srep).unwrap_or(Json::Null));
    }

    Ok(report(Json::Object(data), format!("Built '{}' ({} steps, {} parts)", path_str, steps.len(), doc.parts.len())))
}

fn op_brush(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let action = p.str("action")?;
    let (out, rel) = p
        .opt_str("out")
        .map(|raw| {
            let (abs, rel) = resolve_model_path(ws, raw, None);
            (Some(abs), rel)
        })
        .unwrap_or_default();
    let opts = p.get("opts").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
    let data = brush::command(&ws.root, action, p.opt_str("source"), opts, out.as_deref(), dry).map_err(map_err)?;
    if !dry && matches!(action, "create" | "import" | "capture" | "export") {
        notify_asset_changed(ws, rel.as_deref());
    }
    if action == "update"
        && data["applied"] == true
        && let Some(model) = data["model"].as_str()
    {
        let (_, rel) = resolve_model_path(ws, model, None);
        notify_asset_changed(ws, rel.as_deref());
    }
    let human = serde_json::to_string_pretty(&data).unwrap();
    Ok(report(data, human))
}

fn op_history(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let name = p.opt_str("name");
    let id = p.get("id").filter(|v| !v.is_null()).map(|v| from_json(v, "history id")).transpose()?;
    let action = p.str("action")?;
    let data = match action {
        "list" if name.is_none() && id.is_none() => doc.history.list(),
        "show" if name.is_none() => doc.history.show(id).map_err(map_err)?,
        "checkpoint" | "undo" | "redo" | "switch" => {
            if action == "checkpoint" {
                if id.is_some() {
                    return err(Kind::Usage, "checkpoint uses the current revision");
                }
                doc.checkpoint(p.str("name")?).map_err(map_err)?;
            } else {
                doc.navigate(action, id, name).map_err(map_err)?;
            }
            save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
            let mut list = doc.history.list();
            list["dryRun"] = json!(dry);
            list
        }
        _ => return err(Kind::Usage, "use list, show, checkpoint, undo, redo or switch with matching options"),
    };
    let human = serde_json::to_string_pretty(&data).unwrap();
    Ok(report(data, human))
}

fn op_step(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let step_val = p.get("step").ok_or_else(|| CliError::new(Kind::Usage, "model.op requires 'step'"))?;
    let mut input = step_val.clone();
    brush::Resolver::new(&ws.root).step(&mut input).map_err(map_err)?;
    let step: RecipeStep =
        serde_json::from_value(input).map_err(|e| CliError::new(Kind::Usage, format!("invalid step: {e}")))?;
    let rep = recipe::execute_step(&mut doc, 0, &step).map_err(map_err)?;
    if let Some(rec) = &mut doc.recipe {
        rec.steps.push(step.clone());
    }
    doc.record_edit(&rep.op, std::slice::from_ref(&step)).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(
        json!({ "op": rep.op, "details": rep.details,"updated_parts":rep.updated_parts, "guid": guid, "dryRun": dry }),
        format!("Applied '{}' to '{}'", rep.op, rel.unwrap_or_else(|| abs.to_string_lossy().into_owned())),
    ))
}

fn parse_steps(ws: &Workspace, mut input: Json) -> CliResult<Vec<RecipeStep>> {
    brush::Resolver::new(&ws.root).steps(&mut input).map_err(map_err)?;
    serde_json::from_value(input).map_err(|e| CliError::new(Kind::Usage, format!("invalid steps: {e}")))
}

fn op_batch(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let steps_val = p.get("steps").ok_or_else(|| CliError::new(Kind::Usage, "model.batch requires 'steps'"))?;
    let raw = match steps_val {
        Json::String(file_str) => {
            let (sabs, _) = resolve_model_path(ws, file_str, None);
            let txt = std::fs::read_to_string(&sabs)
                .map_err(|e| CliError::new(Kind::NotFound, format!("cannot read steps '{file_str}': {e}")))?;
            serde_json::from_str(&txt).map_err(|e| CliError::new(Kind::Usage, format!("invalid steps JSON: {e}")))?
        }
        v => v.clone(),
    };
    let steps = parse_steps(ws, raw)?;
    let mut reports = Vec::with_capacity(steps.len());
    for (i, step) in steps.iter().enumerate() {
        let rep = recipe::execute_step(&mut doc, i, step).map_err(map_err)?;
        reports.push(rep);
    }
    if let Some(rec) = &mut doc.recipe {
        rec.steps.extend(steps.iter().cloned());
    }
    doc.record_edit("batch", &steps).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(json!({ "steps": reports, "guid": guid, "dryRun": dry }), format!("Applied {} steps", reports.len())))
}

fn op_modifier(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
    let action = p.str("action")?;
    match action {
        "add" => {
            let mval =
                p.get("modifier").ok_or_else(|| CliError::new(Kind::Usage, "modifier add requires 'modifier'"))?;
            let m: Modifier = from_json(mval, "modifier")?;
            if matches!(m, Modifier::Multires { .. }) {
                return err(Kind::Usage, "use model op with op=multires to allocate detail levels");
            }
            part.modifiers.push(m);
        }
        "remove" => {
            let idx = opt_i64(p, "index").unwrap_or(-1);
            if idx < 0 || (idx as usize) >= part.modifiers.len() {
                return err(Kind::Usage, format!("invalid modifier index {idx}"));
            }
            part.modifiers.remove(idx as usize);
        }
        "clear" => part.modifiers.clear(),
        "apply" => {
            let eval = modifiers::evaluate_modifiers(&part.mesh, &part.modifiers).map_err(map_err)?;
            part.mesh = eval;
            part.modifiers.clear();
        }
        _ => return err(Kind::Usage, format!("unknown modifier action '{action}' (add, remove, clear, apply)")),
    }
    let count = part.modifiers.len();
    before.propagate(&mut doc).map_err(map_err)?;
    doc.record_edit("modifier", &[]).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(
        json!({ "action": action, "modifiers": count, "guid": guid, "dryRun": dry }),
        format!("Modifier {action}: {count} active"),
    ))
}

fn op_sculpt(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let sval = p.get("sculpt").ok_or_else(|| CliError::new(Kind::Usage, "model.sculpt requires 'sculpt'"))?;
    let op: SculptOp = from_json(sval, "sculpt")?;
    let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
    let moved = sculpt::sculpt_part(part, &op).map_err(map_err)?;
    if let Some(recipe) = &mut doc.recipe {
        recipe.steps.push(RecipeStep::Sculpt { part: p.opt_str("part").map(str::to_owned), sculpt: op });
    }
    before.propagate(&mut doc).map_err(map_err)?;
    doc.record_edit("sculpt", &[]).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(json!({ "moved": moved, "guid": guid, "dryRun": dry }), format!("Sculpt moved {moved} vertices")))
}

fn op_remesh(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let opts = VoxelRemeshOpts {
        voxel_size: p.get("voxelSize").and_then(Json::as_f64).unwrap_or(0.05) as f32,
        smooth_union_k: p.get("smoothUnionK").and_then(Json::as_f64).unwrap_or(0.0) as f32,
        smooth_iterations: opt_i64(p, "smoothIterations").unwrap_or(2).max(0) as u32,
        project_to_source: p.get("projectToSource").and_then(Json::as_bool).unwrap_or(true),
        max_grid_res: opt_i64(p, "maxGridRes").unwrap_or(128).clamp(8, 256) as usize,
    };
    let merge_parts: Vec<String> = p
        .get("mergeParts")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();

    let remeshed = if merge_parts.is_empty() {
        let part = doc.part_or_default(p.opt_str("part")).map_err(map_err)?;
        let eval = doc.evaluate_part_mesh(part);
        remesh::voxel_remesh(&eval, &opts).map_err(map_err)?
    } else {
        let mut evals = Vec::with_capacity(merge_parts.len());
        for name in &merge_parts {
            let part =
                doc.part(name).ok_or_else(|| CliError::new(Kind::NotFound, format!("part '{name}' not found")))?;
            evals.push(doc.evaluate_part_mesh(part));
        }
        let refs: Vec<&zengine_model::BMesh> = evals.iter().collect();
        remesh::voxel_remesh_many(&refs, &opts).map_err(map_err)?
    };
    let sum = remeshed.describe();
    let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
    part.mesh = remeshed;
    part.modifiers.clear();
    before.propagate(&mut doc).map_err(map_err)?;
    doc.record_edit("remesh", &[]).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(
        json!({ "verts": sum.verts, "faces": sum.faces, "quads": sum.quads, "guid": guid, "dryRun": dry }),
        format!("Voxel remesh: {} verts, {} quads", sum.verts, sum.quads),
    ))
}

fn op_boolean(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let cutter_name = p.str("cutterPart")?;
    let mode_str = p.str("mode")?;
    let mode = match mode_str {
        "union" => BoolOp::Union,
        "difference" => BoolOp::Difference,
        "intersection" => BoolOp::Intersection,
        _ => return err(Kind::Usage, format!("unknown boolean mode '{mode_str}' (union, difference, intersection)")),
    };
    let quad = p.get("quadrangulate").and_then(Json::as_bool).unwrap_or(true);
    let remove_cutter = p.bool("removeCutter");

    let cutter = doc
        .part(cutter_name)
        .ok_or_else(|| CliError::new(Kind::NotFound, format!("cutter part '{cutter_name}' not found")))?;
    let cutter_eval = doc.evaluate_part_mesh(cutter);
    let target_eval = doc.evaluate_part_mesh(doc.part_or_default(p.opt_str("part")).map_err(map_err)?);
    let res = boolean::boolean(&target_eval, &cutter_eval, mode, quad).map_err(map_err)?;
    let sum = res.describe();
    let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
    part.mesh = res;
    part.modifiers.clear();
    if remove_cutter {
        doc.parts.retain(|x| x.name != cutter_name);
    }
    before.propagate(&mut doc).map_err(map_err)?;
    doc.record_edit("boolean", &[]).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(
        json!({ "verts": sum.verts, "faces": sum.faces, "guid": guid, "dryRun": dry }),
        format!("Boolean {mode_str}: {} verts, {} faces", sum.verts, sum.faces),
    ))
}

fn op_uv(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let action = p.str("action")?;
    let margin_px = opt_i64(p, "marginPx").unwrap_or(4).max(0) as u32;
    let atlas_size = opt_i64(p, "atlasSize").unwrap_or(1024).max(64) as u32;
    let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;

    let (data, human, mutated) = match action {
        "auto_seams" => {
            let ang = p.get("angleDeg").and_then(Json::as_f64).unwrap_or(60.0) as f32;
            let n = uv::auto_seams(&mut part.mesh, ang);
            (json!({ "seamsMarked": n }), format!("Marked {n} UV seams (>= {ang} deg)"), true)
        }
        "unwrap" => {
            let method: UnwrapMethod = match p.opt_str("method") {
                Some(m) => from_json(&Json::String(m.to_owned()), "method")?,
                None => UnwrapMethod::Lscm,
            };
            let rep = uv::unwrap(&mut part.mesh, method, margin_px, atlas_size).map_err(map_err)?;
            let human = format!(
                "Unwrapped UV ({} islands, coverage {:.1}%, overlaps {})",
                rep.islands,
                rep.coverage * 100.0,
                rep.overlapping_pairs
            );
            (serde_json::to_value(&rep).unwrap_or(Json::Null), human, true)
        }
        "pack" => {
            uv::pack_uvs(&mut part.mesh, margin_px, atlas_size, true);
            let rep = uv::check_uvs(&part.mesh);
            (
                serde_json::to_value(&rep).unwrap_or(Json::Null),
                format!("Packed {} UV islands (coverage {:.1}%)", rep.islands, rep.coverage * 100.0),
                true,
            )
        }
        "check" => {
            let rep = uv::check_uvs(&part.mesh);
            (
                serde_json::to_value(&rep).unwrap_or(Json::Null),
                format!(
                    "UV check: {} islands, overlaps {}, oob {}",
                    rep.islands, rep.overlapping_pairs, rep.out_of_bounds_faces
                ),
                false,
            )
        }
        _ => return err(Kind::Usage, format!("unknown uv action '{action}' (auto_seams, unwrap, pack, check)")),
    };
    if mutated {
        before.propagate(&mut doc).map_err(map_err)?;
        doc.record_edit("uv", &[]).map_err(map_err)?;
        save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    }
    Ok(report(data, human))
}

fn op_bake(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let low_part = doc.part(p.str("lowPart")?).ok_or_else(|| CliError::new(Kind::NotFound, "lowPart not found"))?;
    let high_part = doc.part(p.str("highPart")?).ok_or_else(|| CliError::new(Kind::NotFound, "highPart not found"))?;
    let low = low_part.name.clone();
    let mut slots = low_part
        .mesh
        .face_ids()
        .map(|f| low_part.mesh.face(f).unwrap().material)
        .collect::<std::collections::BTreeSet<_>>();
    let slot = slots.pop_first().ok_or_else(|| CliError::new(Kind::Usage, "empty lowpoly surface"))?;
    if p.bool("embed") && !slots.is_empty() {
        return err(Kind::Usage, "use bake_material per output material when embedding on a multi-material mesh");
    }
    let source = high_part.name.clone();

    let maps: Vec<BakeMapKind> = match p.get("maps").filter(|v| !v.is_null()) {
        Some(v) => from_json(v, "maps")?,
        None => vec![BakeMapKind::Normal, BakeMapKind::AmbientOcclusion],
    };
    let opts = BakeOpts {
        width: opt_i64(p, "width").unwrap_or(512).clamp(32, 4096) as u32,
        height: opt_i64(p, "height").unwrap_or(512).clamp(32, 4096) as u32,
        cage_offset: p.get("cageOffset").and_then(Json::as_f64).unwrap_or(0.05) as f32,
        max_ray_dist: p.get("maxRayDist").and_then(Json::as_f64).unwrap_or(0.25) as f32,
        padding_px: opt_i64(p, "paddingPx").unwrap_or(8).max(0) as u32,
        ao_samples: opt_i64(p, "aoSamples").unwrap_or(32).clamp(4, 256) as u32,
        ao_radius: p.get("aoRadius").and_then(Json::as_f64).unwrap_or(0.5) as f32,
    };

    let cage = bake::Cage {
        source,
        target_faces: None,
        source_faces: None,
        shell: None,
        offset: None,
        distance: None,
        fallback: true,
    };
    let (images, bake_rep) = bake::bake_document(&doc, &low, None, &[cage], &maps, &opts).map_err(map_err)?;
    let mut written = Vec::new();
    if !dry {
        if let Some(out_dir_raw) = p.opt_str("outDir") {
            let (out_dir_abs, _) = resolve_model_path(ws, out_dir_raw, None);
            let stem = p.opt_str("stem").unwrap_or(&doc.name);
            let write_meta = p.get("writeMeta").and_then(Json::as_bool).unwrap_or(true);
            written = bake::save_baked_maps(&images, &out_dir_abs, stem, write_meta).map_err(map_err)?;
        }
        if p.bool("embed") {
            bake::embed(&mut doc, &low, slot, &images, bake_rep.emissive_scale).map_err(map_err)?;
            before.propagate(&mut doc).map_err(map_err)?;
            doc.record_edit("bake", &[]).map_err(map_err)?;
            save_and_notify(ws, &doc, &abs, rel.as_deref(), false)?;
        } else {
            ws.db.refresh();
        }
    }

    Ok(report(
        json!({ "report": bake_rep, "files": written, "dryRun": dry }),
        format!("Baked {} map(s) ({}x{}, {} texels)", images.len(), opts.width, opts.height, bake_rep.texels_baked),
    ))
}

fn op_lod(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let ratios: Vec<f32> = match p.get("ratios").filter(|v| !v.is_null()) {
        Some(v) => from_json(v, "ratios")?,
        None => vec![0.5, 0.25, 0.1],
    };
    let lods = lod::generate_lods(&mut doc, p.opt_str("part"), &ratios).map_err(map_err)?;
    before.propagate(&mut doc).map_err(map_err)?;
    doc.record_edit("lod", &[]).map_err(map_err)?;
    let guid = save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(json!({ "lods": lods, "guid": guid, "dryRun": dry }), format!("Generated {} LOD level(s)", lods.len())))
}

fn op_rig(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let before = zengine_model::assembly::BeforeEdit::capture(&doc);
    let action = p.str("action")?;
    let args = p.get("args").cloned().unwrap_or_else(|| json!({}));

    let (data, human) = match action {
        "template" => {
            let tmpl: RigTemplate = from_json(&args, "rig template")?;
            doc.skeleton = rig::build_skeleton_template(&tmpl);
            let n = doc.skeleton.bones.len();
            (json!({ "bones": n }), format!("Created skeleton from template ({n} bones)"))
        }
        "add_bone" => {
            let bone: SkeletonBone = from_json(&args, "bone")?;
            let name = bone.name.clone();
            doc.skeleton.bones.push(bone);
            (json!({ "bones": doc.skeleton.bones.len() }), format!("Added bone '{name}'"))
        }
        "mirror_bones" => {
            let added = rig::mirror_bones(&mut doc.skeleton, Axis::X);
            (json!({ "added": added, "bones": doc.skeleton.bones.len() }), format!("Mirrored {added} bones"))
        }
        "auto_skin" => {
            let opts: AutoSkinOpts =
                if args.is_object() { from_json(&args, "auto_skin opts")? } else { AutoSkinOpts::default() };
            let skel = doc.skeleton.clone();
            let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
            let n = rig::auto_skin(&mut part.mesh, &skel, &opts).map_err(map_err)?;
            (json!({ "skinnedVerts": n }), format!("Auto-skinned {n} vertices across {} bones", skel.bones.len()))
        }
        "paint_weight" => {
            let bone_name = args
                .get("bone")
                .and_then(Json::as_str)
                .ok_or_else(|| CliError::new(Kind::Usage, "paint_weight requires 'bone'"))?;
            let bi = doc
                .skeleton
                .find_bone(bone_name)
                .ok_or_else(|| CliError::new(Kind::NotFound, format!("bone '{bone_name}' not found")))?
                as u16;
            let center: [f32; 3] = from_json(args.get("center").unwrap_or(&json!([0.0, 0.0, 0.0])), "center")?;
            let radius = args.get("radius").and_then(Json::as_f64).unwrap_or(0.2) as f32;
            let weight = args.get("weight").and_then(Json::as_f64).unwrap_or(1.0) as f32;
            let strength = args.get("strength").and_then(Json::as_f64).unwrap_or(1.0) as f32;
            let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
            let n = rig::paint_bone_weight(
                &mut part.mesh,
                bi,
                Vec3::new(center[0], center[1], center[2]),
                radius,
                weight,
                strength,
                Falloff::Smooth,
            );
            (json!({ "painted": n }), format!("Painted weight for '{bone_name}' on {n} vertices"))
        }
        "mirror_weights" => {
            let skel = doc.skeleton.clone();
            let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
            let n = rig::mirror_weights(&mut part.mesh, &skel, Axis::X);
            (json!({ "mirrored": n }), format!("Mirrored skin weights onto {n} vertices"))
        }
        "split_morph_lr" => {
            let name = args
                .get("name")
                .and_then(Json::as_str)
                .ok_or_else(|| CliError::new(Kind::Usage, "split_morph_lr requires 'name'"))?;
            let width = args.get("transitionWidth").and_then(Json::as_f64).unwrap_or(0.04) as f32;
            let part = doc.part_or_default_mut(p.opt_str("part")).map_err(map_err)?;
            rig::split_morph_lr(&mut part.mesh, name, width).map_err(map_err)?;
            (json!({ "morphs": part.mesh.morphs.len() }), format!("Split morph '{name}' into _L / _R"))
        }
        _ => {
            return err(
                Kind::Usage,
                format!(
                    "unknown rig action '{action}' (template, add_bone, mirror_bones, auto_skin, paint_weight, mirror_weights, split_morph_lr)"
                ),
            );
        }
    };
    before.propagate(&mut doc).map_err(map_err)?;
    doc.record_edit("rig", &[]).map_err(map_err)?;
    save_and_notify(ws, &doc, &abs, rel.as_deref(), dry)?;
    Ok(report(data, human))
}

fn op_describe(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let evaluated = p.get("evaluated").and_then(Json::as_bool).unwrap_or(true);
    let mut parts_json = Vec::with_capacity(doc.parts.len());
    for part in &doc.parts {
        let m = if evaluated { doc.evaluate_part_mesh(part) } else { part.mesh.clone() };
        parts_json.push(json!({
            "name": part.name,
            "position":[part.position.x,part.position.y,part.position.z],
            "rotation_deg":[part.rotation_deg.x,part.rotation_deg.y,part.rotation_deg.z],
            "scale":[part.scale.x,part.scale.y,part.scale.z],
            "role": part.role,
            "visible": part.visible,
            "modifiers": part.modifiers.len(),
            "detailVertices":zengine_model::multires::stack(part).map(|s|s.layers.iter().map(|l|l.len()).collect::<Vec<_>>()),
            "summary": m.describe(),
        }));
    }
    let bone_names: Vec<&str> = doc.skeleton.bones.iter().map(|b| b.name.as_str()).collect();
    Ok(report(
        json!({
            "name": doc.name,
            "parts": parts_json,
            "materials": doc.materials.len(),
            "textures": doc.textures.len(),
            "bones": bone_names,
            "hasRecipe": doc.recipe.is_some(),
            "assembly":zengine_model::assembly::describe(&doc).map_err(map_err)?,
        }),
        format!("Model '{}' ({} parts, {} bones)", doc.name, doc.parts.len(), doc.skeleton.bones.len()),
    ))
}

fn op_calibrate(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: zengine_model::calibration::Calibration =
        from_json(p.get("opts").unwrap_or(&Json::Null), "calibration opts")?;
    let data = opts.solve(&doc).map_err(map_err)?;
    let human = serde_json::to_string_pretty(&data).unwrap();
    Ok(report(data, human))
}

fn op_fit(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: zengine_model::reference_fit::Request = from_json(p.get("opts").unwrap_or(&Json::Null), "fit opts")?;
    let out = p.opt_str("out").filter(|_| !dry).map(|o| resolve_model_path(ws, o, Some("png")).0);
    let result = opts.run(&doc, &ws.root, out.is_some()).map_err(map_err)?;
    if let Some(path) = &out {
        result.save(path).map_err(map_err)?;
    }
    let mut data = result.report;
    let step = RecipeStep::ApplyFit(Box::new(result.step));
    let apply = p.bool("apply") && !dry && data["moved"].as_u64().unwrap_or_default() > 0;
    if p.bool("includeStep") {
        data["step"] = json!(&step);
    }
    if apply {
        let change = recipe::execute_step(&mut doc, 0, &step).map_err(map_err)?;
        data["updated_parts"] = json!(change.updated_parts);
        if let Some(recipe) = &mut doc.recipe {
            recipe.steps.push(step);
        }
        doc.record_edit("fit", &[]).map_err(map_err)?;
        save_and_notify(ws, &doc, &abs, rel.as_deref(), false)?;
    }
    data["applied"] = json!(apply);
    data["path"] = json!(out);
    data["dryRun"] = json!(dry || !p.bool("apply"));
    let mut human = format!("{} {} vertex changes", if apply { "Applied" } else { "Previewed" }, data["moved"]);
    for part in data["targets"].as_array().unwrap() {
        let trace = part["loss_px"].as_array().unwrap();
        human.push_str(&format!(
            "\n{}  {:.3} -> {:.3} px  ({} iterations, {} protected)",
            part["part"].as_str().unwrap(),
            trace[0].as_f64().unwrap(),
            trace.last().unwrap().as_f64().unwrap(),
            part["accepted"],
            part["protected"]
        ));
    }
    Ok(report(data, human))
}

fn op_inspect(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: zengine_model::inspect::Inspect =
        p.get("opts").filter(|v| !v.is_null()).map(|v| from_json(v, "inspect opts")).transpose()?.unwrap_or_default();
    let data = opts.run(&doc, p.opt_str("part")).map_err(map_err)?;
    let human = serde_json::to_string_pretty(&data).unwrap();
    Ok(report(data, human))
}

fn op_measure(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let evaluated = p.get("evaluated").and_then(Json::as_bool).unwrap_or(true);
    let requests: Vec<zengine_model::measure::Measurement> =
        from_json(p.get("measures").unwrap_or(&Json::Null), "measures")?;
    if requests.is_empty() {
        return err(Kind::Usage, "provide at least one measurement");
    }
    let results = requests.iter().map(|r| r.run(&doc, evaluated)).collect::<Result<Vec<_>, _>>().map_err(map_err)?;
    let human = results.iter().map(|r| format!("{}  {} {}", r.kind, r.value, r.unit)).collect::<Vec<_>>().join("\n");
    Ok(report(json!({"measurements":results}), human))
}

fn review_opts(p: &Params) -> CliResult<SheetOpts> {
    p.get("opts").filter(|v| !v.is_null()).map(|v| from_json(v, "sheet opts")).transpose().map(|opts| {
        opts.unwrap_or_else(|| SheetOpts {
            mode: render_sheet::SheetMode::Color,
            wireframe: false,
            ..Default::default()
        })
    })
}

pub fn schema_report() -> Report {
    let schema = zengine_model::schema::recipe_schema();
    report(schema.clone(), serde_json::to_string_pretty(schema).unwrap())
}

pub fn validation_report(root: &Path, raw: &Json) -> Report {
    let data = zengine_model::schema::validate_in(root, raw);
    let human = serde_json::to_string_pretty(&data).unwrap();
    report(data, human)
}

fn op_explain(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: zengine_model::explain::Explain = from_json(p.get("opts").unwrap_or(&Json::Null), "explain opts")?;
    let data = opts.run(&doc).map_err(map_err)?;
    let human = serde_json::to_string_pretty(&data).unwrap();
    Ok(report(data, human))
}

fn op_repair(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, rel) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let step = RecipeStep::Repair(from_json(p.get("repair").unwrap_or(&Json::Null), "repair")?);
    let opts: CheckOpts =
        p.get("checks").filter(|v| !v.is_null()).map(|v| from_json(v, "checks")).transpose()?.unwrap_or_default();
    let before = check::check_assembly(&doc, &opts);
    let mut staged = doc.clone();
    let result = recipe::execute_step(&mut staged, 0, &step).map_err(map_err)?;
    let after = check::check_assembly(&staged, &opts);
    let out = p.opt_str("out").map(|o| resolve_model_path(ws, o, Some("png")).0);
    if let Some(path) = &out {
        zengine_model::review::render_pair(&doc, &staged, &review_opts(p)?, path).map_err(map_err)?;
    }
    let apply = p.bool("apply") && !dry;
    if apply {
        if let Some(recipe) = &mut staged.recipe {
            recipe.steps.push(step);
        }
        staged.record_edit("repair", &[]).map_err(map_err)?;
        save_and_notify(ws, &staged, &abs, rel.as_deref(), false)?;
    }
    let human = format!(
        "{} {} repair(s), check passed: {}",
        if apply { "Applied" } else { "Previewed" },
        result.details["repaired"],
        after.passed
    );
    Ok(report(
        json!({"applied":apply,"dryRun":!apply,"path":out,"before":before,"after":after,"details":result.details}),
        human,
    ))
}

fn op_diff(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let load = |key| -> CliResult<ModelDocument> {
        let (abs, _) = resolve_model_path(ws, p.str(key)?, Some("zmodel"));
        ModelDocument::load_file(&abs).map_err(map_err)
    };
    let out = p.opt_str("out").map(|o| resolve_model_path(ws, o, Some("png")).0);
    let scale = p.get("scaleM").filter(|v| !v.is_null()).map(|v| from_json(v, "scaleM")).transpose()?;
    let result = zengine_model::review::diff(&load("model")?, &load("other")?, &review_opts(p)?, out.as_deref(), scale)
        .map_err(map_err)?;
    let human = serde_json::to_string_pretty(&result).unwrap();
    Ok(report(result, human))
}

fn op_preview(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let (out, _) = resolve_model_path(ws, p.str("out")?, Some("png"));
    let steps = parse_steps(ws, p.get("steps").cloned().unwrap_or(Json::Null))?;
    let checks =
        p.get("checks").filter(|v| !v.is_null()).map(|v| from_json(v, "checks")).transpose()?.unwrap_or_default();
    let result = zengine_model::review::preview(&doc, &steps, &review_opts(p)?, &checks, &out).map_err(map_err)?;
    let human = format!("Rendered {} (check passed: {})", out.display(), result["check"]["passed"]);
    Ok(report(result, human))
}

fn op_check(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: CheckOpts = match p.get("opts") {
        Some(v) if !v.is_null() => from_json(v, "check opts")?,
        _ => CheckOpts::default(),
    };
    if p.opt_str("part").is_some()
        && (opts.profile.is_some() || opts.motion.is_some() || opts.deviation.is_some() || !opts.conditions.is_empty())
    {
        return err(Kind::Usage, "profile, motion, deviation and conditions inspect the assembly; omit --part");
    }
    let chk_rep = if let Some(pname) = p.opt_str("part") {
        let part = doc.part_or_default(Some(pname)).map_err(map_err)?;
        let eval = if opts.evaluated { doc.evaluate_part_mesh(part) } else { part.mesh.clone() };
        check::check_mesh(&eval, &opts)
    } else {
        check::check_assembly(&doc, &opts)
    };
    let status = if chk_rep.passed { "PASS" } else { "FAIL" };
    let human = format!(
        "RESULT: {status} ({} verts, {} faces, {} est. tris, {} issue(s))",
        chk_rep.summary.verts,
        chk_rep.summary.faces,
        chk_rep.summary.estimated_tris,
        chk_rep.issues.len()
    );
    Ok(report(serde_json::to_value(&chk_rep).unwrap_or(Json::Null), human))
}

fn op_sheet(ws: &Workspace, p: &Params) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let (out_abs, _) = resolve_model_path(ws, p.str("out")?, Some("png"));
    let opts: SheetOpts = match p.get("opts") {
        Some(v) if !v.is_null() => from_json(v, "sheet opts")?,
        _ => SheetOpts::default(),
    };
    let rep = render_sheet::render_document_sheet(&doc, &opts, &out_abs).map_err(map_err)?;
    Ok(report(
        json!({ "path": out_abs.to_string_lossy(), "report": rep }),
        format!(
            "Rendered contact sheet '{}' ({}x{}, {} views)",
            out_abs.display(),
            rep.width,
            rep.height,
            rep.views.len()
        ),
    ))
}

fn op_export(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    if let Some(value) = p.get("map").filter(|v| !v.is_null()) {
        let channel: zengine_model::paint::Channel = from_json(value, "map")?;
        let material: u16 = match p.get("material").filter(|v| !v.is_null()) {
            Some(v) => from_json(v, "material")?,
            None => 0,
        };
        let (path, rel) = resolve_model_path(ws, p.str("out")?, Some("png"));
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
            return err(Kind::Usage, "map export requires a .png output");
        }
        let img = zengine_model::paint::map_image(&doc, material, channel).map_err(map_err)?;
        let guid = if dry {
            None
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
            }
            std::fs::write(&path, bake::encode_png(&img).map_err(map_err)?)
                .map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
            notify_asset_changed(ws, rel.as_deref())
        };
        return Ok(report(
            json!({"path":path,"map":channel,"material":material,"width":img.width(),"height":img.height(),"guid":guid,"dryRun":dry}),
            format!("Exported {channel:?} map to '{}'", path.display()),
        ));
    }
    let (out_abs, out_rel) = resolve_model_path(ws, p.str("out")?, Some("glb"));
    let guid = if !dry {
        glb::export_glb_file(&doc, &out_abs).map_err(map_err)?;
        notify_asset_changed(ws, out_rel.as_deref())
    } else {
        None
    };
    let path_str = out_rel.unwrap_or_else(|| out_abs.to_string_lossy().into_owned());
    Ok(report(json!({ "path": path_str, "guid": guid, "dryRun": dry }), format!("Exported GLB to '{path_str}'")))
}

fn op_pack(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: zengine_model::pack::PackOpts = match p.get("opts").filter(|v| !v.is_null()) {
        Some(v) => from_json(v, "opts")?,
        None => Default::default(),
    };
    let pack_rep = zengine_model::pack::pack_asset(&mut doc, &opts).map_err(map_err)?;
    let (out_abs, out_rel) = resolve_model_path(ws, p.str("out")?, Some("zmodel"));
    let is_glb = out_abs.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb"));
    let guid = if !dry {
        if let Some(parent) = out_abs.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
        }
        if is_glb {
            glb::export_glb_file(&doc, &out_abs).map_err(map_err)?;
        } else {
            doc.save_file(&out_abs).map_err(map_err)?;
        }
        notify_asset_changed(ws, out_rel.as_deref())
    } else {
        None
    };
    let path_str = out_rel.unwrap_or_else(|| out_abs.to_string_lossy().into_owned());
    Ok(report(
        json!({
            "path": path_str,
            "guid": guid,
            "dryRun": dry,
            "pack": pack_rep,
        }),
        format!(
            "Packed {} parts into '{}' ({} draw calls, {} atlases, {} tris, {:.1} px/m)",
            pack_rep.source_parts,
            path_str,
            pack_rep.draw_calls,
            pack_rep.atlases,
            pack_rep.total_tris,
            pack_rep.texels_per_meter
        ),
    ))
}

fn op_optimize(ws: &mut Workspace, p: &Params, dry: bool) -> CliResult<Report> {
    let (abs, _) = resolve_model_path(ws, p.str("model")?, Some("zmodel"));
    let mut doc = ModelDocument::load_file(&abs).map_err(map_err)?;
    let opts: zengine_model::optimize::OptimizeOpts = match p.get("opts").filter(|v| !v.is_null()) {
        Some(v) => from_json(v, "opts")?,
        None => Default::default(),
    };
    let opt_rep = zengine_model::optimize::optimize_model(&mut doc, &opts).map_err(map_err)?;
    let (out_abs, out_rel) = resolve_model_path(ws, p.str("out")?, Some("zmodel"));
    let is_glb = out_abs.extension().is_some_and(|e| e.eq_ignore_ascii_case("glb"));
    let guid = if !dry {
        if let Some(parent) = out_abs.parent() {
            std::fs::create_dir_all(parent).map_err(|e| CliError::new(Kind::Internal, e.to_string()))?;
        }
        if is_glb {
            glb::export_glb_file(&doc, &out_abs).map_err(map_err)?;
        } else {
            doc.save_file(&out_abs).map_err(map_err)?;
        }
        notify_asset_changed(ws, out_rel.as_deref())
    } else {
        None
    };
    let path_str = out_rel.unwrap_or_else(|| out_abs.to_string_lossy().into_owned());
    Ok(report(
        json!({
            "path": path_str,
            "guid": guid,
            "dryRun": dry,
            "optimize": opt_rep,
        }),
        format!(
            "Optimized '{}' -> '{}' ({} -> {} tris, {} texture(s) resized, mean err {:.4})",
            abs.display(),
            path_str,
            opt_rep.tris_before,
            opt_rep.tris_after,
            opt_rep.textures_resized,
            opt_rep.mean_error
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_doc_to_model_data_matches_glb_round_trip() {
        let mut doc = ModelDocument::new("BoxHero");
        let mesh = zengine_model::primitives::build_primitive(&PrimitiveSpec::Cube {
            size: [1.2, 2.0, 0.8],
            center: [0.0; 3],
            subdivisions: 1,
        })
        .unwrap();
        doc.parts.push(zengine_model::document::ModelPart::new("Body", mesh));
        let guid = "0123456789abcdef0123456789abcdef";

        let direct = doc_to_model_data(&doc, guid).unwrap();
        let bytes = glb::export_glb_bytes(&doc).unwrap();
        let via_glb = zengine_anim::load_gltf_bytes(&bytes, &doc.name, Path::new(""), guid).unwrap();

        assert_eq!(direct.name, via_glb.name);
        assert_eq!(direct.roots, via_glb.roots);
        assert_eq!(direct.nodes.len(), via_glb.nodes.len());
        assert_eq!(direct.materials.len(), via_glb.materials.len());
        assert_eq!(direct.meshes.len(), via_glb.meshes.len());
        let dm = direct.meshes[0].primitives[0].mesh.as_ref().unwrap();
        let gm = via_glb.meshes[0].primitives[0].mesh.as_ref().unwrap();
        assert_eq!(dm.vertices.len(), gm.vertices.len());
        assert_eq!(dm.indices, gm.indices);
        assert_eq!(dm.tangents.len(), gm.tangents.len());
        for (a, b) in dm.vertices.iter().zip(&gm.vertices) {
            assert!((a.position - b.position).length() < 1e-5);
            assert!((a.normal - b.normal).length() < 1e-5);
            assert!((a.uv.x - b.uv.x).abs() < 1e-5 && (a.uv.y - b.uv.y).abs() < 1e-5);
        }
        for (a, b) in dm.tangents.iter().zip(&gm.tangents) {
            for k in 0..4 {
                assert!((a[k] - b[k]).abs() < 1e-4, "tangent mismatch: {a:?} vs {b:?}");
            }
        }
    }
}
