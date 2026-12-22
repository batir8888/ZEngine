//! `zengine scene ...`: objects and components of a scene ([`zengine_remote::ops::scene`]), on the scene files or
//! through the running editor (`--live`, and every write while it has the project open).

use serde_json::{Map, json};
use zengine_core::Json;

use crate::cli::{ComponentCmd, Global, SceneCmd, SceneTemplate};
use crate::cmd::live::run_method;
use crate::exit::{CliResult, Kind, err};
use crate::output::{Out, Report};
use crate::props::parse_value;

pub fn run(g: &Global, cmd: &SceneCmd, _out: &Out) -> CliResult<Report> {
    let (method, params) = match cmd {
        SceneCmd::List => ("scene.list", json!({})),
        SceneCmd::New { path, template, w } => {
            let template = match template {
                SceneTemplate::Default => "default",
                SceneTemplate::Empty => "empty",
            };
            ("scene.new", json!({"path": path, "template": template, "dryRun": w.dry_run}))
        }
        SceneCmd::Open { path, save, force } => {
            let root = crate::project::find(g.project.as_deref())?;
            let c = crate::cmd::live::client(g, &root)?;
            return c.call("scene.open", json!({"path": path, "save": save, "force": force}));
        }
        SceneCmd::Save { path } => {
            let root = crate::project::find(g.project.as_deref())?;
            return crate::cmd::live::client(g, &root)?.call("scene.save", json!({"path": path}));
        }
        SceneCmd::Tree { file, s, depth, components } => (
            "scene.tree",
            json!({"scene": file.as_deref().or(s.scene.as_deref()), "depth": depth, "components": components}),
        ),
        SceneCmd::Get { object, component, s } => {
            ("object.get", json!({"object": object, "component": component, "scene": s.scene}))
        }
        SceneCmd::Find { name, tag, component, s } => {
            ("object.find", json!({"name": name, "tag": tag, "component": component, "scene": s.scene}))
        }
        SceneCmd::Create { name, parent, pos, rot, scale, primitive, components, tag, s, w } => (
            "object.create",
            json!({
                "name": name,
                "parent": parent,
                "pos": pos,
                "rot": rot,
                "scale": scale,
                "primitive": primitive.map(|p| p.mesh().to_ascii_lowercase()),
                "components": components,
                "tag": tag,
                "scene": s.scene,
                "dryRun": w.dry_run,
            }),
        ),
        SceneCmd::Delete { object, s, w } => {
            ("object.delete", json!({"object": object, "scene": s.scene, "dryRun": w.dry_run}))
        }
        SceneCmd::Rename { object, name, s, w } => {
            ("object.rename", json!({"object": object, "name": name, "scene": s.scene, "dryRun": w.dry_run}))
        }
        SceneCmd::Reparent { object, parent, keep_world, index, s, w } => (
            "object.reparent",
            json!({
                "object": object,
                "parent": parent,
                "keepWorld": keep_world,
                "index": index,
                "scene": s.scene,
                "dryRun": w.dry_run,
            }),
        ),
        SceneCmd::Duplicate { object, s, w } => {
            ("object.duplicate", json!({"object": object, "scene": s.scene, "dryRun": w.dry_run}))
        }
        SceneCmd::SetActive { object, active, s, w } => {
            ("object.update", json!({"object": object, "active": active, "scene": s.scene, "dryRun": w.dry_run}))
        }
        SceneCmd::SetTag { object, tag, s, w } => {
            ("object.update", json!({"object": object, "tag": tag, "scene": s.scene, "dryRun": w.dry_run}))
        }
        SceneCmd::Component(c) => component(c)?,
        SceneCmd::Validate { file, s } => ("scene.validate", json!({"scene": file.as_deref().or(s.scene.as_deref())})),
        SceneCmd::Batch { ops, label, defer_save, s, w } => {
            let text = if ops.trim_start().starts_with('[') {
                ops.clone()
            } else {
                let path = ops.strip_prefix('@').unwrap_or(ops.as_str());
                std::fs::read_to_string(path).map_err(|e| {
                    crate::exit::CliError::new(Kind::NotFound, format!("Cannot read batch ops file '{path}': {e}"))
                })?
            };
            let parsed: Json = serde_json::from_str(&text)
                .map_err(|e| crate::exit::CliError::new(Kind::Usage, format!("Invalid batch ops JSON: {e}")))?;
            if !parsed.is_array() {
                return err(Kind::Usage, "batch ops must be a JSON array of {method, params?}");
            }
            let mut p = Map::new();
            p.insert("ops".into(), parsed);
            if let Some(sc) = &s.scene {
                p.insert("scene".into(), json!(sc));
            }
            if let Some(lb) = label {
                p.insert("label".into(), json!(lb));
            }
            if *defer_save {
                p.insert("deferSave".into(), json!(true));
            }
            if w.dry_run {
                p.insert("dryRun".into(), json!(true));
            }
            let root = crate::project::find(g.project.as_deref())?;
            return crate::cmd::live::client(g, &root)?.call("batch.apply", Json::Object(p));
        }
        SceneCmd::Shard { no_prune, s } => {
            let mut p = Map::new();
            if let Some(sc) = &s.scene {
                p.insert("scene".into(), json!(sc));
            }
            if *no_prune {
                p.insert("prune".into(), json!(false));
            }
            let root = crate::project::find(g.project.as_deref())?;
            return crate::cmd::live::client(g, &root)?.call("scene.shard", Json::Object(p));
        }
        SceneCmd::MergeShards { no_save, s, w } => {
            let mut p = Map::new();
            if let Some(sc) = &s.scene {
                p.insert("scene".into(), json!(sc));
            }
            if *no_save {
                p.insert("save".into(), json!(false));
            }
            if w.dry_run {
                p.insert("dryRun".into(), json!(true));
            }
            let root = crate::project::find(g.project.as_deref())?;
            return crate::cmd::live::client(g, &root)?.call("scene.merge_shards", Json::Object(p));
        }
    };
    run_method(g, method, params)
}

/// `<PROP> <VALUE>` or `--props '{...}'` as one object.
fn props_arg(prop: Option<&str>, value: Option<&str>, props: Option<&str>) -> CliResult<Map<String, Json>> {
    if let Some(p) = props {
        return match serde_json::from_str::<Json>(p) {
            Ok(Json::Object(m)) => Ok(m),
            Ok(_) => err(Kind::Usage, "--props must be a JSON object"),
            Err(e) => err(Kind::Usage, format!("--props is not valid JSON: {e}")),
        };
    }
    match (prop, value) {
        (Some(p), Some(v)) => {
            let mut m = Map::new();
            m.insert(p.to_owned(), parse_value(v));
            Ok(m)
        }
        (Some(p), None) => err(Kind::Usage, format!("No value for '{p}'")),
        _ => err(Kind::Usage, "Give a property and a value, or --props '{...}'"),
    }
}

fn component(c: &ComponentCmd) -> CliResult<(&'static str, Json)> {
    Ok(match c {
        ComponentCmd::Add { object, type_name, props, force, s, w } => {
            let values = match props {
                Some(p) => Some(props_arg(None, None, Some(p))?),
                None => None,
            };
            (
                "component.add",
                json!({
                    "object": object,
                    "type": type_name,
                    "props": values,
                    "force": force,
                    "scene": s.scene,
                    "dryRun": w.dry_run,
                }),
            )
        }
        ComponentCmd::Remove { object, type_name, s, w } => {
            ("component.remove", json!({"object": object, "type": type_name, "scene": s.scene, "dryRun": w.dry_run}))
        }
        ComponentCmd::Set { object, type_name, prop, value, props, force, s, w } => {
            let values = props_arg(prop.as_deref(), value.as_deref(), props.as_deref())?;
            (
                "component.set",
                json!({
                    "object": object,
                    "type": type_name,
                    "props": values,
                    "force": force,
                    "scene": s.scene,
                    "dryRun": w.dry_run,
                }),
            )
        }
    })
}
