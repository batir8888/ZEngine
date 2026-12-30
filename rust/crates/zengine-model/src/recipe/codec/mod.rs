use serde::Serialize;
use serde::de::{DeserializeOwned, Error as DeError, Unexpected};
use serde::ser::Error as SerError;
use serde_json::{Map, Value};

use super::RecipeStep;

mod authoring;
mod curves_tags;
mod edit;
mod pipeline;

type JsonMap = Map<String, Value>;
type SerdeResult<T> = std::result::Result<T, serde_json::Error>;

const ALL_OPS: &[&str] = &[
    "parameters",
    "define",
    "instance",
    "mount",
    "mate",
    "unmate",
    "detach",
    "repair",
    "pose_corrective",
    "decal",
    "boolean_stack",
    "edit_stack",
    "hardware",
    "sketch",
    "adjust_sketch",
    "profile_bevel",
    "fiber",
    "style",
    "dynamics",
    "edit_groom",
    "anatomy",
    "adjust_anatomy",
    "feature_loops",
    "stitch",
    "pose_lods",
    "character_atlas",
    "bake_material",
    "pbr_paint",
    "curvature_mask",
    "pattern",
    "alter_pattern",
    "trim",
    "landmark_rig",
    "twist_weights",
    "rig_controls",
    "corrective",
    "motion_clip",
    "contour_drag",
    "fit_landmarks",
    "apply_fit",
    "symmetrize",
    "knife_project",
    "grid_fill",
    "slide",
    "lattice",
    "mesh_deform",
    "loft",
    "curve",
    "curve_edit",
    "curve_to_mesh",
    "screen_edit",
    "project_paint",
    "groom",
    "path_array",
    "patch",
    "lathe",
    "separate",
    "drape",
    "bone_chain",
    "smooth_weights",
    "transfer_skin",
    "new_part",
    "tag_faces",
    "tag_edges",
    "tag_verts",
    "extrude",
    "extrude_along",
    "inset",
    "bevel",
    "loop_cut",
    "slice",
    "bridge_faces",
    "cap_hole",
    "spin",
    "move",
    "scale",
    "rotate",
    "align",
    "circle_hole",
    "subdivide",
    "delete_faces",
    "dissolve_edges",
    "merge_by_distance",
    "halve",
    "set_crease",
    "set_sharp",
    "set_seam",
    "set_material",
    "set_smooth",
    "recalc_normals",
    "add_modifier",
    "apply_modifiers",
    "sculpt",
    "multires",
    "displace",
    "paint",
    "material_layer",
    "paint_path",
    "pack_asset",
    "field",
    "geo_graph",
    "scatter",
    "panelize",
    "architecture",
    "foliage",
    "route_cable",
    "damage",
    "proc_texture",
    "smart_material",
    "project_texture",
    "trim_strip",
    "uv_op",
    "photo_to_normal",
    "build_brush",
    "optimize",
    "add_socket",
    "set_pivot",
    "bake_impostor",
    "shrinkwrap",
    "uv_unwrap",
    "generate_lods",
    "voxel_remesh",
    "quad_remesh",
    "boolean",
    "rig_from_template",
    "auto_skin",
];

#[inline(never)]
pub(super) fn deserialize_step(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let op_val = map.remove("op").ok_or_else(|| serde_json::Error::missing_field("op"))?;
    let op = match op_val {
        Value::String(s) => s,
        Value::Null => return Err(serde_json::Error::invalid_type(Unexpected::Unit, &"string op")),
        Value::Bool(b) => return Err(serde_json::Error::invalid_type(Unexpected::Bool(b), &"string op")),
        Value::Number(_) => return Err(serde_json::Error::invalid_type(Unexpected::Other("number"), &"string op")),
        Value::Array(_) => return Err(serde_json::Error::invalid_type(Unexpected::Seq, &"string op")),
        Value::Object(_) => return Err(serde_json::Error::invalid_type(Unexpected::Map, &"string op")),
    };
    match op.as_str() {
        "parameters" | "define" | "instance" | "mount" | "mate" | "unmate" | "detach" | "repair"
        | "pose_corrective" | "decal" | "boolean_stack" | "edit_stack" | "hardware" | "sketch" | "adjust_sketch"
        | "profile_bevel" | "fiber" | "style" | "dynamics" | "edit_groom" | "anatomy" | "adjust_anatomy"
        | "feature_loops" | "stitch" | "pose_lods" | "character_atlas" | "bake_material" | "pbr_paint"
        | "curvature_mask" | "pattern" | "alter_pattern" | "trim" => authoring::de_authoring(&op, map).unwrap(),
        "landmark_rig" | "twist_weights" | "rig_controls" | "corrective" | "motion_clip" | "contour_drag"
        | "fit_landmarks" | "apply_fit" | "symmetrize" | "knife_project" | "grid_fill" | "slide" | "lattice"
        | "mesh_deform" | "loft" | "curve" | "curve_edit" | "curve_to_mesh" | "screen_edit" | "project_paint"
        | "groom" | "path_array" | "patch" | "lathe" | "separate" | "drape" | "bone_chain" | "smooth_weights"
        | "transfer_skin" | "new_part" | "tag_faces" => curves_tags::de_curves_tags(&op, map).unwrap(),
        "tag_edges" | "tag_verts" | "extrude" | "extrude_along" | "inset" | "bevel" | "loop_cut" | "slice"
        | "bridge_faces" | "cap_hole" | "spin" | "move" | "scale" | "rotate" | "align" | "circle_hole"
        | "subdivide" | "delete_faces" | "dissolve_edges" | "merge_by_distance" | "halve" | "set_crease"
        | "set_sharp" | "set_seam" | "set_material" | "set_smooth" | "recalc_normals" | "add_modifier"
        | "apply_modifiers" | "sculpt" | "multires" | "displace" => edit::de_edit(&op, map).unwrap(),
        "paint" | "material_layer" | "paint_path" | "pack_asset" | "field" | "geo_graph" | "scatter" | "panelize"
        | "architecture" | "foliage" | "route_cable" | "damage" | "proc_texture" | "smart_material"
        | "project_texture" | "trim_strip" | "uv_op" | "photo_to_normal" | "build_brush" | "optimize"
        | "add_socket" | "set_pivot" | "bake_impostor" | "shrinkwrap" | "uv_unwrap" | "generate_lods"
        | "voxel_remesh" | "quad_remesh" | "boolean" | "rig_from_template" | "auto_skin" => {
            pipeline::de_pipeline(&op, map).unwrap()
        }
        _ => Err(serde_json::Error::unknown_variant(&op, ALL_OPS)),
    }
}

#[inline(never)]
pub(super) fn serialize_step(step: &RecipeStep) -> SerdeResult<Value> {
    if let Some(res) = authoring::ser_authoring(step) {
        return res;
    }
    if let Some(res) = curves_tags::ser_curves_tags(step) {
        return res;
    }
    if let Some(res) = edit::ser_edit(step) {
        return res;
    }
    pipeline::ser_pipeline(step).expect("all RecipeStep variants handled")
}

fn de_obj<T: DeserializeOwned>(map: JsonMap) -> SerdeResult<T> {
    serde_json::from_value(Value::Object(map))
}

fn take_req<T: DeserializeOwned>(map: &mut JsonMap, key: &'static str) -> SerdeResult<T> {
    let v = map.remove(key).ok_or_else(|| serde_json::Error::missing_field(key))?;
    serde_json::from_value(v)
}

fn take_def<T: Default + DeserializeOwned>(map: &mut JsonMap, key: &'static str) -> SerdeResult<T> {
    match map.remove(key) {
        Some(v) => serde_json::from_value(v),
        None => Ok(T::default()),
    }
}

fn take_def_with<T: DeserializeOwned>(map: &mut JsonMap, key: &'static str, default: fn() -> T) -> SerdeResult<T> {
    match map.remove(key) {
        Some(v) => serde_json::from_value(v),
        None => Ok(default()),
    }
}

/// Round-trip through compact JSON bytes so `f32` values keep clean decimal precision
/// (matching `serde_json::to_string`) while monomorphizing `Serialize` once per type.
fn to_clean_value<T: Serialize>(v: &T) -> SerdeResult<Value> {
    let bytes = serde_json::to_vec(v)?;
    serde_json::from_slice(&bytes)
}

fn insert_val<T: Serialize>(map: &mut JsonMap, key: &str, v: &T) -> SerdeResult<()> {
    map.insert(key.to_owned(), to_clean_value(v)?);
    Ok(())
}

fn ser_tagged_obj<T: Serialize>(op: &str, inner: &T) -> SerdeResult<Value> {
    let Value::Object(inner_map) = to_clean_value(inner)? else {
        return Err(<serde_json::Error as SerError>::custom(format!(
            "recipe step '{op}' must serialize to a JSON object"
        )));
    };
    let mut out = Map::with_capacity(inner_map.len() + 1);
    out.insert("op".to_owned(), Value::String(op.to_owned()));
    out.extend(inner_map);
    Ok(Value::Object(out))
}

fn ser_insert_flattened<T: Serialize>(out: &mut JsonMap, inner: &T) -> SerdeResult<()> {
    let Value::Object(inner_map) = to_clean_value(inner)? else {
        return Err(<serde_json::Error as SerError>::custom("flattened recipe fields must serialize to a JSON object"));
    };
    out.extend(inner_map);
    Ok(())
}

fn take_req_fn<T>(map: &mut JsonMap, key: &'static str, de: fn(Value) -> SerdeResult<T>) -> SerdeResult<T> {
    let v = map.remove(key).ok_or_else(|| serde_json::Error::missing_field(key))?;
    de(v)
}

fn take_def_fn<T: Default>(map: &mut JsonMap, key: &'static str, de: fn(Value) -> SerdeResult<T>) -> SerdeResult<T> {
    match map.remove(key) {
        Some(v) => de(v),
        None => Ok(T::default()),
    }
}

fn take_def_with_fn<T>(
    map: &mut JsonMap,
    key: &'static str,
    default: fn() -> T,
    de: fn(Value) -> SerdeResult<T>,
) -> SerdeResult<T> {
    match map.remove(key) {
        Some(v) => de(v),
        None => Ok(default()),
    }
}

fn insert_bytes(map: &mut JsonMap, key: &str, bytes: Vec<u8>) -> SerdeResult<()> {
    map.insert(key.to_owned(), serde_json::from_slice(&bytes)?);
    Ok(())
}

fn ser_tagged_bytes(op: &str, bytes: Vec<u8>) -> SerdeResult<Value> {
    let Value::Object(inner_map) = serde_json::from_slice(&bytes)? else {
        return Err(<serde_json::Error as SerError>::custom(format!(
            "recipe step '{op}' must serialize to a JSON object"
        )));
    };
    let mut out = Map::with_capacity(inner_map.len() + 1);
    out.insert("op".to_owned(), Value::String(op.to_owned()));
    out.extend(inner_map);
    Ok(Value::Object(out))
}

fn ser_insert_flattened_bytes(out: &mut JsonMap, bytes: Vec<u8>) -> SerdeResult<()> {
    let Value::Object(inner_map) = serde_json::from_slice(&bytes)? else {
        return Err(<serde_json::Error as SerError>::custom("flattened recipe fields must serialize to a JSON object"));
    };
    out.extend(inner_map);
    Ok(())
}
