//! `zengine model ...`: procedural & polygonal 3D modeling commands backed by `zengine-model` via
//! `zengine-remote` (works offline on project files and live inside a running `zengine-editor`).

use std::path::Path;

use serde_json::{Map, json};
use zengine_core::Json;

use crate::cli::{Global, ModelCmd};
use crate::cmd::live::{run_live, run_method};
use crate::exit::{CliResult, Kind, err};
use crate::output::Report;

fn parse_json_arg(raw: &str, label: &str) -> CliResult<Json> {
    // Allow `@file.json` or inline JSON.
    let txt = if let Some(path) = raw.strip_prefix('@') {
        std::fs::read_to_string(path).map_err(|e| crate::exit::CliError::new(Kind::NotFound, format!("{path}: {e}")))?
    } else {
        raw.to_owned()
    };
    serde_json::from_str(&txt)
        .map_err(|e| crate::exit::CliError::new(Kind::Usage, format!("invalid {label} JSON: {e}")))
}

fn abs_if_outside(p: &Path) -> String {
    let s = p.to_string_lossy();
    if s.starts_with("Assets/") || s.starts_with("Assets\\") || s.starts_with("Packages/") {
        s.replace('\\', "/")
    } else {
        std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string()
    }
}

pub fn run(g: &Global, cmd: &ModelCmd) -> CliResult<Report> {
    let (method, params) = match cmd {
        ModelCmd::New { path, name, part, primitive, w } => {
            let prim = match primitive {
                Some(s) => Some(parse_json_arg(s, "primitive")?),
                None => None,
            };
            ("model.new", json!({ "path": path, "name": name, "part": part, "primitive": prim, "dryRun": w.dry_run }))
        }
        ModelCmd::FromAsset { src, dst, no_quadrangulate, w } => (
            "model.from_asset",
            json!({ "src": src, "dst": dst, "quadrangulate": !no_quadrangulate, "dryRun": w.dry_run }),
        ),
        ModelCmd::Build { recipe, out, export_glb, sheet, check, history, w } => {
            let recipe_val = if recipe.trim_start().starts_with('{') {
                parse_json_arg(recipe, "recipe")?
            } else {
                Json::String(abs_if_outside(Path::new(recipe)))
            };
            let sheet_str = sheet.as_deref().map(|s| abs_if_outside(Path::new(s)));
            (
                "model.build",
                json!({
                    "recipe": recipe_val,
                    "out": out,
                    "exportGlb": export_glb,
                    "sheet": sheet_str,
                    "check": check,
                    "history":history,
                    "dryRun": w.dry_run,
                }),
            )
        }
        ModelCmd::Brush { action, source, out, opts, w } => {
            let opts = opts.as_deref().map(|s| parse_json_arg(s, "opts")).transpose()?.unwrap_or_else(|| json!({}));
            let source = source
                .as_deref()
                .map(|v| if v.starts_with("builtin:") { v.to_owned() } else { abs_if_outside(Path::new(v)) });
            let out = out.as_deref().map(|v| abs_if_outside(Path::new(v)));
            ("model.brush", json!({"action":action,"source":source,"out":out,"opts":opts,"dryRun":w.dry_run}))
        }
        ModelCmd::History { model, action, name, id, w } => {
            ("model.history", json!({"model":model,"action":action,"name":name,"id":id,"dryRun":w.dry_run}))
        }
        ModelCmd::Op { model, step, w } => {
            let step_val = parse_json_arg(step, "step")?;
            ("model.op", json!({ "model": model, "step": step_val, "dryRun": w.dry_run }))
        }
        ModelCmd::Batch { model, steps, w } => {
            let steps_val = if steps.trim_start().starts_with('[') || steps.starts_with('@') {
                parse_json_arg(steps, "steps")?
            } else {
                Json::String(abs_if_outside(Path::new(steps)))
            };
            ("model.batch", json!({ "model": model, "steps": steps_val, "dryRun": w.dry_run }))
        }
        ModelCmd::Modifier { model, action, part, modifier, index, w } => {
            let mod_val = match modifier {
                Some(s) => Some(parse_json_arg(s, "modifier")?),
                None => None,
            };
            (
                "model.modifier",
                json!({ "model": model, "action": action, "part": part, "modifier": mod_val, "index": index, "dryRun": w.dry_run }),
            )
        }
        ModelCmd::Sculpt { model, sculpt, part, w } => {
            let sval = parse_json_arg(sculpt, "sculpt")?;
            ("model.sculpt", json!({ "model": model, "part": part, "sculpt": sval, "dryRun": w.dry_run }))
        }
        ModelCmd::Remesh {
            model,
            part,
            merge_parts,
            voxel_size,
            smooth_union,
            smooth_iters,
            no_project,
            max_res,
            w,
        } => (
            "model.remesh",
            json!({
                "model": model,
                "part": part,
                "mergeParts": merge_parts,
                "voxelSize": voxel_size,
                "smoothUnionK": smooth_union,
                "smoothIterations": smooth_iters,
                "projectToSource": !no_project,
                "maxGridRes": max_res,
                "dryRun": w.dry_run,
            }),
        ),
        ModelCmd::Boolean { model, cutter_part, mode, part, no_quadrangulate, remove_cutter, w } => (
            "model.boolean",
            json!({
                "model": model,
                "part": part,
                "cutterPart": cutter_part,
                "mode": mode,
                "quadrangulate": !no_quadrangulate,
                "removeCutter": remove_cutter,
                "dryRun": w.dry_run,
            }),
        ),
        ModelCmd::Uv { model, action, part, method, angle, margin, atlas_size, w } => (
            "model.uv",
            json!({
                "model": model,
                "action": action,
                "part": part,
                "method": method,
                "angleDeg": angle,
                "marginPx": margin,
                "atlasSize": atlas_size,
                "dryRun": w.dry_run,
            }),
        ),
        ModelCmd::Bake {
            model,
            low,
            high,
            maps,
            out_dir,
            stem,
            size,
            cage,
            ray_dist,
            padding,
            ao_samples,
            ao_radius,
            embed,
            no_meta,
            w,
        } => {
            let out_dir_s = out_dir.as_deref().map(|d| abs_if_outside(Path::new(d)));
            let maps_val = if maps.is_empty() { None } else { Some(maps) };
            (
                "model.bake",
                json!({
                    "model": model,
                    "lowPart": low,
                    "highPart": high,
                    "maps": maps_val,
                    "outDir": out_dir_s,
                    "stem": stem,
                    "width": size,
                    "height": size,
                    "cageOffset": cage,
                    "maxRayDist": ray_dist,
                    "paddingPx": padding,
                    "aoSamples": ao_samples,
                    "aoRadius": ao_radius,
                    "embed": embed,
                    "writeMeta": !no_meta,
                    "dryRun": w.dry_run,
                }),
            )
        }
        ModelCmd::Lod { model, part, ratios, w } => {
            let r = if ratios.is_empty() { None } else { Some(ratios) };
            ("model.lod", json!({ "model": model, "part": part, "ratios": r, "dryRun": w.dry_run }))
        }
        ModelCmd::Rig { model, action, part, args, w } => {
            let aval = match args {
                Some(s) => Some(parse_json_arg(s, "args")?),
                None => None,
            };
            ("model.rig", json!({ "model": model, "action": action, "part": part, "args": aval, "dryRun": w.dry_run }))
        }
        ModelCmd::Describe { model, raw } => ("model.describe", json!({ "model": model, "evaluated": !raw })),
        ModelCmd::Calibrate { model, opts } => {
            let opts = parse_json_arg(opts, "opts")?;
            ("model.calibrate", json!({"model":model,"opts":opts}))
        }
        ModelCmd::Fit { model, opts, out, apply, include_step, w } => {
            let opts = parse_json_arg(opts, "opts")?;
            let out = out.as_deref().map(|path| abs_if_outside(Path::new(path)));
            (
                "model.fit",
                json!({"model":model,"opts":opts,"out":out,"apply":apply,
                "includeStep":include_step,"dryRun":w.dry_run || (!apply && out.is_none())}),
            )
        }
        ModelCmd::Inspect { model, part, opts } => {
            let opts = opts.as_deref().map(|s| parse_json_arg(s, "opts")).transpose()?.unwrap_or_else(|| json!({}));
            ("model.inspect", json!({"model":model,"part":part,"opts":opts}))
        }
        ModelCmd::Measure { model, opts, raw } => {
            let requests = parse_json_arg(opts, "opts")?;
            let measures = match requests {
                Json::Array(items) => items,
                one => vec![one],
            };
            ("model.measure", json!({"model":model,"measures":measures,"evaluated":!raw}))
        }
        ModelCmd::Schema => {
            if !g.live && !g.game {
                return Ok(zengine_remote::ops::model::schema_report());
            }
            ("model.schema", json!({}))
        }
        ModelCmd::ValidateRecipe { recipe } => {
            let value = if recipe.trim_start().starts_with('{') || recipe.starts_with('@') {
                parse_json_arg(recipe, "recipe")?
            } else {
                let path = Path::new(recipe);
                let path = if path.starts_with("Assets") || path.starts_with("Packages") {
                    g.project.as_deref().unwrap_or_else(|| Path::new(".")).join(path)
                } else {
                    path.to_path_buf()
                };
                parse_json_arg(&format!("@{}", path.display()), "recipe")?
            };
            if !g.live && !g.game {
                return Ok(zengine_remote::ops::model::validation_report(
                    g.project.as_deref().unwrap_or_else(|| Path::new(".")),
                    &value,
                ));
            }
            ("model.validate_recipe", json!({"recipe":value}))
        }
        ModelCmd::Explain { model, opts } => {
            let opts = parse_json_arg(opts, "opts")?;
            ("model.explain", json!({"model":model,"opts":opts}))
        }
        ModelCmd::Repair { model, opts, out, sheet_opts, check_opts, apply, w } => {
            let fix = parse_json_arg(opts, "opts")?;
            let checks = check_opts.as_deref().map(|s| parse_json_arg(s, "check-opts")).transpose()?;
            let sheet = sheet_opts.as_deref().map(|s| parse_json_arg(s, "sheet-opts")).transpose()?;
            (
                "model.repair",
                json!({"model":model,"repair":fix,"opts":sheet,"checks":checks,"out":out,"apply":apply,"dryRun":w.dry_run || !apply}),
            )
        }
        ModelCmd::Diff { model, other, out, scale_m, opts } => {
            let opts = opts.as_deref().map(|s| parse_json_arg(s, "opts")).transpose()?;
            ("model.diff", json!({"model":model,"other":other,"out":out,"scaleM":scale_m,"opts":opts}))
        }
        ModelCmd::Preview { model, step, out, opts, check_opts } => {
            let opts = opts.as_deref().map(|s| parse_json_arg(s, "opts")).transpose()?;
            let checks = check_opts.as_deref().map(|s| parse_json_arg(s, "check-opts")).transpose()?;
            let steps = match parse_json_arg(step, "step")? {
                Json::Array(items) => items,
                one => vec![one],
            };
            ("model.preview", json!({"model":model,"steps":steps,"out":out,"opts":opts,"checks":checks}))
        }
        ModelCmd::Check { model, part, opts } => {
            let oval = match opts {
                Some(s) => Some(parse_json_arg(s, "opts")?),
                None => None,
            };
            ("model.check", json!({ "model": model, "part": part, "opts": oval }))
        }
        ModelCmd::Sheet {
            model,
            out,
            mode,
            level,
            tile_size,
            views,
            picks,
            highlight,
            refs,
            focus,
            no_wireframe,
            raw,
            opts,
        } => {
            let mut m = match opts {
                Some(s) => match parse_json_arg(s, "opts")? {
                    Json::Object(map) => map,
                    _ => return err(Kind::Usage, "--opts must be a JSON object"),
                },
                None => Map::new(),
            };
            if let Some(md) = mode {
                m.insert("mode".into(), json!(md));
            }
            if let Some(level) = level {
                m.insert("level".into(), json!(level));
            }
            if let Some(ts) = tile_size {
                m.insert("tile_size".into(), json!(ts));
            }
            if !views.is_empty() {
                m.insert("views".into(), json!(views));
            }
            if !picks.is_empty() {
                let mut pixels = Vec::new();
                for p in picks {
                    let Some((x, y)) = p
                        .split_once(',')
                        .and_then(|(x, y)| Some((x.trim().parse::<u32>().ok()?, y.trim().parse::<u32>().ok()?)))
                    else {
                        return err(Kind::Usage, "--pick expects x,y in pixels");
                    };
                    pixels.push([x, y]);
                }
                m.insert("picks".into(), json!(pixels));
            }
            if !highlight.is_empty() {
                m.insert("highlight".into(), json!(highlight));
            }
            if !refs.is_empty() {
                let abs_refs: Vec<String> = refs.iter().map(|r| abs_if_outside(r)).collect();
                m.insert("refs".into(), json!(abs_refs));
            }
            if let Some(fstr) = focus {
                let nums: Vec<f32> = fstr.split(',').filter_map(|t| t.trim().parse::<f32>().ok()).collect();
                if nums.len() != 6 {
                    return err(Kind::Usage, "--focus expects 6 comma-separated numbers: x0,y0,z0,x1,y1,z1");
                }
                m.insert("focus".into(), json!([[nums[0], nums[1], nums[2]], [nums[3], nums[4], nums[5]]]));
            }
            if *no_wireframe {
                m.insert("wireframe".into(), json!(false));
            }
            if *raw {
                m.insert("evaluated".into(), json!(false));
            }
            if m.get("mode").and_then(Json::as_str) == Some("pbr") {
                m.remove("mode");
                let size = m.get("tile_size").and_then(Json::as_u64).unwrap_or(512);
                return run_live(
                    g,
                    "model.pbr_sheet",
                    json!({"model":model,"out":abs_if_outside(out),"tileSize":size,"opts":m}),
                );
            }
            ("model.sheet", json!({ "model": model, "out": abs_if_outside(out), "opts": Json::Object(m) }))
        }
        ModelCmd::PbrSheet { model, out, tile_size } => {
            return run_live(
                g,
                "model.pbr_sheet",
                json!({ "model": model, "out": abs_if_outside(out), "tileSize": tile_size }),
            );
        }
        ModelCmd::Export { model, out, map, material, w } => (
            "model.export",
            json!({ "model": model, "out": abs_if_outside(out), "map":map,"material":material, "dryRun": w.dry_run }),
        ),
        ModelCmd::Pack { model, out, opts, w } => {
            let opts = opts.as_deref().map(|s| parse_json_arg(s, "opts")).transpose()?;
            ("model.pack", json!({ "model": model, "out": abs_if_outside(out), "opts": opts, "dryRun": w.dry_run }))
        }
        ModelCmd::Optimize { model, out, opts, w } => {
            let opts = opts.as_deref().map(|s| parse_json_arg(s, "opts")).transpose()?;
            ("model.optimize", json!({ "model": model, "out": abs_if_outside(out), "opts": opts, "dryRun": w.dry_run }))
        }
    };
    run_method(g, method, params)
}
