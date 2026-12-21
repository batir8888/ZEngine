//! Declarative JSON recipe format and executor for reproducible, parametric AI-agent modeling.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use zengine_math::Vec3;

use crate::bmesh::{EdgeId, FaceId, VertId};
use crate::bmesh_bvh::TriBvh;
use crate::boolean::{self, BoolOp};
use crate::document::{ModelDocument, ModelMaterial, ModelPart, Modifier, PartRole};
use crate::lod;
use crate::modifiers;
use crate::ops::{self, Axis, ExtrudeAlongOpts, ExtrudeOpts, TransformOpts};
use crate::primitives::{CapMode, PrimitiveSpec, build_primitive};
use crate::quad_remesh::{self, QuadRemeshOpts};
use crate::remesh::{self, VoxelRemeshOpts};
use crate::rig::{self, AutoSkinOpts, RigTemplate};
use crate::sculpt::{self, SculptOp, ShrinkwrapOpts};
use crate::select::{self, EdgeQuery, FaceQuery, VertQuery};
use crate::uv::{self, UnwrapMethod};
use crate::{ModelError, Result};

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

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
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
        #[serde(default)]
        edges: EdgeQuery,
        width: f32,
        samples: Vec<[f32; 2]>,
        #[serde(default)]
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
        #[serde(default)]
        pins: Vec<String>,
    },
    TransferSkin {
        part: String,
        source: String,
        #[serde(default)]
        morphs: bool,
        #[serde(default)]
        max_distance: Option<f32>,
    },
    NewPart {
        name: String,
        primitive: PrimitiveSpec,
        #[serde(default)]
        role: PartRole,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        position: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default = "default_one3")]
        scale: [f32; 3],
    },
    TagFaces {
        #[serde(default)]
        part: Option<String>,
        tag: String,
        query: FaceQuery,
    },
    TagEdges {
        #[serde(default)]
        part: Option<String>,
        tag: String,
        query: EdgeQuery,
    },
    TagVerts {
        #[serde(default)]
        part: Option<String>,
        tag: String,
        query: VertQuery,
    },
    Extrude {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
        #[serde(flatten)]
        opts: ExtrudeOpts,
        #[serde(default)]
        tag_top: Option<String>,
        #[serde(default)]
        tag_sides: Option<String>,
    },
    ExtrudeAlong {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
        points: Vec<[f32; 3]>,
        #[serde(flatten)]
        opts: ExtrudeAlongOpts,
        #[serde(default)]
        tag_top: Option<String>,
        #[serde(default)]
        tag_sides: Option<String>,
    },
    Inset {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
        thickness: f32,
        #[serde(default)]
        depth: f32,
        #[serde(default)]
        individual: bool,
        #[serde(default)]
        tag_inner: Option<String>,
        #[serde(default)]
        tag_rim: Option<String>,
    },
    Bevel {
        #[serde(default)]
        part: Option<String>,
        edges: EdgeQuery,
        width: f32,
        #[serde(default = "default_two_u32")]
        segments: u32,
        #[serde(default = "default_half")]
        profile: f32,
        #[serde(default)]
        tag_faces: Option<String>,
    },
    LoopCut {
        #[serde(default)]
        part: Option<String>,
        edge: EdgeQuery,
        #[serde(default = "default_one_u32")]
        cuts: u32,
        #[serde(default = "default_half")]
        factor: f32,
        #[serde(default)]
        tag_edges: Option<String>,
    },
    Slice {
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
    },
    BridgeFaces {
        #[serde(default)]
        part: Option<String>,
        faces_a: FaceQuery,
        faces_b: FaceQuery,
        #[serde(default = "default_one_u32")]
        segments: u32,
        #[serde(default)]
        tag_faces: Option<String>,
    },
    CapHole {
        #[serde(default)]
        part: Option<String>,
        near: [f32; 3],
        #[serde(default)]
        mode: CapMode,
    },
    Spin {
        #[serde(default)]
        part: Option<String>,
        #[serde(default = "default_axis_y")]
        axis: Axis,
        #[serde(default)]
        pivot: [f32; 3],
        #[serde(default = "default_360")]
        angle_deg: f32,
        #[serde(default = "default_16")]
        steps: u32,
    },
    Move {
        #[serde(default)]
        part: Option<String>,
        verts: VertQuery,
        offset: [f32; 3],
        #[serde(flatten)]
        opts: TransformOpts,
    },
    Scale {
        #[serde(default)]
        part: Option<String>,
        verts: VertQuery,
        factor: [f32; 3],
        #[serde(flatten)]
        opts: TransformOpts,
    },
    Rotate {
        #[serde(default)]
        part: Option<String>,
        verts: VertQuery,
        axis: [f32; 3],
        angle_deg: f32,
        #[serde(flatten)]
        opts: TransformOpts,
    },
    Align {
        #[serde(default)]
        part: Option<String>,
        verts: VertQuery,
        #[serde(default)]
        x: Option<f32>,
        #[serde(default)]
        y: Option<f32>,
        #[serde(default)]
        z: Option<f32>,
    },
    CircleHole {
        #[serde(default)]
        part: Option<String>,
        near: [f32; 3],
        #[serde(default)]
        radius: Option<f32>,
        #[serde(default = "default_true")]
        flatten: bool,
    },
    Subdivide {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
        #[serde(default = "default_one_u32")]
        cuts: u32,
    },
    DeleteFaces {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
    },
    DissolveEdges {
        #[serde(default)]
        part: Option<String>,
        edges: EdgeQuery,
    },
    MergeByDistance {
        #[serde(default)]
        part: Option<String>,
        dist: f32,
    },
    Halve {
        #[serde(default)]
        part: Option<String>,
        #[serde(default = "default_axis_x")]
        axis: Axis,
        #[serde(default = "default_true")]
        keep_positive: bool,
    },
    SetCrease {
        #[serde(default)]
        part: Option<String>,
        edges: EdgeQuery,
        crease: f32,
    },
    SetSharp {
        #[serde(default)]
        part: Option<String>,
        edges: EdgeQuery,
        sharp: bool,
    },
    SetSeam {
        #[serde(default)]
        part: Option<String>,
        edges: EdgeQuery,
        seam: bool,
    },
    SetMaterial {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
        material: u16,
    },
    SetSmooth {
        #[serde(default)]
        part: Option<String>,
        faces: FaceQuery,
        smooth: bool,
    },
    RecalcNormals {
        #[serde(default)]
        part: Option<String>,
    },
    AddModifier {
        #[serde(default)]
        part: Option<String>,
        modifier: Modifier,
    },
    ApplyModifiers {
        #[serde(default)]
        part: Option<String>,
    },
    Sculpt {
        #[serde(default)]
        part: Option<String>,
        #[serde(flatten)]
        sculpt: SculptOp,
    },
    Multires {
        #[serde(default)]
        part: Option<String>,
        #[serde(flatten)]
        edit: crate::multires::Edit,
    },
    Displace {
        #[serde(default)]
        part: Option<String>,
        #[serde(default)]
        material: u16,
        strength: f32,
        #[serde(default = "default_half")]
        midlevel: f32,
        #[serde(default)]
        level: Option<usize>,
    },
    Paint {
        #[serde(default)]
        part: Option<String>,
        #[serde(flatten)]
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
        #[serde(default)]
        part: Option<String>,
        target_part: String,
        #[serde(flatten)]
        opts: ShrinkwrapOpts,
    },
    UvUnwrap {
        #[serde(default)]
        part: Option<String>,
        #[serde(default)]
        method: UnwrapMethod,
        #[serde(default = "default_margin_px")]
        margin_px: u32,
        #[serde(default = "default_atlas_size")]
        atlas_size: u32,
    },
    GenerateLods {
        #[serde(default)]
        part: Option<String>,
        ratios: Vec<f32>,
    },
    VoxelRemesh {
        #[serde(default)]
        part: Option<String>,
        #[serde(default)]
        merge_parts: Vec<String>,
        #[serde(flatten)]
        opts: VoxelRemeshOpts,
    },
    QuadRemesh {
        #[serde(default)]
        part: Option<String>,
        #[serde(flatten)]
        opts: QuadRemeshOpts,
    },
    Boolean {
        #[serde(default)]
        part: Option<String>,
        cutter_part: String,
        mode: BoolOp,
        #[serde(default = "default_true")]
        quadrangulate: bool,
        #[serde(default)]
        remove_cutter: bool,
    },
    RigFromTemplate {
        #[serde(flatten)]
        template: RigTemplate,
    },
    AutoSkin {
        #[serde(default)]
        part: Option<String>,
        #[serde(flatten)]
        opts: AutoSkinOpts,
    },
}

fn default_margin_px() -> u32 {
    4
}
fn default_atlas_size() -> u32 {
    1024
}

fn default_one3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_one_u32() -> u32 {
    1
}
fn default_two_u32() -> u32 {
    2
}
fn default_16() -> u32 {
    16
}
fn default_half() -> f32 {
    0.5
}
fn default_360() -> f32 {
    360.0
}
fn default_true() -> bool {
    true
}
fn default_axis_x() -> Axis {
    Axis::X
}
fn default_axis_y() -> Axis {
    Axis::Y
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
    // A detail index is meaningful only on the original cage topology.
    match step {
        RecipeStep::Extrude { part, .. }
        | RecipeStep::ExtrudeAlong { part, .. }
        | RecipeStep::Inset { part, .. }
        | RecipeStep::Bevel { part, .. }
        | RecipeStep::LoopCut { part, .. }
        | RecipeStep::Slice { part, .. }
        | RecipeStep::BridgeFaces { part, .. }
        | RecipeStep::CapHole { part, .. }
        | RecipeStep::Spin { part, .. }
        | RecipeStep::Subdivide { part, .. }
        | RecipeStep::DeleteFaces { part, .. }
        | RecipeStep::DissolveEdges { part, .. }
        | RecipeStep::MergeByDistance { part, .. }
        | RecipeStep::Halve { part, .. }
        | RecipeStep::RecalcNormals { part }
            if crate::multires::stack(doc.part_or_default(part.as_deref())?).is_some() =>
        {
            return Err(ModelError::topology("apply multires before changing cage topology"));
        }
        RecipeStep::AddModifier { modifier: Modifier::Multires { .. }, .. } => {
            return Err(ModelError::invalid("use the multires operation to allocate detail levels"));
        }
        _ => {}
    }
    let mut details = BTreeMap::new();
    let op_name = match step {
        RecipeStep::Parameters(_)
        | RecipeStep::Define(_)
        | RecipeStep::Instance(_)
        | RecipeStep::Mount(_)
        | RecipeStep::Mate(_)
        | RecipeStep::Unmate { .. }
        | RecipeStep::Detach { .. } => crate::assembly::change(doc, step)?,
        RecipeStep::Repair(op) => {
            details.insert("repaired".into(), op.apply(doc)?);
            "repair"
        }
        RecipeStep::PoseCorrective(op) => {
            details.insert("verts".into(), op.build(doc)?);
            "pose_corrective"
        }
        RecipeStep::Decal(op) => {
            let rep = op.apply(doc)?;
            details.insert("texture".into(), rep.texture);
            details.insert("painted_texels".into(), rep.painted_texels);
            details.insert("material".into(), rep.material);
            "decal"
        }
        RecipeStep::BooleanStack(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "boolean_stack"
        }
        RecipeStep::EditStack(op) => {
            details.insert("faces".into(), op.apply(doc)?);
            "edit_stack"
        }
        RecipeStep::Hardware(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "hardware"
        }
        RecipeStep::Sketch(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "sketch"
        }
        RecipeStep::AdjustSketch(op) => {
            details.insert("faces".into(), op.apply(doc)?);
            "adjust_sketch"
        }
        RecipeStep::ProfileBevel { part, edges, width, samples, tag_faces } => {
            let p = doc.part_or_default_mut(Some(part))?;
            if crate::multires::stack(p).is_some() {
                return Err(ModelError::topology("apply multires before changing cage topology"));
            }
            let es = select::select_edges(&p.mesh, edges)?;
            let mut mesh = p.mesh.clone();
            let bevel = ops::profile_bevel(&mut mesh, &es, *width, samples)?;
            if let Some(tag) = tag_faces {
                mesh.tag_faces(tag, &bevel.bevel_faces);
            }
            details.insert("bevel_faces".into(), bevel.bevel_faces.len());
            p.mesh = mesh;
            "profile_bevel"
        }
        RecipeStep::Fiber(op) => {
            details.insert("faces".into(), op.apply(doc)?);
            "fiber"
        }
        RecipeStep::Style { material, style } => {
            if style.is_some_and(|s| !s.valid()) {
                return Err(ModelError::invalid("invalid art style"));
            }
            let m =
                doc.materials.get_mut(*material as usize).ok_or_else(|| ModelError::not_found("missing material"))?;
            m.style = *style;
            details.insert("material".into(), *material as usize);
            "style"
        }
        RecipeStep::Dynamics(setup) => {
            details.insert("layers".into(), crate::dynamics::configure(doc, setup)?);
            "dynamics"
        }
        RecipeStep::EditGroom(edit) => {
            details.insert("faces".into(), edit.apply(doc)?);
            "edit_groom"
        }
        RecipeStep::Anatomy(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "anatomy"
        }
        RecipeStep::AdjustAnatomy(op) => {
            details.insert("faces".into(), op.apply(doc)?);
            "adjust_anatomy"
        }
        RecipeStep::FeatureLoops(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "feature_loops"
        }
        RecipeStep::Stitch(op) => {
            details.insert("welded".into(), op.build(doc)?);
            "stitch"
        }
        RecipeStep::PoseLods(op) => {
            let levels = op.generate(doc)?;
            details.insert("lods".into(), levels.len());
            for l in levels {
                details.insert(format!("{}_triangles", l.part), l.triangles);
                for (name, d) in l.poses {
                    details.insert(format!("{}_{name}_max_um", l.part), (d.maximum * 1e6).round() as usize);
                    details.insert(format!("{}_{name}_mean_um", l.part), (d.mean * 1e6).round() as usize);
                }
            }
            "pose_lods"
        }
        RecipeStep::CharacterAtlas(op) => {
            details = op.apply(doc)?;
            "character_atlas"
        }
        RecipeStep::BakeMaterial(op) => {
            details = op.apply(doc)?;
            "bake_material"
        }
        RecipeStep::PbrPaint(op) => {
            details = op.apply(doc)?;
            "pbr_paint"
        }
        RecipeStep::CurvatureMask { part, tag, range } => {
            let mesh = &mut doc.part_or_default_mut(Some(part))?.mesh;
            details.insert("selected".into(), crate::detail::mask(mesh, tag, *range)?);
            "curvature_mask"
        }
        RecipeStep::Pattern(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "pattern"
        }
        RecipeStep::AlterPattern(op) => {
            details.insert("rebuilt".into(), op.apply(doc)?);
            "alter_pattern"
        }
        RecipeStep::Trim(op) => {
            details = op.build(doc)?;
            "trim"
        }
        RecipeStep::LandmarkRig(rig) => {
            details.insert("bones".into(), rig.build(doc)?);
            "landmark_rig"
        }
        RecipeStep::RigControls(rig) => {
            crate::motion::configure(doc, rig)?;
            "rig_controls"
        }
        RecipeStep::TwistWeights(twist) => {
            details.insert("vertices".into(), twist.build(doc)?);
            "twist_weights"
        }
        RecipeStep::Corrective(corrective) => {
            let rig = crate::motion::Rig { corrections: vec![corrective.clone()], ..Default::default() };
            crate::motion::configure(doc, &rig)?;
            "corrective"
        }
        RecipeStep::MotionClip(clip) => {
            clip.validate(doc)?;
            details.insert("keys".into(), clip.keys.len());
            doc.motion.clips.insert(clip.name.clone(), *clip.clone());
            "motion_clip"
        }
        RecipeStep::ContourDrag(op) => {
            details.insert("moved".into(), op.apply(doc)?);
            "contour_drag"
        }
        RecipeStep::ApplyFit(op) => {
            details.insert("moved".into(), op.apply(doc)?);
            "apply_fit"
        }
        RecipeStep::Symmetrize(op) => {
            details.insert("changed".into(), op.apply(doc)?);
            "symmetrize"
        }
        RecipeStep::KnifeProject(op) => {
            let (cut_edges, inside_faces) = op.apply(doc)?;
            details.insert("cut_edges".into(), cut_edges);
            details.insert("inside_faces".into(), inside_faces);
            "knife_project"
        }
        RecipeStep::GridFill(op) => {
            details.insert("quads".into(), op.apply(doc)?);
            "grid_fill"
        }
        RecipeStep::Slide(op) => {
            details.insert("moved".into(), op.apply(doc)?);
            "slide"
        }
        RecipeStep::Lattice(op) => {
            details.insert("moved".into(), op.apply(doc)?);
            "lattice"
        }
        RecipeStep::MeshDeform(op) => {
            details.insert("moved".into(), op.apply(doc)?);
            "mesh_deform"
        }
        RecipeStep::Loft(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "loft"
        }
        RecipeStep::Curve(op) => {
            details.insert("points".into(), op.apply(doc)?);
            "curve"
        }
        RecipeStep::CurveEdit(op) => {
            details.insert("changed".into(), op.apply(doc)?);
            "curve_edit"
        }
        RecipeStep::CurveToMesh(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "curve_to_mesh"
        }
        RecipeStep::FitLandmarks(op) => {
            details.insert("moved".into(), op.apply(doc)?);
            "fit_landmarks"
        }
        RecipeStep::ScreenEdit(edit) => {
            details.insert("selected".into(), edit.apply(doc)?);
            "screen_edit"
        }
        RecipeStep::ProjectPaint { part, frame, paint } => {
            let rep = crate::paint::project(doc, part, paint, frame)?;
            details.insert("painted_texels".into(), rep.painted_texels);
            details.insert("texture".into(), rep.texture);
            details.insert("material".into(), rep.material);
            details.insert("dirty_x".into(), rep.dirty_rect[0] as usize);
            details.insert("dirty_y".into(), rep.dirty_rect[1] as usize);
            details.insert("dirty_w".into(), rep.dirty_rect[2] as usize);
            details.insert("dirty_h".into(), rep.dirty_rect[3] as usize);
            "project_paint"
        }
        RecipeStep::Groom(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "groom"
        }
        RecipeStep::PathArray(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "path_array"
        }
        RecipeStep::Patch(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "patch"
        }
        RecipeStep::Lathe(op) => {
            details.insert("faces".into(), op.build(doc)?);
            "lathe"
        }
        RecipeStep::Separate(op) => {
            details = op.solve(doc, None)?;
            "separate"
        }
        RecipeStep::Drape(op) => {
            details = op.contacts.solve(doc, Some(op))?;
            "drape"
        }
        RecipeStep::BoneChain(op) => {
            details.insert("bones".into(), op.apply(doc)?);
            "bone_chain"
        }
        RecipeStep::SmoothWeights { part, iterations, factor, pins } => {
            details.insert("vertices".into(), crate::rig_tools::smooth(doc, part, *iterations, *factor, pins)?);
            "smooth_weights"
        }
        RecipeStep::TransferSkin { source, part, morphs, max_distance } => {
            details
                .insert("vertices".into(), crate::surface_tools::transfer(doc, source, part, *morphs, *max_distance)?);
            "transfer_skin"
        }
        RecipeStep::NewPart { name, primitive, role, parent, position, rotation_deg, scale } => {
            let mesh = build_primitive(primitive)?;
            details.insert("verts".into(), mesh.vert_count());
            details.insert("faces".into(), mesh.face_count());
            let mut part = ModelPart::new(name.clone(), mesh);
            part.role = *role;
            part.parent = parent.clone();
            part.position = Vec3::new(position[0], position[1], position[2]);
            part.rotation_deg = Vec3::new(rotation_deg[0], rotation_deg[1], rotation_deg[2]);
            part.scale = Vec3::new(scale[0], scale[1], scale[2]);
            doc.parts.push(part);
            "new_part"
        }
        RecipeStep::TagFaces { part, tag, query } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, query)?;
            p.mesh.tag_faces(tag, &fs);
            details.insert("tagged".into(), fs.len());
            "tag_faces"
        }
        RecipeStep::TagEdges { part, tag, query } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, query)?;
            p.mesh.tag_edges(tag, &es);
            details.insert("tagged".into(), es.len());
            "tag_edges"
        }
        RecipeStep::TagVerts { part, tag, query } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let vs = select::select_verts(&p.mesh, query)?;
            p.mesh.tag_verts(tag, &vs);
            details.insert("tagged".into(), vs.len());
            "tag_verts"
        }
        RecipeStep::Extrude { part, faces, opts, tag_top, tag_sides } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, faces)?;
            let res = ops::extrude_faces(&mut p.mesh, &fs, opts)?;
            if let Some(t) = tag_top {
                p.mesh.tag_faces(t, &res.top);
            }
            if let Some(t) = tag_sides {
                p.mesh.tag_faces(t, &res.sides);
            }
            details.insert("top".into(), res.top.len());
            details.insert("sides".into(), res.sides.len());
            "extrude"
        }
        RecipeStep::ExtrudeAlong { part, faces, points, opts, tag_top, tag_sides } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, faces)?;
            let pts: Vec<Vec3> = points.iter().map(|q| Vec3::new(q[0], q[1], q[2])).collect();
            let res = ops::extrude_along(&mut p.mesh, &fs, &pts, opts)?;
            if let Some(t) = tag_top {
                p.mesh.tag_faces(t, &res.top);
            }
            if let Some(t) = tag_sides {
                p.mesh.tag_faces(t, &res.sides);
            }
            details.insert("top".into(), res.top.len());
            details.insert("sides".into(), res.sides.len());
            "extrude_along"
        }
        RecipeStep::Inset { part, faces, thickness, depth, individual, tag_inner, tag_rim } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, faces)?;
            let res = ops::inset_faces(&mut p.mesh, &fs, *thickness, *depth, *individual)?;
            if let Some(t) = tag_inner {
                p.mesh.tag_faces(t, &res.inner);
            }
            if let Some(t) = tag_rim {
                p.mesh.tag_faces(t, &res.rim);
            }
            details.insert("inner".into(), res.inner.len());
            details.insert("rim".into(), res.rim.len());
            "inset"
        }
        RecipeStep::Bevel { part, edges, width, segments, profile, tag_faces } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, edges)?;
            let res = ops::bevel_edges(&mut p.mesh, &es, *width, *segments, *profile)?;
            if let Some(t) = tag_faces {
                p.mesh.tag_faces(t, &res.bevel_faces);
            }
            details.insert("bevel_faces".into(), res.bevel_faces.len());
            "bevel"
        }
        RecipeStep::LoopCut { part, edge, cuts, factor, tag_edges } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, edge)?;
            let Some(&first) = es.first() else {
                return Err(ModelError::selection("loop_cut edge query matched 0 edges"));
            };
            let loops = ops::loop_cut(&mut p.mesh, first, *cuts, *factor)?;
            let flat: Vec<EdgeId> = loops.iter().flatten().copied().collect();
            if let Some(t) = tag_edges {
                p.mesh.tag_edges(t, &flat);
            }
            details.insert("loops".into(), loops.len());
            details.insert("edges".into(), flat.len());
            "loop_cut"
        }
        RecipeStep::Slice { part, origin, normal, fill, clear_inner, clear_outer } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let res = ops::slice_plane(
                &mut p.mesh,
                Vec3::new(origin[0], origin[1], origin[2]),
                Vec3::new(normal[0], normal[1], normal[2]),
                *fill,
                *clear_inner,
                *clear_outer,
            )?;
            details.insert("cut_verts".into(), res.cut_verts.len());
            details.insert("cut_edges".into(), res.cut_edges.len());
            "slice"
        }
        RecipeStep::BridgeFaces { part, faces_a, faces_b, segments, tag_faces } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fa = select::select_faces(&p.mesh, faces_a)?;
            let fb = select::select_faces(&p.mesh, faces_b)?;
            let created = ops::bridge_faces(&mut p.mesh, &fa, &fb, *segments)?;
            if let Some(t) = tag_faces {
                p.mesh.tag_faces(t, &created);
            }
            details.insert("faces".into(), created.len());
            "bridge_faces"
        }
        RecipeStep::CapHole { part, near, mode } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let lp = select::hole_near(&p.mesh, Vec3::new(near[0], near[1], near[2]))?;
            let created = ops::cap_loop(&mut p.mesh, &lp, *mode)?;
            details.insert("faces".into(), created.len());
            "cap_hole"
        }
        RecipeStep::Spin { part, axis, pivot, angle_deg, steps } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let created =
                ops::spin(&mut p.mesh, *axis, Vec3::new(pivot[0], pivot[1], pivot[2]), *angle_deg, *steps, 1e-4)?;
            details.insert("faces".into(), created.len());
            "spin"
        }
        RecipeStep::Move { part, verts, offset, opts } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let vs: Vec<VertId> = select::select_verts(&p.mesh, verts)?;
            ops::move_verts(&mut p.mesh, &vs, Vec3::new(offset[0], offset[1], offset[2]), opts);
            details.insert("verts".into(), vs.len());
            "move"
        }
        RecipeStep::Scale { part, verts, factor, opts } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let vs = select::select_verts(&p.mesh, verts)?;
            ops::scale_verts(&mut p.mesh, &vs, Vec3::new(factor[0], factor[1], factor[2]), opts);
            details.insert("verts".into(), vs.len());
            "scale"
        }
        RecipeStep::Rotate { part, verts, axis, angle_deg, opts } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let vs = select::select_verts(&p.mesh, verts)?;
            ops::rotate_verts(&mut p.mesh, &vs, Vec3::new(axis[0], axis[1], axis[2]), *angle_deg, opts);
            details.insert("verts".into(), vs.len());
            "rotate"
        }
        RecipeStep::Align { part, verts, x, y, z } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let vs = select::select_verts(&p.mesh, verts)?;
            ops::align_verts(&mut p.mesh, &vs, *x, *y, *z);
            details.insert("verts".into(), vs.len());
            "align"
        }
        RecipeStep::CircleHole { part, near, radius, flatten } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let lp = select::hole_near(&p.mesh, Vec3::new(near[0], near[1], near[2]))?;
            ops::circle_loop(&mut p.mesh, &lp, *radius, *flatten)?;
            details.insert("verts".into(), lp.len());
            "circle_hole"
        }
        RecipeStep::Subdivide { part, faces, cuts } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, faces)?;
            let nf = ops::subdivide_faces(&mut p.mesh, &fs, *cuts)?;
            details.insert("faces".into(), nf.len());
            "subdivide"
        }
        RecipeStep::DeleteFaces { part, faces } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs: Vec<FaceId> = select::select_faces(&p.mesh, faces)?;
            for &f in &fs {
                p.mesh.remove_face(f);
            }
            p.mesh.cleanup_loose();
            details.insert("deleted".into(), fs.len());
            "delete_faces"
        }
        RecipeStep::DissolveEdges { part, edges } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, edges)?;
            let n = ops::dissolve_edges(&mut p.mesh, &es);
            details.insert("dissolved".into(), n);
            "dissolve_edges"
        }
        RecipeStep::MergeByDistance { part, dist } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let n = ops::merge_by_distance(&mut p.mesh, *dist);
            details.insert("merged".into(), n);
            "merge_by_distance"
        }
        RecipeStep::Halve { part, axis, keep_positive } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let res = ops::halve(&mut p.mesh, *axis, *keep_positive)?;
            details.insert("seam_verts".into(), res.cut_verts.len());
            "halve"
        }
        RecipeStep::SetCrease { part, edges, crease } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, edges)?;
            for &e in &es {
                if let Some(ed) = p.mesh.edge_mut(e) {
                    ed.crease = crease.clamp(0.0, 1.0);
                }
            }
            details.insert("edges".into(), es.len());
            "set_crease"
        }
        RecipeStep::SetSharp { part, edges, sharp } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, edges)?;
            for &e in &es {
                if let Some(ed) = p.mesh.edge_mut(e) {
                    ed.sharp = *sharp;
                }
            }
            details.insert("edges".into(), es.len());
            "set_sharp"
        }
        RecipeStep::SetSeam { part, edges, seam } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let es = select::select_edges(&p.mesh, edges)?;
            for &e in &es {
                if let Some(ed) = p.mesh.edge_mut(e) {
                    ed.seam = *seam;
                }
            }
            details.insert("edges".into(), es.len());
            "set_seam"
        }
        RecipeStep::SetMaterial { part, faces, material } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, faces)?;
            for &f in &fs {
                if let Some(fc) = p.mesh.face_mut(f) {
                    fc.material = *material;
                }
            }
            details.insert("faces".into(), fs.len());
            "set_material"
        }
        RecipeStep::SetSmooth { part, faces, smooth } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let fs = select::select_faces(&p.mesh, faces)?;
            for &f in &fs {
                if let Some(fc) = p.mesh.face_mut(f) {
                    fc.smooth = *smooth;
                }
            }
            details.insert("faces".into(), fs.len());
            "set_smooth"
        }
        RecipeStep::RecalcNormals { part } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            ops::recalc_normals(&mut p.mesh);
            "recalc_normals"
        }
        RecipeStep::AddModifier { part, modifier } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            p.modifiers.push(modifier.clone());
            details.insert("modifiers".into(), p.modifiers.len());
            "add_modifier"
        }
        RecipeStep::ApplyModifiers { part } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let eval = modifiers::evaluate_modifiers(&p.mesh, &p.modifiers)?;
            details.insert("verts".into(), eval.vert_count());
            details.insert("faces".into(), eval.face_count());
            p.mesh = eval;
            p.modifiers.clear();
            "apply_modifiers"
        }
        RecipeStep::Sculpt { part, sculpt } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let moved = sculpt::sculpt_part(p, sculpt)?;
            details.insert("moved".into(), moved);
            "sculpt"
        }
        RecipeStep::Multires { part, edit } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let (count, level, moved) = crate::multires::apply(p, edit)?;
            details.insert("levels".into(), count);
            details.insert("level".into(), level);
            details.insert("moved".into(), moved);
            "multires"
        }
        RecipeStep::Displace { part, material, strength, midlevel, level } => {
            let moved = crate::paint::displace(doc, part.as_deref(), *material, *strength, *midlevel, *level)?;
            details.insert("moved".into(), moved);
            "displace"
        }
        RecipeStep::Paint { part, paint } => {
            let result = crate::paint::paint(doc, part.as_deref(), paint)?;
            details.insert("painted_texels".into(), result.painted_texels);
            details.insert("texture".into(), result.texture);
            details.insert("material".into(), result.material);
            details.insert("dirty_x".into(), result.dirty_rect[0] as usize);
            details.insert("dirty_y".into(), result.dirty_rect[1] as usize);
            details.insert("dirty_w".into(), result.dirty_rect[2] as usize);
            details.insert("dirty_h".into(), result.dirty_rect[3] as usize);
            "paint"
        }
        RecipeStep::MaterialLayer(op) => {
            let rep = crate::material_stack::apply(doc, op)?;
            details.insert("layers".into(), rep.layers);
            details.insert("channels_baked".into(), rep.channels_baked);
            details.insert("material".into(), rep.material);
            "material_layer"
        }
        RecipeStep::PaintPath(op) => {
            details.extend(crate::paint_path::apply(doc, op)?);
            "paint_path"
        }
        RecipeStep::PackAsset(opts) => {
            let rep = crate::pack::pack_asset(doc, opts)?;
            details.insert("draw_calls".into(), rep.draw_calls);
            details.insert("atlases".into(), rep.atlases);
            details.insert("opaque_slots".into(), rep.opaque_slots);
            details.insert("cutout_slots".into(), rep.cutout_slots);
            details.insert("total_tris".into(), rep.total_tris);
            details.insert("lods".into(), rep.lods);
            details.insert("texels_per_meter".into(), rep.texels_per_meter.round() as usize);
            "pack_asset"
        }
        RecipeStep::Field(step) => {
            let rep = crate::fields::apply_field_step(doc, step)?;
            details.insert("evaluated".into(), rep.evaluated);
            details.insert("affected".into(), rep.affected);
            "field"
        }
        RecipeStep::GeoGraph(graph) => {
            let rep = crate::geo_graph::eval_geo_graph(doc, graph)?;
            details.insert("nodes".into(), rep.nodes_evaluated);
            details.insert("verts".into(), rep.verts);
            details.insert("faces".into(), rep.faces);
            "geo_graph"
        }
        RecipeStep::Scatter(opts) => {
            let rep = crate::scatter::apply_scatter(doc, opts)?;
            details.insert("placed".into(), rep.placed);
            details.insert("rejected_density".into(), rep.rejected_density);
            details.insert("rejected_boundary".into(), rep.rejected_boundary);
            details.insert("rejected_spacing".into(), rep.rejected_spacing);
            "scatter"
        }
        RecipeStep::Panelize(opts) => {
            let rep = crate::panelize::apply_panelize(doc, opts)?;
            details.insert("panels".into(), rep.panels);
            details.insert("seam_faces".into(), rep.seam_faces);
            details.insert("frame_faces".into(), rep.frame_faces);
            "panelize"
        }
        RecipeStep::Architecture(opts) => {
            let rep = crate::arch::apply_architecture(doc, opts)?;
            details.insert("walls".into(), rep.walls);
            details.insert("floors".into(), rep.floors as usize);
            details.insert("openings".into(), rep.openings);
            details.insert("faces".into(), rep.faces);
            "architecture"
        }
        RecipeStep::Foliage(opts) => {
            let rep = crate::foliage::apply_foliage(doc, opts)?;
            details.insert("branches".into(), rep.branches);
            details.insert("leaf_cards".into(), rep.leaf_cards);
            details.insert("lods_created".into(), rep.lods_created as usize);
            details.insert("faces".into(), rep.faces);
            "foliage"
        }
        RecipeStep::RouteCable(opts) => {
            let rep = crate::routing::apply_routing(doc, opts)?;
            details.insert("path_points".into(), rep.path_points);
            details.insert("obstacle_pushes".into(), rep.obstacle_pushes);
            details.insert("brackets".into(), rep.brackets);
            details.insert("faces".into(), rep.faces);
            "route_cable"
        }
        RecipeStep::Damage(opts) => {
            let rep = crate::damage::apply_damage(doc, opts)?;
            details.insert("verts_displaced".into(), rep.verts_displaced);
            details.insert("chips_applied".into(), rep.chips_applied);
            details.insert("cracks_applied".into(), rep.cracks_applied);
            details.insert("dents_applied".into(), rep.dents_applied);
            details.insert("shards_created".into(), rep.shards_created);
            "damage"
        }
        RecipeStep::ProcTexture(opts) => {
            let rep = crate::proc_tex::apply_proc_texture(doc, opts)?;
            details.insert("texture_index".into(), rep.texture_index);
            details.insert("width".into(), rep.width as usize);
            details.insert("height".into(), rep.height as usize);
            "proc_texture"
        }
        RecipeStep::SmartMaterial(opts) => {
            let rep = crate::smart_material::apply_smart_material(doc, opts)?;
            details.insert("mask_texture_index".into(), rep.mask_texture_index);
            details.insert("albedo_texture_index".into(), rep.albedo_texture_index);
            details.insert("active_pixels".into(), rep.active_pixels);
            details.insert("excluded_pixels".into(), rep.excluded_pixels);
            "smart_material"
        }
        RecipeStep::ProjectTexture(opts) => {
            let rep = crate::projection::apply_projection(doc, opts)?;
            details.insert("texture_index".into(), rep.texture_index);
            details.insert("seam_pixels".into(), rep.seam_pixels);
            "project_texture"
        }
        RecipeStep::TrimStrip(opts) => {
            let rep = crate::trim_sheet::apply_trim_strip(doc, opts)?;
            details.insert("faces".into(), rep.faces);
            "trim_strip"
        }
        RecipeStep::UvOp(step) => {
            let rep = crate::uv_ops::apply_uv_op(doc, step)?;
            details.insert("islands".into(), rep.islands);
            details.insert("modified_loops".into(), rep.modified_loops);
            details.insert("transferred_maps".into(), rep.transferred_maps);
            details.insert("missed_pixels".into(), rep.missed_pixels);
            "uv_op"
        }
        RecipeStep::PhotoToNormal(opts) => {
            let rep = crate::photo_normal::apply_photo_normal(doc, opts)?;
            details.insert("texture_index".into(), rep.texture_index);
            details.insert("width".into(), rep.width as usize);
            details.insert("height".into(), rep.height as usize);
            "photo_to_normal"
        }
        RecipeStep::BuildBrush(spec) => {
            let rep = crate::brush_builder::apply_build_brush(doc, spec)?;
            details.insert("texture_index".into(), rep.texture_index);
            details.insert("tip_index".into(), rep.tip_index);
            "build_brush"
        }
        RecipeStep::Optimize(opts) => {
            let rep = crate::optimize::optimize_model(doc, opts)?;
            details.insert("tris_before".into(), rep.tris_before);
            details.insert("tris_after".into(), rep.tris_after);
            details.insert("textures_resized".into(), rep.textures_resized);
            "optimize"
        }
        RecipeStep::AddSocket(sock) => {
            let _ = crate::sockets::add_socket(doc, sock)?;
            details.insert("sockets".into(), crate::sockets::list_sockets(doc).len());
            "add_socket"
        }
        RecipeStep::SetPivot(opts) => {
            let rep = crate::sockets::apply_pivot(doc, opts)?;
            details.insert("verts_shifted".into(), rep.verts_shifted);
            "set_pivot"
        }
        RecipeStep::BakeImpostor(opts) => {
            let rep = crate::impostor::bake_impostor(doc, opts)?;
            details.insert("atlas_texture_index".into(), rep.atlas_texture_index);
            details.insert("views".into(), rep.views as usize);
            details.insert("filled_pixels".into(), rep.filled_pixels);
            "bake_impostor"
        }
        RecipeStep::Shrinkwrap { part, target_part, opts } => {
            let target = doc
                .part(target_part)
                .ok_or_else(|| ModelError::not_found(format!("shrinkwrap target part '{target_part}' not found")))?;
            let target_eval = doc.evaluate_part_mesh(target);
            let bvh = TriBvh::build(&target_eval);
            let p = doc.part_or_default_mut(part.as_deref())?;
            let moved = sculpt::shrinkwrap(&mut p.mesh, &bvh, opts);
            details.insert("moved".into(), moved);
            "shrinkwrap"
        }
        RecipeStep::UvUnwrap { part, method, margin_px, atlas_size } => {
            let p = doc.part_or_default_mut(part.as_deref())?;
            let rep = uv::unwrap(&mut p.mesh, *method, *margin_px, *atlas_size)?;
            details.insert("islands".into(), rep.islands);
            details.insert("overlaps".into(), rep.overlapping_pairs);
            "uv_unwrap"
        }
        RecipeStep::GenerateLods { part, ratios } => {
            let lods = lod::generate_lods(doc, part.as_deref(), ratios)?;
            details.insert("lods".into(), lods.len());
            "generate_lods"
        }
        RecipeStep::VoxelRemesh { part, merge_parts, opts } => {
            let remeshed = if merge_parts.is_empty() {
                let p = doc.part_or_default(part.as_deref())?;
                let eval = doc.evaluate_part_mesh(p);
                remesh::voxel_remesh(&eval, opts)?
            } else {
                let mut evals = Vec::with_capacity(merge_parts.len());
                for name in merge_parts {
                    let mp = doc.part(name).ok_or_else(|| ModelError::not_found(format!("part '{name}' not found")))?;
                    evals.push(doc.evaluate_part_mesh(mp));
                }
                let refs: Vec<&crate::BMesh> = evals.iter().collect();
                remesh::voxel_remesh_many(&refs, opts)?
            };
            let p = doc.part_or_default_mut(part.as_deref())?;
            details.insert("verts".into(), remeshed.vert_count());
            details.insert("faces".into(), remeshed.face_count());
            p.mesh = remeshed;
            p.modifiers.clear();
            "voxel_remesh"
        }
        RecipeStep::QuadRemesh { part, opts } => {
            let eval = {
                let p = doc.part_or_default(part.as_deref())?;
                let has_weights = p.mesh.vert_ids().any(|v| p.mesh.vert(v).is_some_and(|vd| !vd.weights.is_empty()));
                let has_morphs = !p.mesh.morphs.is_empty();
                let has_multires = p.modifiers.iter().any(|m| matches!(m, Modifier::Multires { .. }));
                if has_weights || has_morphs || has_multires {
                    return Err(ModelError::invalid(
                        "quad_remesh cannot run on a part with skin weights, morph targets, or a multires modifier; bake or strip them first",
                    ));
                }
                doc.evaluate_part_mesh(p)
            };
            let guides = quad_remesh::resolve_guides(doc, &opts.guides, opts.target_edge)?;
            let remeshed = quad_remesh::quad_remesh_with_polylines(&eval, opts, &guides)?;
            let p = doc.part_or_default_mut(part.as_deref())?;
            details.insert("verts".into(), remeshed.vert_count());
            details.insert("faces".into(), remeshed.face_count());
            p.mesh = remeshed;
            p.modifiers.clear();
            "quad_remesh"
        }
        RecipeStep::Boolean { part, cutter_part, mode, quadrangulate, remove_cutter } => {
            let cutter = doc
                .part(cutter_part)
                .ok_or_else(|| ModelError::not_found(format!("boolean cutter part '{cutter_part}' not found")))?;
            let cutter_eval = doc.evaluate_part_mesh(cutter);
            let target_eval = {
                let p = doc.part_or_default(part.as_deref())?;
                doc.evaluate_part_mesh(p)
            };
            let res = boolean::boolean(&target_eval, &cutter_eval, *mode, *quadrangulate)?;
            let p = doc.part_or_default_mut(part.as_deref())?;
            details.insert("verts".into(), res.vert_count());
            details.insert("faces".into(), res.face_count());
            p.mesh = res;
            p.modifiers.clear();
            if *remove_cutter {
                doc.parts.retain(|x| x.name != *cutter_part);
            }
            "boolean"
        }
        RecipeStep::RigFromTemplate { template } => {
            doc.skeleton = rig::build_skeleton_template(template);
            details.insert("bones".into(), doc.skeleton.bones.len());
            "rig_from_template"
        }
        RecipeStep::AutoSkin { part, opts } => {
            let skel = doc.skeleton.clone();
            let p = doc.part_or_default_mut(part.as_deref())?;
            let skinned = rig::auto_skin(&mut p.mesh, &skel, opts)?;
            details.insert("skinned_verts".into(), skinned);
            "auto_skin"
        }
    };
    Ok(StepReport { index, op: op_name.to_owned(), details, updated_parts: Vec::new() })
}
