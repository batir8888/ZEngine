use schemars::{JsonSchema, SchemaGenerator};
use serde_json::Value;

#[allow(unused_imports)]
use super::super::defaults::*;
use super::{push_tagged_inline, push_tagged_newtype};

#[allow(dead_code)]
#[derive(JsonSchema)]
struct UnmateSchema {
    name: String,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct DetachSchema {
    part: String,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ProfileBevelSchema {
    part: String,
    #[serde(default)]
    edges: crate::select::EdgeQuery,
    width: f32,
    samples: Vec<[f32; 2]>,
    #[serde(default)]
    tag_faces: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct StyleSchema {
    material: u16,
    style: Option<zengine_assets::ArtStyle>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct CurvatureMaskSchema {
    part: String,
    tag: String,
    range: [f32; 2],
}

#[inline(never)]
pub(super) fn push_authoring(generator: &mut SchemaGenerator, out: &mut Vec<Value>) {
    push_tagged_newtype::<crate::assembly::Parameters>(generator, out, "parameters");
    push_tagged_newtype::<crate::assembly::Define>(generator, out, "define");
    push_tagged_newtype::<crate::assembly::Instance>(generator, out, "instance");
    push_tagged_newtype::<crate::assembly::Mount>(generator, out, "mount");
    push_tagged_newtype::<crate::assembly::Mate>(generator, out, "mate");
    push_tagged_inline::<UnmateSchema>(generator, out, "unmate");
    push_tagged_inline::<DetachSchema>(generator, out, "detach");
    push_tagged_newtype::<crate::repair::Repair>(generator, out, "repair");
    push_tagged_newtype::<crate::motion::PoseCorrective>(generator, out, "pose_corrective");
    push_tagged_newtype::<crate::paint::Decal>(generator, out, "decal");
    push_tagged_newtype::<crate::hardware::Stack>(generator, out, "boolean_stack");
    push_tagged_newtype::<crate::hardware::EditStack>(generator, out, "edit_stack");
    push_tagged_newtype::<crate::hardware::Hardware>(generator, out, "hardware");
    push_tagged_newtype::<crate::sketch::Sketch>(generator, out, "sketch");
    push_tagged_newtype::<crate::sketch::Edit>(generator, out, "adjust_sketch");
    push_tagged_inline::<ProfileBevelSchema>(generator, out, "profile_bevel");
    push_tagged_newtype::<crate::fiber::Fibers>(generator, out, "fiber");
    push_tagged_inline::<StyleSchema>(generator, out, "style");
    push_tagged_newtype::<crate::dynamics::Setup>(generator, out, "dynamics");
    push_tagged_newtype::<crate::groom::Edit>(generator, out, "edit_groom");
    push_tagged_newtype::<crate::anatomy::Base>(generator, out, "anatomy");
    push_tagged_newtype::<crate::anatomy::Edit>(generator, out, "adjust_anatomy");
    push_tagged_newtype::<crate::retopo::Loops>(generator, out, "feature_loops");
    push_tagged_newtype::<crate::retopo::Stitch>(generator, out, "stitch");
    push_tagged_newtype::<crate::lod::Family>(generator, out, "pose_lods");
    push_tagged_newtype::<crate::atlas::Atlas>(generator, out, "character_atlas");
    push_tagged_newtype::<crate::bake::Transfer>(generator, out, "bake_material");
    push_tagged_newtype::<crate::paint::PbrPaint>(generator, out, "pbr_paint");
    push_tagged_inline::<CurvatureMaskSchema>(generator, out, "curvature_mask");
    push_tagged_newtype::<crate::garment::Pattern>(generator, out, "pattern");
    push_tagged_newtype::<crate::garment::Alter>(generator, out, "alter_pattern");
    push_tagged_newtype::<crate::trim::Trim>(generator, out, "trim");
    push_tagged_newtype::<crate::motion::LandmarkRig>(generator, out, "landmark_rig");
    push_tagged_newtype::<crate::motion::TwistWeights>(generator, out, "twist_weights");
    push_tagged_newtype::<crate::motion::Rig>(generator, out, "rig_controls");
    push_tagged_newtype::<crate::motion::Corrective>(generator, out, "corrective");
    push_tagged_newtype::<crate::motion::Clip>(generator, out, "motion_clip");
    push_tagged_newtype::<crate::contour::Drag>(generator, out, "contour_drag");
    push_tagged_newtype::<crate::contour::Fit>(generator, out, "fit_landmarks");
    push_tagged_newtype::<crate::reference_fit::Fitted>(generator, out, "apply_fit");
    push_tagged_newtype::<crate::symmetry::Symmetrize>(generator, out, "symmetrize");
    push_tagged_newtype::<crate::topology::KnifeProject>(generator, out, "knife_project");
}
