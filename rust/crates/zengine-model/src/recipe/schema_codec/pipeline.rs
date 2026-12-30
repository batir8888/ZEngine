use schemars::{JsonSchema, SchemaGenerator};
use serde_json::Value;

#[allow(unused_imports)]
use super::super::defaults::*;
use super::{push_tagged_inline, push_tagged_newtype};

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SetCreaseSchema {
    #[serde(default)]
    part: Option<String>,
    edges: crate::select::EdgeQuery,
    crease: f32,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SetSharpSchema {
    #[serde(default)]
    part: Option<String>,
    edges: crate::select::EdgeQuery,
    sharp: bool,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SetSeamSchema {
    #[serde(default)]
    part: Option<String>,
    edges: crate::select::EdgeQuery,
    seam: bool,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SetMaterialSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
    material: u16,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SetSmoothSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
    smooth: bool,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct RecalcNormalsSchema {
    #[serde(default)]
    part: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct AddModifierSchema {
    #[serde(default)]
    part: Option<String>,
    modifier: crate::document::Modifier,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ApplyModifiersSchema {
    #[serde(default)]
    part: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SculptSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(flatten)]
    sculpt: crate::sculpt::SculptOp,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct MultiresSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(flatten)]
    edit: crate::multires::Edit,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct DisplaceSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(default)]
    material: u16,
    strength: f32,
    #[serde(default = "default_half")]
    midlevel: f32,
    #[serde(default)]
    level: Option<usize>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct PaintSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(flatten)]
    paint: crate::paint::Paint,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ShrinkwrapSchema {
    #[serde(default)]
    part: Option<String>,
    target_part: String,
    #[serde(flatten)]
    opts: crate::sculpt::ShrinkwrapOpts,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct UvUnwrapSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(default)]
    method: crate::uv::UnwrapMethod,
    #[serde(default = "default_margin_px")]
    margin_px: u32,
    #[serde(default = "default_atlas_size")]
    atlas_size: u32,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct GenerateLodsSchema {
    #[serde(default)]
    part: Option<String>,
    ratios: Vec<f32>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct VoxelRemeshSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(default)]
    merge_parts: Vec<String>,
    #[serde(flatten)]
    opts: crate::remesh::VoxelRemeshOpts,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct QuadRemeshSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(flatten)]
    opts: crate::quad_remesh::QuadRemeshOpts,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct BooleanSchema {
    #[serde(default)]
    part: Option<String>,
    cutter_part: String,
    mode: crate::boolean::BoolOp,
    #[serde(default = "default_true")]
    quadrangulate: bool,
    #[serde(default)]
    remove_cutter: bool,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct RigFromTemplateSchema {
    #[serde(flatten)]
    template: crate::rig::RigTemplate,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct AutoSkinSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(flatten)]
    opts: crate::rig::AutoSkinOpts,
}

#[inline(never)]
pub(super) fn push_pipeline(generator: &mut SchemaGenerator, out: &mut Vec<Value>) {
    push_tagged_inline::<SetCreaseSchema>(generator, out, "set_crease");
    push_tagged_inline::<SetSharpSchema>(generator, out, "set_sharp");
    push_tagged_inline::<SetSeamSchema>(generator, out, "set_seam");
    push_tagged_inline::<SetMaterialSchema>(generator, out, "set_material");
    push_tagged_inline::<SetSmoothSchema>(generator, out, "set_smooth");
    push_tagged_inline::<RecalcNormalsSchema>(generator, out, "recalc_normals");
    push_tagged_inline::<AddModifierSchema>(generator, out, "add_modifier");
    push_tagged_inline::<ApplyModifiersSchema>(generator, out, "apply_modifiers");
    push_tagged_inline::<SculptSchema>(generator, out, "sculpt");
    push_tagged_inline::<MultiresSchema>(generator, out, "multires");
    push_tagged_inline::<DisplaceSchema>(generator, out, "displace");
    push_tagged_inline::<PaintSchema>(generator, out, "paint");
    push_tagged_newtype::<crate::material_stack::MaterialLayerOp>(generator, out, "material_layer");
    push_tagged_newtype::<crate::paint_path::PaintPathOp>(generator, out, "paint_path");
    push_tagged_newtype::<crate::pack::PackOpts>(generator, out, "pack_asset");
    push_tagged_newtype::<crate::fields::FieldStep>(generator, out, "field");
    push_tagged_newtype::<crate::geo_graph::GeoGraph>(generator, out, "geo_graph");
    push_tagged_newtype::<crate::scatter::ScatterOpts>(generator, out, "scatter");
    push_tagged_newtype::<crate::panelize::PanelizeOpts>(generator, out, "panelize");
    push_tagged_newtype::<crate::arch::ArchOpts>(generator, out, "architecture");
    push_tagged_newtype::<crate::foliage::FoliageOpts>(generator, out, "foliage");
    push_tagged_newtype::<crate::routing::RoutingOpts>(generator, out, "route_cable");
    push_tagged_newtype::<crate::damage::DamageOpts>(generator, out, "damage");
    push_tagged_newtype::<crate::proc_tex::ProcTexOpts>(generator, out, "proc_texture");
    push_tagged_newtype::<crate::smart_material::SmartMaterialOpts>(generator, out, "smart_material");
    push_tagged_newtype::<crate::projection::ProjectionOpts>(generator, out, "project_texture");
    push_tagged_newtype::<crate::trim_sheet::TrimStripOpts>(generator, out, "trim_strip");
    push_tagged_newtype::<crate::uv_ops::UvOpStep>(generator, out, "uv_op");
    push_tagged_newtype::<crate::photo_normal::PhotoNormalOpts>(generator, out, "photo_to_normal");
    push_tagged_newtype::<crate::brush_builder::BrushBuilderSpec>(generator, out, "build_brush");
    push_tagged_newtype::<crate::optimize::OptimizeOpts>(generator, out, "optimize");
    push_tagged_newtype::<crate::sockets::GameSocket>(generator, out, "add_socket");
    push_tagged_newtype::<crate::sockets::PivotOpts>(generator, out, "set_pivot");
    push_tagged_newtype::<crate::impostor::ImpostorOpts>(generator, out, "bake_impostor");
    push_tagged_inline::<ShrinkwrapSchema>(generator, out, "shrinkwrap");
    push_tagged_inline::<UvUnwrapSchema>(generator, out, "uv_unwrap");
    push_tagged_inline::<GenerateLodsSchema>(generator, out, "generate_lods");
    push_tagged_inline::<VoxelRemeshSchema>(generator, out, "voxel_remesh");
    push_tagged_inline::<QuadRemeshSchema>(generator, out, "quad_remesh");
    push_tagged_inline::<BooleanSchema>(generator, out, "boolean");
    push_tagged_inline::<RigFromTemplateSchema>(generator, out, "rig_from_template");
    push_tagged_inline::<AutoSkinSchema>(generator, out, "auto_skin");
}
