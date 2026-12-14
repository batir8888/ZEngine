//! Attach dynamic layers to the exported meshes. Authoring tags remain live
//! until export, including after re-tessellating a pattern or combing a lock.
use crate::{ModelDocument, ModelError, PartRole, Result};
pub use zengine_anim::dynamics::{Body, Layer, Setup};

pub fn configure(doc: &mut ModelDocument, setup: &Setup) -> Result<usize> {
    let names = doc
        .parts
        .iter()
        .filter(|p| p.visible && matches!(p.role, PartRole::Main | PartRole::Lowpoly))
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>();
    compile(doc, setup, &names)?;
    doc.designs.dynamics = setup.clone();
    Ok(setup.layers.len())
}
pub(crate) fn compile(doc: &ModelDocument, setup: &Setup, meshes: &[&str]) -> Result<Setup> {
    let mut result = setup.clone();
    let mut nodes = meshes.to_vec();
    nodes.extend(doc.skeleton.bones.iter().map(|b| b.name.as_str()));
    for layer in &mut result.layers {
        let p = doc.part_or_default(Some(&layer.part))?;
        let mesh = doc.evaluate_part_mesh(p);
        if layer.fixed_bones.iter().any(|b| doc.skeleton.find_bone(b).is_none())
            || (!layer.fixed_bones.is_empty() && !mesh.vert_ids().any(|id| !mesh.vert(id).unwrap().weights.is_empty()))
        {
            return Err(ModelError::invalid("bone pins require a skinned part and existing joints"));
        }
        let mut fixed = std::collections::BTreeSet::new();
        for tag in &layer.pins {
            let ids = mesh
                .vert_tags
                .get(tag)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ModelError::selection(format!("{}: missing attachment '{}'", layer.part, tag)))?;
            fixed.extend(ids.iter().copied());
        }
        for i in fixed {
            let v = mesh.vert(i).ok_or_else(|| ModelError::selection("stale pin vertex"))?;
            layer.points.push([v.pos.x, v.pos.y, v.pos.z]);
        }
        if !layer.points.is_empty() {
            let key = |point: [f32; 3]| point.map(|x| if x == 0. { 0 } else { x.to_bits() });
            let vertices = mesh
                .vert_ids()
                .map(|id| key(crate::surface_tools::xyz(mesh.pos(id))))
                .collect::<std::collections::BTreeSet<_>>();
            if layer.points.iter().any(|p| !vertices.contains(&key(*p))) {
                return Err(ModelError::selection("pin point not on mesh"));
            }
        }
        if !doc.skeleton.is_empty() && mesh.vert_ids().any(|i| !mesh.vert(i).unwrap().weights.is_empty()) {
            let world = doc.world_transform(p).0;
            for x in &mut layer.points {
                *x = crate::surface_tools::xyz(world.transform_point(crate::surface_tools::v(*x)));
            }
        }
        layer.pins.clear();
    }
    result.validate(meshes, &nodes).map_err(ModelError::invalid)?;
    Ok(result)
}
