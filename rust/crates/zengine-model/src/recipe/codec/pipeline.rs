use serde_json::{Map, Value};

use super::super::RecipeStep;
use super::super::defaults::*;
use super::{
    JsonMap, SerdeResult, de_obj, insert_bytes, insert_val, ser_insert_flattened, ser_insert_flattened_bytes,
    ser_tagged_bytes, ser_tagged_obj, take_def, take_def_fn, take_def_with, take_req, take_req_fn,
};

#[inline(never)]
fn de_paint(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let paint: crate::paint::Paint = de_obj(map)?;
    Ok(RecipeStep::Paint { part, paint })
}

#[inline(never)]
fn de_material_layer(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::MaterialLayer(de_obj::<crate::material_stack::MaterialLayerOp>(map)?))
}

#[inline(never)]
fn de_paint_path(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PaintPath(Box::new(de_obj::<crate::paint_path::PaintPathOp>(map)?)))
}

#[inline(never)]
fn de_pack_asset(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PackAsset(de_obj::<crate::pack::PackOpts>(map)?))
}

#[inline(never)]
fn de_field(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Field(Box::new(de_obj::<crate::fields::FieldStep>(map)?)))
}

#[inline(never)]
fn de_geo_graph(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::GeoGraph(Box::new(de_obj::<crate::geo_graph::GeoGraph>(map)?)))
}

#[inline(never)]
fn de_scatter(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Scatter(Box::new(de_obj::<crate::scatter::ScatterOpts>(map)?)))
}

#[inline(never)]
fn de_panelize(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Panelize(Box::new(de_obj::<crate::panelize::PanelizeOpts>(map)?)))
}

#[inline(never)]
fn de_architecture(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Architecture(Box::new(zengine_model_mesh::json_codec::de_arch_opts(Value::Object(map))?)))
}

#[inline(never)]
fn de_foliage(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Foliage(Box::new(de_obj::<crate::foliage::FoliageOpts>(map)?)))
}

#[inline(never)]
fn de_route_cable(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::RouteCable(Box::new(de_obj::<crate::routing::RoutingOpts>(map)?)))
}

#[inline(never)]
fn de_damage(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Damage(Box::new(de_obj::<crate::damage::DamageOpts>(map)?)))
}

#[inline(never)]
fn de_proc_texture(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::ProcTexture(Box::new(zengine_model_tex::json_codec::de_proc_tex_opts(Value::Object(map))?)))
}

#[inline(never)]
fn de_smart_material(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::SmartMaterial(Box::new(de_obj::<crate::smart_material::SmartMaterialOpts>(map)?)))
}

#[inline(never)]
fn de_project_texture(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::ProjectTexture(Box::new(zengine_model_tex::json_codec::de_projection_opts(Value::Object(map))?)))
}

#[inline(never)]
fn de_trim_strip(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::TrimStrip(Box::new(zengine_model_mesh::json_codec::de_trim_strip_opts(Value::Object(map))?)))
}

#[inline(never)]
fn de_uv_op(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::UvOp(Box::new(zengine_model_tex::json_codec::de_uv_op_step(Value::Object(map))?)))
}

#[inline(never)]
fn de_photo_to_normal(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::PhotoToNormal(Box::new(zengine_model_tex::json_codec::de_photo_normal_opts(Value::Object(map))?)))
}

#[inline(never)]
fn de_build_brush(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::BuildBrush(Box::new(zengine_model_tex::json_codec::de_brush_builder_spec(Value::Object(map))?)))
}

#[inline(never)]
fn de_optimize(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::Optimize(de_obj::<crate::optimize::OptimizeOpts>(map)?))
}

#[inline(never)]
fn de_add_socket(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::AddSocket(de_obj::<crate::sockets::GameSocket>(map)?))
}

#[inline(never)]
fn de_set_pivot(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::SetPivot(de_obj::<crate::sockets::PivotOpts>(map)?))
}

#[inline(never)]
fn de_bake_impostor(map: JsonMap) -> SerdeResult<RecipeStep> {
    Ok(RecipeStep::BakeImpostor(de_obj::<crate::impostor::ImpostorOpts>(map)?))
}

#[inline(never)]
fn de_shrinkwrap(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let target_part: String = take_req(&mut map, "target_part")?;
    let opts: crate::sculpt::ShrinkwrapOpts = zengine_model_mesh::json_codec::de_shrinkwrap_opts(Value::Object(map))?;
    Ok(RecipeStep::Shrinkwrap { part, target_part, opts })
}

#[inline(never)]
fn de_uv_unwrap(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let method: crate::uv::UnwrapMethod =
        take_def_fn(&mut map, "method", zengine_model_mesh::json_codec::de_unwrap_method)?;
    let margin_px: u32 = take_def_with(&mut map, "margin_px", default_margin_px)?;
    let atlas_size: u32 = take_def_with(&mut map, "atlas_size", default_atlas_size)?;
    Ok(RecipeStep::UvUnwrap { part, method, margin_px, atlas_size })
}

#[inline(never)]
fn de_generate_lods(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let ratios: Vec<f32> = take_req(&mut map, "ratios")?;
    Ok(RecipeStep::GenerateLods { part, ratios })
}

#[inline(never)]
fn de_voxel_remesh(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let merge_parts: Vec<String> = take_def(&mut map, "merge_parts")?;
    let opts: crate::remesh::VoxelRemeshOpts =
        zengine_model_mesh::json_codec::de_voxel_remesh_opts(Value::Object(map))?;
    Ok(RecipeStep::VoxelRemesh { part, merge_parts, opts })
}

#[inline(never)]
fn de_quad_remesh(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let opts: crate::quad_remesh::QuadRemeshOpts =
        zengine_model_mesh::json_codec::de_quad_remesh_opts(Value::Object(map))?;
    Ok(RecipeStep::QuadRemesh { part, opts })
}

#[inline(never)]
fn de_boolean(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let cutter_part: String = take_req(&mut map, "cutter_part")?;
    let mode: crate::boolean::BoolOp = take_req_fn(&mut map, "mode", zengine_model_mesh::json_codec::de_bool_op)?;
    let quadrangulate: bool = take_def_with(&mut map, "quadrangulate", default_true)?;
    let remove_cutter: bool = take_def(&mut map, "remove_cutter")?;
    Ok(RecipeStep::Boolean { part, cutter_part, mode, quadrangulate, remove_cutter })
}

#[inline(never)]
fn de_rig_from_template(map: JsonMap) -> SerdeResult<RecipeStep> {
    let template: crate::rig::RigTemplate = zengine_model_mesh::json_codec::de_rig_template(Value::Object(map))?;
    Ok(RecipeStep::RigFromTemplate { template })
}

#[inline(never)]
fn de_auto_skin(mut map: JsonMap) -> SerdeResult<RecipeStep> {
    let part: Option<String> = take_def(&mut map, "part")?;
    let opts: crate::rig::AutoSkinOpts = zengine_model_mesh::json_codec::de_auto_skin_opts(Value::Object(map))?;
    Ok(RecipeStep::AutoSkin { part, opts })
}

#[inline(never)]
pub(super) fn de_pipeline(op: &str, map: JsonMap) -> Option<SerdeResult<RecipeStep>> {
    match op {
        "paint" => Some(de_paint(map)),
        "material_layer" => Some(de_material_layer(map)),
        "paint_path" => Some(de_paint_path(map)),
        "pack_asset" => Some(de_pack_asset(map)),
        "field" => Some(de_field(map)),
        "geo_graph" => Some(de_geo_graph(map)),
        "scatter" => Some(de_scatter(map)),
        "panelize" => Some(de_panelize(map)),
        "architecture" => Some(de_architecture(map)),
        "foliage" => Some(de_foliage(map)),
        "route_cable" => Some(de_route_cable(map)),
        "damage" => Some(de_damage(map)),
        "proc_texture" => Some(de_proc_texture(map)),
        "smart_material" => Some(de_smart_material(map)),
        "project_texture" => Some(de_project_texture(map)),
        "trim_strip" => Some(de_trim_strip(map)),
        "uv_op" => Some(de_uv_op(map)),
        "photo_to_normal" => Some(de_photo_to_normal(map)),
        "build_brush" => Some(de_build_brush(map)),
        "optimize" => Some(de_optimize(map)),
        "add_socket" => Some(de_add_socket(map)),
        "set_pivot" => Some(de_set_pivot(map)),
        "bake_impostor" => Some(de_bake_impostor(map)),
        "shrinkwrap" => Some(de_shrinkwrap(map)),
        "uv_unwrap" => Some(de_uv_unwrap(map)),
        "generate_lods" => Some(de_generate_lods(map)),
        "voxel_remesh" => Some(de_voxel_remesh(map)),
        "quad_remesh" => Some(de_quad_remesh(map)),
        "boolean" => Some(de_boolean(map)),
        "rig_from_template" => Some(de_rig_from_template(map)),
        "auto_skin" => Some(de_auto_skin(map)),
        _ => None,
    }
}

#[inline(never)]
fn ser_paint(part: &Option<String>, paint: &crate::paint::Paint) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("paint".to_owned()));
    insert_val(&mut map, "part", part)?;
    ser_insert_flattened(&mut map, paint)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_material_layer(inner: &crate::material_stack::MaterialLayerOp) -> SerdeResult<Value> {
    ser_tagged_obj("material_layer", inner)
}

#[inline(never)]
fn ser_paint_path(inner: &crate::paint_path::PaintPathOp) -> SerdeResult<Value> {
    ser_tagged_obj("paint_path", inner)
}

#[inline(never)]
fn ser_pack_asset(inner: &crate::pack::PackOpts) -> SerdeResult<Value> {
    ser_tagged_obj("pack_asset", inner)
}

#[inline(never)]
fn ser_field(inner: &crate::fields::FieldStep) -> SerdeResult<Value> {
    ser_tagged_obj("field", inner)
}

#[inline(never)]
fn ser_geo_graph(inner: &crate::geo_graph::GeoGraph) -> SerdeResult<Value> {
    ser_tagged_obj("geo_graph", inner)
}

#[inline(never)]
fn ser_scatter(inner: &crate::scatter::ScatterOpts) -> SerdeResult<Value> {
    ser_tagged_obj("scatter", inner)
}

#[inline(never)]
fn ser_panelize(inner: &crate::panelize::PanelizeOpts) -> SerdeResult<Value> {
    ser_tagged_obj("panelize", inner)
}

#[inline(never)]
fn ser_architecture(inner: &crate::arch::ArchOpts) -> SerdeResult<Value> {
    ser_tagged_bytes("architecture", zengine_model_mesh::json_codec::ser_arch_opts(inner)?)
}

#[inline(never)]
fn ser_foliage(inner: &crate::foliage::FoliageOpts) -> SerdeResult<Value> {
    ser_tagged_obj("foliage", inner)
}

#[inline(never)]
fn ser_route_cable(inner: &crate::routing::RoutingOpts) -> SerdeResult<Value> {
    ser_tagged_obj("route_cable", inner)
}

#[inline(never)]
fn ser_damage(inner: &crate::damage::DamageOpts) -> SerdeResult<Value> {
    ser_tagged_obj("damage", inner)
}

#[inline(never)]
fn ser_proc_texture(inner: &crate::proc_tex::ProcTexOpts) -> SerdeResult<Value> {
    ser_tagged_bytes("proc_texture", zengine_model_tex::json_codec::ser_proc_tex_opts(inner)?)
}

#[inline(never)]
fn ser_smart_material(inner: &crate::smart_material::SmartMaterialOpts) -> SerdeResult<Value> {
    ser_tagged_obj("smart_material", inner)
}

#[inline(never)]
fn ser_project_texture(inner: &crate::projection::ProjectionOpts) -> SerdeResult<Value> {
    ser_tagged_bytes("project_texture", zengine_model_tex::json_codec::ser_projection_opts(inner)?)
}

#[inline(never)]
fn ser_trim_strip(inner: &crate::trim_sheet::TrimStripOpts) -> SerdeResult<Value> {
    ser_tagged_bytes("trim_strip", zengine_model_mesh::json_codec::ser_trim_strip_opts(inner)?)
}

#[inline(never)]
fn ser_uv_op(inner: &crate::uv_ops::UvOpStep) -> SerdeResult<Value> {
    ser_tagged_bytes("uv_op", zengine_model_tex::json_codec::ser_uv_op_step(inner)?)
}

#[inline(never)]
fn ser_photo_to_normal(inner: &crate::photo_normal::PhotoNormalOpts) -> SerdeResult<Value> {
    ser_tagged_bytes("photo_to_normal", zengine_model_tex::json_codec::ser_photo_normal_opts(inner)?)
}

#[inline(never)]
fn ser_build_brush(inner: &crate::brush_builder::BrushBuilderSpec) -> SerdeResult<Value> {
    ser_tagged_bytes("build_brush", zengine_model_tex::json_codec::ser_brush_builder_spec(inner)?)
}

#[inline(never)]
fn ser_optimize(inner: &crate::optimize::OptimizeOpts) -> SerdeResult<Value> {
    ser_tagged_obj("optimize", inner)
}

#[inline(never)]
fn ser_add_socket(inner: &crate::sockets::GameSocket) -> SerdeResult<Value> {
    ser_tagged_obj("add_socket", inner)
}

#[inline(never)]
fn ser_set_pivot(inner: &crate::sockets::PivotOpts) -> SerdeResult<Value> {
    ser_tagged_obj("set_pivot", inner)
}

#[inline(never)]
fn ser_bake_impostor(inner: &crate::impostor::ImpostorOpts) -> SerdeResult<Value> {
    ser_tagged_obj("bake_impostor", inner)
}

#[inline(never)]
fn ser_shrinkwrap(
    part: &Option<String>,
    target_part: &String,
    opts: &crate::sculpt::ShrinkwrapOpts,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("shrinkwrap".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "target_part", target_part)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_shrinkwrap_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_uv_unwrap(
    part: &Option<String>,
    method: &crate::uv::UnwrapMethod,
    margin_px: &u32,
    atlas_size: &u32,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("uv_unwrap".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_bytes(&mut map, "method", zengine_model_mesh::json_codec::ser_unwrap_method(method)?)?;
    insert_val(&mut map, "margin_px", margin_px)?;
    insert_val(&mut map, "atlas_size", atlas_size)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_generate_lods(part: &Option<String>, ratios: &Vec<f32>) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("generate_lods".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "ratios", ratios)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_voxel_remesh(
    part: &Option<String>,
    merge_parts: &Vec<String>,
    opts: &crate::remesh::VoxelRemeshOpts,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("voxel_remesh".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "merge_parts", merge_parts)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_voxel_remesh_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_quad_remesh(part: &Option<String>, opts: &crate::quad_remesh::QuadRemeshOpts) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("quad_remesh".to_owned()));
    insert_val(&mut map, "part", part)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_quad_remesh_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_boolean(
    part: &Option<String>,
    cutter_part: &String,
    mode: &crate::boolean::BoolOp,
    quadrangulate: &bool,
    remove_cutter: &bool,
) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("boolean".to_owned()));
    insert_val(&mut map, "part", part)?;
    insert_val(&mut map, "cutter_part", cutter_part)?;
    insert_bytes(&mut map, "mode", zengine_model_mesh::json_codec::ser_bool_op(mode)?)?;
    insert_val(&mut map, "quadrangulate", quadrangulate)?;
    insert_val(&mut map, "remove_cutter", remove_cutter)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_rig_from_template(template: &crate::rig::RigTemplate) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("rig_from_template".to_owned()));
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_rig_template(template)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
fn ser_auto_skin(part: &Option<String>, opts: &crate::rig::AutoSkinOpts) -> SerdeResult<Value> {
    let mut map = Map::new();
    map.insert("op".to_owned(), Value::String("auto_skin".to_owned()));
    insert_val(&mut map, "part", part)?;
    ser_insert_flattened_bytes(&mut map, zengine_model_mesh::json_codec::ser_auto_skin_opts(opts)?)?;
    Ok(Value::Object(map))
}

#[inline(never)]
pub(super) fn ser_pipeline(step: &RecipeStep) -> Option<SerdeResult<Value>> {
    match step {
        RecipeStep::Paint { part, paint } => Some(ser_paint(part, paint)),
        RecipeStep::MaterialLayer(inner) => Some(ser_material_layer(inner)),
        RecipeStep::PaintPath(inner) => Some(ser_paint_path(inner.as_ref())),
        RecipeStep::PackAsset(inner) => Some(ser_pack_asset(inner)),
        RecipeStep::Field(inner) => Some(ser_field(inner.as_ref())),
        RecipeStep::GeoGraph(inner) => Some(ser_geo_graph(inner.as_ref())),
        RecipeStep::Scatter(inner) => Some(ser_scatter(inner.as_ref())),
        RecipeStep::Panelize(inner) => Some(ser_panelize(inner.as_ref())),
        RecipeStep::Architecture(inner) => Some(ser_architecture(inner.as_ref())),
        RecipeStep::Foliage(inner) => Some(ser_foliage(inner.as_ref())),
        RecipeStep::RouteCable(inner) => Some(ser_route_cable(inner.as_ref())),
        RecipeStep::Damage(inner) => Some(ser_damage(inner.as_ref())),
        RecipeStep::ProcTexture(inner) => Some(ser_proc_texture(inner.as_ref())),
        RecipeStep::SmartMaterial(inner) => Some(ser_smart_material(inner.as_ref())),
        RecipeStep::ProjectTexture(inner) => Some(ser_project_texture(inner.as_ref())),
        RecipeStep::TrimStrip(inner) => Some(ser_trim_strip(inner.as_ref())),
        RecipeStep::UvOp(inner) => Some(ser_uv_op(inner.as_ref())),
        RecipeStep::PhotoToNormal(inner) => Some(ser_photo_to_normal(inner.as_ref())),
        RecipeStep::BuildBrush(inner) => Some(ser_build_brush(inner.as_ref())),
        RecipeStep::Optimize(inner) => Some(ser_optimize(inner)),
        RecipeStep::AddSocket(inner) => Some(ser_add_socket(inner)),
        RecipeStep::SetPivot(inner) => Some(ser_set_pivot(inner)),
        RecipeStep::BakeImpostor(inner) => Some(ser_bake_impostor(inner)),
        RecipeStep::Shrinkwrap { part, target_part, opts } => Some(ser_shrinkwrap(part, target_part, opts)),
        RecipeStep::UvUnwrap { part, method, margin_px, atlas_size } => {
            Some(ser_uv_unwrap(part, method, margin_px, atlas_size))
        }
        RecipeStep::GenerateLods { part, ratios } => Some(ser_generate_lods(part, ratios)),
        RecipeStep::VoxelRemesh { part, merge_parts, opts } => Some(ser_voxel_remesh(part, merge_parts, opts)),
        RecipeStep::QuadRemesh { part, opts } => Some(ser_quad_remesh(part, opts)),
        RecipeStep::Boolean { part, cutter_part, mode, quadrangulate, remove_cutter } => {
            Some(ser_boolean(part, cutter_part, mode, quadrangulate, remove_cutter))
        }
        RecipeStep::RigFromTemplate { template } => Some(ser_rig_from_template(template)),
        RecipeStep::AutoSkin { part, opts } => Some(ser_auto_skin(part, opts)),
        _ => None,
    }
}
