use serde_json::{Map, Value};

use super::super::RecipeStep;
use super::super::defaults::*;
use super::{
    JsonMap, SerdeResult, insert_bytes, insert_val, ser_insert_flattened_bytes, take_def, take_def_fn, take_def_with,
    take_def_with_fn, take_req, take_req_fn,
};

#[inline(never)]
fn de_tag_edges(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let tag: String = take_req(&mut map, "tag")?;
    let query: crate::select::EdgeQuery =
        take_req_fn(&mut map, "query", zengine_model_mesh::json_codec::de_edge_query)?;
    Ok(RecipeStep::TagEdges { part, tag, query })
}

#[inline(never)]
fn de_tag_verts(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let tag: String = take_req(&mut map, "tag")?;
    let query: crate::select::VertQuery =
        take_req_fn(&mut map, "query", zengine_model_mesh::json_codec::de_vert_query)?;
    Ok(RecipeStep::TagVerts { part, tag, query })
}

#[inline(never)]
fn de_extrude(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    let tag_top: Option<String> = take_def(&mut map, "tag_top")?;
    let tag_sides: Option<String> = take_def(&mut map, "tag_sides")?;
    let opts: crate::ops::ExtrudeOpts = zengine_model_mesh::json_codec::de_extrude_opts(Value::Object(map))?;
    Ok(RecipeStep::Extrude { part, faces, opts, tag_top, tag_sides })
}

#[inline(never)]
fn de_extrude_along(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    let points: Vec<[f32; 3]> = take_req(&mut map, "points")?;
    let tag_top: Option<String> = take_def(&mut map, "tag_top")?;
    let tag_sides: Option<String> = take_def(&mut map, "tag_sides")?;
    let opts: crate::ops::ExtrudeAlongOpts = zengine_model_mesh::json_codec::de_extrude_along_opts(Value::Object(map))?;
    Ok(RecipeStep::ExtrudeAlong { part, faces, points, opts, tag_top, tag_sides })
}

#[inline(never)]
fn de_inset(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    let thickness: f32 = take_req(&mut map, "thickness")?;
    let depth: f32 = take_def(&mut map, "depth")?;
    let individual: bool = take_def(&mut map, "individual")?;
    let tag_inner: Option<String> = take_def(&mut map, "tag_inner")?;
    let tag_rim: Option<String> = take_def(&mut map, "tag_rim")?;
    Ok(RecipeStep::Inset { part, faces, thickness, depth, individual, tag_inner, tag_rim })
}

#[inline(never)]
fn de_bevel(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edges: crate::select::EdgeQuery =
        take_req_fn(&mut map, "edges", zengine_model_mesh::json_codec::de_edge_query)?;
    let width: f32 = take_req(&mut map, "width")?;
    let segments: u32 = take_def_with(&mut map, "segments", default_two_u32)?;
    let profile: f32 = take_def_with(&mut map, "profile", default_half)?;
    let tag_faces: Option<String> = take_def(&mut map, "tag_faces")?;
    Ok(RecipeStep::Bevel { part, edges, width, segments, profile, tag_faces })
}

#[inline(never)]
fn de_loop_cut(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edge: crate::select::EdgeQuery = take_req_fn(&mut map, "edge", zengine_model_mesh::json_codec::de_edge_query)?;
    let cuts: u32 = take_def_with(&mut map, "cuts", default_one_u32)?;
    let factor: f32 = take_def_with(&mut map, "factor", default_half)?;
    let tag_edges: Option<String> = take_def(&mut map, "tag_edges")?;
    Ok(RecipeStep::LoopCut { part, edge, cuts, factor, tag_edges })
}

#[inline(never)]
fn de_slice(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let origin: [f32; 3] = take_req(&mut map, "origin")?;
    let normal: [f32; 3] = take_req(&mut map, "normal")?;
    let fill: bool = take_def(&mut map, "fill")?;
    let clear_inner: bool = take_def(&mut map, "clear_inner")?;
    let clear_outer: bool = take_def(&mut map, "clear_outer")?;
    Ok(RecipeStep::Slice { part, origin, normal, fill, clear_inner, clear_outer })
}

#[inline(never)]
fn de_bridge_faces(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces_a: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces_a", zengine_model_mesh::json_codec::de_face_query)?;
    let faces_b: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces_b", zengine_model_mesh::json_codec::de_face_query)?;
    let segments: u32 = take_def_with(&mut map, "segments", default_one_u32)?;
    let tag_faces: Option<String> = take_def(&mut map, "tag_faces")?;
    Ok(RecipeStep::BridgeFaces { part, faces_a, faces_b, segments, tag_faces })
}

#[inline(never)]
fn de_cap_hole(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let near: [f32; 3] = take_req(&mut map, "near")?;
    let mode: crate::primitives::CapMode = take_def_fn(&mut map, "mode", zengine_model_mesh::json_codec::de_cap_mode)?;
    Ok(RecipeStep::CapHole { part, near, mode })
}

#[inline(never)]
fn de_spin(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let axis: crate::ops::Axis =
        take_def_with_fn(&mut map, "axis", default_axis_y, zengine_model_mesh::json_codec::de_axis)?;
    let pivot: [f32; 3] = take_def(&mut map, "pivot")?;
    let angle_deg: f32 = take_def_with(&mut map, "angle_deg", default_360)?;
    let steps: u32 = take_def_with(&mut map, "steps", default_16)?;
    Ok(RecipeStep::Spin { part, axis, pivot, angle_deg, steps })
}

#[inline(never)]
fn de_move(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let verts: crate::select::VertQuery =
        take_req_fn(&mut map, "verts", zengine_model_mesh::json_codec::de_vert_query)?;
    let offset: [f32; 3] = take_req(&mut map, "offset")?;
    let opts: crate::ops::TransformOpts = zengine_model_mesh::json_codec::de_transform_opts(Value::Object(map))?;
    Ok(RecipeStep::Move { part, verts, offset, opts })
}

#[inline(never)]
fn de_scale(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let verts: crate::select::VertQuery =
        take_req_fn(&mut map, "verts", zengine_model_mesh::json_codec::de_vert_query)?;
    let factor: [f32; 3] = take_req(&mut map, "factor")?;
    let opts: crate::ops::TransformOpts = zengine_model_mesh::json_codec::de_transform_opts(Value::Object(map))?;
    Ok(RecipeStep::Scale { part, verts, factor, opts })
}

#[inline(never)]
fn de_rotate(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let verts: crate::select::VertQuery =
        take_req_fn(&mut map, "verts", zengine_model_mesh::json_codec::de_vert_query)?;
    let axis: [f32; 3] = take_req(&mut map, "axis")?;
    let angle_deg: f32 = take_req(&mut map, "angle_deg")?;
    let opts: crate::ops::TransformOpts = zengine_model_mesh::json_codec::de_transform_opts(Value::Object(map))?;
    Ok(RecipeStep::Rotate { part, verts, axis, angle_deg, opts })
}

#[inline(never)]
fn de_align(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let verts: crate::select::VertQuery =
        take_req_fn(&mut map, "verts", zengine_model_mesh::json_codec::de_vert_query)?;
    let x: Option<f32> = take_def(&mut map, "x")?;
    let y: Option<f32> = take_def(&mut map, "y")?;
    let z: Option<f32> = take_def(&mut map, "z")?;
    Ok(RecipeStep::Align { part, verts, x, y, z })
}

#[inline(never)]
fn de_circle_hole(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let near: [f32; 3] = take_req(&mut map, "near")?;
    let radius: Option<f32> = take_def(&mut map, "radius")?;
    let flatten: bool = take_def_with(&mut map, "flatten", default_true)?;
    Ok(RecipeStep::CircleHole { part, near, radius, flatten })
}

#[inline(never)]
fn de_subdivide(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    let cuts: u32 = take_def_with(&mut map, "cuts", default_one_u32)?;
    Ok(RecipeStep::Subdivide { part, faces, cuts })
}

#[inline(never)]
fn de_delete_faces(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    Ok(RecipeStep::DeleteFaces { part, faces })
}

#[inline(never)]
fn de_dissolve_edges(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edges: crate::select::EdgeQuery =
        take_req_fn(&mut map, "edges", zengine_model_mesh::json_codec::de_edge_query)?;
    Ok(RecipeStep::DissolveEdges { part, edges })
}

#[inline(never)]
fn de_merge_by_distance(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let dist: f32 = take_req(&mut map, "dist")?;
    Ok(RecipeStep::MergeByDistance { part, dist })
}

#[inline(never)]
fn de_halve(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let axis: crate::ops::Axis =
        take_def_with_fn(&mut map, "axis", default_axis_x, zengine_model_mesh::json_codec::de_axis)?;
    let keep_positive: bool = take_def_with(&mut map, "keep_positive", default_true)?;
    Ok(RecipeStep::Halve { part, axis, keep_positive })
}

#[inline(never)]
fn de_set_crease(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edges: crate::select::EdgeQuery =
        take_req_fn(&mut map, "edges", zengine_model_mesh::json_codec::de_edge_query)?;
    let crease: f32 = take_req(&mut map, "crease")?;
    Ok(RecipeStep::SetCrease { part, edges, crease })
}

#[inline(never)]
fn de_set_sharp(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edges: crate::select::EdgeQuery =
        take_req_fn(&mut map, "edges", zengine_model_mesh::json_codec::de_edge_query)?;
    let sharp: bool = take_req(&mut map, "sharp")?;
    Ok(RecipeStep::SetSharp { part, edges, sharp })
}

#[inline(never)]
fn de_set_seam(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edges: crate::select::EdgeQuery =
        take_req_fn(&mut map, "edges", zengine_model_mesh::json_codec::de_edge_query)?;
    let seam: bool = take_req(&mut map, "seam")?;
    Ok(RecipeStep::SetSeam { part, edges, seam })
}

#[inline(never)]
fn de_set_material(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    let material: u16 = take_req(&mut map, "material")?;
    Ok(RecipeStep::SetMaterial { part, faces, material })
}

#[inline(never)]
fn de_set_smooth(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let faces: crate::select::FaceQuery =
        take_req_fn(&mut map, "faces", zengine_model_mesh::json_codec::de_face_query)?;
    let smooth: bool = take_req(&mut map, "smooth")?;
    Ok(RecipeStep::SetSmooth { part, faces, smooth })
}

#[inline(never)]
fn de_recalc_normals(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    Ok(RecipeStep::RecalcNormals { part })
}

#[inline(never)]
fn de_add_modifier(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let modifier: crate::document::Modifier =
        take_req_fn(&mut map, "modifier", zengine_model_mesh::json_codec::de_modifier)?;
    Ok(RecipeStep::AddModifier { part, modifier })
}

#[inline(never)]
fn de_apply_modifiers(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    Ok(RecipeStep::ApplyModifiers { part })
}

#[inline(never)]
fn de_sculpt(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let sculpt: crate::sculpt::SculptOp = zengine_model_mesh::json_codec::de_sculpt_op(Value::Object(map))?;
    Ok(RecipeStep::Sculpt { part, sculpt })
}

#[inline(never)]
fn de_multires(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let edit: crate::multires::Edit = zengine_model_mesh::json_codec::de_multires_edit(Value::Object(map))?;
    Ok(RecipeStep::Multires { part, edit })
}

#[inline(never)]
fn de_displace(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let material: u16 = take_def(&mut map, "material")?;
    let strength: f32 = take_req(&mut map, "strength")?;
    let midlevel: f32 = take_def_with(&mut map, "midlevel", default_half)?;
    let level: Option<usize> = take_def(&mut map, "level")?;
    Ok(RecipeStep::Displace { part, material, strength, midlevel, level })
}

#[inline(never)]
pub(super) fn de_edit(op: &str, map: JsonMap) -> Option<SerdeResult<RecipeStep>> {
    match op {
        "tag_edges" => Some(de_tag_edges(map)),
        "tag_verts" => Some(de_tag_verts(map)),
        "extrude" => Some(de_extrude(map)),
        "extrude_along" => Some(de_extrude_along(map)),
        "inset" => Some(de_inset(map)),
        "bevel" => Some(de_bevel(map)),
        "loop_cut" => Some(de_loop_cut(map)),
        "slice" => Some(de_slice(map)),
        "bridge_faces" => Some(de_bridge_faces(map)),
        "cap_hole" => Some(de_cap_hole(map)),
        "spin" => Some(de_spin(map)),
        "move" => Some(de_move(map)),
        "scale" => Some(de_scale(map)),
        "rotate" => Some(de_rotate(map)),
        "align" => Some(de_align(map)),
        "circle_hole" => Some(de_circle_hole(map)),
        "subdivide" => Some(de_subdivide(map)),
        "delete_faces" => Some(de_delete_faces(map)),
        "dissolve_edges" => Some(de_dissolve_edges(map)),
        "merge_by_distance" => Some(de_merge_by_distance(map)),
        "halve" => Some(de_halve(map)),
        "set_crease" => Some(de_set_crease(map)),
        "set_sharp" => Some(de_set_sharp(map)),
        "set_seam" => Some(de_set_seam(map)),
        "set_material" => Some(de_set_material(map)),
        "set_smooth" => Some(de_set_smooth(map)),
        "recalc_normals" => Some(de_recalc_normals(map)),
        "add_modifier" => Some(de_add_modifier(map)),
        "apply_modifiers" => Some(de_apply_modifiers(map)),
        "sculpt" => Some(de_sculpt(map)),
        "multires" => Some(de_multires(map)),
        "displace" => Some(de_displace(map)),
        _ => None,
    }
}

#[inline(never)]
fn ser_tag_edges(part: &Option<String>, tag: &String, query: &crate::select::EdgeQuery) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("tag_edges".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "tag", tag)?;
    insert_bytes(&mut map, "query", zengine_model_mesh::json_codec::ser_edge_query(query)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_tag_verts(part: &Option<String>, tag: &String, query: &crate::select::VertQuery) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("tag_verts".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "tag", tag)?;
    insert_bytes(&mut map, "query", zengine_model_mesh::json_codec::ser_vert_query(query)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_extrude(
    part: &Option<String>,
    faces: &crate::select::FaceQuery,
    opts: &crate::ops::ExtrudeOpts,
    tag_top: &Option<String>,
    tag_sides: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("extrude".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_extrude_opts(opts)?)?;
    insert_val(&mut map, "tag_top", tag_top)?;
    insert_val(&mut map, "tag_sides", tag_sides)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_extrude_along(
    part: &Option<String>,
    faces: &crate::select::FaceQuery,
    points: &Vec<[f32; 3]>,
    opts: &crate::ops::ExtrudeAlongOpts,
    tag_top: &Option<String>,
    tag_sides: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("extrude_along".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    insert_val(&mut map, "points", points)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_extrude_along_opts(opts)?)?;
    insert_val(&mut map, "tag_top", tag_top)?;
    insert_val(&mut map, "tag_sides", tag_sides)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_inset(
    part: &Option<String>,
    faces: &crate::select::FaceQuery,
    thickness: &f32,
    depth: &f32,
    individual: &bool,
    tag_inner: &Option<String>,
    tag_rim: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("inset".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    insert_val(&mut map, "thickness", thickness)?;
    insert_val(&mut map, "depth", depth)?;
    insert_val(&mut map, "individual", individual)?;
    insert_val(&mut map, "tag_inner", tag_inner)?;
    insert_val(&mut map, "tag_rim", tag_rim)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_bevel(
    part: &Option<String>,
    edges: &crate::select::EdgeQuery,
    width: &f32,
    segments: &u32,
    profile: &f32,
    tag_faces: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("bevel".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edges", zengine_model_mesh::json_codec::ser_edge_query(edges)?)?;
    insert_val(&mut map, "width", width)?;
    insert_val(&mut map, "segments", segments)?;
    insert_val(&mut map, "profile", profile)?;
    insert_val(&mut map, "tag_faces", tag_faces)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_loop_cut(
    part: &Option<String>,
    edge: &crate::select::EdgeQuery,
    cuts: &u32,
    factor: &f32,
    tag_edges: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("loop_cut".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edge", zengine_model_mesh::json_codec::ser_edge_query(edge)?)?;
    insert_val(&mut map, "cuts", cuts)?;
    insert_val(&mut map, "factor", factor)?;
    insert_val(&mut map, "tag_edges", tag_edges)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_slice(
    part: &Option<String>,
    origin: &[f32; 3],
    normal: &[f32; 3],
    fill: &bool,
    clear_inner: &bool,
    clear_outer: &bool,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("slice".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "origin", origin)?;
    insert_val(&mut map, "normal", normal)?;
    insert_val(&mut map, "fill", fill)?;
    insert_val(&mut map, "clear_inner", clear_inner)?;
    insert_val(&mut map, "clear_outer", clear_outer)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_bridge_faces(
    part: &Option<String>,
    faces_a: &crate::select::FaceQuery,
    faces_b: &crate::select::FaceQuery,
    segments: &u32,
    tag_faces: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("bridge_faces".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces_a", zengine_model_mesh::json_codec::ser_face_query(faces_a)?)?;
    insert_bytes(&mut map, "faces_b", zengine_model_mesh::json_codec::ser_face_query(faces_b)?)?;
    insert_val(&mut map, "segments", segments)?;
    insert_val(&mut map, "tag_faces", tag_faces)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_cap_hole(part: &Option<String>, near: &[f32; 3], mode: &crate::primitives::CapMode) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("cap_hole".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "near", near)?;
    insert_bytes(&mut map, "mode", zengine_model_mesh::json_codec::ser_cap_mode(mode)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_spin(
    part: &Option<String>,
    axis: &crate::ops::Axis,
    pivot: &[f32; 3],
    angle_deg: &f32,
    steps: &u32,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("spin".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "axis", zengine_model_mesh::json_codec::ser_axis(axis)?)?;
    insert_val(&mut map, "pivot", pivot)?;
    insert_val(&mut map, "angle_deg", angle_deg)?;
    insert_val(&mut map, "steps", steps)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_move(
    part: &Option<String>,
    verts: &crate::select::VertQuery,
    offset: &[f32; 3],
    opts: &crate::ops::TransformOpts,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("move".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "verts", zengine_model_mesh::json_codec::ser_vert_query(verts)?)?;
    insert_val(&mut map, "offset", offset)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_transform_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_scale(
    part: &Option<String>,
    verts: &crate::select::VertQuery,
    factor: &[f32; 3],
    opts: &crate::ops::TransformOpts,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("scale".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "verts", zengine_model_mesh::json_codec::ser_vert_query(verts)?)?;
    insert_val(&mut map, "factor", factor)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_transform_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_rotate(
    part: &Option<String>,
    verts: &crate::select::VertQuery,
    axis: &[f32; 3],
    angle_deg: &f32,
    opts: &crate::ops::TransformOpts,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("rotate".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "verts", zengine_model_mesh::json_codec::ser_vert_query(verts)?)?;
    insert_val(&mut map, "axis", axis)?;
    insert_val(&mut map, "angle_deg", angle_deg)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_transform_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_align(
    part: &Option<String>,
    verts: &crate::select::VertQuery,
    x: &Option<f32>,
    y: &Option<f32>,
    z: &Option<f32>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("align".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "verts", zengine_model_mesh::json_codec::ser_vert_query(verts)?)?;
    insert_val(&mut map, "x", x)?;
    insert_val(&mut map, "y", y)?;
    insert_val(&mut map, "z", z)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_circle_hole(part: &Option<String>, near: &[f32; 3], radius: &Option<f32>, flatten: &bool) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("circle_hole".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "near", near)?;
    insert_val(&mut map, "radius", radius)?;
    insert_val(&mut map, "flatten", flatten)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_subdivide(part: &Option<String>, faces: &crate::select::FaceQuery, cuts: &u32) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("subdivide".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    insert_val(&mut map, "cuts", cuts)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_delete_faces(part: &Option<String>, faces: &crate::select::FaceQuery) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("delete_faces".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_dissolve_edges(part: &Option<String>, edges: &crate::select::EdgeQuery) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("dissolve_edges".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edges", zengine_model_mesh::json_codec::ser_edge_query(edges)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_merge_by_distance(part: &Option<String>, dist: &f32) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("merge_by_distance".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "dist", dist)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_halve(part: &Option<String>, axis: &crate::ops::Axis, keep_positive: &bool) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("halve".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "axis", zengine_model_mesh::json_codec::ser_axis(axis)?)?;
    insert_val(&mut map, "keep_positive", keep_positive)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_set_crease(part: &Option<String>, edges: &crate::select::EdgeQuery, crease: &f32) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("set_crease".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edges", zengine_model_mesh::json_codec::ser_edge_query(edges)?)?;
    insert_val(&mut map, "crease", crease)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_set_sharp(part: &Option<String>, edges: &crate::select::EdgeQuery, sharp: &bool) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("set_sharp".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edges", zengine_model_mesh::json_codec::ser_edge_query(edges)?)?;
    insert_val(&mut map, "sharp", sharp)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_set_seam(part: &Option<String>, edges: &crate::select::EdgeQuery, seam: &bool) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("set_seam".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edges", zengine_model_mesh::json_codec::ser_edge_query(edges)?)?;
    insert_val(&mut map, "seam", seam)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_set_material(part: &Option<String>, faces: &crate::select::FaceQuery, material: &u16) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("set_material".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    insert_val(&mut map, "material", material)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_set_smooth(part: &Option<String>, faces: &crate::select::FaceQuery, smooth: &bool) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("set_smooth".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "faces", zengine_model_mesh::json_codec::ser_face_query(faces)?)?;
    insert_val(&mut map, "smooth", smooth)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_recalc_normals(part: &Option<String>) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("recalc_normals".to_owned()));
    insert_val(&mut map, "part", part)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_add_modifier(part: &Option<String>, modifier: &crate::document::Modifier) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("add_modifier".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "modifier", zengine_model_mesh::json_codec::ser_modifier(modifier)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_apply_modifiers(part: &Option<String>) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("apply_modifiers".to_owned()));
    insert_val(&mut map, "part", part)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_sculpt(part: &Option<String>, sculpt: &crate::sculpt::SculptOp) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("sculpt".to_owned()));
    insert_val(&mut map, "part", part)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_sculpt_op(sculpt)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_multires(part: &Option<String>, edit: &crate::multires::Edit) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("multires".to_owned()));
    insert_val(&mut map, "part", part)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_multires_edit(edit)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_displace(
    part: &Option<String>,
    material: &u16,
    strength: &f32,
    midlevel: &f32,
    level: &Option<usize>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("displace".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "material", material)?;
    insert_val(&mut map, "strength", strength)?;
    insert_val(&mut map, "midlevel", midlevel)?;
    insert_val(&mut map, "level", level)?;
    Ok(Value::Object(map))
}

#[inline(never)]
pub(super) fn ser_edit(step: &RecipeStep) -> Option<SerdeResult<Value>> {
    match step {
        RecipeStep::TagEdges { part, tag, query } => Some(ser_tag_edges(part, tag, query)),
        RecipeStep::TagVerts { part, tag, query } => Some(ser_tag_verts(part, tag, query)),
        RecipeStep::Extrude { part, faces, opts, tag_top, tag_sides } => {
            Some(ser_extrude(part, faces, opts, tag_top, tag_sides))
        }
        RecipeStep::ExtrudeAlong { part, faces, points, opts, tag_top, tag_sides } => {
            Some(ser_extrude_along(part, faces, points, opts, tag_top, tag_sides))
        }
        RecipeStep::Inset { part, faces, thickness, depth, individual, tag_inner, tag_rim } => {
            Some(ser_inset(part, faces, thickness, depth, individual, tag_inner, tag_rim))
        }
        RecipeStep::Bevel { part, edges, width, segments, profile, tag_faces } => {
            Some(ser_bevel(part, edges, width, segments, profile, tag_faces))
        }
        RecipeStep::LoopCut { part, edge, cuts, factor, tag_edges } => {
            Some(ser_loop_cut(part, edge, cuts, factor, tag_edges))
        }
        RecipeStep::Slice { part, origin, normal, fill, clear_inner, clear_outer } => {
            Some(ser_slice(part, origin, normal, fill, clear_inner, clear_outer))
        }
        RecipeStep::BridgeFaces { part, faces_a, faces_b, segments, tag_faces } => {
            Some(ser_bridge_faces(part, faces_a, faces_b, segments, tag_faces))
        }
        RecipeStep::CapHole { part, near, mode } => Some(ser_cap_hole(part, near, mode)),
        RecipeStep::Spin { part, axis, pivot, angle_deg, steps } => Some(ser_spin(part, axis, pivot, angle_deg, steps)),
        RecipeStep::Move { part, verts, offset, opts } => Some(ser_move(part, verts, offset, opts)),
        RecipeStep::Scale { part, verts, factor, opts } => Some(ser_scale(part, verts, factor, opts)),
        RecipeStep::Rotate { part, verts, axis, angle_deg, opts } => {
            Some(ser_rotate(part, verts, axis, angle_deg, opts))
        }
        RecipeStep::Align { part, verts, x, y, z } => Some(ser_align(part, verts, x, y, z)),
        RecipeStep::CircleHole { part, near, radius, flatten } => Some(ser_circle_hole(part, near, radius, flatten)),
        RecipeStep::Subdivide { part, faces, cuts } => Some(ser_subdivide(part, faces, cuts)),
        RecipeStep::DeleteFaces { part, faces } => Some(ser_delete_faces(part, faces)),
        RecipeStep::DissolveEdges { part, edges } => Some(ser_dissolve_edges(part, edges)),
        RecipeStep::MergeByDistance { part, dist } => Some(ser_merge_by_distance(part, dist)),
        RecipeStep::Halve { part, axis, keep_positive } => Some(ser_halve(part, axis, keep_positive)),
        RecipeStep::SetCrease { part, edges, crease } => Some(ser_set_crease(part, edges, crease)),
        RecipeStep::SetSharp { part, edges, sharp } => Some(ser_set_sharp(part, edges, sharp)),
        RecipeStep::SetSeam { part, edges, seam } => Some(ser_set_seam(part, edges, seam)),
        RecipeStep::SetMaterial { part, faces, material } => Some(ser_set_material(part, faces, material)),
        RecipeStep::SetSmooth { part, faces, smooth } => Some(ser_set_smooth(part, faces, smooth)),
        RecipeStep::RecalcNormals { part } => Some(ser_recalc_normals(part)),
        RecipeStep::AddModifier { part, modifier } => Some(ser_add_modifier(part, modifier)),
        RecipeStep::ApplyModifiers { part } => Some(ser_apply_modifiers(part)),
        RecipeStep::Sculpt { part, sculpt } => Some(ser_sculpt(part, sculpt)),
        RecipeStep::Multires { part, edit } => Some(ser_multires(part, edit)),
        RecipeStep::Displace { part, material, strength, midlevel, level } => {
            Some(ser_displace(part, material, strength, midlevel, level))
        }
        _ => None,
    }
}
