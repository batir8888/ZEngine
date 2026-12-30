use serde_json::{Map, Value};

use super::super::RecipeStep;
use super::super::defaults::*;
use super::{
    JsonMap, SerdeResult, de_obj, insert_bytes, insert_val, ser_tagged_obj, take_def, take_def_fn, take_def_with,
    take_req, take_req_fn,
};

#[inline(never)]
fn de_landmark_rig(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::LandmarkRig(Box::new(de_obj::<crate::motion::LandmarkRig>(map)?)))
}

#[inline(never)]
fn de_twist_weights(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::TwistWeights(Box::new(de_obj::<crate::motion::TwistWeights>(map)?)))
}

#[inline(never)]
fn de_rig_controls(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::RigControls(Box::new(de_obj::<crate::motion::Rig>(map)?)))
}

#[inline(never)]
fn de_corrective(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Corrective(de_obj::<crate::motion::Corrective>(map)?))
}

#[inline(never)]
fn de_motion_clip(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::MotionClip(Box::new(de_obj::<crate::motion::Clip>(map)?)))
}

#[inline(never)]
fn de_contour_drag(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::ContourDrag(Box::new(de_obj::<crate::contour::Drag>(map)?)))
}

#[inline(never)]
fn de_fit_landmarks(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::FitLandmarks(Box::new(de_obj::<crate::contour::Fit>(map)?)))
}

#[inline(never)]
fn de_apply_fit(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::ApplyFit(Box::new(de_obj::<crate::reference_fit::Fitted>(map)?)))
}

#[inline(never)]
fn de_symmetrize(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Symmetrize(Box::new(de_obj::<crate::symmetry::Symmetrize>(map)?)))
}

#[inline(never)]
fn de_knife_project(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::KnifeProject(Box::new(de_obj::<crate::topology::KnifeProject>(map)?)))
}

#[inline(never)]
fn de_grid_fill(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::GridFill(Box::new(de_obj::<crate::topology::GridFill>(map)?)))
}

#[inline(never)]
fn de_slide(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Slide(Box::new(de_obj::<crate::topology::Slide>(map)?)))
}

#[inline(never)]
fn de_lattice(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Lattice(Box::new(de_obj::<crate::deform::Lattice>(map)?)))
}

#[inline(never)]
fn de_mesh_deform(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::MeshDeform(Box::new(de_obj::<crate::deform::MeshDeform>(map)?)))
}

#[inline(never)]
fn de_loft(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Loft(Box::new(de_obj::<crate::loft::Loft>(map)?)))
}

#[inline(never)]
fn de_curve(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Curve(Box::new(de_obj::<crate::curve::Create>(map)?)))
}

#[inline(never)]
fn de_curve_edit(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::CurveEdit(Box::new(de_obj::<crate::curve::Edit>(map)?)))
}

#[inline(never)]
fn de_curve_to_mesh(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::CurveToMesh(Box::new(de_obj::<crate::curve::ToMesh>(map)?)))
}

#[inline(never)]
fn de_screen_edit(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::ScreenEdit(de_obj::<crate::screen::Edit>(map)?))
}

#[inline(never)]
fn de_project_paint(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: String = take_req(&mut map, "part")?;
    let frame: crate::screen::Frame = take_req(&mut map, "frame")?;
    let paint: Box<crate::paint::Paint> = take_req(&mut map, "paint")?;
    Ok(RecipeStep::ProjectPaint { part, frame, paint })
}

#[inline(never)]
fn de_groom(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Groom(de_obj::<crate::groom::Groom>(map)?))
}

#[inline(never)]
fn de_path_array(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PathArray(de_obj::<crate::groom::PathArray>(map)?))
}

#[inline(never)]
fn de_patch(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Patch(de_obj::<crate::surface_tools::Patch>(map)?))
}

#[inline(never)]
fn de_lathe(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Lathe(de_obj::<crate::surface_tools::Lathe>(map)?))
}

#[inline(never)]
fn de_separate(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Separate(de_obj::<crate::drape::Contacts>(map)?))
}

#[inline(never)]
fn de_drape(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Drape(de_obj::<crate::drape::Drape>(map)?))
}

#[inline(never)]
fn de_bone_chain(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::BoneChain(de_obj::<crate::rig_tools::Chain>(map)?))
}

#[inline(never)]
fn de_smooth_weights(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: String = take_req(&mut map, "part")?;
    let iterations: u32 = take_req(&mut map, "iterations")?;
    let factor: f32 = take_req(&mut map, "factor")?;
    let pins: Vec<String> = take_def(&mut map, "pins")?;
    Ok(RecipeStep::SmoothWeights { part, iterations, factor, pins })
}

#[inline(never)]
fn de_transfer_skin(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: String = take_req(&mut map, "part")?;
    let source: String = take_req(&mut map, "source")?;
    let morphs: bool = take_def(&mut map, "morphs")?;
    let max_distance: Option<f32> = take_def(&mut map, "max_distance")?;
    Ok(RecipeStep::TransferSkin { part, source, morphs, max_distance })
}

#[inline(never)]
fn de_new_part(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let name: String = take_req(&mut map, "name")?;
    let primitive: crate::primitives::PrimitiveSpec =
        take_req_fn(&mut map, "primitive", zengine_model_mesh::json_codec::de_primitive_spec)?;
    let role: crate::document::PartRole = take_def_fn(&mut map, "role", zengine_model_mesh::json_codec::de_part_role)?;
    let parent: Option<String> = take_def(&mut map, "parent")?;
    let position: [f32; 3] = take_def(&mut map, "position")?;
    let rotation_deg: [f32; 3] = take_def(&mut map, "rotation_deg")?;
    let scale: [f32; 3] = take_def_with(&mut map, "scale", default_one3)?;
    Ok(RecipeStep::NewPart { name, primitive, role, parent, position, rotation_deg, scale })
}

#[inline(never)]
fn de_tag_faces(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let tag: String = take_req(&mut map, "tag")?;
    let query: crate::select::FaceQuery =
        take_req_fn(&mut map, "query", zengine_model_mesh::json_codec::de_face_query)?;
    Ok(RecipeStep::TagFaces { part, tag, query })
}

#[inline(never)]
pub(super) fn de_curves_tags(op: &str, map: JsonMap) -> Option<SerdeResult<RecipeStep>> {
    match op {
        "landmark_rig" => Some(de_landmark_rig(map)),
        "twist_weights" => Some(de_twist_weights(map)),
        "rig_controls" => Some(de_rig_controls(map)),
        "corrective" => Some(de_corrective(map)),
        "motion_clip" => Some(de_motion_clip(map)),
        "contour_drag" => Some(de_contour_drag(map)),
        "fit_landmarks" => Some(de_fit_landmarks(map)),
        "apply_fit" => Some(de_apply_fit(map)),
        "symmetrize" => Some(de_symmetrize(map)),
        "knife_project" => Some(de_knife_project(map)),
        "grid_fill" => Some(de_grid_fill(map)),
        "slide" => Some(de_slide(map)),
        "lattice" => Some(de_lattice(map)),
        "mesh_deform" => Some(de_mesh_deform(map)),
        "loft" => Some(de_loft(map)),
        "curve" => Some(de_curve(map)),
        "curve_edit" => Some(de_curve_edit(map)),
        "curve_to_mesh" => Some(de_curve_to_mesh(map)),
        "screen_edit" => Some(de_screen_edit(map)),
        "project_paint" => Some(de_project_paint(map)),
        "groom" => Some(de_groom(map)),
        "path_array" => Some(de_path_array(map)),
        "patch" => Some(de_patch(map)),
        "lathe" => Some(de_lathe(map)),
        "separate" => Some(de_separate(map)),
        "drape" => Some(de_drape(map)),
        "bone_chain" => Some(de_bone_chain(map)),
        "smooth_weights" => Some(de_smooth_weights(map)),
        "transfer_skin" => Some(de_transfer_skin(map)),
        "new_part" => Some(de_new_part(map)),
        "tag_faces" => Some(de_tag_faces(map)),
        _ => None,
    }
}

#[inline(never)]
fn ser_landmark_rig(inner: &crate::motion::LandmarkRig) -> SerdeResult<Value> {
    ser_tagged_obj("landmark_rig", inner)
}

#[inline(never)]
fn ser_twist_weights(inner: &crate::motion::TwistWeights) -> SerdeResult<Value> {
    ser_tagged_obj("twist_weights", inner)
}

#[inline(never)]
fn ser_rig_controls(inner: &crate::motion::Rig) -> SerdeResult<Value> {
    ser_tagged_obj("rig_controls", inner)
}

#[inline(never)]
fn ser_corrective(inner: &crate::motion::Corrective) -> SerdeResult<Value> {
    ser_tagged_obj("corrective", inner)
}

#[inline(never)]
fn ser_motion_clip(inner: &crate::motion::Clip) -> SerdeResult<Value> {
    ser_tagged_obj("motion_clip", inner)
}

#[inline(never)]
fn ser_contour_drag(inner: &crate::contour::Drag) -> SerdeResult<Value> {
    ser_tagged_obj("contour_drag", inner)
}

#[inline(never)]
fn ser_fit_landmarks(inner: &crate::contour::Fit) -> SerdeResult<Value> {
    ser_tagged_obj("fit_landmarks", inner)
}

#[inline(never)]
fn ser_apply_fit(inner: &crate::reference_fit::Fitted) -> SerdeResult<Value> {
    ser_tagged_obj("apply_fit", inner)
}

#[inline(never)]
fn ser_symmetrize(inner: &crate::symmetry::Symmetrize) -> SerdeResult<Value> {
    ser_tagged_obj("symmetrize", inner)
}

#[inline(never)]
fn ser_knife_project(inner: &crate::topology::KnifeProject) -> SerdeResult<Value> {
    ser_tagged_obj("knife_project", inner)
}

#[inline(never)]
fn ser_grid_fill(inner: &crate::topology::GridFill) -> SerdeResult<Value> {
    ser_tagged_obj("grid_fill", inner)
}

#[inline(never)]
fn ser_slide(inner: &crate::topology::Slide) -> SerdeResult<Value> {
    ser_tagged_obj("slide", inner)
}

#[inline(never)]
fn ser_lattice(inner: &crate::deform::Lattice) -> SerdeResult<Value> {
    ser_tagged_obj("lattice", inner)
}

#[inline(never)]
fn ser_mesh_deform(inner: &crate::deform::MeshDeform) -> SerdeResult<Value> {
    ser_tagged_obj("mesh_deform", inner)
}

#[inline(never)]
fn ser_loft(inner: &crate::loft::Loft) -> SerdeResult<Value> {
    ser_tagged_obj("loft", inner)
}

#[inline(never)]
fn ser_curve(inner: &crate::curve::Create) -> SerdeResult<Value> {
    ser_tagged_obj("curve", inner)
}

#[inline(never)]
fn ser_curve_edit(inner: &crate::curve::Edit) -> SerdeResult<Value> {
    ser_tagged_obj("curve_edit", inner)
}

#[inline(never)]
fn ser_curve_to_mesh(inner: &crate::curve::ToMesh) -> SerdeResult<Value> {
    ser_tagged_obj("curve_to_mesh", inner)
}

#[inline(never)]
fn ser_screen_edit(inner: &crate::screen::Edit) -> SerdeResult<Value> {
    ser_tagged_obj("screen_edit", inner)
}

#[inline(never)]
fn ser_project_paint(part: &String, frame: &crate::screen::Frame, paint: &crate::paint::Paint) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("project_paint".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "frame", frame)?;
    insert_val(&mut map, "paint", paint)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_groom(inner: &crate::groom::Groom) -> SerdeResult<Value> {
    ser_tagged_obj("groom", inner)
}

#[inline(never)]
fn ser_path_array(inner: &crate::groom::PathArray) -> SerdeResult<Value> {
    ser_tagged_obj("path_array", inner)
}

#[inline(never)]
fn ser_patch(inner: &crate::surface_tools::Patch) -> SerdeResult<Value> {
    ser_tagged_obj("patch", inner)
}

#[inline(never)]
fn ser_lathe(inner: &crate::surface_tools::Lathe) -> SerdeResult<Value> {
    ser_tagged_obj("lathe", inner)
}

#[inline(never)]
fn ser_separate(inner: &crate::drape::Contacts) -> SerdeResult<Value> {
    ser_tagged_obj("separate", inner)
}

#[inline(never)]
fn ser_drape(inner: &crate::drape::Drape) -> SerdeResult<Value> {
    ser_tagged_obj("drape", inner)
}

#[inline(never)]
fn ser_bone_chain(inner: &crate::rig_tools::Chain) -> SerdeResult<Value> {
    ser_tagged_obj("bone_chain", inner)
}

#[inline(never)]
fn ser_smooth_weights(part: &String, iterations: &u32, factor: &f32, pins: &Vec<String>) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("smooth_weights".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "iterations", iterations)?;
    insert_val(&mut map, "factor", factor)?;
    insert_val(&mut map, "pins", pins)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_transfer_skin(part: &String, source: &String, morphs: &bool, max_distance: &Option<f32>) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("transfer_skin".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "source", source)?;
    insert_val(&mut map, "morphs", morphs)?;
    insert_val(&mut map, "max_distance", max_distance)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_new_part(
    name: &String,
    primitive: &crate::primitives::PrimitiveSpec,
    role: &crate::document::PartRole,
    parent: &Option<String>,
    position: &[f32; 3],
    rotation_deg: &[f32; 3],
    scale: &[f32; 3],
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("new_part".to_owned()));
    insert_val(&mut map, "name", name)?;
    insert_bytes(&mut map, "primitive", zengine_model_mesh::json_codec::ser_primitive_spec(primitive)?)?;
    insert_bytes(&mut map, "role", zengine_model_mesh::json_codec::ser_part_role(role)?)?;
    insert_val(&mut map, "parent", parent)?;
    insert_val(&mut map, "position", position)?;
    insert_val(&mut map, "rotation_deg", rotation_deg)?;
    insert_val(&mut map, "scale", scale)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_tag_faces(part: &Option<String>, tag: &String, query: &crate::select::FaceQuery) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("tag_faces".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "tag", tag)?;
    insert_bytes(&mut map, "query", zengine_model_mesh::json_codec::ser_face_query(query)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
pub(super) fn ser_curves_tags(step: &RecipeStep) -> Option<SerdeResult<Value>> {
    match step {
        RecipeStep::LandmarkRig(inner) => Some(ser_landmark_rig(inner.as_ref())),
        RecipeStep::TwistWeights(inner) => Some(ser_twist_weights(inner.as_ref())),
        RecipeStep::RigControls(inner) => Some(ser_rig_controls(inner.as_ref())),
        RecipeStep::Corrective(inner) => Some(ser_corrective(inner)),
        RecipeStep::MotionClip(inner) => Some(ser_motion_clip(inner.as_ref())),
        RecipeStep::ContourDrag(inner) => Some(ser_contour_drag(inner.as_ref())),
        RecipeStep::FitLandmarks(inner) => Some(ser_fit_landmarks(inner.as_ref())),
        RecipeStep::ApplyFit(inner) => Some(ser_apply_fit(inner.as_ref())),
        RecipeStep::Symmetrize(inner) => Some(ser_symmetrize(inner.as_ref())),
        RecipeStep::KnifeProject(inner) => Some(ser_knife_project(inner.as_ref())),
        RecipeStep::GridFill(inner) => Some(ser_grid_fill(inner.as_ref())),
        RecipeStep::Slide(inner) => Some(ser_slide(inner.as_ref())),
        RecipeStep::Lattice(inner) => Some(ser_lattice(inner.as_ref())),
        RecipeStep::MeshDeform(inner) => Some(ser_mesh_deform(inner.as_ref())),
        RecipeStep::Loft(inner) => Some(ser_loft(inner.as_ref())),
        RecipeStep::Curve(inner) => Some(ser_curve(inner.as_ref())),
        RecipeStep::CurveEdit(inner) => Some(ser_curve_edit(inner.as_ref())),
        RecipeStep::CurveToMesh(inner) => Some(ser_curve_to_mesh(inner.as_ref())),
        RecipeStep::ScreenEdit(inner) => Some(ser_screen_edit(inner)),
        RecipeStep::ProjectPaint { part, frame, paint } => Some(ser_project_paint(part, frame, paint)),
        RecipeStep::Groom(inner) => Some(ser_groom(inner)),
        RecipeStep::PathArray(inner) => Some(ser_path_array(inner)),
        RecipeStep::Patch(inner) => Some(ser_patch(inner)),
        RecipeStep::Lathe(inner) => Some(ser_lathe(inner)),
        RecipeStep::Separate(inner) => Some(ser_separate(inner)),
        RecipeStep::Drape(inner) => Some(ser_drape(inner)),
        RecipeStep::BoneChain(inner) => Some(ser_bone_chain(inner)),
        RecipeStep::SmoothWeights { part, iterations, factor, pins } => {
            Some(ser_smooth_weights(part, iterations, factor, pins))
        }
        RecipeStep::TransferSkin { part, source, morphs, max_distance } => {
            Some(ser_transfer_skin(part, source, morphs, max_distance))
        }
        RecipeStep::NewPart { name, primitive, role, parent, position, rotation_deg, scale } => {
            Some(ser_new_part(name, primitive, role, parent, position, rotation_deg, scale))
        }
        RecipeStep::TagFaces { part, tag, query } => Some(ser_tag_faces(part, tag, query)),
        _ => None,
    }
}
