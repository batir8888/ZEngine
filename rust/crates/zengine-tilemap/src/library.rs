//! The tile library (C++ `TileLibrary`): .tile assets cached by file stamp, runtime tiles registered by scripts,
//! and palettes. Process-wide like the C++ one; the asset database is passed in to resolve references.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use zengine_assets::AssetDatabase;
use zengine_core::{Json, files};

use crate::asset::{TileAsset, TilePaletteAsset};

#[derive(Default)]
struct Library {
    tiles: HashMap<String, (u64, Option<Arc<TileAsset>>)>,
    transient: HashMap<String, Arc<TileAsset>>,
    palettes: HashMap<String, (u64, Option<Arc<TilePaletteAsset>>)>,
    generation: u64,
    transient_counter: u64,
}

static LIBRARY: LazyLock<Mutex<Library>> =
    LazyLock::new(|| Mutex::new(Library { generation: 1, ..Default::default() }));

fn lib() -> MutexGuard<'static, Library> {
    LIBRARY.lock().unwrap_or_else(|e| e.into_inner())
}

fn pretty(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_default()
}

fn read_json(db: &AssetDatabase, r: &str) -> Option<Json> {
    let text = files::read_text_file(db.absolute_path(&db.path_from_ref(r))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Changes whenever a tile asset changes (on disk, saved, or registered at run time).
pub fn generation() -> u64 {
    lib().generation
}

/// A tile asset by reference (transient tiles first, then the .tile file, reloaded when it changed).
pub fn load(db: &AssetDatabase, r: &str) -> Option<Arc<TileAsset>> {
    if r.is_empty() {
        return None;
    }
    if let Some(t) = lib().transient.get(r) {
        return Some(t.clone());
    }
    let stamp = db.asset_file_stamp(r);
    let known = {
        let l = lib();
        match l.tiles.get(r) {
            Some((s, t)) if *s == stamp => return t.clone(),
            other => other.is_some(),
        }
    };
    if stamp == 0 {
        return None;
    }
    let t = read_json(db, r).and_then(|j| TileAsset::parse(&j)).map(Arc::new);
    let mut l = lib();
    if known {
        l.generation += 1; // changed on disk
    }
    l.tiles.insert(r.to_owned(), (stamp, t.clone()));
    t
}

/// Registers a tile made at run time; returns a reference usable like a GUID.
pub fn register_transient(t: &TileAsset) -> String {
    let mut l = lib();
    l.transient_counter += 1;
    let r = format!("7113000000000000000000{:010}", l.transient_counter);
    l.transient.insert(r.clone(), Arc::new(t.clone()));
    l.generation += 1;
    r
}

pub fn clear_transient() {
    let mut l = lib();
    if !l.transient.is_empty() {
        l.generation += 1;
    }
    l.transient.clear();
}

/// Writes a .tile asset and updates every user.
pub fn save(db: &AssetDatabase, r: &str, t: &TileAsset) -> bool {
    let path = db.path_from_ref(r);
    if path.is_empty() || files::write_text_file(db.absolute_path(&path), &pretty(&t.to_json())).is_err() {
        return false;
    }
    let stamp = db.asset_file_stamp(r);
    let mut l = lib();
    l.tiles.insert(r.to_owned(), (stamp, Some(Arc::new(t.clone()))));
    l.generation += 1;
    true
}

pub fn load_palette(db: &AssetDatabase, r: &str) -> Option<Arc<TilePaletteAsset>> {
    if r.is_empty() {
        return None;
    }
    let stamp = db.asset_file_stamp(r);
    if let Some((s, p)) = lib().palettes.get(r)
        && *s == stamp
    {
        return p.clone();
    }
    if stamp == 0 {
        return None;
    }
    let p = read_json(db, r).and_then(|j| TilePaletteAsset::parse(&j)).map(Arc::new);
    lib().palettes.insert(r.to_owned(), (stamp, p.clone()));
    p
}

pub fn save_palette(db: &AssetDatabase, r: &str, p: &TilePaletteAsset) -> bool {
    let path = db.path_from_ref(r);
    if path.is_empty() || files::write_text_file(db.absolute_path(&path), &pretty(&p.to_json())).is_err() {
        return false;
    }
    let stamp = db.asset_file_stamp(r);
    lib().palettes.insert(r.to_owned(), (stamp, Some(Arc::new(p.clone()))));
    true
}
