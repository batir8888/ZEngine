//! Machine-readable recipe grammar and a non-writing preflight. Use the same
//! enum and serde names as the builder, including flattened selector fields.
use crate::{
    ModelDocument, ModelError, Result,
    recipe::{Recipe, RecipeStep, execute_recipe, execute_step},
    select,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const VERSION: u32 = 1;
static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    let mut schema = serde_json::to_value(schemars::schema_for!(Recipe)).expect("serializable model schema");
    schema["$id"] = json!(format!("urn:zengine:model:recipe:{VERSION}"));
    schema["properties"]["schema_version"] = json!({"const":VERSION,"default":VERSION});
    schema["properties"]["auto_smooth_deg"]["minimum"] = json!(0);
    schema["properties"]["auto_smooth_deg"]["maximum"] = json!(180);
    schema["unevaluatedProperties"] = json!(false);
    // A project brush supplies the mode for partial per-stroke overrides.
    schema["$defs"]["Placement"].as_object_mut().unwrap().remove("required");
    for name in ["Stroke", "PbrPaint"] {
        let owner = &mut schema["$defs"][name];
        owner["if"] = json!({"properties":{"brush":{"type":"null"}}});
        owner["then"] = json!({"properties":{"stroke":{"required":["mode"]}}});
    }
    for step in schema["$defs"]["RecipeStep"]["oneOf"].as_array_mut().expect("tagged steps") {
        step["unevaluatedProperties"] = json!(false);
    }
    generators(&mut schema);
    schema["x-zengine-units"] = json!({"length":"m","angle":"deg","project_paint":"frame pixels","time":"s"});
    schema
});

/// Reuse the normal recipe grammar, including each primitive discriminator,
/// while allowing expressions only at numeric positions in a generator.
fn generators(schema: &mut Value) {
    type Defs = serde_json::Map<String, Value>;

    fn expressions(node: &mut Value, defs: &Defs, cloned: &mut Defs) {
        let numeric = |ty: &Value| matches!(ty.as_str(), Some("number" | "integer"));
        if numeric(&node["type"]) || node["type"].as_array().is_some_and(|a| a.iter().any(numeric)) {
            *node = json!({"anyOf":[node,{"type":"string","pattern":"^=.+"}]});
            return;
        }
        if let Some(key) = node["$ref"].as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
            let name = format!("Parametric{key}");
            if !cloned.contains_key(&name) {
                let mut target = defs[key].clone();
                cloned.insert(name.clone(), Value::Null);
                expressions(&mut target, defs, cloned);
                cloned.insert(name.clone(), target);
            }
            node["$ref"] = json!(format!("#/$defs/{name}"));
        }
        match node {
            Value::Object(o) => {
                for child in o.values_mut() {
                    expressions(child, defs, cloned);
                }
            }
            Value::Array(a) => {
                for child in a {
                    expressions(child, defs, cloned);
                }
            }
            _ => {}
        }
    }

    let defs = schema["$defs"].as_object_mut().unwrap();
    let mut cloned = Defs::new();
    let mut choices = Vec::new();
    for op in defs["RecipeStep"]["oneOf"].as_array().unwrap() {
        if !op["properties"]["op"]["const"].as_str().is_some_and(|s| crate::assembly::GENERATORS.contains(&s)) {
            continue;
        }
        let mut step = op.clone();
        if let Some(key) = step["$ref"].as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
            let refer = &defs[key];
            step.as_object_mut().unwrap().remove("$ref");
            step["properties"].as_object_mut().unwrap().extend(refer["properties"].as_object().unwrap().clone());
            step["required"]
                .as_array_mut()
                .unwrap()
                .extend(refer["required"].as_array().into_iter().flatten().cloned());
        }
        step["properties"].as_object_mut().unwrap().remove("name");
        step["required"].as_array_mut().unwrap().retain(|v| v != "name");
        expressions(&mut step, defs, &mut cloned);
        choices.push(step);
    }
    defs.extend(cloned);
    defs.insert("Generator".into(), json!({"oneOf":choices}));
    let generator = json!({"$ref":"#/$defs/Generator"});
    if let Some(define) = defs.get_mut("Define") {
        define["properties"]["generator"] = generator;
    } else if let Some(define) = defs.get_mut("RecipeStep").unwrap()["oneOf"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["properties"]["op"]["const"] == "define")
    {
        define["properties"]["generator"] = generator;
    }
}

pub fn recipe_schema() -> &'static Value {
    &SCHEMA
}

#[derive(Serialize, Debug)]
pub struct Diagnostic {
    path: String,
    code: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    suggestion: Option<String>,
}

fn error(path: &str, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic { path: path.to_string(), code, message: message.into(), suggestion: None }
}

fn distance(a: &str, b: &str) -> usize {
    let mut costs = (0..=b.len()).collect::<Vec<_>>();
    for (i, c) in a.bytes().enumerate() {
        let mut last = i;
        costs[0] = i + 1;
        for (j, d) in b.bytes().enumerate() {
            let prev = costs[j + 1];
            costs[j + 1] = (last + usize::from(c != d)).min(prev.min(costs[j]) + 1);
            last = prev;
        }
    }
    costs[b.len()]
}

fn suggestion<'a>(key: &str, names: impl Iterator<Item = &'a str>) -> Option<String> {
    if key.len() > 128 {
        return None;
    }
    names.map(|s| (distance(key, s), s)).min().filter(|(d, _)| *d <= 3).map(|(_, s)| s.to_owned())
}

// Resolve only alternatives applicable to this discriminator. Flattened
// structs share an object with the containing enum, so inspect their union.
fn branches<'a>(schema: &'a Value, value: &Value, out: &mut Vec<&'a Value>) {
    if let Some(props) = schema["properties"].as_object()
        && props.iter().any(|(key, s)| s.get("const").is_some_and(|c| value.get(key).is_some_and(|v| v != c)))
    {
        return;
    }
    if let Some(id) = schema["$ref"].as_str().and_then(|r| r.strip_prefix("#/$defs/")) {
        branches(&SCHEMA["$defs"][id], value, out);
    }
    out.push(schema);
    for combiner in ["oneOf", "anyOf", "allOf"] {
        if let Some(variants) = schema[combiner].as_array() {
            for v in variants {
                branches(v, value, out);
            }
        }
    }
}

fn fields(schema: &Value, value: &Value, path: &str, issues: &mut Vec<Diagnostic>) {
    if issues.len() >= 64 || !(value.is_array() || value.is_object()) {
        return;
    }
    let mut schemas = Vec::new();
    branches(schema, value, &mut schemas);
    if let Some(obj) = value.as_object() {
        let props = schemas.iter().filter_map(|s| s["properties"].as_object()).collect::<Vec<_>>();
        let extra = schemas.iter().find_map(|s| s.get("additionalProperties").filter(|p| p.is_object()));
        for (key, child) in obj {
            let at = format!("{path}.{key}");
            if let Some(v) = props.iter().find_map(|p| p.get(key)).or(extra) {
                fields(v, child, &at, issues);
            } else if !props.is_empty() {
                let mut issue = error(&at, "unknown_field", format!("unknown field '{key}'"));
                issue.suggestion = suggestion(key, props.iter().flat_map(|p| p.keys().map(String::as_str)));
                issues.push(issue);
            }
            if issues.len() >= 64 {
                break;
            }
        }
    } else if let Some(array) = value.as_array()
        && let Some(item) = schemas.iter().find_map(|s| s.get("items").filter(|v| v.is_object()))
    {
        for (i, child) in array.iter().enumerate().filter(|(_, v)| v.is_array() || v.is_object()) {
            fields(item, child, &format!("{path}[{i}]"), issues);
            if issues.len() >= 64 {
                break;
            }
        }
    }
}

pub(crate) fn check_generator(generator: &Value) -> Result<()> {
    let mut issues = Vec::new();
    fields(&SCHEMA["$defs"]["RecipeStep"], generator, "generator", &mut issues);
    if let Some(issue) = issues.first() {
        return Err(ModelError::invalid(format!("{}: {}", issue.path, issue.message)));
    }
    Ok(())
}

fn selectors(doc: &ModelDocument, raw: &Value) -> Result<()> {
    for name in ["faces", "verts", "edge", "edges", "query", "faces_a", "faces_b", "to", "side"] {
        let Some(q) = raw.get(name).filter(|v| v.is_object()) else { continue };
        let kind = match (name, raw["op"].as_str()) {
            ("query", Some("tag_faces")) | ("faces", _) => 0,
            ("query", Some("tag_edges")) | ("edge" | "edges", _) => 1,
            ("query", Some("tag_verts")) | ("verts", _) => 2,
            ("faces_a" | "faces_b", Some("bridge_faces")) => 0,
            ("to", Some("slide")) => 2,
            ("side", Some("slide")) => 0,
            _ => continue,
        };
        let m = &doc.part_or_default(raw["part"].as_str())?.mesh;
        let invalid = |e: serde_json::Error| ModelError::invalid(format!("{name}: {e}"));
        let count = match kind {
            0 => select::select_faces(m, &serde_json::from_value(q.clone()).map_err(invalid)?)?.len(),
            1 => select::select_edges(m, &serde_json::from_value(q.clone()).map_err(invalid)?)?.len(),
            _ => select::select_verts(m, &serde_json::from_value(q.clone()).map_err(invalid)?)?.len(),
        };
        if let Some(ids) = q["ids"].as_array() {
            for id in ids {
                let id = id.as_u64().unwrap_or(u64::MAX) as u32;
                let missing = match kind {
                    0 => m.face(crate::FaceId(id)).is_none(),
                    1 => m.edge(crate::EdgeId(id)).is_none(),
                    _ => m.vert(crate::VertId(id)).is_none(),
                };
                if missing {
                    return Err(ModelError::selection(format!("{name}: missing id {id}")));
                }
            }
        }
        if count == 0 && q["expect"] != 0 && q["expect"]["min"] != 0 {
            return Err(ModelError::selection(format!("{name}: selector matched nothing")));
        }
    }
    Ok(())
}

pub fn validate(raw: &Value) -> Value {
    validate_in(std::path::Path::new("."), raw)
}

pub fn validate_in(root: &std::path::Path, raw: &Value) -> Value {
    let mut brushes = crate::brush::Resolver::new(root);
    let mut issues = Vec::new();
    let mut checked = 0;
    if let Some(version) = raw.get("schema_version")
        && version != VERSION
    {
        issues.push(error("$.schema_version", "version", format!("expected recipe schema version {VERSION}")));
    }
    fields(&SCHEMA, raw, "$", &mut issues);
    let mut header = raw.clone();
    if let Some(steps) = header.get_mut("steps").filter(|v| v.is_array()) {
        *steps = json!([]);
    }
    let mut doc = match serde_json::from_value::<Recipe>(header) {
        Ok(r) if !(0.0..=180.).contains(&r.auto_smooth_deg) => {
            issues.push(error("$.auto_smooth_deg", "units", "use degrees in 0..180"));
            None
        }
        Ok(r) => execute_recipe(&r).map_err(|e| issues.push(error("$", e.code, e.message))).ok().map(|(d, _)| d),
        Err(e) => {
            issues.push(error("$", "type", e.to_string()));
            None
        }
    };
    if let Some(steps) = raw["steps"].as_array() {
        for (i, item) in steps.iter().enumerate() {
            let path = format!("$.steps[{i}]");
            let mut input = item.clone();
            if let Err(e) = brushes.step(&mut input) {
                issues.push(error(&format!("{path}.brush"), e.code, e.message));
                doc = None;
                if issues.len() >= 64 {
                    break;
                }
                continue;
            }
            let step = match serde_json::from_value::<RecipeStep>(input) {
                Ok(step) => step,
                Err(e) => {
                    let mut issue = error(&path, "step", e.to_string());
                    if let Some(op) = item["op"].as_str()
                        && let Some(entries) = SCHEMA["$defs"]["RecipeStep"]["oneOf"].as_array()
                    {
                        let names = entries.iter().filter_map(|v| v["properties"]["op"]["const"].as_str());
                        issue.suggestion = suggestion(op, names).filter(|s| s != op);
                    }
                    issues.push(issue);
                    doc = None;
                    if issues.len() >= 64 {
                        break;
                    }
                    continue;
                }
            };
            if let Some(doc) = doc.as_mut()
                && issues.is_empty()
            {
                let check = selectors(doc, item).and_then(|_| execute_step(doc, i, &step));
                if let Err(e) = check {
                    issues.push(error(&path, e.code, e.message));
                } else {
                    checked += 1;
                }
            }
        }
    }
    json!({"passed":issues.is_empty(),"schema_version":VERSION,"checked_steps":checked,"issues":issues})
}
