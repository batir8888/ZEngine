use serde_json::{Map, Value};

use super::super::RecipeStep;
use super::{JsonMap, SerdeResult, de_obj, insert_bytes, insert_val, ser_tagged_obj, take_def, take_def_fn, take_req};

#[inline(never)]
fn de_parameters(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Parameters(de_obj::<crate::assembly::Parameters>(map)?))
}

#[inline(never)]
fn de_define(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Define(de_obj::<crate::assembly::Define>(map)?))
}

#[inline(never)]
fn de_instance(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Instance(de_obj::<crate::assembly::Instance>(map)?))
}

#[inline(never)]
fn de_mount(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Mount(de_obj::<crate::assembly::Mount>(map)?))
}

#[inline(never)]
fn de_mate(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Mate(de_obj::<crate::assembly::Mate>(map)?))
}

#[inline(never)]
fn de_unmate(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let name: String = take_req(&mut map, "name")?;
    Ok(RecipeStep::Unmate { name })
}

#[inline(never)]
fn de_detach(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: String = take_req(&mut map, "part")?;
    Ok(RecipeStep::Detach { part })
}

#[inline(never)]
fn de_repair(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Repair(Box::new(de_obj::<crate::repair::Repair>(map)?)))
}

#[inline(never)]
fn de_pose_corrective(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PoseCorrective(Box::new(de_obj::<crate::motion::PoseCorrective>(map)?)))
}

#[inline(never)]
fn de_decal(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Decal(Box::new(de_obj::<crate::paint::Decal>(map)?)))
}

#[inline(never)]
fn de_boolean_stack(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::BooleanStack(de_obj::<crate::hardware::Stack>(map)?))
}

#[inline(never)]
fn de_edit_stack(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::EditStack(de_obj::<crate::hardware::EditStack>(map)?))
}

#[inline(never)]
fn de_hardware(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Hardware(de_obj::<crate::hardware::Hardware>(map)?))
}

#[inline(never)]
fn de_sketch(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Sketch(Box::new(de_obj::<crate::sketch::Sketch>(map)?)))
}

#[inline(never)]
fn de_adjust_sketch(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::AdjustSketch(de_obj::<crate::sketch::Edit>(map)?))
}

#[inline(never)]
fn de_profile_bevel(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: String = take_req(&mut map, "part")?;
    let edges: crate::select::EdgeQuery =
        take_def_fn(&mut map, "edges", zengine_model_mesh::json_codec::de_edge_query)?;
    let width: f32 = take_req(&mut map, "width")?;
    let samples: Vec<[f32; 2]> = take_req(&mut map, "samples")?;
    let tag_faces: Option<String> = take_def(&mut map, "tag_faces")?;
    Ok(RecipeStep::ProfileBevel { part, edges, width, samples, tag_faces })
}

#[inline(never)]
fn de_fiber(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Fiber(de_obj::<crate::fiber::Fibers>(map)?))
}

#[inline(never)]
fn de_style(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let material: u16 = take_req(&mut map, "material")?;
    let style: Option<zengine_assets::ArtStyle> = take_req(&mut map, "style")?;
    Ok(RecipeStep::Style { material, style })
}

#[inline(never)]
fn de_dynamics(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Dynamics(de_obj::<crate::dynamics::Setup>(map)?))
}

#[inline(never)]
fn de_edit_groom(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::EditGroom(de_obj::<crate::groom::Edit>(map)?))
}

#[inline(never)]
fn de_anatomy(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Anatomy(Box::new(de_obj::<crate::anatomy::Base>(map)?)))
}

#[inline(never)]
fn de_adjust_anatomy(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::AdjustAnatomy(Box::new(de_obj::<crate::anatomy::Edit>(map)?)))
}

#[inline(never)]
fn de_feature_loops(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::FeatureLoops(Box::new(de_obj::<crate::retopo::Loops>(map)?)))
}

#[inline(never)]
fn de_stitch(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Stitch(Box::new(de_obj::<crate::retopo::Stitch>(map)?)))
}

#[inline(never)]
fn de_pose_lods(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PoseLods(Box::new(de_obj::<crate::lod::Family>(map)?)))
}

#[inline(never)]
fn de_character_atlas(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::CharacterAtlas(Box::new(de_obj::<crate::atlas::Atlas>(map)?)))
}

#[inline(never)]
fn de_bake_material(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::BakeMaterial(Box::new(de_obj::<crate::bake::Transfer>(map)?)))
}

#[inline(never)]
fn de_pbr_paint(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PbrPaint(Box::new(de_obj::<crate::paint::PbrPaint>(map)?)))
}

#[inline(never)]
fn de_curvature_mask(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: String = take_req(&mut map, "part")?;
    let tag: String = take_req(&mut map, "tag")?;
    let range: [f32; 2] = take_req(&mut map, "range")?;
    Ok(RecipeStep::CurvatureMask { part, tag, range })
}

#[inline(never)]
fn de_pattern(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Pattern(Box::new(de_obj::<crate::garment::Pattern>(map)?)))
}

#[inline(never)]
fn de_alter_pattern(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::AlterPattern(Box::new(de_obj::<crate::garment::Alter>(map)?)))
}

#[inline(never)]
fn de_trim(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Trim(Box::new(de_obj::<crate::trim::Trim>(map)?)))
}

#[inline(never)]
pub(super) fn de_authoring(op: &str, map: JsonMap) -> Option<SerdeResult<RecipeStep>> {
    match op {
        "parameters" => Some(de_parameters(map)),
        "define" => Some(de_define(map)),
        "instance" => Some(de_instance(map)),
        "mount" => Some(de_mount(map)),
        "mate" => Some(de_mate(map)),
        "unmate" => Some(de_unmate(map)),
        "detach" => Some(de_detach(map)),
        "repair" => Some(de_repair(map)),
        "pose_corrective" => Some(de_pose_corrective(map)),
        "decal" => Some(de_decal(map)),
        "boolean_stack" => Some(de_boolean_stack(map)),
        "edit_stack" => Some(de_edit_stack(map)),
        "hardware" => Some(de_hardware(map)),
        "sketch" => Some(de_sketch(map)),
        "adjust_sketch" => Some(de_adjust_sketch(map)),
        "profile_bevel" => Some(de_profile_bevel(map)),
        "fiber" => Some(de_fiber(map)),
        "style" => Some(de_style(map)),
        "dynamics" => Some(de_dynamics(map)),
        "edit_groom" => Some(de_edit_groom(map)),
        "anatomy" => Some(de_anatomy(map)),
        "adjust_anatomy" => Some(de_adjust_anatomy(map)),
        "feature_loops" => Some(de_feature_loops(map)),
        "stitch" => Some(de_stitch(map)),
        "pose_lods" => Some(de_pose_lods(map)),
        "character_atlas" => Some(de_character_atlas(map)),
        "bake_material" => Some(de_bake_material(map)),
        "pbr_paint" => Some(de_pbr_paint(map)),
        "curvature_mask" => Some(de_curvature_mask(map)),
        "pattern" => Some(de_pattern(map)),
        "alter_pattern" => Some(de_alter_pattern(map)),
        "trim" => Some(de_trim(map)),
        _ => None,
    }
}

#[inline(never)]
fn ser_parameters(inner: &crate::assembly::Parameters) -> SerdeResult<Value> {
    ser_tagged_obj("parameters", inner)
}

#[inline(never)]
fn ser_define(inner: &crate::assembly::Define) -> SerdeResult<Value> {
    ser_tagged_obj("define", inner)
}

#[inline(never)]
fn ser_instance(inner: &crate::assembly::Instance) -> SerdeResult<Value> {
    ser_tagged_obj("instance", inner)
}

#[inline(never)]
fn ser_mount(inner: &crate::assembly::Mount) -> SerdeResult<Value> {
    ser_tagged_obj("mount", inner)
}

#[inline(never)]
fn ser_mate(inner: &crate::assembly::Mate) -> SerdeResult<Value> {
    ser_tagged_obj("mate", inner)
}

#[inline(never)]
fn ser_unmate(name: &String) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("unmate".to_owned()));
    insert_val(&mut map, "name", name)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_detach(part: &String) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("detach".to_owned()));
    insert_val(&mut map, "part", part)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_repair(inner: &crate::repair::Repair) -> SerdeResult<Value> {
    ser_tagged_obj("repair", inner)
}

#[inline(never)]
fn ser_pose_corrective(inner: &crate::motion::PoseCorrective) -> SerdeResult<Value> {
    ser_tagged_obj("pose_corrective", inner)
}

#[inline(never)]
fn ser_decal(inner: &crate::paint::Decal) -> SerdeResult<Value> {
    ser_tagged_obj("decal", inner)
}

#[inline(never)]
fn ser_boolean_stack(inner: &crate::hardware::Stack) -> SerdeResult<Value> {
    ser_tagged_obj("boolean_stack", inner)
}

#[inline(never)]
fn ser_edit_stack(inner: &crate::hardware::EditStack) -> SerdeResult<Value> {
    ser_tagged_obj("edit_stack", inner)
}

#[inline(never)]
fn ser_hardware(inner: &crate::hardware::Hardware) -> SerdeResult<Value> {
    ser_tagged_obj("hardware", inner)
}

#[inline(never)]
fn ser_sketch(inner: &crate::sketch::Sketch) -> SerdeResult<Value> {
    ser_tagged_obj("sketch", inner)
}

#[inline(never)]
fn ser_adjust_sketch(inner: &crate::sketch::Edit) -> SerdeResult<Value> {
    ser_tagged_obj("adjust_sketch", inner)
}

#[inline(never)]
fn ser_profile_bevel(
    part: &String,
    edges: &crate::select::EdgeQuery,
    width: &f32,
    samples: &Vec<[f32; 2]>,
    tag_faces: &Option<String>,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("profile_bevel".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "edges", zengine_model_mesh::json_codec::ser_edge_query(edges)?)?;
    insert_val(&mut map, "width", width)?;
    insert_val(&mut map, "samples", samples)?;
    insert_val(&mut map, "tag_faces", tag_faces)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_fiber(inner: &crate::fiber::Fibers) -> SerdeResult<Value> {
    ser_tagged_obj("fiber", inner)
}

#[inline(never)]
fn ser_style(material: &u16, style: &Option<zengine_assets::ArtStyle>) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("style".to_owned()));
    insert_val(&mut map, "material", material)?;
    insert_val(&mut map, "style", style)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_dynamics(inner: &crate::dynamics::Setup) -> SerdeResult<Value> {
    ser_tagged_obj("dynamics", inner)
}

#[inline(never)]
fn ser_edit_groom(inner: &crate::groom::Edit) -> SerdeResult<Value> {
    ser_tagged_obj("edit_groom", inner)
}

#[inline(never)]
fn ser_anatomy(inner: &crate::anatomy::Base) -> SerdeResult<Value> {
    ser_tagged_obj("anatomy", inner)
}

#[inline(never)]
fn ser_adjust_anatomy(inner: &crate::anatomy::Edit) -> SerdeResult<Value> {
    ser_tagged_obj("adjust_anatomy", inner)
}

#[inline(never)]
fn ser_feature_loops(inner: &crate::retopo::Loops) -> SerdeResult<Value> {
    ser_tagged_obj("feature_loops", inner)
}

#[inline(never)]
fn ser_stitch(inner: &crate::retopo::Stitch) -> SerdeResult<Value> {
    ser_tagged_obj("stitch", inner)
}

#[inline(never)]
fn ser_pose_lods(inner: &crate::lod::Family) -> SerdeResult<Value> {
    ser_tagged_obj("pose_lods", inner)
}

#[inline(never)]
fn ser_character_atlas(inner: &crate::atlas::Atlas) -> SerdeResult<Value> {
    ser_tagged_obj("character_atlas", inner)
}

#[inline(never)]
fn ser_bake_material(inner: &crate::bake::Transfer) -> SerdeResult<Value> {
    ser_tagged_obj("bake_material", inner)
}

#[inline(never)]
fn ser_pbr_paint(inner: &crate::paint::PbrPaint) -> SerdeResult<Value> {
    ser_tagged_obj("pbr_paint", inner)
}

#[inline(never)]
fn ser_curvature_mask(part: &String, tag: &String, range: &[f32; 2]) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("curvature_mask".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "tag", tag)?;
    insert_val(&mut map, "range", range)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_pattern(inner: &crate::garment::Pattern) -> SerdeResult<Value> {
    ser_tagged_obj("pattern", inner)
}

#[inline(never)]
fn ser_alter_pattern(inner: &crate::garment::Alter) -> SerdeResult<Value> {
    ser_tagged_obj("alter_pattern", inner)
}

#[inline(never)]
fn ser_trim(inner: &crate::trim::Trim) -> SerdeResult<Value> {
    ser_tagged_obj("trim", inner)
}

#[inline(never)]
pub(super) fn ser_authoring(step: &RecipeStep) -> Option<SerdeResult<Value>> {
    match step {
        RecipeStep::Parameters(inner) => Some(ser_parameters(inner)),
        RecipeStep::Define(inner) => Some(ser_define(inner)),
        RecipeStep::Instance(inner) => Some(ser_instance(inner)),
        RecipeStep::Mount(inner) => Some(ser_mount(inner)),
        RecipeStep::Mate(inner) => Some(ser_mate(inner)),
        RecipeStep::Unmate { name } => Some(ser_unmate(name)),
        RecipeStep::Detach { part } => Some(ser_detach(part)),
        RecipeStep::Repair(inner) => Some(ser_repair(inner.as_ref())),
        RecipeStep::PoseCorrective(inner) => Some(ser_pose_corrective(inner.as_ref())),
        RecipeStep::Decal(inner) => Some(ser_decal(inner.as_ref())),
        RecipeStep::BooleanStack(inner) => Some(ser_boolean_stack(inner)),
        RecipeStep::EditStack(inner) => Some(ser_edit_stack(inner)),
        RecipeStep::Hardware(inner) => Some(ser_hardware(inner)),
        RecipeStep::Sketch(inner) => Some(ser_sketch(inner.as_ref())),
        RecipeStep::AdjustSketch(inner) => Some(ser_adjust_sketch(inner)),
        RecipeStep::ProfileBevel { part, edges, width, samples, tag_faces } => {
            Some(ser_profile_bevel(part, edges, width, samples, tag_faces))
        }
        RecipeStep::Fiber(inner) => Some(ser_fiber(inner)),
        RecipeStep::Style { material, style } => Some(ser_style(material, style)),
        RecipeStep::Dynamics(inner) => Some(ser_dynamics(inner)),
        RecipeStep::EditGroom(inner) => Some(ser_edit_groom(inner)),
        RecipeStep::Anatomy(inner) => Some(ser_anatomy(inner.as_ref())),
        RecipeStep::AdjustAnatomy(inner) => Some(ser_adjust_anatomy(inner.as_ref())),
        RecipeStep::FeatureLoops(inner) => Some(ser_feature_loops(inner.as_ref())),
        RecipeStep::Stitch(inner) => Some(ser_stitch(inner.as_ref())),
        RecipeStep::PoseLods(inner) => Some(ser_pose_lods(inner.as_ref())),
        RecipeStep::CharacterAtlas(inner) => Some(ser_character_atlas(inner.as_ref())),
        RecipeStep::BakeMaterial(inner) => Some(ser_bake_material(inner.as_ref())),
        RecipeStep::PbrPaint(inner) => Some(ser_pbr_paint(inner.as_ref())),
        RecipeStep::CurvatureMask { part, tag, range } => Some(ser_curvature_mask(part, tag, range)),
        RecipeStep::Pattern(inner) => Some(ser_pattern(inner.as_ref())),
        RecipeStep::AlterPattern(inner) => Some(ser_alter_pattern(inner.as_ref())),
        RecipeStep::Trim(inner) => Some(ser_trim(inner.as_ref())),
        _ => None,
    }
}
