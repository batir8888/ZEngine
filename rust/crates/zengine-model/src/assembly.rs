//! Directed, parametric assemblies. Expressions feed generators, generators
//! feed Boolean stacks and instances, and mounts feed static mates. Resolve
//! dependencies once per edit, in a staged document, before publishing it.
use crate::{
    ModelDocument, ModelError, Result,
    recipe::{RecipeStep, StepReport, execute_single},
    surface_tools::{v, xyz},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod graph;
pub(crate) const GENERATORS: [&str; 7] = ["new_part", "sketch", "hardware", "boolean_stack", "patch", "lathe", "loft"];
mod mate;
mod mount;
mod parameters;
pub use mate::{Kind, Mate};
pub(crate) use mount::frame;
pub use mount::{Location, Mount};
pub use parameters::{Expression, Parameters, Values};

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Define {
    pub name: String,
    /// A single new_part, sketch, hardware, boolean_stack, lathe, patch or loft step
    /// without its name. Prefix a numeric expression with '='.
    pub generator: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub name: String,
    pub source: String,
    /// Local bindings are evaluated in the original environment. Dependent
    /// dimensions are then recomputed for the instance alone.
    #[serde(default)]
    pub parameters: Values,
    #[serde(default)]
    pub material: Option<u16>,
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    #[serde(default)]
    pub scale: Option<[f32; 3]>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Assembly {
    parameters: Values,
    definitions: BTreeMap<String, Value>,
    instances: BTreeMap<String, Instance>,
    mounts: BTreeMap<String, Mount>,
    mates: BTreeMap<String, Mate>,
    /// Refuse to discard manual mesh edits during a later generator rebuild.
    edited: BTreeSet<String>,
    /// Replay semantic, part-local edits in order on fresh generator output.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    edits: BTreeMap<String, Vec<RecipeStep>>,
}

impl Assembly {
    pub fn is_empty(&self) -> bool {
        self.parameters.is_empty()
            && self.definitions.is_empty()
            && self.instances.is_empty()
            && self.mounts.is_empty()
            && self.mates.is_empty()
            && self.edited.is_empty()
            && self.edits.is_empty()
    }

    fn linked(&self, part: &str) -> bool {
        self.definitions.contains_key(part) || self.instances.contains_key(part)
    }
}

/// Read-only graph, including world-space frames suitable for inspection and measurements.
pub fn describe(doc: &ModelDocument) -> Result<Value> {
    let state = &doc.designs.assembly;
    if state.is_empty() && doc.designs.stacks.is_empty() {
        return Ok(Value::Null);
    }
    let plan = graph::Plan::build(doc)?;
    let mut mounts = BTreeMap::new();
    for (name, mount) in &state.mounts {
        let mut info = mount.resolve(doc)?.describe();
        info["part"] = json!(mount.part);
        mounts.insert(name, info);
    }
    Ok(json!({"parameters":plan.env.describe(),"formulas":state.parameters,"mounts":mounts,"mates":state.mates,
        "instances":state.instances,"generators":state.definitions,"order":plan.order,"dependencies":plan.dependencies,
        "edited":state.edited, "edits":state.edits}))
}

fn checked_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(ModelError::invalid("expected a nonempty assembly name"));
    }
    Ok(())
}

pub(crate) fn change(doc: &mut ModelDocument, op: &RecipeStep) -> Result<&'static str> {
    let state = &mut doc.designs.assembly;
    match op {
        RecipeStep::Parameters(p) => {
            if p.values.is_empty() {
                return Err(ModelError::invalid("provide at least one parameter"));
            }
            state.parameters.extend(p.values.clone());
            Ok("parameters")
        }
        RecipeStep::Define(op) => {
            checked_name(&op.name)?;
            if !state.definitions.contains_key(&op.name) && doc.parts.iter().any(|part| part.name == op.name) {
                return Err(ModelError::invalid(format!("part '{}' already exists", op.name)));
            }
            state.definitions.insert(op.name.clone(), op.generator.clone());
            Ok("define")
        }
        RecipeStep::Instance(op) => {
            checked_name(&op.name)?;
            if !state.instances.contains_key(&op.name) && doc.parts.iter().any(|part| part.name == op.name) {
                return Err(ModelError::invalid(format!("part '{}' already exists", op.name)));
            }
            if op.material.is_some_and(|id| id as usize >= doc.materials.len()) {
                return Err(ModelError::invalid("unknown material slot on instance"));
            }
            state.instances.insert(op.name.clone(), op.clone());
            Ok("instance")
        }
        RecipeStep::Mount(op) => {
            checked_name(&op.name)?;
            state.mounts.insert(op.name.clone(), op.clone());
            Ok("mount")
        }
        RecipeStep::Mate(op) => {
            checked_name(&op.name)?;
            state.mates.insert(op.name.clone(), op.clone());
            Ok("mate")
        }
        RecipeStep::Unmate { name } => {
            state.mates.remove(name).ok_or_else(|| ModelError::not_found(format!("missing mate '{name}'")))?;
            Ok("unmate")
        }
        RecipeStep::Detach { part } => {
            if !state.linked(part) && !doc.designs.stacks.contains_key(part) {
                return Err(ModelError::not_found(format!("no linked generator for '{part}'")));
            }
            state.instances.remove(part);
            state.definitions.remove(part);
            state.edited.remove(part);
            state.edits.remove(part);
            doc.designs.stacks.remove(part);
            doc.designs.sketches.remove(part);
            Ok("detach")
        }
        _ => unreachable!(),
    }
}

fn generated(doc: &mut ModelDocument, name: &str, generator: &Value) -> Result<()> {
    let step = serde_json::from_value::<RecipeStep>(generator.clone())
        .map_err(|e| ModelError::invalid(format!("generator '{name}': {e}")))?;
    let previous = doc.parts.iter().position(|p| p.name == name).map(|i| (i, doc.parts.remove(i)));
    doc.designs.sketches.remove(name);
    doc.designs.stacks.remove(name);
    execute_single(doc, 0, &step).map_err(|e| ModelError::new(e.code, format!("generator '{name}': {}", e.message)))?;
    if let Some((index, old)) = previous {
        let mut next = doc.parts.pop().ok_or_else(|| ModelError::invalid("missing generated part"))?;
        next.visible = old.visible;
        next.modifiers = old.modifiers;
        doc.parts.insert(index, next);
    }
    Ok(())
}

fn instantiate(doc: &mut ModelDocument, inst: &Instance, generator: Option<&Value>) -> Result<()> {
    if let Some(generator) = generator {
        generated(doc, &inst.name, generator)?;
    } else {
        let mut part = doc.part_or_default(Some(&inst.source))?.clone();
        part.name = inst.name.clone();
        part.parent = None;
        part.visible = true;
        doc.designs.sketches.remove(&inst.name);
        doc.designs.stacks.remove(&inst.name);
        if let Some(old) = doc.part_mut(&inst.name) {
            part.visible = old.visible;
            *old = part;
        } else {
            doc.parts.push(part);
        }
    }
    let part = doc.part_or_default_mut(Some(&inst.name))?;
    // Instances own their placement. Moving a master must not move or
    // regenerate the other fasteners in the assembly.
    part.parent = None;
    part.position = v(inst.position.unwrap_or_default());
    part.rotation_deg = v(inst.rotation_deg.unwrap_or_default());
    part.scale = v(inst.scale.unwrap_or([1.; 3]));
    if !part.position.length().is_finite()
        || !part.rotation_deg.length().is_finite()
        || xyz(part.scale).iter().any(|n| !n.is_finite() || *n == 0.)
    {
        return Err(ModelError::invalid("instance requires a finite, non-singular transform"));
    }
    if let Some(slot) = inst.material {
        for id in part.mesh.face_ids().collect::<Vec<_>>() {
            part.mesh.face_mut(id).unwrap().material = slot;
        }
    }
    Ok(())
}

pub(crate) fn execute(doc: &mut ModelDocument, index: usize, step: &RecipeStep) -> Result<StepReport> {
    if !active(doc)
        && !matches!(
            step,
            RecipeStep::Parameters(_)
                | RecipeStep::Define(_)
                | RecipeStep::Instance(_)
                | RecipeStep::Mount(_)
                | RecipeStep::Mate(_)
                | RecipeStep::Unmate { .. }
                | RecipeStep::Detach { .. }
        )
    {
        return execute_single(doc, index, step);
    }
    let mut next = doc.clone();
    let mut report = execute_single(&mut next, index, step)?;
    let mut edited = None;
    // Explicit edits replace only the requested bindings of a live generator.
    match step {
        RecipeStep::EditStack(edit) => {
            edited = Some(edit.part.as_str());
            if let Some(raw) = next.designs.assembly.definitions.get_mut(&edit.part) {
                if let Some(cutters) = &edit.cutters {
                    raw["cutters"] = json!(cutters);
                }
                if let Some(q) = edit.quadrangulate {
                    raw["quadrangulate"] = json!(q);
                }
            }
        }
        RecipeStep::AdjustSketch(edit) => {
            edited = Some(edit.part.as_str());
            if let Some(raw) = next.designs.assembly.definitions.get_mut(&edit.part) {
                for (key, value) in &edit.dimensions {
                    raw["dimensions"][key] = json!(value);
                }
                if let Some(value) = &edit.constraints {
                    raw["constraints"] = json!(value);
                }
                if let Some(value) = &edit.points {
                    raw["points"] = json!(value);
                }
                if let Some(value) = &edit.depth {
                    raw["depth"] = json!(value);
                }
            }
        }
        _ => {}
    }
    let changes = graph::propagate(doc, &mut next, edited, Some(step))?;
    if !changes.is_empty() {
        report.details.insert("updated_parts".into(), changes.len());
        report.updated_parts = changes;
    }
    *doc = next;
    Ok(report)
}

fn active(doc: &ModelDocument) -> bool {
    !doc.designs.assembly.is_empty() || !doc.designs.stacks.is_empty()
}

/// Stage only documents with dependencies when an editor operation works on the mesh directly.
pub struct BeforeEdit(Option<ModelDocument>);
impl BeforeEdit {
    pub fn capture(doc: &ModelDocument) -> Self {
        Self(active(doc).then(|| doc.clone()))
    }
    pub fn propagate(self, doc: &mut ModelDocument) -> Result<()> {
        if let Some(previous) = self.0
            && let Err(e) = graph::propagate(&previous, doc, None, None)
        {
            *doc = previous;
            return Err(e);
        }
        Ok(())
    }
}
