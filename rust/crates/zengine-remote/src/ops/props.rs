//! Component properties as the engine describes them ([`Archive`] / [`PropInfo`]): the schema of a component,
//! conversion of CLI values (asset paths, object paths, Euler angles) and setting them with a check that the engine
//! read what was written (its JSON reader silently keeps the old value on a wrong type).

use serde_json::{Map, json};
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Quat, Vec2, Vec3};
use zengine_scene::components::ScriptComponent;
use zengine_scene::{Archive, Component, JsonReader, PropInfo, Scene, Transform};

use super::workspace::{Workspace, find_object};
use crate::error::{CliError, CliResult, Kind, err};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropKind {
    Bool,
    Int,
    Float,
    Text,
    Vector3,
    Vector2,
    Rotation,
    Color,
    Choice,
    Asset,
    Object,
    Raw,
}

impl PropKind {
    pub fn name(self) -> &'static str {
        match self {
            PropKind::Bool => "bool",
            PropKind::Int => "int",
            PropKind::Float => "float",
            PropKind::Text => "string",
            PropKind::Vector3 => "vector3",
            PropKind::Vector2 => "vector2",
            PropKind::Rotation => "quaternion",
            PropKind::Color => "color",
            PropKind::Choice => "enum",
            PropKind::Asset => "asset",
            PropKind::Object => "object",
            PropKind::Raw => "json",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Prop {
    pub info: PropInfo,
    pub kind: PropKind,
    pub choices: Vec<String>,
    /// The value as the scene file stores it.
    pub value: Json,
}

/// Collects the described properties with their current values (as `JsonWriter` writes them).
#[derive(Default)]
struct Collector(Vec<Prop>);

fn fl(v: f32) -> Json {
    Json::from(v)
}

impl Collector {
    fn push(&mut self, p: &PropInfo, kind: PropKind, value: Json) {
        self.0.push(Prop { info: *p, kind, choices: Vec::new(), value });
    }
}

impl Archive for Collector {
    fn reading(&self) -> bool {
        false
    }
    fn bool(&mut self, p: &PropInfo, v: &mut bool) {
        self.push(p, PropKind::Bool, Json::Bool(*v));
    }
    fn int(&mut self, p: &PropInfo, v: &mut i32) {
        self.push(p, PropKind::Int, Json::from(*v));
    }
    fn float(&mut self, p: &PropInfo, v: &mut f32) {
        self.push(p, PropKind::Float, fl(*v));
    }
    fn text(&mut self, p: &PropInfo, v: &mut String) {
        self.push(p, PropKind::Text, Json::String(v.clone()));
    }
    fn vector(&mut self, p: &PropInfo, v: &mut Vec3) {
        self.push(p, PropKind::Vector3, json!([fl(v.x), fl(v.y), fl(v.z)]));
    }
    fn vector2(&mut self, p: &PropInfo, v: &mut Vec2) {
        // Stored like a vector3 with z = 0 (Archive::vector2's default).
        self.push(p, PropKind::Vector2, json!([fl(v.x), fl(v.y), fl(0.0)]));
    }
    fn rotation(&mut self, p: &PropInfo, v: &mut Quat) {
        self.push(p, PropKind::Rotation, json!([fl(v.x), fl(v.y), fl(v.z), fl(v.w)]));
    }
    fn colour(&mut self, p: &PropInfo, v: &mut Color) {
        self.push(p, PropKind::Color, json!([fl(v.r), fl(v.g), fl(v.b), fl(v.a)]));
    }
    fn choice(&mut self, p: &PropInfo, v: &mut i32, names: &[&str]) {
        let s = usize::try_from(*v).ok().and_then(|i| names.get(i)).map_or_else(|| v.to_string(), |n| (*n).to_owned());
        self.0.push(Prop {
            info: *p,
            kind: PropKind::Choice,
            choices: names.iter().map(|n| (*n).to_owned()).collect(),
            value: Json::String(s),
        });
    }
    fn asset_ref(&mut self, p: &PropInfo, v: &mut String) {
        self.push(p, PropKind::Asset, Json::String(v.clone()));
    }
    fn raw(&mut self, p: &PropInfo, v: &mut Json) {
        self.push(p, PropKind::Raw, v.clone());
    }
    fn object_ref(&mut self, p: &PropInfo, v: &mut ObjectId) {
        self.push(p, PropKind::Object, json!({"$ref": *v}));
    }
}

pub fn describe(c: &mut dyn Component) -> Vec<Prop> {
    let mut col = Collector::default();
    c.describe(&mut col);
    col.0
}

pub fn describe_transform(mut t: Transform) -> Vec<Prop> {
    let mut col = Collector::default();
    t.describe(&mut col);
    col.0
}

// ------------------------------------------------------------------------------------------------ JSON Schema

fn number_schema(ty: &str, p: &Prop) -> Map<String, Json> {
    let mut m = Map::new();
    m.insert("type".into(), json!(ty));
    if let Some((lo, hi)) = p.info.range {
        m.insert("minimum".into(), fl(lo));
        m.insert("maximum".into(), fl(hi));
    }
    m
}

fn array_schema(n: usize, min: usize) -> Map<String, Json> {
    let mut m = Map::new();
    m.insert("type".into(), json!("array"));
    m.insert("items".into(), json!({"type": "number"}));
    m.insert("minItems".into(), json!(min));
    m.insert("maxItems".into(), json!(n));
    m
}

/// JSON Schema of one property (with `x-zengine-*` hints: kind, asset type, Inspector range).
pub fn prop_schema(p: &Prop) -> Json {
    let mut m = match p.kind {
        PropKind::Bool => {
            let mut m = Map::new();
            m.insert("type".into(), json!("boolean"));
            m
        }
        PropKind::Int => number_schema("integer", p),
        PropKind::Float => number_schema("number", p),
        PropKind::Text => {
            let mut m = Map::new();
            m.insert("type".into(), json!("string"));
            m
        }
        PropKind::Vector3 => array_schema(3, 3),
        // [x, y] or [x, y, 0].
        PropKind::Vector2 => array_schema(3, 2),
        // A quaternion [x, y, z, w]; the CLI also takes Euler angles in degrees [x, y, z].
        PropKind::Rotation => array_schema(4, 3),
        // [r, g, b] or [r, g, b, a], linear 0..1 (HDR values above 1 allowed).
        PropKind::Color => array_schema(4, 3),
        PropKind::Choice => {
            let mut m = Map::new();
            m.insert("type".into(), json!(["string", "integer"]));
            m.insert("enum".into(), json!(p.choices));
            m
        }
        PropKind::Asset => {
            let mut m = Map::new();
            m.insert("type".into(), json!("string"));
            m.insert(
                "description".into(),
                json!("Asset reference: \"\" (none), a GUID, \"<guid>#sub\", \"builtin:Name\"; the CLI also takes Assets/... paths"),
            );
            m
        }
        PropKind::Object => {
            let mut m = Map::new();
            m.insert("type".into(), json!("object"));
            m.insert("properties".into(), json!({"$ref": {"type": "integer"}}));
            m.insert(
                "description".into(),
                json!("Object reference {\"$ref\": id} (0 = none); the CLI also takes an id or \"@Root/Child\""),
            );
            m
        }
        PropKind::Raw => Map::new(),
    };
    m.insert("default".into(), p.value.clone());
    if let Some(t) = p.info.tooltip {
        let d = match m.get("description").and_then(Json::as_str) {
            Some(prev) => format!("{t}. {prev}"),
            None => t.to_owned(),
        };
        m.insert("description".into(), json!(d));
    }
    if p.info.read_only {
        m.insert("readOnly".into(), json!(true));
    }
    m.insert("x-zengine-kind".into(), json!(p.kind.name()));
    if let Some(a) = p.info.asset_type {
        m.insert("x-zengine-assetType".into(), json!(a));
    }
    if p.info.hidden {
        m.insert("x-zengine-hidden".into(), json!(true));
    }
    if p.info.layer_mask {
        m.insert("x-zengine-layerMask".into(), json!(true));
    }
    if p.info.sorting_layer {
        m.insert("x-zengine-sortingLayer".into(), json!(true));
    }
    Json::Object(m)
}

pub fn props_schema(title: &str, props: &[Prop], extra: &[(&str, Json)]) -> Json {
    let mut properties = Map::new();
    for p in props {
        properties.insert(p.info.name.to_owned(), prop_schema(p));
    }
    for (k, v) in extra {
        properties.insert((*k).to_owned(), v.clone());
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": title,
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    })
}

// ------------------------------------------------------------------------------------------------ values

/// A CLI value: JSON, or a bare word taken as a string (`Player`, `Assets/Mat.mat`).
pub fn parse_value(s: &str) -> Json {
    serde_json::from_str(s).unwrap_or_else(|_| Json::String(s.to_owned()))
}

/// `"x,y,z"` (or a JSON array) as three numbers.
pub fn parse_vec3(s: &str) -> CliResult<Vec3> {
    let parts: Vec<f32> = s
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|p| p.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| CliError::new(Kind::Usage, format!("'{s}' is not x,y,z")))?;
    match parts[..] {
        [x, y, z] => Ok(Vec3::new(x, y, z)),
        _ => err(Kind::Usage, format!("'{s}' is not x,y,z")),
    }
}

fn numbers(v: &Json) -> Option<Vec<f64>> {
    v.as_array()?.iter().map(Json::as_f64).collect()
}

/// An object reference value: `{"$ref": id}`, an id, `"@path"`, or `null` (none).
fn object_value(scene: &Scene, v: &Json, warnings: &mut Vec<String>) -> CliResult<Json> {
    let id = match v {
        Json::Null => 0,
        Json::Number(n) => {
            n.as_u64().ok_or_else(|| CliError::new(Kind::Usage, format!("{v} is not an object id")))? as ObjectId
        }
        Json::String(s) => find_object(scene, s)?,
        Json::Object(o) => match o.get("$ref").and_then(Json::as_u64) {
            Some(id) => id as ObjectId,
            None => return err(Kind::Usage, format!("{v} is not an object reference {{\"$ref\": id}}")),
        },
        _ => return err(Kind::Usage, format!("{v} is not an object reference")),
    };
    if id != 0 && scene.get(id).is_none() {
        warnings.push(format!("No object with id {id} in the scene"));
    }
    Ok(json!({"$ref": id}))
}

/// Free-form JSON: `Assets/...` strings become GUIDs (`{"$asset": guid}` in C# script fields, `script`),
/// `"@Root/Child"` strings object references.
pub fn convert_raw(ws: &Workspace, scene: &Scene, v: &Json, script: bool, warnings: &mut Vec<String>) -> Json {
    match v {
        Json::String(s) if s.starts_with("Assets/") || s.starts_with("Packages/") => {
            match ws.asset_value(s, None, warnings) {
                Ok(g) if script => json!({"$asset": g}),
                Ok(g) => Json::String(g),
                Err(e) => {
                    warnings.push(format!("{}; kept as text", e.message));
                    v.clone()
                }
            }
        }
        Json::String(s) if s.starts_with('@') && s.len() > 1 => match find_object(scene, s) {
            Ok(id) => json!({"$ref": id}),
            Err(_) => {
                warnings.push(format!("No object '{s}' in the scene; kept as text"));
                v.clone()
            }
        },
        Json::Array(a) => Json::Array(a.iter().map(|x| convert_raw(ws, scene, x, script, warnings)).collect()),
        Json::Object(o) if !o.contains_key("$ref") && !o.contains_key("$asset") => {
            Json::Object(o.iter().map(|(k, x)| (k.clone(), convert_raw(ws, scene, x, script, warnings))).collect())
        }
        _ => v.clone(),
    }
}

/// The value to store for `p`: conversions the CLI offers, and the form the engine writes back (to compare with).
pub fn convert(ws: &Workspace, scene: &Scene, p: &Prop, v: &Json, warnings: &mut Vec<String>) -> CliResult<Json> {
    let bad = |what: &str| CliError::new(Kind::ValidationFailed, format!("'{}' expects {what}, got {v}", p.info.name));
    let out = match p.kind {
        PropKind::Asset => match v {
            Json::String(s) => Json::String(ws.asset_value(s, p.info.asset_type, warnings)?),
            Json::Null => Json::String(String::new()),
            _ => return Err(bad("an asset reference (string)")),
        },
        PropKind::Object => object_value(scene, v, warnings)?,
        PropKind::Raw => convert_raw(ws, scene, v, false, warnings),
        PropKind::Vector2 => match numbers(v).as_deref() {
            Some([x, y]) | Some([x, y, _]) => json!([*x as f32, *y as f32, 0.0f32]),
            _ => return Err(bad("[x, y]")),
        },
        PropKind::Vector3 => match numbers(v).as_deref() {
            Some([x, y, z]) => json!([*x as f32, *y as f32, *z as f32]),
            _ => return Err(bad("[x, y, z]")),
        },
        PropKind::Color => match numbers(v).as_deref() {
            Some([r, g, b]) => json!([*r as f32, *g as f32, *b as f32, 1.0f32]),
            Some([r, g, b, a]) => json!([*r as f32, *g as f32, *b as f32, *a as f32]),
            _ => return Err(bad("[r, g, b] or [r, g, b, a]")),
        },
        PropKind::Rotation => match numbers(v).as_deref() {
            Some([x, y, z]) => {
                let q = Quat::euler(Vec3::new(*x as f32, *y as f32, *z as f32));
                json!([q.x, q.y, q.z, q.w])
            }
            Some([x, y, z, w]) => json!([*x as f32, *y as f32, *z as f32, *w as f32]),
            _ => return Err(bad("Euler angles [x, y, z] in degrees or a quaternion [x, y, z, w]")),
        },
        PropKind::Choice => match v {
            Json::String(s) if p.choices.iter().any(|c| c == s) => v.clone(),
            Json::Number(n) => match n.as_u64().and_then(|i| p.choices.get(i as usize)) {
                Some(c) => Json::String(c.clone()),
                None => return Err(bad(&format!("one of {}", p.choices.join(", ")))),
            },
            _ => return Err(bad(&format!("one of {}", p.choices.join(", ")))),
        },
        PropKind::Bool | PropKind::Int | PropKind::Float | PropKind::Text => v.clone(),
    };
    if let (Some((lo, hi)), Some(x)) = (p.info.range, out.as_f64())
        && (x < lo as f64 || x > hi as f64)
    {
        warnings.push(format!("'{}' = {x} is outside the Inspector range {lo}..{hi}", p.info.name));
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ targets

/// A component of an object: its Transform, or a component by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Transform,
    Component(ObjectId),
}

/// The type a component is addressed by: its registered name, or the C# class of a Script component.
pub fn display_type(scene: &Scene, cid: ObjectId) -> String {
    match scene.component(cid) {
        Some(e) => match e.data.downcast_ref::<ScriptComponent>() {
            Some(s) if !s.script_type.is_empty() => s.script_type.clone(),
            _ => e.data.type_name().to_owned(),
        },
        None => String::new(),
    }
}

fn script_matches(script_type: &str, wanted: &str) -> bool {
    script_type == wanted || script_type.rsplit('.').next() == Some(wanted)
}

/// The component `ty` of `go`: "Transform", a registered type ("Light", "Light#2" for the second), "Script", or a
/// C# class name (a Script component running that class).
pub fn find_target(scene: &Scene, go: ObjectId, ty: &str) -> CliResult<Target> {
    let (name, nth) = match ty.rsplit_once('#') {
        Some((n, i)) if i.parse::<usize>().is_ok_and(|i| i >= 1) => (n, i.parse::<usize>().unwrap_or(1)),
        _ => (ty, 1),
    };
    if name == Transform::TYPE_NAME {
        return Ok(Target::Transform);
    }
    let comps = scene.get(go).map(|g| g.components().to_vec()).unwrap_or_default();
    let hit = comps
        .iter()
        .copied()
        .filter(|&c| {
            let Some(e) = scene.component(c) else { return false };
            if e.data.type_name() == name {
                return true;
            }
            e.data.downcast_ref::<ScriptComponent>().is_some_and(|s| script_matches(&s.script_type, name))
        })
        .nth(nth - 1);
    match hit {
        Some(c) => Ok(Target::Component(c)),
        None => {
            let mut have = vec!["Transform".to_string()];
            have.extend(comps.iter().map(|&c| display_type(scene, c)));
            err(Kind::NotFound, format!("The object has no {ty} component (it has: {})", have.join(", ")))
        }
    }
}

pub fn target_props(scene: &mut Scene, go: ObjectId, t: Target) -> Vec<Prop> {
    match t {
        Target::Transform => describe_transform(*scene.transform(go)),
        Target::Component(c) => scene.component_mut(c).map(|e| describe(&mut e.data)).unwrap_or_default(),
    }
}

fn read_into(scene: &mut Scene, go: ObjectId, t: Target, props: &Json) {
    match t {
        Target::Transform => scene.transform_mut(go).describe(&mut JsonReader::new(props)),
        Target::Component(c) => {
            if let Some(e) = scene.component_mut(c) {
                e.data.describe(&mut JsonReader::new(props));
            }
        }
    }
}

fn is_script(scene: &Scene, t: Target) -> bool {
    matches!(t, Target::Component(c) if scene.component(c).is_some_and(|e| e.data.is::<ScriptComponent>()))
}

/// What `set_props` changed: (property, old value, new value).
pub type Changes = Vec<(String, Json, Json)>;

/// Sets properties of a component. For Script components the names are script fields (`fields.<name>`), unless
/// they are `scriptType` / `fields` themselves; `enabled` turns the component on or off. Values the engine would
/// read differently fail with `VALIDATION_FAILED` (`force`: kept with a warning).
pub fn set_props(
    ws: &Workspace,
    scene: &mut Scene,
    go: ObjectId,
    t: Target,
    values: &Map<String, Json>,
    force: bool,
    warnings: &mut Vec<String>,
) -> CliResult<Changes> {
    let script = is_script(scene, t);
    let schema = target_props(scene, go, t);
    let mut changes = Vec::new();
    let mut input = Map::new();
    let mut expected = Map::new();
    let mut fields = Map::new();
    for (k, v) in values {
        if k == "enabled" && !schema.iter().any(|p| p.info.name == "enabled") {
            let Target::Component(c) = t else { return err(Kind::Usage, "The Transform cannot be disabled") };
            let Some(b) = v.as_bool() else { return err(Kind::ValidationFailed, "'enabled' expects true or false") };
            let Some(e) = scene.component_mut(c) else {
                return err(Kind::NotFound, "Component no longer exists");
            };
            changes.push(("enabled".into(), Json::Bool(e.enabled), Json::Bool(b)));
            e.enabled = b;
            continue;
        }
        if script && k != "scriptType" && k != "fields" {
            let name = k.strip_prefix("fields.").unwrap_or(k);
            fields.insert(name.to_owned(), convert_raw(ws, scene, v, true, warnings));
            continue;
        }
        let Some(p) = schema.iter().find(|p| p.info.name == k) else {
            let known: Vec<&str> = schema.iter().map(|p| p.info.name).collect();
            return err(Kind::NotFound, format!("No property '{k}'; known: {}", known.join(", ")));
        };
        if p.info.read_only {
            return err(Kind::ValidationFailed, format!("'{k}' is read-only"));
        }
        let value = convert(ws, scene, p, v, warnings)?;
        input.insert(k.clone(), value.clone());
        expected.insert(k.clone(), value);
    }
    if !fields.is_empty() {
        let Target::Component(c) = t else { return err(Kind::Internal, "Scripts are components") };
        let Some(sc) = scene.get_as_mut::<ScriptComponent>(c) else {
            return err(Kind::NotFound, "Script component no longer exists");
        };
        if !sc.fields.is_object() {
            sc.fields = Json::Object(Map::new());
        }
        let class = sc.script_type.clone();
        if let Some(obj) = sc.fields.as_object_mut() {
            for (k, v) in fields {
                let old = obj.insert(k.clone(), v.clone()).unwrap_or(Json::Null);
                changes.push((format!("fields.{k}"), old, v));
            }
        }
        warnings.push(format!(
            "Fields of the C# script {class} are not checked offline (their types are only known when the scripts \
             run); misspelled names are kept and ignored by the script"
        ));
    }
    if input.is_empty() {
        return Ok(changes);
    }
    let before = target_props(scene, go, t);
    read_into(scene, go, t, &Json::Object(input));
    let after = target_props(scene, go, t);
    for (k, want) in &expected {
        let got = after.iter().find(|p| p.info.name == k).map(|p| p.value.clone()).unwrap_or(Json::Null);
        let old = before.iter().find(|p| p.info.name == k).map(|p| p.value.clone()).unwrap_or(Json::Null);
        if !super::project::same_value(&got, want) {
            let msg = format!("The engine read '{k}' as {got}, not {want}");
            if !force {
                return err(
                    Kind::ValidationFailed,
                    format!("{msg}; nothing written (--force saves what the engine read)"),
                );
            }
            warnings.push(msg);
        }
        changes.push((k.clone(), old, got));
    }
    Ok(changes)
}
