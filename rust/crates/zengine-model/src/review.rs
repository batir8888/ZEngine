//! Read-only comparisons of two assemblies or a proposed batch of recipe edits.
use crate::{
    BMesh, ModelDocument, ModelError, ModelPart, PartRole, Result,
    bmesh_bvh::TriBvh,
    check::{CheckOpts, check_assembly},
    lod,
    recipe::{RecipeStep, execute_step},
    render_sheet::{self, SheetMode, SheetOpts},
    surface_tools::xyz,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};
use zengine_math::Aabb;

fn visible(p: &ModelPart) -> bool {
    p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly)
}

fn common_frame(opts: &SheetOpts, bounds: Aabb) -> Result<SheetOpts> {
    if !bounds.is_valid() {
        return Err(ModelError::selection("no visible geometry to compare"));
    }
    let mut aligned = opts.clone();
    aligned.focus.get_or_insert((xyz(bounds.min), xyz(bounds.max)));
    Ok(aligned)
}

fn matching_topology(a: &BMesh, b: &BMesh) -> bool {
    a.vert_ids().eq(b.vert_ids())
        && a.face_count() == b.face_count()
        && a.face_ids().zip(b.face_ids()).all(|(i, j)| a.face(i).unwrap().verts == b.face(j).unwrap().verts)
}

/// Corresponding meshes can interpolate vertex displacement. Changed topology
/// needs an actual closest-point query at each fragment: a moved hole may be
/// connected to a distant corner by a very long, otherwise stationary triangle.
#[derive(Default)]
pub(crate) struct SurfaceDelta {
    trees: Vec<TriBvh>,
    face_to_tree: Vec<Option<usize>>,
    scale: f32,
}

impl SurfaceDelta {
    pub fn new(source: &ModelDocument, other: &ModelDocument, scale: f32) -> Self {
        let mut delta = Self { scale, ..Default::default() };
        for part in &source.parts {
            let target = other.part(&part.name).filter(|p| !matching_topology(&part.mesh, &p.mesh));
            let index = target.map(|p| {
                delta.trees.push(TriBvh::build(&p.mesh));
                delta.trees.len() - 1
            });
            delta.face_to_tree.extend(std::iter::repeat_n(index, part.mesh.face_count()));
        }
        delta
    }

    pub fn sample(&self, face: u32, world: zengine_math::Vec3) -> Option<f32> {
        let id = self.face_to_tree.get(face as usize).copied().flatten()?;
        let amount =
            self.trees[id].closest_point_within(world, self.scale).map_or(1., |h| h.dist_sq.sqrt() / self.scale);
        Some(amount)
    }
}

/// A disposable mesh carries the displacement between matching vertex IDs.
/// Never replace weights in either authoring document.
fn heat(mesh: &mut BMesh, other: Option<&BMesh>, same: bool) {
    for id in mesh.vert_ids().collect::<Vec<_>>() {
        let distance = match other {
            Some(other) if same => (other.pos(id) - mesh.pos(id)).length(),
            Some(_) => 0.,
            None => f32::INFINITY,
        };
        mesh.vert_mut(id).unwrap().weights = vec![(0, distance)];
    }
}

pub fn diff(
    a: &ModelDocument,
    b: &ModelDocument,
    opts: &SheetOpts,
    out: Option<&Path>,
    scale: Option<f32>,
) -> Result<Value> {
    if scale.is_some_and(|s| !s.is_finite() || s <= 0.) {
        return Err(ModelError::invalid("diff scale_m must be positive"));
    }
    let names: BTreeSet<_> = a.parts.iter().chain(&b.parts).filter(|p| visible(p)).map(|p| p.name.as_str()).collect();
    let mut parts = Vec::new();
    let mut maximum = 0f32;
    let mut bounds = Aabb::default();
    let mut images = [ModelDocument::new("Before"), ModelDocument::new("After")];
    for name in names {
        let [mut left, mut right] =
            [a, b].map(|doc| doc.part(name).filter(|p| visible(p)).map(|p| doc.world_mesh(p, opts.evaluated)));
        let mut same = false;
        let mut entry = json!({"name":name,"before":left.as_ref().map(BMesh::describe),"after":right.as_ref().map(BMesh::describe)});
        match (&left, &right) {
            (Some(x), Some(y)) => {
                same = matching_topology(x, y);
                let surface = if x.face_count() > 0 && y.face_count() > 0 { Some(lod::deviation(x, y)?) } else { None };
                entry["surface"] = json!(surface);
                entry["same_topology"] = json!(same);
                let mut max = surface.map_or(0., |s| s.maximum);
                if same {
                    let mut moved = 0;
                    let mut sum = 0.;
                    max = 0.;
                    for id in x.vert_ids() {
                        let d = (x.pos(id) - y.pos(id)).length();
                        max = max.max(d);
                        sum += d as f64;
                        moved += usize::from(d > 1e-7);
                    }
                    entry["vertices"] = json!({"moved":moved,"maximum":max,"mean":sum/x.vert_count().max(1) as f64});
                }
                maximum = maximum.max(max);
                entry["status"] = json!(if same && max <= 1e-7 { "unchanged_geometry" } else { "changed" });
            }
            (None, Some(_)) => entry["status"] = json!("added"),
            (Some(_), None) => entry["status"] = json!("removed"),
            _ => unreachable!(),
        }
        parts.push(entry);
        if out.is_some() {
            if let Some(m) = &mut left {
                heat(m, right.as_ref(), same);
            }
            if let Some(m) = &mut right {
                heat(m, left.as_ref(), same);
            }
            for (image, m) in images.iter_mut().zip([left, right]) {
                if let Some(m) = m {
                    bounds.encapsulate(&m.bounds());
                    image.parts.push(ModelPart::new(name, m));
                }
            }
        }
    }
    let scale = scale.unwrap_or(maximum.max(1e-6));
    if let Some(path) = out {
        let mut aligned = common_frame(opts, bounds)?;
        aligned.mode = SheetMode::Weights;
        aligned.wireframe = false;
        aligned.highlight.clear();
        for p in images.iter_mut().flat_map(|doc| &mut doc.parts) {
            for id in p.mesh.vert_ids().collect::<Vec<_>>() {
                let w = &mut p.mesh.vert_mut(id).unwrap().weights[0].1;
                *w = (*w / scale).clamp(0., 1.);
            }
        }
        render_sheet::pair(&images[0], &images[1], &aligned, Some(scale), path)?;
    }
    Ok(json!({"parts":parts,"unit":"m","maximum":maximum,"scale_m":scale,"path":out,
        "changed_textures":a.textures.iter().zip(&b.textures).filter(|(x,y)|x.png_bytes!=y.png_bytes).count()
           + a.textures.len().abs_diff(b.textures.len())}))
}

pub fn preview(
    doc: &ModelDocument,
    steps: &[RecipeStep],
    opts: &SheetOpts,
    checks: &CheckOpts,
    out: &Path,
) -> Result<Value> {
    if steps.is_empty() {
        return Err(ModelError::invalid("preview needs at least one operation"));
    }
    let mut staged = doc.clone();
    let mut reports = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        reports.push(
            execute_step(&mut staged, i, step)
                .map_err(|e| ModelError::new(e.code, format!("preview step {i}: {}", e.message)))?,
        );
    }
    let comparison = diff(doc, &staged, opts, None, None)?;
    let check = check_assembly(&staged, checks);
    render_pair(doc, &staged, opts, out)?;
    Ok(json!({"path":out,"steps":reports,"diff":comparison,"check":check}))
}

pub fn render_pair(doc: &ModelDocument, staged: &ModelDocument, opts: &SheetOpts, out: &Path) -> Result<()> {
    let mut bounds = Aabb::default();
    for model in [doc, staged] {
        for p in model.parts.iter().filter(|p| visible(p)) {
            bounds.encapsulate(&model.world_mesh(p, opts.evaluated).bounds());
        }
    }
    let aligned = common_frame(opts, bounds)?;
    render_sheet::pair(doc, staged, &aligned, None, out)
}
