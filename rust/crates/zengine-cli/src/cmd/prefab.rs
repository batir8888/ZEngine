//! `zengine prefab ...`: prefab assets and their instances in a scene ([`zengine_remote::ops::prefab`]), on the
//! files or through the running editor.

use serde_json::json;

use crate::cli::{Global, PrefabCmd};
use crate::cmd::live::run_method;
use crate::exit::CliResult;
use crate::output::Report;

pub fn run(g: &Global, cmd: &PrefabCmd) -> CliResult<Report> {
    let (method, params) = match cmd {
        PrefabCmd::Create { object, out, s, w } => {
            ("prefab.create", json!({"object": object, "out": out, "scene": s.scene, "dryRun": w.dry_run}))
        }
        PrefabCmd::Variant { base, out, w } => {
            ("prefab.variant", json!({"base": base, "out": out, "dryRun": w.dry_run}))
        }
        PrefabCmd::Instantiate { prefab, parent, pos, name, s, w } => (
            "prefab.instantiate",
            json!({"prefab": prefab, "parent": parent, "pos": pos, "name": name, "scene": s.scene, "dryRun": w.dry_run}),
        ),
        PrefabCmd::Apply { object, s, w } => {
            ("prefab.apply", json!({"object": object, "scene": s.scene, "dryRun": w.dry_run}))
        }
        PrefabCmd::Revert { object, s, w } => {
            ("prefab.revert", json!({"object": object, "scene": s.scene, "dryRun": w.dry_run}))
        }
        PrefabCmd::Unpack { object, s, w } => {
            ("prefab.unpack", json!({"object": object, "scene": s.scene, "dryRun": w.dry_run}))
        }
    };
    run_method(g, method, params)
}
