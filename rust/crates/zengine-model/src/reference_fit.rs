//! Multi-view fitting of a cage against per-part silhouettes and landmarks.
//! Save only the accepted positions in a recipe, not machine-specific input
//! paths, so that replaying a model never depends on reference images.
use crate::{
    ModelDocument, ModelError, Result,
    contour::Observation,
    render_sheet::ViewSpec,
    surface_tools::{v, xyz},
};
use image::RgbImage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

mod align;
mod display;
mod field;
mod solve;

trait PixelLength {
    fn length(self) -> f32;
}
impl PixelLength for zengine_math::Vec2 {
    fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fitted {
    pub parts: Vec<PartEdit>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartEdit {
    part: String,
    count: usize,
    topology: String,
    positions: Vec<Position>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Position {
    /// Dense vertex ordinal survives compaction of vacant mesh slots.
    vertex: usize,
    from: [f32; 3],
    to: [f32; 3],
}

impl Fitted {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let mut touched = BTreeSet::new();
        let mut edits = Vec::new();
        for change in &self.parts {
            if !touched.insert(&change.part) {
                return Err(ModelError::invalid("duplicate fitted part"));
            }
            let part = doc.part_or_default(Some(&change.part))?;
            let mesh = &part.mesh;
            let ids = mesh.vert_ids().collect::<Vec<_>>();
            if ids.len() != change.count || change.topology != format!("{:016x}", crate::multires::signature(mesh)) {
                return Err(ModelError::selection("fitted mesh topology changed"));
            }
            let mut selected = BTreeSet::new();
            for p in &change.positions {
                let Some(&id) = ids.get(p.vertex) else {
                    return Err(ModelError::selection("missing fitted vertex"));
                };
                if !v(p.from).length().is_finite()
                    || !v(p.to).length().is_finite()
                    || !selected.insert(id)
                    || (mesh.pos(id) - v(p.from)).length() > 1e-6
                {
                    return Err(ModelError::selection(format!(
                        "stale or invalid fit for '{}' vertex {}",
                        change.part, p.vertex
                    )));
                }
                edits.push((&change.part, id, v(p.to)));
            }
        }
        let count = edits.len();
        for (part, id, position) in edits {
            doc.part_mut(part).unwrap().mesh.vert_mut(id).unwrap().pos = position;
        }
        Ok(count)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(default = "size")]
    tile_size: u32,
    #[serde(default = "iterations")]
    iterations: u32,
    #[serde(default = "strength")]
    strength: f32,
    #[serde(default = "limit")]
    max_step_px: f32,
    #[serde(default = "tolerance")]
    tolerance_px: f32,
    #[serde(default = "smooth")]
    smooth_steps: u32,
    #[serde(default = "enabled")]
    align: bool,
    #[serde(default = "enabled")]
    avoid_intersections: bool,
    #[serde(default)]
    focus: Option<([f32; 3], [f32; 3])>,
    targets: Vec<Target>,
}
fn size() -> u32 {
    256
}
fn iterations() -> u32 {
    12
}
fn enabled() -> bool {
    true
}
fn strength() -> f32 {
    0.8
}
fn limit() -> f32 {
    8.
}
fn tolerance() -> f32 {
    0.6
}
fn smooth() -> u32 {
    4
}
fn one() -> f32 {
    1.
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    part: String,
    views: Vec<InputView>,
    /// Vertex tags and dense ordinals to hold fixed throughout the solve.
    #[serde(default)]
    protect: Vec<String>,
    #[serde(default)]
    locked: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputView {
    view: ViewSpec,
    #[serde(default)]
    mask: Option<field::Source>,
    #[serde(default)]
    ignore: Option<field::Source>,
    #[serde(default)]
    landmarks: Vec<Observation>,
    #[serde(default = "one")]
    weight: f32,
}

pub struct FitResult {
    pub report: Value,
    pub step: Fitted,
    pub image: Option<RgbImage>,
    inputs: BTreeSet<std::path::PathBuf>,
}

impl FitResult {
    pub fn save(&self, path: &Path) -> Result<()> {
        let image = self.image.as_ref().ok_or_else(|| ModelError::invalid("request a fit image before saving it"))?;
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
            return Err(ModelError::invalid("fit image path must end in .png"));
        }
        if let Ok(existing) = path.canonicalize()
            && self.inputs.contains(&existing)
        {
            return Err(ModelError::invalid("fit image would overwrite a reference mask"));
        }
        crate::render_sheet::save(image, path)
    }
}
impl Request {
    pub fn run(&self, doc: &ModelDocument, root: &Path, render: bool) -> Result<FitResult> {
        let views = self.targets.iter().map(|t| t.views.len()).sum::<usize>();
        if !(128..=1024).contains(&self.tile_size)
            || !(1..=16).contains(&views)
            || views * self.tile_size as usize * self.tile_size as usize > 8_388_608
            || self.iterations > 64
            || !(0.001..=1.).contains(&self.strength)
            || !(0.05..=128.).contains(&self.max_step_px)
            || !(0.0..=64.).contains(&self.tolerance_px)
            || self.smooth_steps > 64
        {
            return Err(ModelError::invalid(
                "fit needs 1..16 views, tiles of 128..1024, up to 8M pixels, 0..64 iterations and a positive step",
            ));
        }
        let mut targets = BTreeSet::new();
        let mut report = Vec::new();
        let mut parts = Vec::new();
        let mut moved = 0;
        let mut images = render.then(|| display::Sheet::new(views, self.tile_size));
        let mut obstacles = std::collections::BTreeMap::new();
        if self.avoid_intersections && self.iterations > 0 && doc.parts.len() > 1 {
            for part in &doc.parts {
                if part.visible
                    && matches!(part.role, crate::document::PartRole::Main | crate::document::PartRole::Lowpoly)
                {
                    let mesh = doc.world_mesh(part, true);
                    obstacles.insert(part.name.clone(), crate::bmesh_bvh::TriBvh::build(&mesh));
                }
            }
        }
        for target in &self.targets {
            if !targets.insert(&target.part) || target.views.is_empty() {
                return Err(ModelError::invalid("each fit target needs a unique part and at least one view"));
            }
            let (edit, info) = solve::run(self, doc, root, target, images.as_mut(), &mut obstacles)?;
            moved += edit.positions.len();
            parts.push(edit);
            report.push(info);
        }
        let inputs = self
            .targets
            .iter()
            .flat_map(|t| &t.views)
            .flat_map(|v| v.mask.iter().chain(&v.ignore))
            .filter_map(|s| root.join(s.path()).canonicalize().ok())
            .collect();
        Ok(FitResult {
            inputs,
            report: json!({"targets":report,"moved":moved,"tile_size":self.tile_size}),
            step: Fitted { parts },
            image: images.map(|s| s.image),
        })
    }
}
