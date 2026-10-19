//! `zengine asset ...`: the asset database ([`zengine_remote::ops::asset`]): listing, .meta and import settings,
//! creating, moving and deleting assets with their .meta (GUIDs kept), references, materials and asset packages;
//! on the files or through the running editor.

use std::path::Path;

use clap::ValueEnum;
use serde_json::{Map, json};
use zengine_core::Json;

use crate::cli::{AssetCmd, Global, ImportSettingsCmd, MaterialCmd};
use crate::cmd::live::run_method;
use crate::exit::{CliResult, Kind, err};
use crate::output::Report;
use crate::props::parse_value;

/// An absolute path for the editor process (its current folder differs).
fn abs(p: &Path) -> String {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string()
}

pub fn run(g: &Global, cmd: &AssetCmd) -> CliResult<Report> {
    let (method, params) = match cmd {
        AssetCmd::List { asset_type, path } => ("asset.list", json!({"type": asset_type, "path": path})),
        AssetCmd::Info { asset } => ("asset.info", json!({"asset": asset})),
        AssetCmd::Refresh { w } => ("asset.refresh", json!({"dryRun": w.dry_run})),
        AssetCmd::Create { kind, path, props, class, w } => {
            let props = match props.as_deref().map(serde_json::from_str::<Json>) {
                None => None,
                Some(Ok(v @ Json::Object(_))) => Some(v),
                Some(_) => return err(Kind::Usage, "--props must be a JSON object"),
            };
            let kind = kind.to_possible_value().map(|v| v.get_name().to_owned()).unwrap_or_default();
            (
                "asset.create",
                json!({"kind": kind, "path": path, "props": props, "class": class, "dryRun": w.dry_run}),
            )
        }
        AssetCmd::Move { src, dst, w } => ("asset.move", json!({"src": src, "dst": dst, "dryRun": w.dry_run})),
        AssetCmd::Rename { asset, name, w } => {
            ("asset.rename", json!({"asset": asset, "name": name, "dryRun": w.dry_run}))
        }
        AssetCmd::Duplicate { asset, dst, w } => {
            ("asset.duplicate", json!({"asset": asset, "dst": dst, "dryRun": w.dry_run}))
        }
        AssetCmd::Delete { asset, force, w } => {
            ("asset.delete", json!({"asset": asset, "force": force, "dryRun": w.dry_run}))
        }
        AssetCmd::Refs { asset } => ("asset.refs", json!({"asset": asset})),
        AssetCmd::Deps { asset, recursive } => ("asset.deps", json!({"asset": asset, "recursive": recursive})),
        AssetCmd::ImportSettings(ImportSettingsCmd::Get { asset }) => {
            ("asset.importSettings.get", json!({"asset": asset}))
        }
        AssetCmd::ImportSettings(ImportSettingsCmd::Set { asset, json, replace, w }) => {
            let Json::Object(settings) = parse_value(json) else {
                return err(Kind::Usage, "The import settings must be a JSON object");
            };
            (
                "asset.importSettings.set",
                json!({"asset": asset, "settings": settings, "replace": replace, "dryRun": w.dry_run}),
            )
        }
        AssetCmd::Material(MaterialCmd::Set { material, prop, value, force, w }) => {
            let mut values = Map::new();
            values.insert(prop.clone(), parse_value(value));
            (
                "asset.material.set",
                json!({"material": material, "props": values, "force": force, "dryRun": w.dry_run}),
            )
        }
        AssetCmd::Material(MaterialCmd::Shader { material, shader, w }) => {
            ("asset.material.shader", json!({"material": material, "shader": shader, "dryRun": w.dry_run}))
        }
        AssetCmd::ExportPackage { out, paths, deps } => {
            ("asset.exportPackage", json!({"out": abs(out), "paths": paths, "deps": deps}))
        }
        AssetCmd::ImportPackage { file, w } => {
            ("asset.importPackage", json!({"file": abs(file), "dryRun": w.dry_run}))
        }
    };
    run_method(g, method, params)
}
