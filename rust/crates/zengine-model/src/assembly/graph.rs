use super::{Mate, generated, instantiate, mate, parameters::Environment};
use crate::{ModelDocument, ModelError, Result, hardware::EditStack};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Edges = BTreeMap<String, BTreeSet<String>>;

pub(super) struct Plan {
    pub env: Environment,
    pub order: Vec<String>,
    pub dependencies: Edges,
    inputs: Edges,
    generators: BTreeMap<String, Value>,
    parents: BTreeMap<String, String>,
    mates: BTreeMap<String, Vec<Mate>>,
}

fn sorted(dependencies: &Edges) -> Result<Vec<String>> {
    let mut remaining = BTreeMap::new();
    let mut outgoing = BTreeMap::<&str, Vec<&str>>::new();
    let mut ready = BTreeSet::new();
    for (name, inputs) in dependencies {
        if inputs.is_empty() {
            ready.insert(name.as_str());
        }
        remaining.insert(name.as_str(), inputs.len());
        for input in inputs {
            if !dependencies.contains_key(input) {
                return Err(ModelError::not_found(format!("part '{name}' depends on missing '{input}'")));
            }
            outgoing.entry(input).or_default().push(name);
        }
    }
    let mut order = Vec::new();
    while let Some(name) = ready.pop_first() {
        order.push(name.to_owned());
        if let Some(children) = outgoing.get(name) {
            for &child in children {
                let n = remaining.get_mut(child).unwrap();
                *n -= 1;
                if *n == 0 {
                    ready.insert(child);
                }
            }
        }
    }
    if order.len() != dependencies.len() {
        let blocked = remaining.iter().filter(|(_, count)| **count != 0).map(|(&n, _)| n).collect::<Vec<_>>();
        return Err(ModelError::invalid(format!("cyclic part dependencies: {}", blocked.join(", "))));
    }
    Ok(order)
}

fn expand(name: &str, raw: &Value, env: &Environment) -> Result<Value> {
    let mut input = raw.clone();
    if !input["op"].as_str().is_some_and(|s| super::GENERATORS.contains(&s)) || input.get("name").is_some() {
        return Err(ModelError::invalid(format!("generator '{name}' needs a supported part operation without a name")));
    }
    env.expand(&mut input, "")?;
    input["name"] = json!(name);
    crate::schema::check_generator(&input)?;
    Ok(input)
}

impl Plan {
    pub fn build(doc: &ModelDocument) -> Result<Self> {
        let assembly = &doc.designs.assembly;
        let env = Environment::new(&assembly.parameters)?;
        let mut inputs = Edges::new();
        let mut parents = BTreeMap::new();
        let mut generators = BTreeMap::new();
        for p in &doc.parts {
            if inputs.insert(p.name.clone(), BTreeSet::new()).is_some() {
                return Err(ModelError::invalid(format!("duplicate assembly part '{}'", p.name)));
            }
            if let Some(parent) = &p.parent
                && !assembly.linked(&p.name)
            {
                parents.insert(p.name.clone(), parent.clone());
            }
        }
        for (name, source) in &assembly.definitions {
            generators.insert(name.clone(), expand(name, source, &env)?);
        }
        for (name, instance) in &assembly.instances {
            inputs.entry(name.clone()).or_default().insert(instance.source.clone());
            if !instance.parameters.is_empty() {
                let source = assembly.definitions.get(&instance.source).ok_or_else(|| {
                    ModelError::invalid(format!("instance '{name}' needs a defined generator for local parameters"))
                })?;
                let local = env.variant(&assembly.parameters, &instance.parameters)?;
                generators.insert(name.clone(), expand(name, source, &local)?);
            }
        }
        for (name, stack) in &doc.designs.stacks {
            if assembly.linked(name) {
                continue;
            }
            let deps = inputs.get_mut(name).ok_or_else(|| ModelError::not_found(format!("missing stack '{name}'")))?;
            deps.insert(stack.base.clone());
            deps.extend(stack.cutters.iter().map(|c| c.part.clone()));
        }
        for (name, raw) in &generators {
            let deps = inputs.entry(name.clone()).or_default();
            if let Some(parent) = raw["parent"].as_str()
                && !assembly.instances.contains_key(name)
            {
                parents.insert(name.clone(), parent.into());
            }
            for key in ["project", "base"] {
                if let Some(input) = raw[key].as_str() {
                    deps.insert(input.into());
                }
            }
            if let Some(cutters) = raw["cutters"].as_array() {
                for cutter in cutters {
                    if let Some(input) = cutter["part"].as_str() {
                        deps.insert(input.into());
                    }
                }
            }
        }
        let mut dependencies = inputs.clone();
        for (child, parent) in &parents {
            dependencies.get_mut(child).unwrap().insert(parent.clone());
        }
        let mut mates = BTreeMap::<String, Vec<Mate>>::new();
        for mount in assembly.mounts.values() {
            if !dependencies.contains_key(&mount.part) {
                return Err(ModelError::not_found(format!("missing part '{}' for mount '{}'", mount.part, mount.name)));
            }
        }
        let owner = |name: &str| {
            assembly
                .mounts
                .get(name)
                .map(|m| m.part.clone())
                .ok_or_else(|| ModelError::not_found(format!("unknown mount '{name}'")))
        };
        for mate in assembly.mates.values() {
            let moving = owner(&mate.moving)?;
            let target = owner(&mate.target)?;
            dependencies.get_mut(&moving).unwrap().insert(target);
            mates.entry(moving).or_default().push(mate.clone());
        }
        let order = sorted(&dependencies)?;
        Ok(Self { env, order, dependencies, inputs, generators, parents, mates })
    }
}

pub(super) fn propagate(before: &ModelDocument, doc: &mut ModelDocument, edited: Option<&str>) -> Result<Vec<String>> {
    let plan = Plan::build(doc)?;
    let previous = Plan::build(before)?;
    let mut dirty = BTreeSet::new();
    let mut geometry_changed = BTreeSet::new();
    let mut changed = Vec::new();
    for name in &plan.order {
        let old = before.part(name);
        let instance = doc.designs.assembly.instances.get(name).cloned();
        let generator = plan.generators.get(name);
        let direct = old.zip(doc.part(name)).is_some_and(|(a, b)| a.mesh != b.mesh);
        let linked = doc.designs.assembly.linked(name) || doc.designs.stacks.contains_key(name);
        if direct && linked && edited != Some(name.as_str()) {
            doc.designs.assembly.edited.insert(name.clone());
        }
        let source_dirty = plan.inputs[name].iter().any(|id| {
            if let Some(inst) = instance.as_ref()
                && &inst.source == id
            {
                // A local variant already has its own expanded generator.
                inst.parameters.is_empty() && geometry_changed.contains(id)
            } else {
                dirty.contains(id)
            }
        });
        let instance_dirty =
            instance.as_ref().is_some_and(|new| before.designs.assembly.instances.get(name) != Some(new));
        let regenerate = linked && (instance_dirty || source_dirty || generator != previous.generators.get(name));
        if regenerate {
            if doc.designs.assembly.edited.contains(name) {
                return Err(ModelError::selection(format!("'{name}' has direct edits, detach it before rebuilding")));
            }
            if let Some(inst) = instance.as_ref() {
                instantiate(doc, inst, generator)?;
            } else if let Some(generator) = generator {
                generated(doc, name, generator)?;
            } else {
                EditStack { part: name.clone(), cutters: None, quadrangulate: None }.apply(doc)?;
            }
        }

        if let Some(mates) = plan.mates.get(name) {
            mate::solve(doc, name, mates, &plan.env)?;
        }
        let current = doc.part_or_default(Some(name))?;
        let moved = old.is_none_or(|p| {
            p.position != current.position
                || p.rotation_deg != current.rotation_deg
                || p.scale != current.scale
                || p.parent != current.parent
        });
        let geometry = regenerate || direct || old.is_none_or(|p| p.modifiers != current.modifiers);
        if geometry {
            geometry_changed.insert(name.clone());
        }
        let inherited = plan.parents.get(name).is_some_and(|parent| dirty.contains(parent));
        // A cutter can move without changing the triangle positions (e.g. a
        // redundant punch). Its dependent attachment still needs to move.
        if geometry || moved || inherited || edited == Some(name.as_str()) {
            dirty.insert(name.clone());
            if regenerate || moved && old.is_some() || inherited {
                changed.push(name.clone());
            }
        }
    }
    for mount in doc.designs.assembly.mounts.values() {
        mount.resolve(doc)?;
    }
    Ok(changed)
}
