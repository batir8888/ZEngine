use schemars::{JsonSchema, SchemaGenerator};
use serde_json::Value;

#[allow(unused_imports)]
use super::super::defaults::*;
use super::{push_tagged_inline, push_tagged_newtype};

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ProjectPaintSchema {
    part: String,
    frame: crate::screen::Frame,
    paint: Box<crate::paint::Paint>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SmoothWeightsSchema {
    part: String,
    iterations: u32,
    factor: f32,
    #[serde(default)]
    pins: Vec<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct TransferSkinSchema {
    part: String,
    source: String,
    #[serde(default)]
    morphs: bool,
    #[serde(default)]
    max_distance: Option<f32>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct NewPartSchema {
    name: String,
    primitive: crate::primitives::PrimitiveSpec,
    #[serde(default)]
    role: crate::document::PartRole,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    position: [f32; 3],
    #[serde(default)]
    rotation_deg: [f32; 3],
    #[serde(default = "default_one3")]
    scale: [f32; 3],
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct TagFacesSchema {
    #[serde(default)]
    part: Option<String>,
    tag: String,
    query: crate::select::FaceQuery,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct TagEdgesSchema {
    #[serde(default)]
    part: Option<String>,
    tag: String,
    query: crate::select::EdgeQuery,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct TagVertsSchema {
    #[serde(default)]
    part: Option<String>,
    tag: String,
    query: crate::select::VertQuery,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ExtrudeSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
    #[serde(flatten)]
    opts: crate::ops::ExtrudeOpts,
    #[serde(default)]
    tag_top: Option<String>,
    #[serde(default)]
    tag_sides: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ExtrudeAlongSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
    points: Vec<[f32; 3]>,
    #[serde(flatten)]
    opts: crate::ops::ExtrudeAlongOpts,
    #[serde(default)]
    tag_top: Option<String>,
    #[serde(default)]
    tag_sides: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct InsetSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
    thickness: f32,
    #[serde(default)]
    depth: f32,
    #[serde(default)]
    individual: bool,
    #[serde(default)]
    tag_inner: Option<String>,
    #[serde(default)]
    tag_rim: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct BevelSchema {
    #[serde(default)]
    part: Option<String>,
    edges: crate::select::EdgeQuery,
    width: f32,
    #[serde(default = "default_two_u32")]
    segments: u32,
    #[serde(default = "default_half")]
    profile: f32,
    #[serde(default)]
    tag_faces: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct LoopCutSchema {
    #[serde(default)]
    part: Option<String>,
    edge: crate::select::EdgeQuery,
    #[serde(default = "default_one_u32")]
    cuts: u32,
    #[serde(default = "default_half")]
    factor: f32,
    #[serde(default)]
    tag_edges: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SliceSchema {
    #[serde(default)]
    part: Option<String>,
    origin: [f32; 3],
    normal: [f32; 3],
    #[serde(default)]
    fill: bool,
    #[serde(default)]
    clear_inner: bool,
    #[serde(default)]
    clear_outer: bool,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct BridgeFacesSchema {
    #[serde(default)]
    part: Option<String>,
    faces_a: crate::select::FaceQuery,
    faces_b: crate::select::FaceQuery,
    #[serde(default = "default_one_u32")]
    segments: u32,
    #[serde(default)]
    tag_faces: Option<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct CapHoleSchema {
    #[serde(default)]
    part: Option<String>,
    near: [f32; 3],
    #[serde(default)]
    mode: crate::primitives::CapMode,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SpinSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(default = "default_axis_y")]
    axis: crate::ops::Axis,
    #[serde(default)]
    pivot: [f32; 3],
    #[serde(default = "default_360")]
    angle_deg: f32,
    #[serde(default = "default_16")]
    steps: u32,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct MoveSchema {
    #[serde(default)]
    part: Option<String>,
    verts: crate::select::VertQuery,
    offset: [f32; 3],
    #[serde(flatten)]
    opts: crate::ops::TransformOpts,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct ScaleSchema {
    #[serde(default)]
    part: Option<String>,
    verts: crate::select::VertQuery,
    factor: [f32; 3],
    #[serde(flatten)]
    opts: crate::ops::TransformOpts,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct RotateSchema {
    #[serde(default)]
    part: Option<String>,
    verts: crate::select::VertQuery,
    axis: [f32; 3],
    angle_deg: f32,
    #[serde(flatten)]
    opts: crate::ops::TransformOpts,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct AlignSchema {
    #[serde(default)]
    part: Option<String>,
    verts: crate::select::VertQuery,
    #[serde(default)]
    x: Option<f32>,
    #[serde(default)]
    y: Option<f32>,
    #[serde(default)]
    z: Option<f32>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct CircleHoleSchema {
    #[serde(default)]
    part: Option<String>,
    near: [f32; 3],
    #[serde(default)]
    radius: Option<f32>,
    #[serde(default = "default_true")]
    flatten: bool,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct SubdivideSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
    #[serde(default = "default_one_u32")]
    cuts: u32,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct DeleteFacesSchema {
    #[serde(default)]
    part: Option<String>,
    faces: crate::select::FaceQuery,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct DissolveEdgesSchema {
    #[serde(default)]
    part: Option<String>,
    edges: crate::select::EdgeQuery,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct MergeByDistanceSchema {
    #[serde(default)]
    part: Option<String>,
    dist: f32,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
struct HalveSchema {
    #[serde(default)]
    part: Option<String>,
    #[serde(default = "default_axis_x")]
    axis: crate::ops::Axis,
    #[serde(default = "default_true")]
    keep_positive: bool,
}

#[inline(never)]
pub(super) fn push_edit(generator: &mut SchemaGenerator, out: &mut Vec<Value>) {
    push_tagged_newtype::<crate::topology::GridFill>(generator, out, "grid_fill");
    push_tagged_newtype::<crate::topology::Slide>(generator, out, "slide");
    push_tagged_newtype::<crate::deform::Lattice>(generator, out, "lattice");
    push_tagged_newtype::<crate::deform::MeshDeform>(generator, out, "mesh_deform");
    push_tagged_newtype::<crate::loft::Loft>(generator, out, "loft");
    push_tagged_newtype::<crate::curve::Create>(generator, out, "curve");
    push_tagged_newtype::<crate::curve::Edit>(generator, out, "curve_edit");
    push_tagged_newtype::<crate::curve::ToMesh>(generator, out, "curve_to_mesh");
    push_tagged_newtype::<crate::screen::Edit>(generator, out, "screen_edit");
    push_tagged_inline::<ProjectPaintSchema>(generator, out, "project_paint");
    push_tagged_newtype::<crate::groom::Groom>(generator, out, "groom");
    push_tagged_newtype::<crate::groom::PathArray>(generator, out, "path_array");
    push_tagged_newtype::<crate::surface_tools::Patch>(generator, out, "patch");
    push_tagged_newtype::<crate::surface_tools::Lathe>(generator, out, "lathe");
    push_tagged_newtype::<crate::drape::Contacts>(generator, out, "separate");
    push_tagged_newtype::<crate::drape::Drape>(generator, out, "drape");
    push_tagged_newtype::<crate::rig_tools::Chain>(generator, out, "bone_chain");
    push_tagged_inline::<SmoothWeightsSchema>(generator, out, "smooth_weights");
    push_tagged_inline::<TransferSkinSchema>(generator, out, "transfer_skin");
    push_tagged_inline::<NewPartSchema>(generator, out, "new_part");
    push_tagged_inline::<TagFacesSchema>(generator, out, "tag_faces");
    push_tagged_inline::<TagEdgesSchema>(generator, out, "tag_edges");
    push_tagged_inline::<TagVertsSchema>(generator, out, "tag_verts");
    push_tagged_inline::<ExtrudeSchema>(generator, out, "extrude");
    push_tagged_inline::<ExtrudeAlongSchema>(generator, out, "extrude_along");
    push_tagged_inline::<InsetSchema>(generator, out, "inset");
    push_tagged_inline::<BevelSchema>(generator, out, "bevel");
    push_tagged_inline::<LoopCutSchema>(generator, out, "loop_cut");
    push_tagged_inline::<SliceSchema>(generator, out, "slice");
    push_tagged_inline::<BridgeFacesSchema>(generator, out, "bridge_faces");
    push_tagged_inline::<CapHoleSchema>(generator, out, "cap_hole");
    push_tagged_inline::<SpinSchema>(generator, out, "spin");
    push_tagged_inline::<MoveSchema>(generator, out, "move");
    push_tagged_inline::<ScaleSchema>(generator, out, "scale");
    push_tagged_inline::<RotateSchema>(generator, out, "rotate");
    push_tagged_inline::<AlignSchema>(generator, out, "align");
    push_tagged_inline::<CircleHoleSchema>(generator, out, "circle_hole");
    push_tagged_inline::<SubdivideSchema>(generator, out, "subdivide");
    push_tagged_inline::<DeleteFacesSchema>(generator, out, "delete_faces");
    push_tagged_inline::<DissolveEdgesSchema>(generator, out, "dissolve_edges");
    push_tagged_inline::<MergeByDistanceSchema>(generator, out, "merge_by_distance");
    push_tagged_inline::<HalveSchema>(generator, out, "halve");
}
