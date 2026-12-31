//! File helpers with transparent read-only `ZENGPAK2` package overlay support.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub use crate::pak::{
    BundleGuard, FileReader, PAK_MAGIC, PakArchive, PakEntry, PakGuard, has_pak, mount_bundle, mount_pak,
    mounted_bundles, read_pak_entry, unmount_bundle, unmount_pak,
};

/// One entry returned by [`read_dir`] (from disk, a mounted `game.pak`, or both merged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    /// Last write time in nanoseconds since `UNIX_EPOCH` (`0` if unavailable).
    pub mtime: u64,
}

/// Last write time in nanoseconds since `UNIX_EPOCH` (`0` if unavailable or before epoch).
pub fn metadata_time(meta: &fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64)
}

/// Reads a UTF-8 text file, stripping a UTF-8 BOM. Invalid UTF-8 is replaced with U+FFFD.
/// Falls back to a mounted `game.pak` when the file is not on disk.
pub fn read_text_file(path: impl AsRef<Path>) -> io::Result<String> {
    let mut bytes = read_binary_file(path)?;
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        bytes.drain(..3);
    }
    // Valid UTF-8 (the usual case) keeps the buffer as it is.
    Ok(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// Atomic write: temp file + rename, creating parent directories.
pub fn write_text_file(path: impl AsRef<Path>, text: &str) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, text)?;
    if fs::rename(&tmp, path).is_err() {
        // Rename over an existing file can fail on some setups; fall back to copy.
        let r = fs::copy(&tmp, path).map(|_| ());
        let _ = fs::remove_file(&tmp);
        return r;
    }
    Ok(())
}

/// Reads a binary file from disk, falling back to mounted `game.pak` / content bundle overlays by priority.
pub fn read_binary_file(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    match fs::read(path) {
        Ok(b) => Ok(b),
        Err(e) => {
            for (arc, rel) in crate::pak::resolve_mounted_all(path) {
                if let Ok(b) = arc.read_file(&rel) {
                    return Ok(b);
                }
            }
            Err(e)
        }
    }
}

/// Reads up to `n` leading bytes from a file on disk or inside mounted `game.pak` / content bundle overlays.
pub fn read_head(path: impl AsRef<Path>, n: usize) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    match fs::File::open(path) {
        Ok(f) => {
            let mut head = Vec::with_capacity(n);
            f.take(n as u64).read_to_end(&mut head)?;
            Ok(head)
        }
        Err(e) => {
            for (arc, rel) in crate::pak::resolve_mounted_all(path) {
                if let Ok(head) = arc.read_head(&rel, n) {
                    return Ok(head);
                }
            }
            Err(e)
        }
    }
}

/// Opens a random-access `Read + Seek` handle from disk or mounted `game.pak` / content bundle overlays.
pub fn open_reader(path: impl AsRef<Path>) -> io::Result<FileReader> {
    let path = path.as_ref();
    match fs::File::open(path) {
        Ok(f) => Ok(FileReader::File(f)),
        Err(e) => {
            for (arc, rel) in crate::pak::resolve_mounted_all(path) {
                if let Ok(r) = arc.open_reader(&rel) {
                    return Ok(r);
                }
            }
            Err(e)
        }
    }
}

/// Whether `path` exists as a file or directory on disk or in mounted `game.pak` / content bundle overlays.
pub fn exists(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    if path.exists() {
        return true;
    }
    crate::pak::resolve_mounted_all(path).iter().any(|(arc, rel)| arc.has_file(rel) || arc.has_dir(rel))
}

/// Whether `path` is a regular file on disk or in mounted `game.pak` / content bundle overlays.
pub fn is_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    if path.is_file() {
        return true;
    }
    crate::pak::resolve_mounted_all(path).iter().any(|(arc, rel)| arc.has_file(rel))
}

/// Whether `path` is a directory on disk or in mounted `game.pak` / content bundle overlays.
pub fn is_dir(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    if path.is_dir() {
        return true;
    }
    crate::pak::resolve_mounted_all(path).iter().any(|(arc, rel)| arc.has_dir(rel))
}

/// Lists direct children of `dir`, merging entries from disk and all mounted bundles (sorted by name; disk wins,
/// then higher-priority bundles win over lower-priority ones).
pub fn read_dir(dir: impl AsRef<Path>) -> io::Result<Vec<DirEntry>> {
    let dir = dir.as_ref();
    let mut map: BTreeMap<String, DirEntry> = BTreeMap::new();
    let mut found_any = false;

    // Iterate from lowest priority to highest so higher-priority bundles overwrite lower ones.
    let overlays = crate::pak::resolve_mounted_all(dir);
    for (arc, rel) in overlays.into_iter().rev() {
        if let Some(children) = arc.dir_children(&rel) {
            found_any = true;
            let mtime = arc.mtime_nanos();
            for c in children {
                map.insert(
                    c.name.clone(),
                    DirEntry { name: c.name.clone(), path: dir.join(&c.name), is_dir: c.is_dir, size: c.size, mtime },
                );
            }
        }
    }

    match fs::read_dir(dir) {
        Ok(rd) => {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let p = e.path();
                let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
                let (size, mtime) = e.metadata().map_or((0, 0), |m| (m.len(), metadata_time(&m)));
                map.insert(name.clone(), DirEntry { name, path: p, is_dir, size, mtime });
            }
        }
        Err(e) if !found_any => return Err(e),
        Err(_) => {}
    }

    Ok(map.into_values().collect())
}

/// Last write time in nanoseconds since `UNIX_EPOCH` (`0` when the file does not exist on disk or in a mounted pak).
pub fn file_stamp(path: impl AsRef<Path>) -> u64 {
    let path = path.as_ref();
    if let Ok(m) = fs::metadata(path) {
        return metadata_time(&m);
    }
    for (arc, rel) in crate::pak::resolve_mounted_all(path) {
        if arc.has_file(&rel) || arc.has_dir(&rel) {
            return arc.mtime_nanos();
        }
    }
    0
}

/// Changes when a file is written or resized (`0` when it does not exist on disk or in a mounted pak).
pub fn source_stamp(path: impl AsRef<Path>) -> u64 {
    let path = path.as_ref();
    if let Ok(meta) = fs::metadata(path) {
        return metadata_time(&meta) ^ meta.len().wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
    for (arc, rel) in crate::pak::resolve_mounted_all(path) {
        if let Some(entry) = arc.entry(&rel) {
            return (arc.mtime_nanos() ^ entry.size.wrapping_mul(0x9E37_79B9_7F4A_7C15)).max(1);
        }
    }
    0
}

/// Case-insensitive ASCII ordering (`_stricmp` / `strcasecmp`).
pub fn str_icmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// Package mounts of a project without resolving: `Library/PackageCache/mounts.json`, else `Packages/*` folders.
pub fn read_package_mounts(project_root: &Path) -> Vec<(String, PathBuf)> {
    let mounts_path = project_root.join("Library").join("PackageCache").join("mounts.json");
    if let Ok(text) = read_text_file(&mounts_path)
        && let Ok(crate::Json::Object(j)) = serde_json::from_str(&text)
    {
        return j
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), PathBuf::from(v))))
            .filter(|(_, p)| p.is_dir())
            .collect();
    }
    let mut m: Vec<(String, PathBuf)> = read_dir(project_root.join("Packages"))
        .map(|entries| {
            entries
                .into_iter()
                .filter(|e| e.is_dir)
                .filter_map(|e| read_package_name(&e.path).map(|name| (name, e.path)))
                .collect()
        })
        .unwrap_or_default();
    m.sort();
    m
}

fn read_package_name(package_dir: &Path) -> Option<String> {
    let text = read_text_file(package_dir.join("package.json")).ok()?;
    let j: crate::Json = serde_json::from_str(&text).ok()?;
    let name = j.as_object()?.get("name")?.as_str()?;
    (!name.is_empty()).then(|| name.to_owned())
}
