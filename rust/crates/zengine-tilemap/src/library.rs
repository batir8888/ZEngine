//! The tile library (C++ `TileLibrary`): .tile assets cached by file stamp, runtime tiles registered by scripts,
//! and palettes. Lock-free generation counter, `RwLock` + `FastMap` storage, and zero `stat` calls during Play Mode.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use zengine_assets::AssetDatabase;
use zengine_core::{FastMap, Json, files};

use crate::asset::{TileAsset, TilePaletteAsset};

#[derive(Default)]
struct Library {
    /// Cached `.tile` assets: `(db_version, file_stamp, asset)`.
    tiles: FastMap<String, (u64, u64, Option<Arc<TileAsset>>)>,
    transient: FastMap<String, Arc<TileAsset>>,
    palettes: FastMap<String, (u64, u64, Option<Arc<TilePaletteAsset>>)>,
    transient_counter: u64,
}

static GENERATION: AtomicU64 = AtomicU64::new(1);
static PLAY_MODE: AtomicBool = AtomicBool::new(false);
static LIBRARY: LazyLock<RwLock<Library>> = LazyLock::new(|| RwLock::new(Library::default()));

fn bump_generation() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn pretty(j: &Json) -> String {
    serde_json::to_string_pretty(j).unwrap_or_default()
}

fn read_json(db: &AssetDatabase, r: &str) -> Option<Json> {
    let text = files::read_text_file(db.absolute_path(&db.path_from_ref(r))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Switches Play Mode on/off: in Play Mode tile assets are not re-stat'd on disk.
pub fn set_play_mode(playing: bool) {
    PLAY_MODE.store(playing, Ordering::Relaxed);
}

/// True while the engine is in Play Mode (no periodic disk `stat` polling).
#[inline]
pub fn is_play_mode() -> bool {
    PLAY_MODE.load(Ordering::Relaxed)
}

/// Changes whenever a tile asset changes (on disk, saved, or registered at run time). Lock-free.
#[inline]
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// A tile asset by reference (transient tiles first, then cached `.tile` file).
/// Avoids disk `stat` calls in Play Mode and whenever `db.version()` has not changed.
pub fn load(db: &AssetDatabase, r: &str) -> Option<Arc<TileAsset>> {
    if r.is_empty() {
        return None;
    }
    let db_ver = db.version();
    let playing = is_play_mode();
    {
        let l = LIBRARY.read().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = l.transient.get(r) {
            return Some(Arc::clone(t));
        }
        if let Some((ver, _, t)) = l.tiles.get(r)
            && (playing || *ver == db_ver)
        {
            return t.clone();
        }
    }
    reload_from_disk(db, r, db_ver)
}

/// Explicitly checks disk mtime for `r` (Edit Mode hot-reload polling only) and reloads if changed.
pub(crate) fn refresh_if_changed(db: &AssetDatabase, r: &str) {
    if r.is_empty() || is_play_mode() {
        return;
    }
    {
        let l = LIBRARY.read().unwrap_or_else(|e| e.into_inner());
        if l.transient.contains_key(r) {
            return;
        }
    }
    let _ = reload_from_disk(db, r, db.version());
}

fn reload_from_disk(db: &AssetDatabase, r: &str, db_ver: u64) -> Option<Arc<TileAsset>> {
    let stamp = db.asset_file_stamp(r);
    let known = {
        let l = LIBRARY.read().unwrap_or_else(|e| e.into_inner());
        match l.tiles.get(r) {
            Some((_, s, t)) if *s == stamp => {
                let res = t.clone();
                drop(l);
                let mut w = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = w.tiles.get_mut(r) {
                    entry.0 = db_ver;
                }
                return res;
            }
            other => other.is_some(),
        }
    };
    if stamp == 0 {
        return None;
    }
    let t = read_json(db, r).and_then(|j| TileAsset::parse(&j)).map(Arc::new);
    let mut l = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
    if known {
        bump_generation(); // changed on disk
    }
    l.tiles.insert(r.to_owned(), (db_ver, stamp, t.clone()));
    t
}

/// Registers a tile made at run time; returns a reference usable like a GUID.
pub fn register_transient(t: &TileAsset) -> String {
    let mut l = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
    l.transient_counter += 1;
    let r = format!("7113000000000000000000{:010}", l.transient_counter);
    l.transient.insert(r.clone(), Arc::new(t.clone()));
    bump_generation();
    r
}

pub fn clear_transient() {
    let mut l = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
    if !l.transient.is_empty() {
        bump_generation();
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
    let mut l = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
    l.tiles.insert(r.to_owned(), (db.version(), stamp, Some(Arc::new(t.clone()))));
    bump_generation();
    true
}

pub fn load_palette(db: &AssetDatabase, r: &str) -> Option<Arc<TilePaletteAsset>> {
    if r.is_empty() {
        return None;
    }
    let db_ver = db.version();
    let playing = is_play_mode();
    {
        let l = LIBRARY.read().unwrap_or_else(|e| e.into_inner());
        if let Some((ver, _, p)) = l.palettes.get(r)
            && (playing || *ver == db_ver)
        {
            return p.clone();
        }
    }
    let stamp = db.asset_file_stamp(r);
    {
        let l = LIBRARY.read().unwrap_or_else(|e| e.into_inner());
        if let Some((_, s, p)) = l.palettes.get(r)
            && *s == stamp
        {
            return p.clone();
        }
    }
    if stamp == 0 {
        return None;
    }
    let p = read_json(db, r).and_then(|j| TilePaletteAsset::parse(&j)).map(Arc::new);
    let mut l = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
    l.palettes.insert(r.to_owned(), (db_ver, stamp, p.clone()));
    p
}

pub fn save_palette(db: &AssetDatabase, r: &str, p: &TilePaletteAsset) -> bool {
    let path = db.path_from_ref(r);
    if path.is_empty() || files::write_text_file(db.absolute_path(&path), &pretty(&p.to_json())).is_err() {
        return false;
    }
    let stamp = db.asset_file_stamp(r);
    let mut l = LIBRARY.write().unwrap_or_else(|e| e.into_inner());
    l.palettes.insert(r.to_owned(), (db.version(), stamp, Some(Arc::new(p.clone()))));
    true
}
