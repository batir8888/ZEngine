//! C# script compilation, source hashing, hot reload, solution generation and custom asset importer hooks.

use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Instant;

use serde_json::json;
use zengine_assets::{AssetDatabase, ImportHooks};
use zengine_core::{Json, log_error, log_info, log_warn};
use zengine_script::{
    HOST_SCRIPT_PLATFORM, call_managed, compile_project_with, player_script_dir, set_script_role, write_script_solution,
};

use super::{Engine, PlayState};

/// Editor builds run their importers and callbacks with the target's role, while source runs use player symbols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptTarget {
    Editor,
    ServerEditor,
    Client,
    Server,
}

impl ScriptTarget {
    pub(super) fn is_editor(self) -> bool {
        matches!(self, Self::Editor | Self::ServerEditor)
    }

    fn is_server(self) -> bool {
        matches!(self, Self::ServerEditor | Self::Server)
    }
}

pub(super) struct AsyncCompile {
    thread: JoinHandle<Result<String, String>>,
    start: Instant,
}

const FNV_OFFSET: u64 = 1469598103934665603;
const FNV_PRIME: u64 = 1099511628211;

fn fnv_bytes(mut h: u64, s: &str) -> u64 {
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(FNV_PRIME);
    }
    h
}

fn collect_sources(dir: &Path, out: &mut Vec<(String, u64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            collect_sources(&p, out);
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        if ext != "cs" && ext != "asmdef" && ext != "asmref" {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        let time = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        let stamp = time ^ md.len().wrapping_mul(0x9E3779B97F4A7C15);
        out.push((p.to_string_lossy().into_owned(), stamp));
    }
}

/// Hash of the script sources (paths, stamps and sizes) under `dir`; `any` = at least one script file.
fn hash_sources(dir: &Path) -> (u64, bool) {
    let mut files = Vec::new();
    collect_sources(dir, &mut files);
    files.sort();
    let mut h = FNV_OFFSET;
    for (p, s) in &files {
        h = fnv_bytes(h, p);
        h = (h ^ s).wrapping_mul(FNV_PRIME);
    }
    (h, !files.is_empty())
}

/// Scripts of Assets/ and of every mounted package (C++ `HashScriptSources`).
pub fn hash_script_sources(db: &AssetDatabase) -> (u64, bool) {
    let (mut h, mut any) = hash_sources(&db.assets_root());
    for (name, dir) in db.package_mounts() {
        let (ph, any_pkg) = hash_sources(dir);
        any |= any_pkg;
        h = fnv_bytes(h, name);
        h = (h ^ ph).wrapping_mul(FNV_PRIME);
    }
    (h, any)
}

/// Compiler output for the log; never empty, so a failure always says something.
fn or_no_diagnostics(diag: &str) -> &str {
    if diag.trim().is_empty() { "the compiler reported failure without diagnostics" } else { diag }
}

impl Engine {
    pub fn script_assembly_path(&self) -> PathBuf {
        let cfg = self.config.borrow();
        if !cfg.compile_scripts {
            return cfg.prebuilt_assembly.clone();
        }
        let root = &cfg.project_root;
        let dir = match cfg.script_target {
            ScriptTarget::Editor => root.join("Library/ScriptAssemblies"),
            ScriptTarget::ServerEditor => root.join("Library/ServerEditorScriptAssemblies"),
            target => player_script_dir(root, target.is_server()),
        };
        dir.join("Assembly-CSharp.dll")
    }

    fn script_options(&self) -> (&'static str, Vec<String>) {
        let target = self.config.borrow().script_target;
        let mut defines = self.settings.borrow().scripting_define_list();
        set_script_role(&mut defines, target.is_server());
        (if target.is_editor() { "Editor" } else { HOST_SCRIPT_PLATFORM }, defines)
    }

    /// Scope a build's editor code to its role. Restore Play mode's assemblies even if the build was cancelled.
    pub fn build_script_scope(&self, server: bool) -> impl Drop + '_ {
        struct Restore<'a>(&'a Engine, ScriptTarget);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let engine = self.0;
                if engine.config.borrow().script_target != self.1 {
                    engine.config.borrow_mut().script_target = self.1;
                    engine.scripts.unload_assembly();
                    engine.rebuild_scripts();
                }
            }
        }
        self.wait_script_rebuild();
        let target = if server { ScriptTarget::ServerEditor } else { ScriptTarget::Editor };
        let previous = std::mem::replace(&mut self.config.borrow_mut().script_target, target);
        Restore(self, previous)
    }
    pub fn script_diagnostics(&self) -> String {
        self.script_diagnostics.borrow().clone()
    }
    /// Every error and warning of the last script compilation, errors first (`{file, line, col, endLine, endCol,
    /// severity, id, message, assembly}`; [`script_diagnostics`](Self::script_diagnostics) is capped text).
    pub fn script_diagnostic_list(&self) -> Vec<Json> {
        self.script_diagnostic_list.borrow().clone()
    }

    fn set_script_result(&self, ok: bool, diag: &str) {
        let list = if diag.is_empty() && ok {
            Vec::new()
        } else {
            let dir = self.script_assembly_path().parent().map(Path::to_path_buf).unwrap_or_default();
            zengine_script::compile_result_diagnostics(&dir, ok, diag)
        };
        *self.script_diagnostic_list.borrow_mut() = list;
        *self.script_diagnostics.borrow_mut() = diag.to_owned();
        self.scripts_ok.set(ok);
    }
    pub fn scripts_ok(&self) -> bool {
        self.scripts_ok.get()
    }

    fn script_hash(&self) -> (u64, bool) {
        let (h, any) = hash_script_sources(&self.db.borrow());
        let h = fnv_bytes(h, &self.settings.borrow().scripting_defines);
        // Switching the code optimization recompiles like a changed script.
        (fnv_bytes(h, if self.scripts.release_code() { "release" } else { "" }), any)
    }

    /// Polls source timestamps: true when scripts changed since the last compilation.
    pub fn script_sources_changed(&self) -> bool {
        if !self.config.borrow().compile_scripts {
            return false; // player builds run a prebuilt assembly
        }
        self.script_hash().0 != self.script_signature.get()
    }

    fn write_solution(&self) {
        let (root, managed) = {
            let c = self.config.borrow();
            if c.script_target != ScriptTarget::Editor {
                return;
            }
            (c.project_root.clone(), c.managed_dir.clone())
        };
        if !managed.as_os_str().is_empty() && managed.join("ZEngine.dll").exists() {
            write_script_solution(&root, &managed);
        }
    }

    /// Editor: registers the C# importers/postprocessors of the loaded code with the asset database (FR-AST-08).
    /// Managed importers must not call back into the asset database through the bridge (it is borrowed while
    /// they run).
    pub fn sync_custom_importers(&self) {
        if !self.is_editor() || !self.scripts.ready() {
            return;
        }
        let Some(api) = self.scripts.managed_api() else { return };
        let hooks = ImportHooks {
            import: Some(Box::new(move |path: &str, guid: &str, out_dir: &Path, error: &mut String| {
                let r = call_managed(
                    &api,
                    &json!({"cmd": "importAsset", "path": path, "guid": guid, "out": out_dir.to_string_lossy()}),
                );
                if r.get("ok").and_then(Json::as_bool) == Some(true) {
                    return true;
                }
                *error = if r.is_object() {
                    r.get("error").and_then(Json::as_str).unwrap_or("import failed").to_owned()
                } else {
                    "no reply from the importer".into()
                };
                false
            })),
            changed: Some(Box::new(
                move |imported: &[String], deleted: &[String], moved: &[String], from: &[String]| {
                    let r = call_managed(
                        &api,
                        &json!({"cmd": "assetsChanged", "imported": imported, "deleted": deleted, "moved": moved,
                        "movedFrom": from}),
                    );
                    r.get("reimport")
                        .and_then(Json::as_array)
                        .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect())
                        .unwrap_or_default()
                },
            )),
        };
        let list = self.scripts.call(&json!({"cmd": "importers"}));
        let mut importers = std::collections::BTreeMap::new();
        if let Some(a) = list.as_array() {
            for i in a {
                let ext = i.get("ext").and_then(Json::as_str).unwrap_or("").to_owned();
                importers.insert(ext, i.get("version").and_then(Json::as_i64).unwrap_or(0) as i32);
            }
        }
        let mut db = self.db.borrow_mut();
        db.set_import_hooks(hooks);
        db.set_custom_importers(importers);
    }

    /// Background compilation (editor, edit mode): Roslyn runs on a worker thread, the new code is loaded on the
    /// calling thread by [`Self::poll_script_rebuild`].
    pub fn begin_rebuild_scripts_async(&self) -> bool {
        if self.async_compile.borrow().is_some()
            || !self.scripts.ready()
            || self.state.get() != PlayState::Edit
            || !self.config.borrow().compile_scripts
        {
            return false;
        }
        let (h, any) = self.script_hash();
        if !any {
            self.rebuild_scripts(); // nothing to compile: unload synchronously
            return false;
        }
        self.script_signature.set(h);
        let Some(api) = self.scripts.managed_api() else { return false };
        let root = self.project_root();
        let out = self.script_assembly_path().parent().map(Path::to_path_buf).unwrap_or_default();
        let (platform, defines) = self.script_options();
        let waker = self.compile_waker.borrow().clone();
        let thread = std::thread::spawn(move || {
            let res = compile_project_with(&api, &root, &out, platform, &defines);
            if let Some(w) = waker {
                w();
            }
            res
        });
        *self.async_compile.borrow_mut() = Some(AsyncCompile { thread, start: Instant::now() });
        log_info!("Compiling scripts in the background...");
        true
    }

    pub fn script_rebuild_running(&self) -> bool {
        self.async_compile.borrow().is_some()
    }

    pub fn script_rebuild_seconds(&self) -> f64 {
        self.async_compile.borrow().as_ref().map_or(0.0, |a| a.start.elapsed().as_secs_f64())
    }

    /// Loads the result of a finished background compilation. True once, when the result is in
    /// [`Self::scripts_ok`].
    pub fn poll_script_rebuild(&self) -> bool {
        if !self.async_compile.borrow().as_ref().is_some_and(|a| a.thread.is_finished()) {
            return false;
        }
        let Some(job) = self.async_compile.borrow_mut().take() else { return false };
        let result = job.thread.join().unwrap_or_else(|_| Err("the compiler thread panicked".into()));
        let ok = result.is_ok() && self.scripts.load_assembly(&self.script_assembly_path(), true);
        self.write_solution();
        let ms = job.start.elapsed().as_secs_f64() * 1000.0;
        let diag = match result {
            Ok(d) if !ok => self.scripts.with_load_error(d),
            Ok(d) | Err(d) => d,
        };
        self.set_script_result(ok, &diag);
        if ok {
            log_info!(
                "Scripts compiled and loaded: {} behaviour type(s) in {ms:.0} ms",
                self.scripts.script_types().len()
            );
            if !diag.is_empty() {
                log_warn!("{diag}");
            }
            self.sync_custom_importers();
        } else {
            log_error!("Script compilation failed:\n{}", or_no_diagnostics(&diag));
        }
        true
    }

    /// Finishes a running background compilation (before Play, etc.).
    pub fn wait_script_rebuild(&self) {
        if self.async_compile.borrow().is_none() {
            return;
        }
        while !self.async_compile.borrow().as_ref().is_some_and(|a| a.thread.is_finished()) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.poll_script_rebuild();
    }

    /// Compile + load (edit mode only).
    pub fn rebuild_scripts(&self) -> bool {
        self.wait_script_rebuild();
        if !self.scripts.ready() {
            if self.config.borrow().compile_scripts {
                log_error!("Scripts were not compiled: the .NET runtime is not running (see the error at startup)");
            }
            return false;
        }
        if self.state.get() != PlayState::Edit {
            return false;
        }
        if !self.config.borrow().compile_scripts {
            return self.scripts_ok.get();
        }
        let (h, any) = self.script_hash();
        self.script_signature.set(h);
        if !any {
            self.scripts.unload_assembly();
            self.set_script_result(true, "");
            return true;
        }
        let t0 = Instant::now();
        let (platform, defines) = self.script_options();
        let result =
            self.scripts.compile_and_load_for(&self.project_root(), &self.script_assembly_path(), platform, &defines);
        // IDE projects follow the assembly layout (one .csproj per assembly definition).
        self.write_solution();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ok = result.is_ok();
        let diag = match result {
            Ok(d) | Err(d) => d,
        };
        self.set_script_result(ok, &diag);
        if ok {
            log_info!(
                "Scripts compiled and loaded: {} behaviour type(s) in {ms:.0} ms",
                self.scripts.script_types().len()
            );
            if !diag.is_empty() {
                log_warn!("{diag}");
            }
            self.sync_custom_importers();
        } else {
            log_error!("Script compilation failed:\n{}", or_no_diagnostics(&diag));
        }
        ok
    }

    /// Play mode: compile, then swap the running scripts to the new code keeping their serialized state. Keeps the
    /// old code running on errors. In edit mode: [`Self::rebuild_scripts`].
    pub fn hot_reload_scripts(&self) -> bool {
        if self.state.get() == PlayState::Edit {
            return self.rebuild_scripts();
        }
        if !self.scripts.ready() || !self.config.borrow().compile_scripts {
            return false;
        }
        let (h, _) = self.script_hash();
        self.script_signature.set(h); // also on failure: wait for the next change instead of retrying every poll
        let t0 = Instant::now();
        let (platform, defines) = self.script_options();
        let result = self.scripts.hot_reload_for(
            &self.scene,
            &self.project_root(),
            &self.script_assembly_path(),
            platform,
            &defines,
        );
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ok = result.is_ok();
        let diag = match result {
            Ok(d) | Err(d) => d,
        };
        self.set_script_result(ok, &diag);
        if ok {
            log_info!("Scripts reloaded while playing in {ms:.0} ms");
        } else {
            log_error!("Script compilation failed (the previous code keeps running):\n{}", or_no_diagnostics(&diag));
        }
        ok
    }
}
