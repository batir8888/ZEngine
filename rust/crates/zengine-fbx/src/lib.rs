//! Autodesk FBX import (binary and ASCII, FBX 6 and 7) through ufbx, into the same [`ModelData`] as glTF: node
//! hierarchy, meshes split by material, skins, materials, embedded or external textures and animation stacks
//! (baked to translation / rotation / scale keys).
//!
//! ufbx converts the file to glTF space (right-handed, Y up, meters) with axis and unit changes applied to the
//! geometry, transforms and animation, so the rest of the conversion mirrors X exactly like the glTF importer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ufbx::{
    BakeOpts, BakedKeyFlags, CoordinateAxes, CoordinateAxis, GeometryTransformHandling, InheritModeHandling, LoadOpts,
    MaterialMap, SpaceConversion, TextureType,
};
use zengine_assets::import::decode_image_bytes;
use zengine_assets::{Material, Mesh, SkinWeight, Texture, Vertex};
use zengine_core::files;
use zengine_math::{Color, Mat4, Quat, Vec2, Vec3};

use zengine_anim::{
    AnimationClip, KeyMode, Keyframe, ModelData, ModelMesh, ModelNode, ModelPrimitive, ModelSkin, flip_matrix,
    flip_pos, flip_rot,
};

fn vec3(v: ufbx::Vec3) -> Vec3 {
    flip_pos(v.x as f32, v.y as f32, v.z as f32)
}

fn quat(q: ufbx::Quat) -> Quat {
    flip_rot(q.x as f32, q.y as f32, q.z as f32, q.w as f32).normalized()
}

fn quat_dot(a: Quat, b: Quat) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w
}

/// An affine ufbx matrix (3x4, column-major) in engine space.
fn matrix(m: &ufbx::Matrix) -> Mat4 {
    let cols = [m.m00, m.m10, m.m20, 0.0, m.m01, m.m11, m.m21, 0.0, m.m02, m.m12, m.m22, 0.0, m.m03, m.m13, m.m23, 1.0];
    flip_matrix(&cols.map(|v| v as f32))
}

fn map_color(m: &MaterialMap) -> Option<Color> {
    m.has_value.then(|| {
        let v = m.value_vec4;
        let a = if m.value_components >= 4 { v.w as f32 } else { 1.0 };
        Color::rgba(v.x as f32, v.y as f32, v.z as f32, a)
    })
}

fn map_real(m: &MaterialMap) -> Option<f32> {
    m.has_value.then_some(m.value_vec4.x as f32)
}

/// The image file behind a texture: itself, or the first file of a layered / shader texture.
fn file_texture(t: &ufbx::Texture) -> Option<&ufbx::Texture> {
    if t.type_ == TextureType::File { Some(t) } else { t.file_textures.first().map(|f| &**f) }
}

/// Pixels of a texture: embedded content, else the file at its absolute path, its path relative to the FBX, or its
/// name next to the FBX (also in a "textures" folder), as exporters often store paths of another machine.
fn load_texture(t: &ufbx::Texture, base_dir: &Path) -> Option<(Texture, Arc<[u8]>)> {
    let mut data: Vec<u8> = t.content.to_vec();
    if data.is_empty()
        && let Some(v) = &t.video
    {
        data = v.content.to_vec();
    }
    if data.is_empty() {
        data = texture_file_candidates(t, base_dir)
            .iter()
            .filter(|p| !p.as_os_str().is_empty() && files::is_file(p))
            .find_map(|p| files::read_binary_file(p).ok().filter(|d| !d.is_empty()))?;
    }
    let (width, height, rgba) = decode_image_bytes(&data).ok()?;
    // The file's name reads better than the element's (exporters name them "base_color_texture" and the like).
    let stem = Path::new(&*t.filename.replace('\\', "/")).file_stem().map(|s| s.to_string_lossy().into_owned());
    let name = stem.filter(|s| !s.is_empty()).unwrap_or_else(|| t.element.name.to_string());
    Some((Texture { name, width, height, rgba, ..Default::default() }, Arc::from(data)))
}

fn convert_material(
    m: &ufbx::Material,
    model_ref: &str,
    tex_index: &HashMap<u32, usize>,
    textures: &[Option<Arc<Texture>>],
) -> Material {
    let tex_ref = |maps: &[&MaterialMap]| -> Option<String> {
        maps.iter().find_map(|map| {
            let t = file_texture(map.texture.as_deref()?)?;
            let i = *tex_index.get(&t.element.typed_id)?;
            textures.get(i)?.as_ref().map(|_| format!("{model_ref}#tex{i}"))
        })
    };
    let mut out = Material {
        name: if m.element.name.is_empty() { "Material".into() } else { m.element.name.to_string() },
        ..Default::default()
    };
    if let Some(c) = map_color(&m.pbr.base_color) {
        let f = map_real(&m.pbr.base_factor).unwrap_or(1.0);
        out.color = Color::rgba(c.r * f, c.g * f, c.b * f, c.a);
    }
    if let Some(t) = tex_ref(&[&m.pbr.base_color, &m.fbx.diffuse_color]) {
        // A texture connected to the color replaces it (exporters leave the unconnected value, often gray).
        let f = map_real(&m.pbr.base_factor).unwrap_or(1.0);
        out.color = Color::rgba(f, f, f, out.color.a);
        out.albedo_map = t;
    }
    if let Some(t) = tex_ref(&[&m.pbr.normal_map, &m.fbx.normal_map]) {
        out.normal_map = t;
    }
    if let Some(v) = map_real(&m.pbr.metalness) {
        out.metallic = v.clamp(0.0, 1.0);
    }
    if let Some(v) = map_real(&m.pbr.roughness) {
        out.roughness = v.clamp(0.0, 1.0);
    }
    if let Some(e) = map_color(&m.pbr.emission_color) {
        let f = map_real(&m.pbr.emission_factor).unwrap_or(1.0);
        out.emission = Color::rgba(e.r * f, e.g * f, e.b * f, 1.0);
    }
    if let Some(t) = tex_ref(&[&m.pbr.emission_color, &m.fbx.emission_color]) {
        // As with the base colour, a connected texture replaces the colour (scaled by the factor).
        let f = map_real(&m.pbr.emission_factor).unwrap_or(1.0);
        out.emission = Color::rgba(f, f, f, 1.0);
        out.emission_map = t;
    }
    if let Some(o) = map_real(&m.pbr.opacity)
        && o < 0.999
    {
        out.color.a *= o.clamp(0.0, 1.0);
        out.blend_mode = 2;
    }
    out.double_sided = m.features.double_sided.enabled;
    out
}

/// The vertices of one material part of a mesh, triangulated, with the X mirror's winding reversal.
fn convert_part(
    mesh: &ufbx::Mesh,
    part: &ufbx::MeshPart,
    skin: Option<&ufbx::SkinDeformer>,
    name: &str,
) -> Option<Mesh> {
    if part.num_triangles == 0 {
        return None;
    }
    let mut out = Mesh { name: name.to_owned(), ..Default::default() };
    let mut weld: HashMap<[u32; 6], u32> = HashMap::new();
    let mut tri = vec![0u32; mesh.max_face_triangles * 3];
    let has_normals = mesh.vertex_normal.exists;
    let has_uv = mesh.vertex_uv.exists;
    for &fi in part.face_indices.iter() {
        let Some(&face) = mesh.faces.get(fi as usize) else { continue };
        let n = mesh.triangulate_face(&mut tri, face) as usize;
        for t in tri[..n * 3].as_chunks::<3>().0 {
            for &ix in &[t[0], t[2], t[1]] {
                let ix = ix as usize;
                let pos_index = mesh.vertex_position.indices[ix];
                let normal = if has_normals { vec3(mesh.vertex_normal[ix]) } else { Vec3::ZERO };
                let uv = if has_uv {
                    let uv = mesh.vertex_uv[ix];
                    Vec2::new(uv.x as f32, 1.0 - uv.y as f32)
                } else {
                    Vec2::default()
                };
                let key = [
                    pos_index,
                    normal.x.to_bits(),
                    normal.y.to_bits(),
                    normal.z.to_bits(),
                    uv.x.to_bits(),
                    uv.y.to_bits(),
                ];
                let index = *weld.entry(key).or_insert_with(|| {
                    out.vertices.push(Vertex { position: vec3(mesh.vertex_position[ix]), normal, uv });
                    if let Some(skin) = skin {
                        out.skin.push(skin_weight(skin, mesh.vertex_indices[ix] as usize));
                    }
                    (out.vertices.len() - 1) as u32
                });
                out.indices.push(index);
            }
        }
    }
    if out.indices.is_empty() {
        return None;
    }
    if !has_normals {
        out.recalculate_normals();
    }
    out.recalculate_bounds();
    Some(out)
}

/// The four strongest influences of a control point, normalized (clusters past 255 are dropped).
fn skin_weight(skin: &ufbx::SkinDeformer, vertex: usize) -> SkinWeight {
    let mut s = SkinWeight::default();
    let Some(v) = skin.vertices.get(vertex) else {
        s.weights[0] = 1.0;
        return s;
    };
    let begin = v.weight_begin as usize;
    let mut all: Vec<(u32, f32)> = skin
        .weights
        .get(begin..begin + v.num_weights as usize)
        .unwrap_or_default()
        .iter()
        .filter(|w| w.cluster_index < 256)
        .map(|w| (w.cluster_index, w.weight as f32))
        .collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut sum = 0.0;
    for (k, &(c, w)) in all.iter().take(4).enumerate() {
        s.joints[k] = c as u8;
        s.weights[k] = w;
        sum += w;
    }
    if sum > 1e-6 {
        for w in &mut s.weights {
            *w /= sum;
        }
    } else {
        s.weights = [1.0, 0.0, 0.0, 0.0];
    }
    s
}

/// Where an external texture of the file may be: its absolute and relative paths, then its name next to the FBX.
fn texture_file_candidates(t: &ufbx::Texture, base_dir: &Path) -> Vec<PathBuf> {
    let name = Path::new(&*t.filename.replace('\\', "/")).file_name().map(|n| n.to_owned());
    let mut candidates =
        vec![Path::new(&*t.absolute_filename).to_owned(), base_dir.join(t.relative_filename.replace('\\', "/"))];
    if let Some(n) = &name {
        candidates.extend([base_dir.join(n), base_dir.join("textures").join(n), base_dir.join("Textures").join(n)]);
    }
    candidates
}

/// The image files an .fbx loads from disk (the textures it does not embed), found as [`load_texture`] finds them.
pub fn fbx_external_images(file: &Path) -> Vec<PathBuf> {
    let Ok(bytes) = files::read_binary_file(file) else { return Vec::new() };
    let opts = LoadOpts { ignore_missing_external_files: true, ..Default::default() };
    let Ok(scene) = ufbx::load_memory(&bytes, opts) else { return Vec::new() };
    let base_dir = file.parent().map(Path::to_owned).unwrap_or_default();
    let embedded = |t: &ufbx::Texture| !t.content.is_empty() || t.video.as_ref().is_some_and(|v| !v.content.is_empty());
    scene
        .textures
        .iter()
        .filter(|t| t.type_ == TextureType::File && !embedded(t))
        .filter_map(|t| {
            texture_file_candidates(t, &base_dir).into_iter().find(|p| !p.as_os_str().is_empty() && p.is_file())
        })
        .collect()
}

/// Parses an .fbx file. `model_ref` is the model's asset GUID, used for the sub-asset references stored in
/// materials.
pub fn load_fbx(file: &Path, model_ref: &str) -> Result<ModelData, String> {
    let bytes = files::read_binary_file(file).map_err(|_| "cannot read file".to_string())?;
    let opts = LoadOpts {
        target_axes: CoordinateAxes {
            right: CoordinateAxis::PositiveX,
            up: CoordinateAxis::PositiveY,
            front: CoordinateAxis::PositiveZ,
        },
        target_unit_meters: 1.0,
        space_conversion: SpaceConversion::ModifyGeometry,
        geometry_transform_handling: GeometryTransformHandling::ModifyGeometry,
        inherit_mode_handling: InheritModeHandling::Compensate,
        clean_skin_weights: true,
        use_blender_pbr_material: true,
        ignore_missing_external_files: true,
        ..Default::default()
    };
    let scene = ufbx::load_memory(&bytes, opts).map_err(|e| format!("{e:?}").trim().to_string())?;
    let base_dir = file.parent().map(Path::to_owned).unwrap_or_default();
    let mut model = ModelData {
        name: file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        ..Default::default()
    };

    // ---- textures (files only; a layered texture uses its first file)
    let mut tex_index: HashMap<u32, usize> = HashMap::new();
    for t in &scene.textures {
        if t.type_ != TextureType::File {
            continue;
        }
        tex_index.insert(t.element.typed_id, model.textures.len());
        match load_texture(t, &base_dir) {
            Some((tex, raw)) => {
                model.textures.push(Some(Arc::new(tex)));
                model.texture_sources.push(Some(raw));
            }
            None => {
                model.textures.push(None);
                model.texture_sources.push(None);
            }
        }
    }

    // ---- materials
    model.materials = scene
        .materials
        .iter()
        .map(|m| Some(Arc::new(convert_material(m, model_ref, &tex_index, &model.textures))))
        .collect();

    // ---- nodes (the synthetic root is left out: its children are the model's roots)
    let mut node_index: HashMap<u32, usize> = HashMap::new();
    for n in &scene.nodes {
        if !n.is_root {
            node_index.insert(n.element.typed_id, node_index.len());
        }
    }
    model.nodes = vec![ModelNode::default(); node_index.len()];
    let skin_of = |m: &ufbx::Mesh| m.skin_deformers.first().map(|s| s.element.typed_id as usize);
    for n in &scene.nodes {
        let Some(&i) = node_index.get(&n.element.typed_id) else { continue };
        let t = &n.local_transform;
        let node = &mut model.nodes[i];
        node.name = n.element.name.to_string();
        node.translation = vec3(t.translation);
        node.rotation = quat(t.rotation);
        node.scale = Vec3::new(t.scale.x as f32, t.scale.y as f32, t.scale.z as f32);
        node.parent = n.parent.as_ref().and_then(|p| node_index.get(&p.element.typed_id).copied());
        node.children = n.children.iter().filter_map(|c| node_index.get(&c.element.typed_id).copied()).collect();
        if let Some(m) = &n.mesh {
            node.mesh = Some(m.element.typed_id as usize);
            node.skin = skin_of(m);
        }
    }
    model.roots =
        scene.root_node.children.iter().filter_map(|c| node_index.get(&c.element.typed_id).copied()).collect();
    model.unique_node_names();

    // ---- meshes: one primitive per material part, in scene.meshes order (typed ids)
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        let name = if mesh.element.name.is_empty() {
            mesh.element.instances.first().map_or(format!("Mesh{mi}"), |n| n.element.name.to_string())
        } else {
            mesh.element.name.to_string()
        };
        let skin = mesh.skin_deformers.first().map(|s| &**s);
        let bind: Vec<Mat4> =
            skin.map_or(Vec::new(), |s| s.clusters.iter().map(|c| matrix(&c.geometry_to_bone)).collect());
        let mut mm = ModelMesh { name: name.clone(), ..Default::default() };
        for part in mesh.material_parts.iter() {
            let Some(mut m) = convert_part(mesh, part, skin, &name) else { continue };
            m.bind_poses = bind.clone();
            let material = mesh.materials.get(part.index as usize).map(|m| m.element.typed_id as usize);
            mm.primitives.push(ModelPrimitive { mesh: Some(Arc::new(m)), material });
        }
        model.meshes.push(mm);
    }

    // ---- skins (joint lists address model nodes; clusters without a bone bind to none)
    model.skins = scene
        .skin_deformers
        .iter()
        .map(|s| ModelSkin {
            joints: s
                .clusters
                .iter()
                .map(|c| {
                    c.bone_node
                        .as_ref()
                        .and_then(|b| node_index.get(&b.element.typed_id).copied())
                        .unwrap_or(usize::MAX)
                })
                .collect(),
        })
        .collect();

    // ---- animation stacks, baked
    let rests = model.rest_rotations();
    for (si, stack) in scene.anim_stacks.iter().enumerate() {
        let bake = BakeOpts { trim_start_time: true, key_reduction_enabled: true, ..Default::default() };
        let baked = match ufbx::bake_anim(&scene, &stack.anim, bake) {
            Ok(b) => b,
            Err(e) => return Err(format!("cannot bake animation '{}': {e:?}", stack.element.name)),
        };
        let name =
            if stack.element.name.is_empty() { format!("Take {}", si + 1) } else { stack.element.name.to_string() };
        let mut clip = AnimationClip { name, looping: true, ..Default::default() };
        for bn in baked.nodes.iter() {
            let Some(&i) = node_index.get(&bn.typed_id) else { continue };
            let path = model.node_path(i);
            let rest = &model.nodes[i];
            let mode = |f: BakedKeyFlags| {
                let step = f.has_any(BakedKeyFlags::STEP_LEFT | BakedKeyFlags::STEP_RIGHT);
                if step { KeyMode::Constant as i32 } else { KeyMode::Linear as i32 }
            };
            let add = |clip: &mut AnimationClip, prop: &str, keys: Vec<Keyframe>| {
                clip.get_or_add(&path, "Transform", prop).curve.keys = keys;
            };
            // Channels that hold the rest pose throughout are left out.
            let t: Vec<(f32, Vec3, i32)> =
                bn.translation_keys.iter().map(|k| (k.time as f32, vec3(k.value), mode(k.flags))).collect();
            if !(bn.constant_translation && t.iter().all(|k| (k.1 - rest.translation).length() < 1e-5)) {
                for (c, prop) in ["localPosition.x", "localPosition.y", "localPosition.z"].iter().enumerate() {
                    add(&mut clip, prop, t.iter().map(|k| Keyframe { time: k.0, value: k.1[c], mode: k.2 }).collect());
                }
            }
            let r: Vec<(f32, Quat, i32)> =
                bn.rotation_keys.iter().map(|k| (k.time as f32, quat(k.value), mode(k.flags))).collect();
            if !(bn.constant_rotation && r.iter().all(|k| quat_dot(k.1, rest.rotation).abs() > 1.0 - 1e-6)) {
                let props = ["localRotation.x", "localRotation.y", "localRotation.z", "localRotation.w"];
                for (c, prop) in props.into_iter().enumerate() {
                    let get = |q: Quat| [q.x, q.y, q.z, q.w][c];
                    add(
                        &mut clip,
                        prop,
                        r.iter().map(|k| Keyframe { time: k.0, value: get(k.1), mode: k.2 }).collect(),
                    );
                }
            }
            let s: Vec<(f32, Vec3, i32)> = bn
                .scale_keys
                .iter()
                .map(|k| {
                    (k.time as f32, Vec3::new(k.value.x as f32, k.value.y as f32, k.value.z as f32), mode(k.flags))
                })
                .collect();
            if !(bn.constant_scale && s.iter().all(|k| (k.1 - rest.scale).length() < 1e-5)) {
                for (c, prop) in ["localScale.x", "localScale.y", "localScale.z"].iter().enumerate() {
                    add(&mut clip, prop, s.iter().map(|k| Keyframe { time: k.0, value: k.1[c], mode: k.2 }).collect());
                }
            }
        }
        // Stacks without keys (exporters write an empty "Take 001") would only add a clip that does nothing.
        if clip.bindings.is_empty() {
            continue;
        }
        clip.continuous_rotations(|path| rests.get(path).copied());
        clip.recalculate_length();
        model.clips.push(Some(Arc::new(clip)));
    }
    Ok(model)
}

/// Registers the ufbx-backed FBX loader and external-image scanner with `zengine-anim` once for the process.
pub fn register() {
    zengine_anim::register_fbx_loader(load_fbx, fbx_external_images);
}
