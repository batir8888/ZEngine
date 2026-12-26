//! Shader variant selection in shipped games.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use zengine_core::{Json, log_warn};

/// The manifest of a precompiled cache: `{"shaders": {"<shader path>": {"<pass>": [[keywords], ...]}}}`.
pub const MANIFEST: &str = "variants.json";

/// Precompiled variants per (shader path, pass).
pub type Manifest = BTreeMap<(String, usize), Vec<Vec<String>>>;

/// The manifests of the shipped caches, by folder.
static SHIPPED: RwLock<Vec<(PathBuf, Manifest)>> = RwLock::new(Vec::new());

/// Reads the manifest of a shipped cache folder ([`crate::program::add_shipped_cache`]).
pub(crate) fn load_manifest(dir: &Path) {
    let Some(j) = zengine_core::files::read_text_file(dir.join(MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str::<Json>(&t).ok())
    else {
        return;
    };
    let mut m = Manifest::new();
    for (path, passes) in j.get("shaders").and_then(Json::as_object).into_iter().flatten() {
        for (pass, variants) in passes.as_object().into_iter().flatten() {
            let Ok(pass) = pass.parse::<usize>() else { continue };
            let list: Vec<Vec<String>> = serde_json::from_value(variants.clone()).unwrap_or_default();
            m.insert((path.clone(), pass), list);
        }
    }
    let mut s = SHIPPED.write().unwrap_or_else(|e| e.into_inner());
    s.retain(|(d, _)| d != dir);
    s.push((dir.to_path_buf(), m));
}

pub(crate) fn unload_manifest(dir: &Path) {
    SHIPPED.write().unwrap_or_else(|e| e.into_inner()).retain(|(d, _)| d != dir);
}

/// The variant of `variants` closest to `active`: the most keywords in common, then the fewest others.
pub fn nearest_variant<'a>(variants: &'a [Vec<String>], active: &[String]) -> Option<&'a Vec<String>> {
    variants.iter().max_by_key(|v| {
        let common = v.iter().filter(|k| active.contains(k)).count();
        (common, std::cmp::Reverse(v.len() - common))
    })
}

/// The keywords to draw pass `pass` of the shader at `path` with: `active` when no shipped cache knows the shader
/// or one has this variant, else the closest shipped variant (a build strips variants; its player has no
/// compiler). The substitution is logged once per variant.
pub fn shipped_variant(path: &str, pass: usize, active: Vec<String>) -> Vec<String> {
    let shipped = SHIPPED.read().unwrap_or_else(|e| e.into_inner());
    let key = (path.to_owned(), pass);
    let lists: Vec<&Vec<Vec<String>>> = shipped.iter().filter_map(|(_, m)| m.get(&key)).collect();
    if lists.is_empty() || lists.iter().any(|l| l.contains(&active)) {
        return active;
    }
    let all: Vec<Vec<String>> = lists.into_iter().flatten().cloned().collect();
    let Some(near) = nearest_variant(&all, &active).cloned() else { return active };
    static LOGGED: Mutex<BTreeSet<(String, usize, Vec<String>)>> = Mutex::new(BTreeSet::new());
    if LOGGED.lock().unwrap_or_else(|e| e.into_inner()).insert((key.0, pass, active.clone())) {
        log_warn!(
            "Shader {path} pass {pass}: variant [{}] was stripped from the build; drawing with [{}]",
            active.join(" "),
            near.join(" ")
        );
    }
    near
}
