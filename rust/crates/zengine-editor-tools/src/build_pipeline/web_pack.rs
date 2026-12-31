//! Web player packaging: incremental `game.pak`, optional ILLink + webcil trimming, parallel wasm deflation,
//! and `index.html` generation.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use serde_json::json;
use zengine_core::{Json, log_info, log_warn};
use zengine_editor_core::app::EditorApp;

use super::assets::{rel_path, sync_file, walk_files};
use super::pak::{html_escape, write_pak_incremental};
use super::web_trim::{
    WEB_PLAYER_FILES, build_illink_args, find_web_il_trim_tools, parse_link_xml, stage_web_wasm, sync_web_file,
    web_boot_config, web_boot_core_assemblies, web_boot_feature_switches, web_boot_roots, web_boot_with_trimmed,
    web_boot_without, web_build_version, web_name,
};
use super::{BUILD_CANCELLED, BuildReport, WEB_DOTNET_INDEX_HTML, WEB_INDEX_HTML};

pub(super) struct WebPackInput<'a> {
    pub(super) root: &'a Path,
    pub(super) web_out: &'a Path,
    pub(super) player: &'a Path,
    pub(super) web_scripts: bool,
    pub(super) web_scripts_dir: &'a Path,
    pub(super) web_mt: bool,
    pub(super) pak_entries: &'a BTreeMap<String, PathBuf>,
}

pub(super) fn pack_web_build(app: &mut EditorApp, input: WebPackInput<'_>, r: &mut BuildReport) -> Result<(), String> {
    let WebPackInput { root, web_out, player, web_scripts, web_scripts_dir, web_mt, pak_entries } = input;
    let e = app.engine.clone();
    if app.report_progress("Pack web", 0.0, "game.pak") {
        return Err(BUILD_CANCELLED.into());
    }
    let mut files = Vec::new();
    let web_hash = {
        use std::hash::Hasher;
        let mut h = std::hash::DefaultHasher::new();
        h.write(web_out.to_string_lossy().as_bytes());
        h.finish()
    };
    let web_stamp = root.join("Library").join("BuildPak").join(format!("web-{web_hash:016x}.json"));
    match write_pak_incremental(pak_entries, &web_out.join("game.pak"), Some(&web_stamp)) {
        Ok(res) => {
            r.copied += res.copied as i32;
            r.skipped += res.skipped as i32;
            files.push(("game.pak".to_string(), res.pak_size));
        }
        Err(err) => return Err(format!("Cannot pack the game: {err}")),
    }
    // The player of the other kind may be left from an earlier build, and files of earlier versions of this
    // one (uncompressed before 2026-11-22).
    let framework = web_out.join("_framework");
    let deflated_dir = if web_mt { "WebPlayer-mt" } else { "WebPlayer" };
    let deflated = app.project_root.join("Library").join(deflated_dir);
    for name in WEB_PLAYER_FILES {
        if web_scripts || web_name(name) != name {
            let _ = std::fs::remove_file(web_out.join(name));
        }
        if web_scripts {
            let _ = std::fs::remove_file(web_out.join(web_name(name)));
        }
    }
    if web_scripts {
        let src = player.join("_framework");
        let (found, err) = walk_files(&src);
        if let Some(err) = err {
            return Err(format!("Cannot read the web player {}: {err}", src.display()));
        }
        let mut rels: BTreeSet<String> = found.iter().map(|f| rel_path(f, &src)).collect();
        // The assemblies of the base library the game cannot reach stay out, and the boot config of
        // dotnet.js no longer lists them (the runtime downloads every assembly it lists).
        let mut boot = src.join("dotnet.js");
        let mut trimmed_wasm_dir: Option<PathBuf> = None;
        let mut trimmed_files: HashSet<String> = HashSet::new();
        let js = std::fs::read_to_string(&boot).unwrap_or_default();
        if let Some(mut roots) = web_boot_roots(&js) {
            let link_xml = app.project_root.join("Assets").join("link.xml");
            if let Ok(xml) = std::fs::read_to_string(&link_xml) {
                let extra = parse_link_xml(&xml);
                if !extra.is_empty() {
                    log_info!("Build: preserving {} assembly(ies) from Assets/link.xml", extra.len());
                    roots.extend(extra);
                }
            }
            let scripts = web_scripts_dir;
            let cmd = json!({"cmd": "webAssemblies", "framework": src.to_string_lossy(),
                "scripts": scripts.to_string_lossy(), "roots": roots});
            let reply = app.with_scripts_renderer(|_| e.scripts().call(&cmd));
            let reflection_preserved: Vec<String> = reply
                .get("reflectionPreserved")
                .and_then(Json::as_array)
                .map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            if !reflection_preserved.is_empty() {
                log_info!("Build: preserved reflection-referenced assemblies: {}", reflection_preserved.join(", "));
            }
            if let Some(warns) = reply.get("warnings").and_then(Json::as_array) {
                for w in warns.iter().filter_map(Json::as_str) {
                    log_warn!("Build: {w}");
                    r.warnings.push(w.to_owned());
                }
            }
            let drop: HashSet<String> = reply
                .get("drop")
                .and_then(Json::as_array)
                .map(|a| a.iter().filter_map(Json::as_str).map(str::to_owned).collect())
                .unwrap_or_default();
            let staged = deflated.join("_framework").join("dotnet.js");

            let mut il_trimmed = false;
            let il_trim_disabled = std::env::var("ZENGINE_WEB_IL_TRIM").ok().as_deref() == Some("0");
            if !il_trim_disabled {
                match find_web_il_trim_tools(player, &app.exe_dir, web_mt) {
                    Ok(tools) => {
                        let trim_root =
                            app.project_root.join("Library").join("WebIlTrim").join(if web_mt { "mt" } else { "st" });
                        let dll_out = trim_root.join("dll");
                        let wasm_out = trim_root.join("wasm");
                        let stamp_file = trim_root.join("stamp.json");
                        let mut script_dlls: Vec<String> = std::fs::read_dir(scripts)
                            .ok()
                            .into_iter()
                            .flatten()
                            .flatten()
                            .filter_map(|ent| {
                                let name = ent.file_name().to_string_lossy().into_owned();
                                name.ends_with(".dll").then_some(name)
                            })
                            .collect();
                        script_dlls.sort();
                        let features = web_boot_feature_switches(&js);
                        let core_assemblies = web_boot_core_assemblies(&js);
                        // Cache key across script DLLs, link.xml, boot js, reflection list, and trimmer tools.
                        let il_stamp = {
                            use std::hash::Hasher;
                            let mut h = std::hash::DefaultHasher::new();
                            let hash_file = |p: &Path, h: &mut std::hash::DefaultHasher| {
                                h.write(p.to_string_lossy().as_bytes());
                                if let Ok(m) = std::fs::metadata(p) {
                                    h.write_u64(m.len());
                                    if let Ok(t) = m.modified()
                                        && let Ok(d) = t.duration_since(SystemTime::UNIX_EPOCH)
                                    {
                                        h.write_u128(d.as_nanos());
                                    }
                                }
                            };
                            h.write(js.as_bytes());
                            for d in &script_dlls {
                                hash_file(&scripts.join(d), &mut h);
                            }
                            hash_file(&tools.illink, &mut h);
                            hash_file(&tools.webcil, &mut h);
                            if let Some(sub) = &tools.substitutions {
                                hash_file(sub, &mut h);
                            }
                            if link_xml.is_file() {
                                hash_file(&link_xml, &mut h);
                            }
                            for s in &reflection_preserved {
                                h.write(s.as_bytes());
                                h.write_u8(0);
                            }
                            for s in &core_assemblies {
                                h.write(s.as_bytes());
                                h.write_u8(0);
                            }
                            format!("{:016x}", h.finish())
                        };
                        let all_src_asms: HashSet<String> = web_boot_config(&js)
                            .map(|(_, _, cfg)| {
                                let mut s = HashSet::new();
                                for ptr in ["/resources/coreAssembly", "/resources/assembly"] {
                                    if let Some(arr) = cfg.pointer(ptr).and_then(Json::as_array) {
                                        for item in arr {
                                            if let Some(n) = item.get("name").and_then(Json::as_str) {
                                                s.insert(n.to_owned());
                                            }
                                        }
                                    }
                                }
                                s
                            })
                            .unwrap_or_default();

                        // Reuse cached ILLink + webcil outputs when all inputs match the stamp.
                        if let Ok(cached_text) = std::fs::read_to_string(&stamp_file)
                            && let Ok(cached_json) = serde_json::from_str::<Json>(&cached_text)
                            && cached_json.get("stamp").and_then(Json::as_str) == Some(il_stamp.as_str())
                            && let Some(kept_arr) = cached_json.get("kept").and_then(Json::as_array)
                            && staged.is_file()
                        {
                            let kept_names: Vec<String> =
                                kept_arr.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                            if !kept_names.is_empty() && kept_names.iter().all(|n| wasm_out.join(n).is_file()) {
                                let kept_set: HashSet<String> = kept_names.iter().cloned().collect();
                                rels.retain(|rel| !all_src_asms.contains(rel) || kept_set.contains(rel));
                                for name in kept_names {
                                    rels.insert(name.clone());
                                    trimmed_files.insert(name);
                                }
                                trimmed_wasm_dir = Some(wasm_out.clone());
                                boot = staged.clone();
                                il_trimmed = true;
                                log_info!(
                                    "Build: reused cached ILLink output ({} trimmed assemblies)",
                                    trimmed_files.len()
                                );
                            }
                        }

                        if !il_trimmed {
                            let _ = std::fs::remove_dir_all(&trim_root);
                            let _ = std::fs::create_dir_all(&dll_out);
                            let _ = std::fs::create_dir_all(&wasm_out);
                            let illink_args = build_illink_args(
                                &tools.il_dirs,
                                scripts,
                                &script_dlls,
                                &reflection_preserved,
                                &core_assemblies,
                                link_xml.is_file().then_some(link_xml.as_path()),
                                tools.substitutions.as_deref(),
                                &features,
                                &dll_out,
                            );
                            // Non-blocking spawn with pipe drain threads so editor progress stays responsive.
                            let spawn_res = std::process::Command::new(&tools.dotnet)
                                .arg(&tools.illink)
                                .args(&illink_args)
                                .stdout(std::process::Stdio::piped())
                                .stderr(std::process::Stdio::piped())
                                .spawn();
                            let out = match spawn_res {
                                Ok(mut child) => {
                                    use std::io::Read;
                                    let stdout_t = child.stdout.take().map(|mut s| {
                                        std::thread::spawn(move || {
                                            let mut b = Vec::new();
                                            let _ = s.read_to_end(&mut b);
                                            b
                                        })
                                    });
                                    let stderr_t = child.stderr.take().map(|mut s| {
                                        std::thread::spawn(move || {
                                            let mut b = Vec::new();
                                            let _ = s.read_to_end(&mut b);
                                            b
                                        })
                                    });
                                    let started = Instant::now();
                                    let status = loop {
                                        match child.try_wait() {
                                            Ok(Some(st)) => break Ok(st),
                                            Ok(None) => {
                                                let t = started.elapsed().as_secs_f32();
                                                if app.report_progress(
                                                    "Pack web",
                                                    0.5 * (1.0 - (-t / 15.0).exp()),
                                                    "Trimming .NET assemblies (ILLink)",
                                                ) {
                                                    let _ = child.kill();
                                                    let _ = child.wait();
                                                    return Err(BUILD_CANCELLED.into());
                                                }
                                                std::thread::sleep(std::time::Duration::from_millis(25));
                                            }
                                            Err(err) => break Err(err),
                                        }
                                    };
                                    let stdout = stdout_t.and_then(|t| t.join().ok()).unwrap_or_default();
                                    let stderr = stderr_t.and_then(|t| t.join().ok()).unwrap_or_default();
                                    status.map(|status| std::process::Output { status, stdout, stderr })
                                }
                                Err(e) => Err(e),
                            };
                            match out {
                                Ok(res) if res.status.success() => {
                                    let combined = format!(
                                        "{}\n{}",
                                        String::from_utf8_lossy(&res.stdout),
                                        String::from_utf8_lossy(&res.stderr)
                                    );
                                    let il_warns = combined.lines().filter(|l| l.contains("warning IL2")).count();
                                    if il_warns > 0 {
                                        log_info!("Build: ILLink completed with {il_warns} IL2xxx analysis warning(s)");
                                    }
                                    let conv_cmd = json!({
                                        "cmd": "webcilConvert",
                                        "converter": tools.webcil.to_string_lossy(),
                                        "inputDir": dll_out.to_string_lossy(),
                                        "outputDir": wasm_out.to_string_lossy(),
                                        "skip": script_dlls,
                                    });
                                    let conv_reply = app.with_scripts_renderer(|_| e.scripts().call(&conv_cmd));
                                    if let Some(err) = conv_reply.get("error").and_then(Json::as_str) {
                                        let msg = format!(
                                            "Webcil conversion after ILLink failed ({err}); falling back to assembly-level trimming"
                                        );
                                        log_warn!("Build: {msg}");
                                        r.warnings.push(msg);
                                    } else {
                                        let mut kept: HashMap<String, (u64, String)> = HashMap::new();
                                        if let (Some(sizes), Some(hashes)) = (
                                            conv_reply.get("sizes").and_then(Json::as_object),
                                            conv_reply.get("hashes").and_then(Json::as_object),
                                        ) {
                                            for (name, sz) in sizes {
                                                if let (Some(s), Some(h)) =
                                                    (sz.as_u64(), hashes.get(name).and_then(Json::as_str))
                                                {
                                                    kept.insert(name.clone(), (s, h.to_owned()));
                                                }
                                            }
                                        }
                                        if let Some(trimmed_js) = web_boot_with_trimmed(&js, &kept) {
                                            let current =
                                                std::fs::read_to_string(&staged).is_ok_and(|t| t == trimmed_js);
                                            let _ = std::fs::create_dir_all(staged.parent().unwrap_or(Path::new("")));
                                            if current || std::fs::write(&staged, &trimmed_js).is_ok() {
                                                let total_bytes: u64 = kept.values().map(|(s, _)| *s).sum();
                                                log_info!(
                                                    "Build: ILLink trimmed _framework to {} assemblies ({:.2} MiB uncompressed webcil)",
                                                    kept.len(),
                                                    total_bytes as f64 / (1024.0 * 1024.0)
                                                );
                                                let mut kept_list: Vec<&str> =
                                                    kept.keys().map(String::as_str).collect();
                                                kept_list.sort_unstable();
                                                let _ = std::fs::write(
                                                    &stamp_file,
                                                    serde_json::to_string(&json!({
                                                        "stamp": il_stamp,
                                                        "kept": kept_list,
                                                    }))
                                                    .unwrap_or_default(),
                                                );
                                                rels.retain(|rel| {
                                                    !all_src_asms.contains(rel) || kept.contains_key(rel)
                                                });
                                                for name in kept.keys() {
                                                    rels.insert(name.clone());
                                                    trimmed_files.insert(name.clone());
                                                }
                                                trimmed_wasm_dir = Some(wasm_out);
                                                boot = staged.clone();
                                                il_trimmed = true;
                                            }
                                        } else {
                                            let msg = "ILLink output is missing a required coreAssembly; falling back to assembly-level trimming".to_owned();
                                            log_warn!("Build: {msg}");
                                            r.warnings.push(msg);
                                        }
                                    }
                                }
                                Ok(res) => {
                                    let stderr = String::from_utf8_lossy(&res.stderr);
                                    let stdout = String::from_utf8_lossy(&res.stdout);
                                    log_warn!("Build: ILLink exited with {}: {stdout}{stderr}", res.status);
                                    r.warnings.push(format!(
                                        "ILLink exited with {}; falling back to assembly-level trimming",
                                        res.status
                                    ));
                                }
                                Err(err) => {
                                    let msg =
                                        format!("Cannot run ILLink ({err}); falling back to assembly-level trimming");
                                    log_warn!("Build: {msg}");
                                    r.warnings.push(msg);
                                }
                            }
                        }
                    }
                    Err(reason) => {
                        let msg =
                            format!("Member-level ILLink trimming skipped ({reason}); using assembly-level trimming");
                        log_warn!("Build: {msg}");
                        r.warnings.push(msg);
                    }
                }
            }

            if !il_trimmed {
                match web_boot_without(&js, &drop) {
                    Some(trimmed) if !drop.is_empty() => {
                        let current = std::fs::read_to_string(&staged).is_ok_and(|t| t == trimmed);
                        let _ = std::fs::create_dir_all(staged.parent().unwrap_or(Path::new("")));
                        if current || std::fs::write(&staged, &trimmed).is_ok() {
                            let total = reply.get("assemblies").and_then(Json::as_u64).unwrap_or(0);
                            let kept = total.saturating_sub(drop.len() as u64);
                            log_info!("Build: the web player takes {kept} of its {total} assemblies");
                            rels.retain(|rel| !drop.contains(rel));
                            boot = staged;
                        }
                    }
                    _ => {
                        let why = reply.get("error").and_then(Json::as_str).unwrap_or("none to leave out");
                        log_warn!("Build: the web player takes all its assemblies ({why})");
                    }
                }
            }
        }
        let names: BTreeSet<String> = rels.iter().map(|rel| web_name(rel)).collect();
        for f in walk_files(&framework).0 {
            if !names.contains(&rel_path(&f, &framework)) {
                let _ = std::fs::remove_file(f);
            }
        }
        let staged_root = if trimmed_wasm_dir.is_some() {
            app.project_root.join("Library").join(format!("{deflated_dir}-il"))
        } else {
            deflated.clone()
        };
        // Deflate missing/stale `_framework/*.wasm` files in parallel across all cores before syncing.
        let fw_jobs: Vec<(String, PathBuf, PathBuf, PathBuf)> = rels
            .iter()
            .map(|rel| {
                let name = web_name(rel);
                let staged = staged_root.join("_framework").join(&name);
                let dst = framework.join(&name);
                let from = if rel == "dotnet.js" {
                    boot.clone()
                } else if let Some(ref wdir) = trimmed_wasm_dir
                    && trimmed_files.contains(rel)
                {
                    wdir.join(rel)
                } else {
                    src.join(rel)
                };
                (name, from, staged, dst)
            })
            .collect();
        let wasm_jobs: Vec<usize> = fw_jobs
            .iter()
            .enumerate()
            .filter(|(_, (_, from, _, _))| from.to_string_lossy().ends_with(".wasm"))
            .map(|(i, _)| i)
            .collect();
        let wasm_errs: Vec<std::sync::Mutex<Option<String>>> =
            wasm_jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
        zengine_platform::JobSystem::get().parallel_for(wasm_jobs.len(), |k| {
            let (_, ref from, ref staged, _) = fw_jobs[wasm_jobs[k]];
            if let Err(err) = stage_web_wasm(from, staged) {
                *wasm_errs[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            }
        });
        for err in wasm_errs {
            if let Some(msg) = err.into_inner().unwrap_or_else(|e| e.into_inner()) {
                r.warnings.push(msg);
            }
        }
        for (name, from, staged, dst) in &fw_jobs {
            if from.to_string_lossy().ends_with(".wasm") {
                sync_file(staged, dst, r);
            } else {
                sync_file(from, dst, r);
            }
            files.push((format!("_framework/{name}"), std::fs::metadata(dst).map(|m| m.len()).unwrap_or(0)));
        }
    } else {
        let _ = std::fs::remove_dir_all(&framework);
        for name in WEB_PLAYER_FILES.map(web_name) {
            let dst = web_out.join(&name);
            sync_web_file(&player.join(name.trim_end_matches(".z")), &deflated.join(&name), &dst, r);
            files.push((name, std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0)));
        }
    }
    let template = if web_scripts { WEB_DOTNET_INDEX_HTML } else { WEB_INDEX_HTML };
    let has_manifest = if web_out.join(zengine_assets::bundles::CONTENT_MANIFEST_FILE).is_file() { "1" } else { "0" };
    let page = template
        .replace("{{PRODUCT_NAME}}", &html_escape(&e.settings().product_name))
        .replace("{{BUILD_VERSION}}", &web_build_version(web_out, &files))
        .replace("{{CONTENT_MANIFEST}}", has_manifest);
    if let Err(err) = zengine_core::files::write_text_file(web_out.join("index.html"), &page) {
        return Err(format!("Cannot write index.html: {err}"));
    }
    files.push(("index.html".to_string(), page.len() as u64));
    // The report lists what the output folder holds.
    r.files = files
        .into_iter()
        .map(|(rel, size)| {
            let cat = if rel == "game.pak" { "Content" } else { "Engine" };
            (rel, cat.to_string(), size)
        })
        .collect();
    r.files.sort_by_key(|f| std::cmp::Reverse(f.2));
    r.total_size = r.files.iter().map(|f| f.2).sum();
    r.warnings.push(
        "Web build: open it through a web server (browsers do not load game.pak from a file:// page); \
         Build And Run serves it from the editor"
            .into(),
    );
    if web_mt {
        r.warnings.push(
            "Web multithreading enabled: serve with Cross-Origin-Opener-Policy: same-origin and \
             Cross-Origin-Embedder-Policy: require-corp headers (Build And Run sends them automatically)"
                .into(),
        );
    }
    Ok(())
}
