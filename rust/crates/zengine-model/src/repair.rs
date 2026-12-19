//! Explicit, bounded repairs. Apply to a private copy first; users can inspect
//! the check report and a paired sheet before choosing to commit the edit.
use crate::{
    BMesh, FaceId, ModelDocument, ModelError, Result, VertId, ops,
    primitives::{CapMode, cap_ring},
    select::{self, FaceQuery},
    surface_tools::v,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zengine_math::Vec3;

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "fix", rename_all = "snake_case", deny_unknown_fields)]
pub enum Repair {
    Winding {
        part: String,
        faces: FaceQuery,
    },
    Slivers {
        part: String,
        faces: FaceQuery,
    },
    Hole {
        part: String,
        near: [f32; 3],
        radius: f32,
        #[serde(default)]
        material: Option<u16>,
    },
}

impl Repair {
    pub fn apply(&self, doc: &mut ModelDocument) -> Result<usize> {
        let name = match self {
            Self::Hole { part, .. } | Self::Winding { part, .. } | Self::Slivers { part, .. } => part,
        };
        let part = doc.part_or_default(Some(name))?;
        if crate::multires::stack(part).is_some() {
            return Err(ModelError::topology("apply multires before repair"));
        }
        let mut mesh = part.mesh.clone();
        let changed = match self {
            Self::Winding { faces, .. } => {
                let selected = select::select_faces(&mesh, faces)?;
                let mut fixed = mesh.clone();
                ops::recalc_normals(&mut fixed);
                let flipped: Vec<FaceId> = selected
                    .into_iter()
                    .filter(|&f| mesh.face(f).unwrap().verts != fixed.face(f).unwrap().verts)
                    .collect();
                ops::flip_normals(&mut mesh, &flipped);
                flipped.len()
            }
            Self::Slivers { faces, .. } => {
                let selected = select::select_faces(&mesh, faces)?.into_iter().collect::<BTreeSet<_>>();
                crate::boolean::fix_slivers(&mut mesh, Some(&selected))?
            }
            Self::Hole { near, radius, material, .. } => {
                let ring = bounded_ring(&mesh, *near, *radius)?;
                let mat = cap(&mut mesh, &ring, *material)?;
                if mat as usize >= doc.materials.len() {
                    return Err(ModelError::invalid("unknown repair material"));
                }
                1
            }
        };
        if changed == 0 {
            return Err(ModelError::selection("no repairable defects in selection"));
        }
        doc.part_or_default_mut(Some(name))?.mesh = mesh;
        Ok(changed)
    }
}

pub(crate) fn bounded_ring(mesh: &BMesh, near: [f32; 3], radius: f32) -> Result<Vec<VertId>> {
    let center = v(near);
    if !center.length().is_finite() || !radius.is_finite() || radius <= 0. {
        return Err(ModelError::invalid("hole repair needs finite near and positive radius"));
    }
    let loops = select::boundary_loops(mesh);
    let mut matches = loops.iter().filter(|ring| ring.iter().all(|&id| (mesh.pos(id) - center).length() <= radius));
    let ring = matches.next().ok_or_else(|| ModelError::selection("no complete hole inside repair radius"))?;
    if matches.next().is_some() {
        return Err(ModelError::selection("multiple holes inside repair radius"));
    }
    Ok(ring.clone())
}

pub(crate) fn boundary_frame(mesh: &BMesh, ring: &[VertId], material: Option<u16>) -> Result<(Vec3, Vec3, u16)> {
    let c = select::chain_center(mesh, ring);
    let mut normal = Vec3::ZERO;
    let mut materials = BTreeSet::new();
    for (i, &a) in ring.iter().enumerate() {
        let b = ring[(i + 1) % ring.len()];
        let edge = mesh
            .edge_between(a, b)
            .filter(|&e| mesh.is_boundary_edge(e))
            .ok_or_else(|| ModelError::topology("open boundary chain"))?;
        let f = mesh.face(mesh.edge_faces(edge)[0]).unwrap();
        let j = f.verts.iter().position(|&id| id == a).unwrap();
        if f.verts[(j + 1) % f.verts.len()] != b
            || mesh.vert_edges(a).iter().filter(|&&e| mesh.is_boundary_edge(e)).count() != 2
        {
            return Err(ModelError::topology("repair branched boundaries or winding before capping"));
        }
        materials.insert(f.material);
        normal += (mesh.pos(b) - c).cross(mesh.pos(a) - c);
    }
    let mat = match material {
        Some(id) => id,
        None if materials.len() == 1 => *materials.first().unwrap(),
        _ => return Err(ModelError::invalid("hole borders multiple materials, choose material")),
    };
    if normal.length() < 1e-8 {
        return Err(ModelError::topology("collapsed boundary"));
    }
    Ok((c, normal.normalize(), mat))
}

fn cap(mesh: &mut BMesh, ring: &[VertId], material: Option<u16>) -> Result<u16> {
    if ring.len() < 3 || ring.len() > 4096 {
        return Err(ModelError::topology("repair holes of 3..4096 edges"));
    }
    let (c, outward, mat) = boundary_frame(mesh, ring, material)?;
    let radius = ring.iter().map(|&id| (mesh.pos(id) - c).length()).fold(0., f32::max);
    if ring.iter().any(|&id| (mesh.pos(id) - c).dot(outward).abs() > 1e-5 * radius.max(0.1)) {
        return Err(ModelError::topology("only planar holes support automatic local repair"));
    }
    let ids = cap_ring(mesh, ring, CapMode::Ngon, outward, c)?;
    if ids.len() != 1 {
        return Err(ModelError::topology("could not cap the hole"));
    }
    mesh.face_mut(ids[0]).unwrap().material = mat;
    mesh.tag_faces("repair_cap", &ids);
    Ok(mat)
}
