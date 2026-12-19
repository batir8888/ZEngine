//! Read-only inspection of the editable mesh. IDs refer to the cage that
//! recipe operations select, not to an evaluated subdivision or a render mesh.
use crate::{
    EdgeId, ModelDocument, ModelError, Result,
    anchor::Anchor,
    select::{self, FaceQuery},
    surface_tools::xyz,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Inspect {
    pub faces: Option<FaceQuery>,
    pub symmetry: Option<crate::symmetry::Query>,
    pub edge: Option<EdgeId>,
    pub offset: usize,
    pub limit: Option<usize>,
}

impl Inspect {
    pub fn run(&self, doc: &ModelDocument, part: Option<&str>) -> Result<Value> {
        let part = doc.part_or_default(part)?;
        let m = &part.mesh;
        let limit = self.limit.unwrap_or(32);
        if !(1..=512).contains(&limit) {
            return Err(ModelError::invalid("inspect limit must be 1..512"));
        }
        let mut selected = match &self.faces {
            Some(query) => select::select_faces(m, query)?,
            None => match self.edge {
                Some(e) if m.edge(e).is_some() => m.edge_faces(e).to_vec(),
                Some(_) => return Err(ModelError::selection("unknown inspect edge")),
                None => m.face_ids().collect(),
            },
        };
        selected.sort_unstable();
        selected.dedup();
        if selected.is_empty() {
            return Err(ModelError::selection("no faces match inspect query"));
        }
        let mut edges = BTreeSet::new();
        let mut vertices = BTreeSet::new();
        let mut faces = Vec::new();
        for &id in selected.iter().skip(self.offset).take(limit) {
            let face = m.face(id).unwrap();
            let boundary = m.face_edges(id);
            edges.extend(boundary.iter().copied());
            vertices.extend(face.verts.iter().copied());
            let mut operations = vec!["tag_faces", "delete_faces", "subdivide"];
            if m.face_area(id) >= 1e-10 && m.face_normal(id).length() > 0. {
                operations.extend(["extrude", "inset"]);
            }
            if crate::multires::stack(part).is_some() {
                operations.truncate(1);
            }
            faces.push(json!({"id":id,"vertices":&face.verts[..],"edges":&boundary[..],
                "neighbors":&m.face_neighbors(id)[..],"area_m2":m.face_area(id),
                "normal":xyz(m.face_normal(id)),"center":xyz(m.face_center(id)),
                "material":face.material,"smooth":face.smooth,"tags":m.tags_of_face(id),
                "reference":Anchor::face(m,id),"operations":operations}));
        }
        let focus = self.edge.or_else(|| edges.first().copied());
        let loops = if let Some(e) = focus {
            if m.edge(e).is_none() {
                return Err(ModelError::selection(format!("unknown inspect edge {}", e.0)));
            }
            let ring = select::edge_ring(m, e);
            let mut operations = vec!["tag_edges"];
            if m.edge_faces(e).len() == 2 {
                operations.extend(["bevel", "dissolve_edges"]);
            }
            if ring.iter().any(|&id| m.edge_faces(id).iter().any(|&f| m.face(f).unwrap().verts.len() == 4)) {
                operations.push("loop_cut");
            }
            if crate::multires::stack(part).is_some() {
                operations.truncate(1);
            }
            Some(json!({"edge":e,"loop":select::edge_loop(m,e),"ring":ring,"operations":operations}))
        } else {
            None
        };
        let edges: Vec<_> = edges
            .into_iter()
            .map(|id| {
                let e = m.edge(id).unwrap();
                let tags: Vec<_> = m.edge_tags.iter().filter(|(_, ids)| ids.contains(&id)).map(|(n, _)| n).collect();
                json!({"id":id,"vertices":e.verts,"faces":m.edge_faces(id),"length_m":m.edge_length(id),
                "seam":e.seam,"sharp":e.sharp,"crease":e.crease,"tags":tags,"reference":Anchor::edge(m,id)})
            })
            .collect();
        let vertices: Vec<_> = vertices
            .into_iter()
            .map(|id| {
                let tags: Vec<_> = m.vert_tags.iter().filter(|(_, ids)| ids.contains(&id)).map(|(n, _)| n).collect();
                json!({"id":id,"position":xyz(m.pos(id)),"tags":tags,"reference":Anchor::vertex(m,id)})
            })
            .collect();
        let end = self.offset.saturating_add(faces.len());
        let design = crate::assembly::describe(doc)?;
        let symmetry = self.symmetry.as_ref().map(|query| query.inspect(m)).transpose()?;
        Ok(
            json!({"part":part.name,"space":"local","symmetry":symmetry,"assembly":design,"matched":selected.len(),"offset":self.offset,
            "next_offset":(end<selected.len()).then_some(end),
            "faces":faces,"edges":edges,"vertices":vertices,"focus":loops}),
        )
    }
}
