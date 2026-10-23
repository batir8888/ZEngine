//! Shader assets of a project: parsed `.shader` files and compiled shader graphs, reloaded when the file (or a
//! sub graph a graph calls) changes, plus in-memory shaders for editor previews.
//!
//! Port of AssetDatabase::LoadShader / ShaderStamp / LoadComputeShader of the C++ engine (the asset database
//! does not know shader types in Rust; it supplies paths and file stamps).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::{Json, files};

use crate::shader::{ComputeShaderAsset, ShaderAsset};
use crate::shadergraph::{ShaderGraph, database_loader, generate_shader};

#[derive(Default)]
pub struct ShaderLibrary {
    shaders: HashMap<String, (u64, Arc<ShaderAsset>)>,
    compute: HashMap<String, (u64, Arc<ComputeShaderAsset>)>,
    /// (stamp epoch, stamp) per reference.
    stamps: HashMap<String, (u64, u64)>,
    /// Graph file stamp -> the sub graphs it calls.
    graph_deps: HashMap<String, (u64, Vec<String>)>,
    transient: HashMap<String, (u64, Arc<ShaderAsset>)>,
    /// Shaders whose passes a shader takes with UsePass (references).
    use_deps: HashMap<String, Vec<String>>,
    /// Shaders being loaded (UsePass cycles).
    loading: Vec<String>,
}

fn is_graph(path: &str) -> bool {
    path.ends_with(".shadergraph") || path.ends_with(".shadersubgraph")
}

impl ShaderLibrary {
    /// In-memory shaders (editor previews), looked up before files; `None` removes one.
    pub fn register_transient(&mut self, r: &str, shader: Option<Arc<ShaderAsset>>, version: u64) {
        match shader {
            Some(s) => self.transient.insert(r.to_owned(), (version, s)),
            None => self.transient.remove(r),
        };
    }

    /// Changes when a shader or anything it is generated from (sub graphs of a shader graph) changes. Files are
    /// checked once per stamp epoch of the asset database.
    pub fn stamp(&mut self, db: &AssetDatabase, r: &str) -> u64 {
        if let Some((v, _)) = self.transient.get(r) {
            return *v;
        }
        let epoch = db.stamp_epoch();
        if let Some(&(e, s)) = self.stamps.get(r)
            && e == epoch
        {
            return s;
        }
        let s = self.compute_stamp(db, r);
        self.stamps.insert(r.to_owned(), (epoch, s));
        s
    }

    fn compute_stamp(&mut self, db: &AssetDatabase, r: &str) -> u64 {
        let mut stamp = db.asset_file_stamp(r);
        let path = db.path_from_ref(r);
        if stamp == 0 || !is_graph(&path) {
            // The shaders it takes passes from.
            for d in self.use_deps.get(r).into_iter().flatten() {
                stamp = stamp.wrapping_mul(1099511628211) ^ db.asset_file_stamp(d);
            }
            return stamp;
        }
        // Graphs: also the sub graphs they call (recursively, at most a few levels). A graph's sub graph list
        // is parsed again only when its file changed.
        let mut todo = vec![r.to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(cur) = todo.pop() {
            if seen.len() >= 64 || !seen.insert(cur.clone()) {
                continue;
            }
            let own = if cur == r { stamp } else { db.asset_file_stamp(&cur) };
            if cur != r {
                stamp = stamp.wrapping_mul(1099511628211) ^ own;
            }
            let deps = self.graph_deps.entry(cur.clone()).or_default();
            if deps.0 != own || own == 0 {
                *deps = (own, Vec::new());
                let text = files::read_text_file(db.absolute_path(&db.path_from_ref(&cur))).unwrap_or_default();
                if let Ok(j) = serde_json::from_str::<Json>(&text) {
                    for n in j.get("nodes").and_then(Json::as_array).into_iter().flatten() {
                        if n.get("type").and_then(Json::as_str) == Some("SubGraph") {
                            let a = n.get("params").and_then(|p| p.get("asset")).and_then(Json::as_str).unwrap_or("");
                            deps.1.push(a.to_owned());
                        }
                    }
                }
            }
            todo.extend(deps.1.iter().cloned());
        }
        stamp
    }

    /// The parsed shader (errors are kept in the result); `None` when the file is missing.
    pub fn load(&mut self, db: &AssetDatabase, r: &str) -> Option<Arc<ShaderAsset>> {
        if let Some((_, s)) = self.transient.get(r) {
            return Some(s.clone());
        }
        let stamp = self.stamp(db, r);
        if stamp == 0 {
            return None;
        }
        if let Some((s, a)) = self.shaders.get(r)
            && *s == stamp
        {
            return Some(a.clone());
        }
        let path = db.path_from_ref(r);
        let text = files::read_text_file(db.absolute_path(&path)).ok()?;
        let asset = if is_graph(&path) {
            // Shader graphs are compiled to shader code first.
            match serde_json::from_str::<Json>(&text).ok().and_then(|j| ShaderGraph::from_json(&j)) {
                None => ShaderAsset {
                    path: path.clone(),
                    errors: vec![format!("{path}: not a valid shader graph")],
                    ..Default::default()
                },
                Some(g) => {
                    let stem =
                        Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let loader = database_loader(db);
                    let out = generate_shader(&g, &format!("Shader Graphs/{stem}"), &path, None, 0, &loader);
                    let mut s = ShaderAsset::parse(&out.shader_text, &path);
                    s.errors.extend(out.errors.iter().map(|e| format!("{path}: {e}")));
                    s
                }
            }
        } else {
            let mut s = ShaderAsset::parse(&text, &path);
            self.resolve_use_passes(db, r, &mut s);
            s
        };
        let a = Arc::new(asset);
        self.shaders.insert(r.to_owned(), (stamp, a.clone()));
        Some(a)
    }

    /// Replaces the UsePass placeholders of `s` (loaded from `r`) with the named passes of other shaders (found by
    /// their `Shader "..."` names among the project's shaders).
    fn resolve_use_passes(&mut self, db: &AssetDatabase, r: &str, s: &mut ShaderAsset) {
        if s.passes.iter().all(|p| p.use_pass.is_empty()) {
            self.use_deps.remove(r);
            return;
        }
        self.loading.push(r.to_owned());
        let shaders: Vec<String> = db
            .all()
            .iter()
            .filter(|a| a.asset_type == AssetType::Shader)
            .map(|a| a.guid.to_string())
            .filter(|g| !self.loading.contains(g))
            .collect();
        let mut deps = Vec::new();
        let mut passes = Vec::with_capacity(s.passes.len());
        for p in std::mem::take(&mut s.passes) {
            if p.use_pass.is_empty() {
                passes.push(p);
                continue;
            }
            let (shader_name, pass_name) = p.use_pass.rsplit_once('/').unwrap_or(("", p.use_pass.as_str()));
            let mut found = None;
            for g in &shaders {
                if let Some(other) = self.load(db, g).filter(|o| o.name == shader_name) {
                    found = other
                        .passes
                        .iter()
                        .find(|q| q.use_pass.is_empty() && q.name.eq_ignore_ascii_case(pass_name))
                        .map(|q| (g.clone(), other.clone(), q.clone()));
                    break;
                }
            }
            match found {
                Some((g, other, mut q)) => {
                    if q.origin.is_none() {
                        q.origin = Some((other.path.clone(), other.includes.clone()));
                    }
                    deps.push(g);
                    passes.push(q);
                }
                None => s.errors.push(format!("{}: UsePass \"{}\": no such shader or pass", s.path, p.use_pass)),
            }
        }
        s.passes = passes;
        s.summarize();
        self.loading.pop();
        self.use_deps.insert(r.to_owned(), deps);
    }

    /// The parsed .compute asset; reloaded when the file changes.
    pub fn load_compute(&mut self, db: &mut AssetDatabase, r: &str) -> Option<Arc<ComputeShaderAsset>> {
        let stamp = db.cached_file_stamp(r);
        if stamp == 0 {
            return None;
        }
        if let Some((s, a)) = self.compute.get(r)
            && *s == stamp
        {
            return Some(a.clone());
        }
        let path = db.path_from_ref(r);
        let text = files::read_text_file(db.absolute_path(&path)).ok()?;
        let a = Arc::new(ComputeShaderAsset::parse(&text, &path));
        self.compute.insert(r.to_owned(), (stamp, a.clone()));
        Some(a)
    }

    pub fn clear(&mut self) {
        self.use_deps.clear();
        self.shaders.clear();
        self.compute.clear();
        self.stamps.clear();
    }
}
