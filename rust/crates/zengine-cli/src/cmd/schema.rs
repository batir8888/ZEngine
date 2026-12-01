//! `zengine schema ...`: what components and scene files look like, from the engine's own property descriptions;
//! C# script classes and the C# API from the loaded code (in an editor, see [`super::live::run_scripts_method`]).

use serde_json::json;
use zengine_core::Json;
use zengine_scene::components::{ScriptComponent, register_builtin_components};
use zengine_scene::{ComponentRegistry, Transform};

use crate::cli::{Global, SchemaCmd};
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::props::{describe, describe_transform, props_schema};

pub fn run(g: &Global, cmd: &SchemaCmd, out: &Out) -> CliResult<Report> {
    register_builtin_components();
    match cmd {
        SchemaCmd::Components => components(),
        SchemaCmd::Component { type_name } => component(type_name),
        SchemaCmd::Scene => {
            Ok(Report::new(scene_schema()).human(serde_json::to_string_pretty(&scene_schema()).unwrap_or_default()))
        }
        SchemaCmd::Script { class } => {
            super::live::run_scripts_method(g, "schema.script", json!({"class": class}), out)
        }
        SchemaCmd::Api { out: file, project_code, filter } => {
            let r = super::live::run_scripts_method(
                g,
                "schema.api",
                json!({"projectCode": project_code, "filter": filter}),
                out,
            )?;
            let Some(file) = file else { return Ok(r) };
            let text = serde_json::to_string_pretty(&r.data).unwrap_or_default();
            zengine_core::files::write_text_file(file, &text)
                .map_err(|e| CliError::new(Kind::Internal, format!("Cannot write {}: {e}", file.display())))?;
            let types = r.data["types"].as_array().map_or(0, Vec::len);
            Ok(Report::new(json!({"out": file.display().to_string(), "types": types}))
                .human(format!("Wrote {types} type(s) to {}", file.display()))
                .warnings(r.warnings))
        }
    }
}

fn components() -> CliResult<Report> {
    let mut list = vec![json!({
        "name": "Transform",
        "addable": false,
        "note": "every object has one (position, rotation, scale)",
        "props": describe_transform(Transform::default()).len(),
    })];
    let mut human = String::from("Transform (every object)\n");
    for name in ComponentRegistry::addable_names() {
        let Some(mut c) = ComponentRegistry::create(&name) else { continue };
        let props = describe(c.as_mut());
        let family = c.family();
        human += &format!("{name}{}\n", family.map(|f| format!(" ({f})")).unwrap_or_default());
        list.push(json!({
            "name": name,
            "addable": true,
            "family": family,
            "canDisable": c.can_disable(),
            "props": props.len(),
        }));
    }
    list.push(json!({
        "name": "Script",
        "addable": false,
        "note": "a C# behaviour: add it by its class name (`zengine scene component add <object> <Class>`)",
        "props": 2,
    }));
    human += "Script (add by C# class name)";
    Ok(Report::new(json!({"components": list})).human(human))
}

fn component(name: &str) -> CliResult<Report> {
    let (props, family, can_disable, note) = if name == Transform::TYPE_NAME {
        (
            describe_transform(Transform::default()),
            None,
            false,
            Some("Rotation also accepts Euler angles [x, y, z] in degrees"),
        )
    } else if name == "Script" {
        let mut s = ScriptComponent::default();
        (
            describe(&mut s),
            None,
            true,
            Some("Fields of C# scripts are only known when the scripts run; set them by name"),
        )
    } else {
        let Some(mut c) = ComponentRegistry::create(name) else {
            let mut known = vec!["Transform".to_string()];
            known.extend(ComponentRegistry::addable_names());
            known.push("Script".into());
            return err(Kind::NotFound, format!("No component type '{name}'; known: {}", known.join(", ")));
        };
        (describe(c.as_mut()), c.family(), c.can_disable(), None)
    };
    let schema = props_schema(name, &props, &[]);
    let mut human = format!("{name}{}\n", family.map(|f| format!(" ({f})")).unwrap_or_default());
    human.extend(props.iter().map(|p| {
        format!(
            "  {:<24} {:<10} = {}{}\n",
            p.info.name,
            p.kind.name(),
            p.value,
            p.info.asset_type.map(|a| format!("  ({a})")).unwrap_or_default()
        )
    }));
    let data = json!({
        "type": name,
        "family": family,
        "canDisable": can_disable,
        "note": note,
        "schema": schema,
    });
    Ok(Report::new(data).human(human))
}

fn scene_schema() -> Json {
    let num_array =
        |n: usize, min: usize| json!({"type": "array", "items": {"type": "number"}, "minItems": min, "maxItems": n});
    let component = json!({
        "type": "object",
        "required": ["type", "props"],
        "properties": {
            "type": {"type": "string", "description": "Component type (`zengine schema components`); Transform comes first"},
            "enabled": {"type": "boolean", "default": true},
            "props": {"type": "object", "description": "Properties (`zengine schema component <Type>`)"},
        },
    });
    let object = json!({
        "type": "object",
        "required": ["id", "name", "parent", "components"],
        "properties": {
            "id": {"type": "integer", "minimum": 1, "description": "Unique in the file; {\"$ref\": id} points here"},
            "name": {"type": "string"},
            "active": {"type": "boolean", "default": true},
            "tag": {"type": "string", "default": "Untagged"},
            "layer": {"type": "integer", "default": 0},
            "static": {"type": "integer", "default": 0, "description": "Static flags bit mask"},
            "parent": {"type": "integer", "description": "Parent object id, 0 for a root; parents come before children"},
            "prefab": {
                "type": "object",
                "description": "Link of a prefab instance object",
                "properties": {
                    "asset": {"type": "string", "description": "GUID of the .prefab"},
                    "src": {"type": "integer", "description": "Id of the object in the prefab file"},
                    "root": {"type": "boolean"},
                    "overrides": {"type": "array", "items": {"type": "string"}, "description": "\"Type.property\" values that differ from the asset"},
                    "removed": {"type": "array", "items": {"type": "integer"}},
                },
            },
            "components": {"type": "array", "items": {"$ref": "#/$defs/component"}},
        },
    });
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ZEngine scene / prefab file",
        "type": "object",
        "required": ["format", "objects"],
        "properties": {
            "format": {"enum": ["zengine.scene", "zengine.prefab"]},
            "version": {"type": "integer", "const": zengine_scene::SceneSerializer::VERSION},
            "name": {"type": "string", "description": "Scene name (scenes only)"},
            "settings": {
                "type": "object",
                "description": "Lighting and fog (scenes only)",
                "properties": {
                    "ambient": num_array(4, 3),
                    "skyTop": num_array(4, 3),
                    "skyHorizon": num_array(4, 3),
                    "skyGround": num_array(4, 3),
                    "ambientIntensity": {"type": "number", "default": 1.0},
                    "environment": {"type": "integer", "description": "Under Automatic lighting: 0 atmosphere or panorama, 1 the colours here"},
                    "skyTexture": {"type": "string", "description": "GUID of a texture"},
                    "skyExposure": {"type": "number", "default": 1.0},
                    "fogMode": {"type": "integer", "description": "0 off, 1 linear, 2 exponential squared"},
                    "fogColor": num_array(4, 3),
                    "fogDensity": {"type": "number", "default": 0.02},
                    "fogStart": {"type": "number", "default": 20.0},
                    "fogEnd": {"type": "number", "default": 120.0},
                },
            },
            "objects": {"type": "array", "items": {"$ref": "#/$defs/object"}},
        },
        "$defs": {"object": object, "component": component},
    })
}
