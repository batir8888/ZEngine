//! Prefab methods (`prefab.*`): prefab assets and their instances in a scene.

use serde_json::json;
use zengine_assets::{AssetType, prefab};
use zengine_core::{Json, ObjectId};
use zengine_scene::Scene;

use super::Params;
use super::workspace::{Workspace, find_object, object_path};
use crate::error::{CliError, CliResult, Kind, err};
use crate::report::Report;

/// The prefab methods that work on a scene: `prefab.create/instantiate/apply/revert/unpack`.
pub fn call(ws: &mut Workspace, method: &str, p: &Params, scene: &mut Scene) -> CliResult<(Json, String)> {
    let dry = p.bool("dryRun");
    match method {
        "prefab.create" => {
            let out = new_prefab_path(ws, p.str("out")?)?;
            let go = find_object(scene, &p.addr("object")?)?;
            let path = object_path(scene, go);
            if dry {
                return Ok((json!({"id": go, "path": path, "asset": out}), format!("Would save '{path}' as {out}")));
            }
            let folder = out.rsplit_once('/').map_or("Assets", |(d, _)| d).to_owned();
            let _ = std::fs::create_dir_all(ws.absolute(&folder));
            let created = prefab::create_asset(&mut ws.db, scene, go, &folder, false)
                .ok_or_else(|| CliError::new(Kind::Internal, "Could not write the prefab"))?;
            if created != out {
                ws.move_with_meta(&created, &out)?;
            }
            let guid = ws.db.ref_from_path(&out);
            Ok((
                json!({"id": go, "path": path, "asset": out, "guid": guid}),
                format!("Saved '{path}' as {out}; the object is now an instance of it"),
            ))
        }
        "prefab.instantiate" => {
            let a = ws.asset(p.str("prefab")?)?;
            let parent = match p.get("parent") {
                Some(_) => Some(find_object(scene, &p.addr("parent")?)?),
                None => None,
            };
            let pos = p.vec3("pos")?;
            let root = match a.asset_type {
                AssetType::Prefab => prefab::instantiate(&mut ws.db, scene, &a.guid, parent),
                AssetType::Model => zengine_anim::instantiate_model(&mut ws.db, scene, &a.guid, parent),
                t => return err(Kind::Usage, format!("{} is a {}, not a prefab or model", a.path, t.name())),
            }
            .ok_or_else(|| CliError::new(Kind::ProjectInvalid, format!("Could not instantiate {}", a.path)))?;
            if let Some(v) = pos {
                scene.transform_mut(root).local_position = v;
            }
            if let Some(n) = p.opt_str("name")
                && let Some(o) = scene.get_mut(root)
            {
                o.name = n.to_owned();
            }
            let path = object_path(scene, root);
            Ok((
                json!({"id": root, "path": path, "asset": a.path, "guid": a.guid}),
                format!("Placed {} as '{path}' (id {root})", a.path),
            ))
        }
        "prefab.apply" => {
            let (root, asset) = instance(ws, scene, &p.addr("object")?)?;
            let overrides = sorted(prefab::overrides(&mut ws.db, scene, root));
            let path = object_path(scene, root);
            if !dry && !prefab::apply(&mut ws.db, scene, root) {
                return err(Kind::Internal, format!("Could not write {asset}"));
            }
            Ok((
                json!({"id": root, "path": path, "asset": asset, "overrides": overrides}),
                format!("Applied '{path}' to {asset} ({} override(s))", overrides.len()),
            ))
        }
        "prefab.revert" => {
            let (root, asset) = instance(ws, scene, &p.addr("object")?)?;
            let overrides = sorted(prefab::overrides(&mut ws.db, scene, root));
            prefab::revert(&mut ws.db, scene, root);
            let path = object_path(scene, root);
            Ok((
                json!({"id": root, "path": path, "asset": asset, "reverted": overrides}),
                format!("Reverted '{path}' to {asset} ({} override(s))", overrides.len()),
            ))
        }
        "prefab.unpack" => {
            let (root, asset) = instance(ws, scene, &p.addr("object")?)?;
            prefab::unpack(scene, root);
            let path = object_path(scene, root);
            Ok((json!({"id": root, "path": path, "asset": asset}), format!("Unpacked '{path}' (was {asset})")))
        }
        _ => err(Kind::NotFound, format!("Unknown method '{method}'")),
    }
}

fn sorted(s: std::collections::HashSet<String>) -> Vec<String> {
    let mut v: Vec<String> = s.into_iter().collect();
    v.sort();
    v
}

/// The instance root of the prefab instance `object` belongs to, and its asset's path.
fn instance(ws: &Workspace, scene: &Scene, object: &str) -> CliResult<(ObjectId, String)> {
    let go = find_object(scene, object)?;
    let root = prefab::root_of(scene, go).ok_or_else(|| {
        CliError::new(Kind::NotFound, format!("'{}' is not part of a prefab instance", object_path(scene, go)))
    })?;
    let asset = scene
        .get(root)
        .ok_or_else(|| CliError::new(Kind::NotFound, "Prefab root no longer exists"))?
        .prefab_asset
        .clone();
    let path = ws.db.path_from_ref(&asset);
    if path.is_empty() {
        return err(Kind::NotFound, format!("The prefab asset {asset} of this instance is missing"));
    }
    Ok((root, path))
}

/// A new `.prefab` path below Assets/ that does not exist yet.
fn new_prefab_path(ws: &Workspace, out: &str) -> CliResult<String> {
    let mut out = ws.project_path(out);
    if !out.ends_with(".prefab") {
        out += ".prefab";
    }
    if !out.starts_with("Assets/") {
        return err(Kind::Usage, format!("'{out}': prefabs live below Assets/"));
    }
    if ws.absolute(&out).exists() {
        return err(Kind::AlreadyExists, format!("{out} already exists"));
    }
    Ok(out)
}

/// `prefab.variant`.
pub fn variant(ws: &mut Workspace, p: &Params) -> CliResult<Report> {
    let dry_run = p.bool("dryRun");
    let b = ws.asset(p.str("base")?)?;
    if b.asset_type != AssetType::Prefab {
        return err(Kind::Usage, format!("{} is not a prefab", b.path));
    }
    let out = new_prefab_path(ws, p.str("out")?)?;
    let mut guid = Json::Null;
    if !dry_run {
        let created = prefab::create_variant(&mut ws.db, &b.guid)
            .ok_or_else(|| CliError::new(Kind::ProjectInvalid, format!("Could not make a variant of {}", b.path)))?;
        if created != out {
            ws.move_with_meta(&created, &out)?;
        }
        guid = json!(ws.db.ref_from_path(&out));
    }
    let human = format!("{}Created {out}, a variant of {}", if dry_run { "(dry run) " } else { "" }, b.path);
    Ok(Report::new(json!({"base": b.path, "asset": out, "guid": guid, "dryRun": dry_run}))
        .human(human)
        .warnings(ws.warnings()))
}
