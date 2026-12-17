//! Replay a stored recipe without writing any output. Record transitions of
//! the requested geometry or check issue, and flag edits outside the recipe.
use crate::{
    FaceId, ModelDocument, ModelError, Result,
    anchor::{Anchor, Feature},
    check::{CheckOpts, check_assembly, check_mesh},
    recipe::{Recipe, execute_recipe, execute_step},
    surface_tools::xyz,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Explain {
    pub part: Option<String>,
    pub face: Option<FaceId>,
    pub issue: Option<String>,
    pub checks: CheckOpts,
}

#[derive(PartialEq)]
struct Observation {
    summary: Value,
    geometry: Option<String>,
}

impl Explain {
    pub fn run(&self, source: &ModelDocument) -> Result<Value> {
        let recipe = source.recipe.as_ref().ok_or_else(|| ModelError::not_found("model has no stored recipe"))?;
        if self.face.is_some() && self.issue.is_some() {
            return Err(ModelError::invalid("choose a face or a check issue"));
        }
        let name = if self.part.is_some() || self.issue.is_none() {
            Some(source.part_or_default(self.part.as_deref())?.name.as_str())
        } else {
            None
        };
        let anchor = if let Some(face) = self.face {
            let m = &source.part_or_default(name)?.mesh;
            m.face(face).ok_or_else(|| ModelError::selection("unknown face"))?;
            Some(Anchor::face(m, face))
        } else {
            None
        };
        if name.is_some()
            && self.issue.is_some()
            && (!self.checks.conditions.is_empty()
                || self.checks.deviation.is_some()
                || self.checks.profile.is_some()
                || self.checks.motion.is_some())
        {
            return Err(ModelError::invalid("omit part for assembly-wide checks"));
        }
        if self.checks.profile.is_some() {
            return Err(ModelError::invalid("explain supports static issues, not performance captures"));
        }
        let empty = Recipe {
            schema_version: recipe.schema_version,
            name: recipe.name.clone(),
            auto_smooth_deg: recipe.auto_smooth_deg,
            materials: recipe.materials.clone(),
            steps: vec![],
        };
        let mut replay = execute_recipe(&empty)?.0;
        let observe = |doc: &ModelDocument| self.observe(doc, name, anchor.as_ref());
        let mut previous = observe(&replay)?;
        let mut changes = Vec::new();
        for (index, step) in recipe.steps.iter().enumerate() {
            let report = execute_step(&mut replay, index, step)
                .map_err(|e| ModelError::new(e.code, format!("cannot replay step {index}: {}", e.message)))?;
            let next = observe(&replay)?;
            if next != previous {
                changes.push(json!({"index":index,"op":report.op,"details":report.details,"before":previous.summary,"after":next.summary}));
            }
            previous = next;
        }
        let current = observe(source)?;
        Ok(json!({"part":name,"face":self.face,"reference":anchor,"issue":self.issue,
            "changes":changes,"matches_recipe":current==previous,"current":current.summary}))
    }

    fn observe(&self, doc: &ModelDocument, name: Option<&str>, anchor: Option<&Anchor>) -> Result<Observation> {
        let summary = |summary| Ok(Observation { summary, geometry: None });
        let part = name.and_then(|n| doc.part(n));
        if let Some(code) = &self.issue {
            let report = if let Some(p) = part {
                check_mesh(&doc.world_mesh(p, self.checks.evaluated), &self.checks)
            } else if name.is_some() || doc.parts.is_empty() {
                return summary(json!([]));
            } else {
                check_assembly(doc, &self.checks)
            };
            let issues: Vec<_> = report.issues.into_iter().filter(|i| i.code == *code).collect();
            return summary(json!(issues));
        }
        let Some(p) = part else {
            return summary(Value::Null);
        };
        if let Some(reference) = anchor {
            // A tag may have been assigned after the face was created.
            let mut query = reference.clone();
            if query.tag.as_ref().is_some_and(|tag| !p.mesh.face_tags.contains_key(tag)) {
                query.tag = None;
            }
            let id = match query.resolve(&p.mesh, Feature::Face, false) {
                Ok(id) => FaceId(id),
                Err(e) => return summary(json!({"unresolved":e.message})),
            };
            let face = p.mesh.face(id).unwrap();
            let corners = face.verts.iter().map(|&v| xyz(p.mesh.pos(v))).collect::<Vec<_>>();
            return summary(
                json!({"points":corners,"loops":&face.loops[..],"smooth":face.smooth,"material":face.material,
                "tags":p.mesh.tags_of_face(id)}),
            );
        }
        // Compare the canonical wire representation; sparse slots change when
        // a document is saved and reloaded. Do not copy history or other parts.
        let mut state = ModelDocument::new(&p.name);
        state.parts.push(p.clone());
        let geometry = state.to_json_string()?;
        Ok(Observation {
            summary: json!({"verts":p.mesh.vert_count(),"faces":p.mesh.face_count(),
            "visible":p.visible,"modifiers":p.modifiers.len(),"position":xyz(p.position),"rotation_deg":xyz(p.rotation_deg),
            "scale":xyz(p.scale)}),
            geometry: Some(geometry),
        })
    }
}
