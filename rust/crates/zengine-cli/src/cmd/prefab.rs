//! `zengine prefab ...`: prefab assets and their instances in a scene.

use serde_json::json;
use zengine_assets::{AssetType, prefab};
use zengine_core::Json;

use crate::cli::{Global, PrefabCmd};
use crate::cmd::scene::edit;
use crate::exit::{CliError, CliResult, Kind, err};
use crate::output::Report;
use crate::props::parse_vec3;
use crate::workspace::{Workspace, find_object, object_path};

pub fn run(g: &Global, cmd: &PrefabCmd) -> CliResult<Report> {
    match cmd {
        PrefabCmd::Create { object, out, s, w } => {
            let dry = w.dry_run;
            edit(g, s, w, |ws, f, _| {
                let out = new_prefab_path(ws, out)?;
                let go = find_object(&f.scene, object)?;
                let path = object_path(&f.scene, go);
                if dry {
                    return Ok((
                        json!({"id": go, "path": path, "asset": out}),
                        format!("Would save '{path}' as {out}"),
                    ));
                }
                let folder = out.rsplit_once('/').map_or("Assets", |(d, _)| d).to_owned();
                let _ = std::fs::create_dir_all(ws.absolute(&folder));
                let created = prefab::create_asset(&mut ws.db, &mut f.scene, go, &folder, false)
                    .ok_or_else(|| CliError::new(Kind::Internal, "Could not write the prefab"))?;
                if created != out {
                    ws.move_with_meta(&created, &out)?;
                }
                let guid = ws.db.ref_from_path(&out);
                Ok((
                    json!({"id": go, "path": path, "asset": out, "guid": guid}),
                    format!("Saved '{path}' as {out}; the object is now an instance of it"),
                ))
            })
        }
        PrefabCmd::Variant { base, out, w } => variant(g, base, out, w.dry_run),
        PrefabCmd::Instantiate { prefab: asset, parent, pos, name, s, w } => edit(g, s, w, |ws, f, _| {
            let a = ws.asset(asset)?;
            let parent = parent.as_deref().map(|p| find_object(&f.scene, p)).transpose()?;
            let root = match a.asset_type {
                AssetType::Prefab => prefab::instantiate(&mut ws.db, &mut f.scene, &a.guid, parent),
                AssetType::Model => zengine_anim::instantiate_model(&mut ws.db, &mut f.scene, &a.guid, parent),
                t => return err(Kind::Usage, format!("{} is a {}, not a prefab or model", a.path, t.name())),
            }
            .ok_or_else(|| CliError::new(Kind::ProjectInvalid, format!("Could not instantiate {}", a.path)))?;
            if let Some(p) = pos {
                f.scene.transform_mut(root).local_position = parse_vec3(p)?;
            }
            if let Some(n) = name {
                f.scene.get_mut(root).expect("created").name = n.clone();
            }
            let path = object_path(&f.scene, root);
            Ok((
                json!({"id": root, "path": path, "asset": a.path, "guid": a.guid}),
                format!("Placed {} as '{path}' (id {root})", a.path),
            ))
        }),
        PrefabCmd::Apply { object, s, w } => {
            let dry = w.dry_run;
            edit(g, s, w, |ws, f, _| {
                let (root, asset) = instance(ws, &f.scene, object)?;
                let overrides = sorted(prefab::overrides(&mut ws.db, &mut f.scene, root));
                let path = object_path(&f.scene, root);
                if !dry && !prefab::apply(&mut ws.db, &mut f.scene, root) {
                    return err(Kind::Internal, format!("Could not write {asset}"));
                }
                Ok((
                    json!({"id": root, "path": path, "asset": asset, "overrides": overrides}),
                    format!("Applied '{path}' to {asset} ({} override(s))", overrides.len()),
                ))
            })
        }
        PrefabCmd::Revert { object, s, w } => edit(g, s, w, |ws, f, _| {
            let (root, asset) = instance(ws, &f.scene, object)?;
            let overrides = sorted(prefab::overrides(&mut ws.db, &mut f.scene, root));
            prefab::revert(&mut ws.db, &mut f.scene, root);
            let path = object_path(&f.scene, root);
            Ok((
                json!({"id": root, "path": path, "asset": asset, "reverted": overrides}),
                format!("Reverted '{path}' to {asset} ({} override(s))", overrides.len()),
            ))
        }),
        PrefabCmd::Unpack { object, s, w } => edit(g, s, w, |ws, f, _| {
            let (root, asset) = instance(ws, &f.scene, object)?;
            prefab::unpack(&mut f.scene, root);
            let path = object_path(&f.scene, root);
            Ok((json!({"id": root, "path": path, "asset": asset}), format!("Unpacked '{path}' (was {asset})")))
        }),
    }
}

fn sorted(s: std::collections::HashSet<String>) -> Vec<String> {
    let mut v: Vec<String> = s.into_iter().collect();
    v.sort();
    v
}

/// The instance root of the prefab instance `object` belongs to, and its asset's path.
fn instance(ws: &Workspace, scene: &zengine_scene::Scene, object: &str) -> CliResult<(zengine_core::ObjectId, String)> {
    let go = find_object(scene, object)?;
    let root = prefab::root_of(scene, go).ok_or_else(|| {
        CliError::new(Kind::NotFound, format!("'{}' is not part of a prefab instance", object_path(scene, go)))
    })?;
    let asset = scene.get(root).expect("live").prefab_asset.clone();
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

fn variant(g: &Global, base: &str, out: &str, dry_run: bool) -> CliResult<Report> {
    let mut ws = Workspace::open_for(g.project.as_deref(), dry_run)?;
    let b = ws.asset(base)?;
    if b.asset_type != AssetType::Prefab {
        return err(Kind::Usage, format!("{} is not a prefab", b.path));
    }
    let out = new_prefab_path(&ws, out)?;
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
