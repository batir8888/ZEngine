//! Declarative JSON recipe format and executor for reproducible, parametric AI-agent modeling.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::boolean::BoolOp;
use crate::document::{ModelDocument, ModelMaterial, Modifier, PartRole};
use crate::ops::{Axis, ExtrudeAlongOpts, ExtrudeOpts, TransformOpts};
use crate::primitives::{CapMode, PrimitiveSpec};
use crate::quad_remesh::QuadRemeshOpts;
use crate::remesh::VoxelRemeshOpts;
use crate::rig::{AutoSkinOpts, RigTemplate};
use crate::sculpt::{SculptOp, ShrinkwrapOpts};
use crate::select::{EdgeQuery, FaceQuery, VertQuery};
use crate::uv::UnwrapMethod;
use crate::{ModelError, Result};

mod codec;
mod exec;
mod schema_codec;

/// A reproducible multi-step modeling recipe.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Recipe {
    /// Omit for legacy recipes. Set to 1 to pin the current recipe grammar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default = "default_model_name")]
    pub name: String,
    #[serde(default = "default_auto_smooth")]
    pub auto_smooth_deg: f32,
    #[serde(default)]
    pub materials: Vec<ModelMaterial>,
    pub steps: Vec<RecipeStep>,
}

fn default_model_name() -> String {
    "Model".to_owned()
}
fn default_auto_smooth() -> f32 {
    60.0
}

#[derive(Clone, Debug)]
pub enum RecipeStep {
    Parameters(crate::assembly::Parameters),
    Define(crate::assembly::Define),
    Instance(crate::assembly::Instance),
    Mount(crate::assembly::Mount),
    Mate(crate::assembly::Mate),
    Unmate {
        name: String,
    },
    Detach {
        part: String,
    },
    Repair(Box<crate::repair::Repair>),
    PoseCorrective(Box<crate::motion::PoseCorrective>),
    Decal(Box<crate::paint::Decal>),
    BooleanStack(crate::hardware::Stack),
    EditStack(crate::hardware::EditStack),
    Hardware(crate::hardware::Hardware),
    Sketch(Box<crate::sketch::Sketch>),
    AdjustSketch(crate::sketch::Edit),
    ProfileBevel {
        part: String,
        edges: EdgeQuery,
        width: f32,
        samples: Vec<[f32; 2]>,
        tag_faces: Option<String>,
    },
    Fiber(crate::fiber::Fibers),
    Style {
        material: u16,
        style: Option<zengine_assets::ArtStyle>,
    },
    Dynamics(crate::dynamics::Setup),
    EditGroom(crate::groom::Edit),
    Anatomy(Box<crate::anatomy::Base>),
    AdjustAnatomy(Box<crate::anatomy::Edit>),
    FeatureLoops(Box<crate::retopo::Loops>),
    Stitch(Box<crate::retopo::Stitch>),
    PoseLods(Box<crate::lod::Family>),
    CharacterAtlas(Box<crate::atlas::Atlas>),
    BakeMaterial(Box<crate::bake::Transfer>),
    PbrPaint(Box<crate::paint::PbrPaint>),
    CurvatureMask {
        part: String,
        tag: String,
        range: [f32; 2],
    },
    Pattern(Box<crate::garment::Pattern>),
    AlterPattern(Box<crate::garment::Alter>),
    Trim(Box<crate::trim::Trim>),
    LandmarkRig(Box<crate::motion::LandmarkRig>),
    TwistWeights(Box<crate::motion::TwistWeights>),
    RigControls(Box<crate::motion::Rig>),
    Corrective(crate::motion::Corrective),
    MotionClip(Box<crate::motion::Clip>),
    ContourDrag(Box<crate::contour::Drag>),
    FitLandmarks(Box<crate::contour::Fit>),
    ApplyFit(Box<crate::reference_fit::Fitted>),
    Symmetrize(Box<crate::symmetry::Symmetrize>),
    KnifeProject(Box<crate::topology::KnifeProject>),
    GridFill(Box<crate::topology::GridFill>),
    Slide(Box<crate::topology::Slide>),
    Lattice(Box<crate::deform::Lattice>),
    MeshDeform(Box<crate::deform::MeshDeform>),
    Loft(Box<crate::loft::Loft>),
    Curve(Box<crate::curve::Create>),
    CurveEdit(Box<crate::curve::Edit>),
    CurveToMesh(Box<crate::curve::ToMesh>),
    ScreenEdit(crate::screen::Edit),
    ProjectPaint {
        part: String,
        frame: crate::screen::Frame,
        paint: Box<crate::paint::Paint>,
    },
    Groom(crate::groom::Groom),
    PathArray(crate::groom::PathArray),
    Patch(crate::surface_tools::Patch),
    Lathe(crate::surface_tools::Lathe),
    Separate(crate::drape::Contacts),
    Drape(crate::drape::Drape),
    BoneChain(crate::rig_tools::Chain),
    SmoothWeights {
        part: String,
        iterations: u32,
        factor: f32,
        pins: Vec<String>,
    },
    TransferSkin {
        part: String,
        source: String,
        morphs: bool,
        max_distance: Option<f32>,
    },
    NewPart {
        name: String,
        primitive: PrimitiveSpec,
        role: PartRole,
        parent: Option<String>,
        position: [f32; 3],
        rotation_deg: [f32; 3],
        scale: [f32; 3],
    },
    TagFaces {
        part: Option<String>,
        tag: String,
        query: FaceQuery,
    },
    TagEdges {
        part: Option<String>,
        tag: String,
        query: EdgeQuery,
    },
    TagVerts {
        part: Option<String>,
        tag: String,
        query: VertQuery,
    },
    Extrude {
        part: Option<String>,
        faces: FaceQuery,
        opts: ExtrudeOpts,
        tag_top: Option<String>,
        tag_sides: Option<String>,
    },
    ExtrudeAlong {
        part: Option<String>,
        faces: FaceQuery,
        points: Vec<[f32; 3]>,
        opts: ExtrudeAlongOpts,
        tag_top: Option<String>,
        tag_sides: Option<String>,
    },
    Inset {
        part: Option<String>,
        faces: FaceQuery,
        thickness: f32,
        depth: f32,
        individual: bool,
        tag_inner: Option<String>,
        tag_rim: Option<String>,
    },
    Bevel {
        part: Option<String>,
        edges: EdgeQuery,
        width: f32,
        segments: u32,
        profile: f32,
        tag_faces: Option<String>,
    },
    LoopCut {
        part: Option<String>,
        edge: EdgeQuery,
        cuts: u32,
        factor: f32,
        tag_edges: Option<String>,
    },
    Slice {
        part: Option<String>,
        origin: [f32; 3],
        normal: [f32; 3],
        fill: bool,
        clear_inner: bool,
        clear_outer: bool,
    },
    BridgeFaces {
        part: Option<String>,
        faces_a: FaceQuery,
        faces_b: FaceQuery,
        segments: u32,
        tag_faces: Option<String>,
    },
    CapHole {
        part: Option<String>,
        near: [f32; 3],
        mode: CapMode,
    },
    Spin {
        part: Option<String>,
        axis: Axis,
        pivot: [f32; 3],
        angle_deg: f32,
        steps: u32,
    },
    Move {
        part: Option<String>,
        verts: VertQuery,
        offset: [f32; 3],
        opts: TransformOpts,
    },
    Scale {
        part: Option<String>,
        verts: VertQuery,
        factor: [f32; 3],
        opts: TransformOpts,
    },
    Rotate {
        part: Option<String>,
        verts: VertQuery,
        axis: [f32; 3],
        angle_deg: f32,
        opts: TransformOpts,
    },
    Align {
        part: Option<String>,
        verts: VertQuery,
        x: Option<f32>,
        y: Option<f32>,
        z: Option<f32>,
    },
    CircleHole {
        part: Option<String>,
        near: [f32; 3],
        radius: Option<f32>,
        flatten: bool,
    },
    Subdivide {
        part: Option<String>,
        faces: FaceQuery,
        cuts: u32,
    },
    DeleteFaces {
        part: Option<String>,
        faces: FaceQuery,
    },
    DissolveEdges {
        part: Option<String>,
        edges: EdgeQuery,
    },
    MergeByDistance {
        part: Option<String>,
        dist: f32,
    },
    Halve {
        part: Option<String>,
        axis: Axis,
        keep_positive: bool,
    },
    SetCrease {
        part: Option<String>,
        edges: EdgeQuery,
        crease: f32,
    },
    SetSharp {
        part: Option<String>,
        edges: EdgeQuery,
        sharp: bool,
    },
    SetSeam {
        part: Option<String>,
        edges: EdgeQuery,
        seam: bool,
    },
    SetMaterial {
        part: Option<String>,
        faces: FaceQuery,
        material: u16,
    },
    SetSmooth {
        part: Option<String>,
        faces: FaceQuery,
        smooth: bool,
    },
    RecalcNormals {
        part: Option<String>,
    },
    AddModifier {
        part: Option<String>,
        modifier: Modifier,
    },
    ApplyModifiers {
        part: Option<String>,
    },
    Sculpt {
        part: Option<String>,
        sculpt: SculptOp,
    },
    Multires {
        part: Option<String>,
        edit: crate::multires::Edit,
    },
    Displace {
        part: Option<String>,
        material: u16,
        strength: f32,
        midlevel: f32,
        level: Option<usize>,
    },
    Paint {
        part: Option<String>,
        paint: crate::paint::Paint,
    },
    MaterialLayer(crate::material_stack::MaterialLayerOp),
    PaintPath(Box<crate::paint_path::PaintPathOp>),
    PackAsset(crate::pack::PackOpts),
    Field(Box<crate::fields::FieldStep>),
    GeoGraph(Box<crate::geo_graph::GeoGraph>),
    Scatter(Box<crate::scatter::ScatterOpts>),
    Panelize(Box<crate::panelize::PanelizeOpts>),
    Architecture(Box<crate::arch::ArchOpts>),
    Foliage(Box<crate::foliage::FoliageOpts>),
    RouteCable(Box<crate::routing::RoutingOpts>),
    Damage(Box<crate::damage::DamageOpts>),
    ProcTexture(Box<crate::proc_tex::ProcTexOpts>),
    SmartMaterial(Box<crate::smart_material::SmartMaterialOpts>),
    ProjectTexture(Box<crate::projection::ProjectionOpts>),
    TrimStrip(Box<crate::trim_sheet::TrimStripOpts>),
    UvOp(Box<crate::uv_ops::UvOpStep>),
    PhotoToNormal(Box<crate::photo_normal::PhotoNormalOpts>),
    BuildBrush(Box<crate::brush_builder::BrushBuilderSpec>),
    Optimize(crate::optimize::OptimizeOpts),
    AddSocket(crate::sockets::GameSocket),
    SetPivot(crate::sockets::PivotOpts),
    BakeImpostor(crate::impostor::ImpostorOpts),
    Shrinkwrap {
        part: Option<String>,
        target_part: String,
        opts: ShrinkwrapOpts,
    },
    UvUnwrap {
        part: Option<String>,
        method: UnwrapMethod,
        margin_px: u32,
        atlas_size: u32,
    },
    GenerateLods {
        part: Option<String>,
        ratios: Vec<f32>,
    },
    VoxelRemesh {
        part: Option<String>,
        merge_parts: Vec<String>,
        opts: VoxelRemeshOpts,
    },
    QuadRemesh {
        part: Option<String>,
        opts: QuadRemeshOpts,
    },
    Boolean {
        part: Option<String>,
        cutter_part: String,
        mode: BoolOp,
        quadrangulate: bool,
        remove_cutter: bool,
    },
    RigFromTemplate {
        template: RigTemplate,
    },
    AutoSkin {
        part: Option<String>,
        opts: AutoSkinOpts,
    },
}

impl Serialize for RecipeStep {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let val = codec::serialize_step(self).map_err(serde::ser::Error::custom)?;
        val.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RecipeStep {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        codec::deserialize_step(map).map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for RecipeStep {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("RecipeStep")
    }

    fn schema_id() -> Cow<'static, str> {
        Cow::Borrowed(concat!(module_path!(), "::RecipeStep"))
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schema_codec::recipe_step_schema(generator)
    }
}

mod defaults {
    use crate::ops::Axis;

    pub(crate) fn default_margin_px() -> u32 {
        4
    }
    pub(crate) fn default_atlas_size() -> u32 {
        1024
    }
    pub(crate) fn default_one3() -> [f32; 3] {
        [1.0, 1.0, 1.0]
    }
    pub(crate) fn default_one_u32() -> u32 {
        1
    }
    pub(crate) fn default_two_u32() -> u32 {
        2
    }
    pub(crate) fn default_16() -> u32 {
        16
    }
    pub(crate) fn default_half() -> f32 {
        0.5
    }
    pub(crate) fn default_360() -> f32 {
        360.0
    }
    pub(crate) fn default_true() -> bool {
        true
    }
    pub(crate) fn default_axis_x() -> Axis {
        Axis::X
    }
    pub(crate) fn default_axis_y() -> Axis {
        Axis::Y
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StepReport {
    pub index: usize,
    pub op: String,
    pub details: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updated_parts: Vec<String>,
}

/// Initialize an interactive authoring session with replayable source steps.
pub fn start(name: &str, initial: Option<(&str, PrimitiveSpec)>) -> Result<ModelDocument> {
    let steps = initial
        .into_iter()
        .map(|(part, primitive)| RecipeStep::NewPart {
            name: part.to_owned(),
            primitive,
            role: PartRole::default(),
            parent: None,
            position: [0.; 3],
            rotation_deg: [0.; 3],
            scale: [1.; 3],
        })
        .collect();
    execute_recipe(&Recipe {
        schema_version: Some(crate::schema::VERSION),
        name: name.into(),
        auto_smooth_deg: default_auto_smooth(),
        steps,
        ..Default::default()
    })
    .map(|(doc, _)| doc)
}

/// Executes a full `Recipe` from scratch into a `ModelDocument`.
pub fn execute_recipe(recipe: &Recipe) -> Result<(ModelDocument, Vec<StepReport>)> {
    execute_with_history(recipe, false)
}

/// Optionally track each recipe step as one branchable revision.
pub fn execute_with_history(recipe: &Recipe, history: bool) -> Result<(ModelDocument, Vec<StepReport>)> {
    if recipe.schema_version.is_some_and(|v| v != crate::schema::VERSION) {
        return Err(ModelError::invalid(format!(
            "unsupported recipe schema version, expected {}",
            crate::schema::VERSION
        )));
    }
    let mut doc = ModelDocument::new(&recipe.name);
    doc.auto_smooth_deg = recipe.auto_smooth_deg;
    if !recipe.materials.is_empty() {
        doc.materials = recipe.materials.clone();
    }
    doc.recipe = Some(Recipe {
        schema_version: recipe.schema_version,
        name: recipe.name.clone(),
        auto_smooth_deg: recipe.auto_smooth_deg,
        materials: recipe.materials.clone(),
        steps: Vec::with_capacity(recipe.steps.len()),
    });
    if history {
        doc.checkpoint("start")?;
    }
    let mut reports = Vec::with_capacity(recipe.steps.len());
    for (idx, step) in recipe.steps.iter().enumerate() {
        let rep = execute_step(&mut doc, idx, step)
            .map_err(|e| ModelError::new(e.code, format!("recipe step {idx}: {}", e.message)))?;
        doc.recipe.as_mut().unwrap().steps.push(step.clone());
        doc.record_edit(&rep.op, std::slice::from_ref(step))?;
        reports.push(rep);
    }
    Ok((doc, reports))
}

pub fn execute_step(doc: &mut ModelDocument, index: usize, step: &RecipeStep) -> Result<StepReport> {
    crate::assembly::execute(doc, index, step)
}

pub(crate) fn execute_single(doc: &mut ModelDocument, index: usize, step: &RecipeStep) -> Result<StepReport> {
    exec::execute_single(doc, index, step)
}
