//! Read-only random-access reader for `ZENGPAK2` game packages and mounted VFS overlays.
//!
//! Layout of `ZENGPAK2` (shared with the web player in `zengine-player/web/index*.html`):
//! - 8 bytes magic: `"ZENGPAK2"`
//! - 4 bytes little-endian `u32`: JSON index byte length
//! - JSON array of `{"path": "Assets/...", "size": u64, "packed"?: u64}`
//! - File payloads back to back (`packed` bytes raw-deflated when present, else `size` raw bytes).
//!
//! Opening a package reads only the header and JSON index, then serves files on demand via lock-free
//! positional reads (`seek_read` on Windows, `read_at` on Unix). Uncompressed entries stream straight
//! from the backing file via [`PakSliceReader`] without loading the whole file into memory.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use crate::{FastMap, Json};

/// Magic prefix of a `ZENGPAK2` package.
pub const PAK_MAGIC: &[u8; 8] = b"ZENGPAK2";

/// One file entry inside a `ZENGPAK2` package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PakEntry {
    pub offset: u64,
    pub size: u64,
    pub packed: Option<u64>,
}

impl PakEntry {
    pub fn stored_len(&self) -> u64 {
        self.packed.unwrap_or(self.size)
    }
}

/// Child entry of a virtual directory inside a `ZENGPAK2` package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PakChild {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
}

#[cfg(any(windows, unix))]
#[derive(Clone)]
struct BackingFile(Arc<File>);

#[cfg(not(any(windows, unix)))]
#[derive(Clone)]
struct BackingFile(Arc<std::sync::Mutex<File>>);

impl BackingFile {
    fn new(file: File) -> Self {
        #[cfg(any(windows, unix))]
        {
            Self(Arc::new(file))
        }
        #[cfg(not(any(windows, unix)))]
        {
            Self(Arc::new(std::sync::Mutex::new(file)))
        }
    }

    fn read_at_exact(&self, offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
        let mut pos = offset;
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            while !buf.is_empty() {
                let n = self.0.seek_read(buf, pos)?;
                if n == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected EOF in game.pak"));
                }
                pos += n as u64;
                buf = &mut buf[n..];
            }
            Ok(())
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            while !buf.is_empty() {
                let n = self.0.read_at(buf, pos)?;
                if n == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected EOF in game.pak"));
                }
                pos += n as u64;
                buf = &mut buf[n..];
            }
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            let mut f = self.0.lock().unwrap_or_else(|e| e.into_inner());
            f.seek(SeekFrom::Start(pos))?;
            f.read_exact(buf)
        }
    }

    fn read_at_partial(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            self.0.seek_read(buf, offset)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            self.0.read_at(buf, offset)
        }
        #[cfg(not(any(windows, unix)))]
        {
            let mut f = self.0.lock().unwrap_or_else(|e| e.into_inner());
            f.seek(SeekFrom::Start(offset))?;
            f.read(buf)
        }
    }
}

/// Streaming `Read + Seek` reader over an uncompressed byte slice inside a `ZENGPAK2` file.
pub struct PakSliceReader {
    file: BackingFile,
    start: u64,
    len: u64,
    pos: u64,
}

impl PakSliceReader {
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Read for PakSliceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let avail = (self.len - self.pos).min(buf.len() as u64) as usize;
        let n = self.file.read_at_partial(self.start + self.pos, &mut buf[..avail])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for PakSliceReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(o) => o as i128,
            SeekFrom::End(o) => self.len as i128 + o as i128,
            SeekFrom::Current(o) => self.pos as i128 + o as i128,
        };
        if next < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start of pak entry"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

/// Random-access `Read + Seek` handle returned by [`crate::files::open_reader`].
pub enum FileReader {
    File(File),
    PakSlice(PakSliceReader),
    Memory(Cursor<Vec<u8>>),
}

impl FileReader {
    /// Total byte length when known.
    pub fn byte_len(&self) -> Option<u64> {
        match self {
            FileReader::File(f) => f.metadata().ok().map(|m| m.len()),
            FileReader::PakSlice(s) => Some(s.len()),
            FileReader::Memory(c) => Some(c.get_ref().len() as u64),
        }
    }
}

impl Read for FileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            FileReader::File(f) => f.read(buf),
            FileReader::PakSlice(s) => s.read(buf),
            FileReader::Memory(c) => c.read(buf),
        }
    }
}

impl Seek for FileReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            FileReader::File(f) => f.seek(pos),
            FileReader::PakSlice(s) => s.seek(pos),
            FileReader::Memory(c) => c.seek(pos),
        }
    }
}

/// An opened `ZENGPAK2` archive with an in-memory path and directory index.
pub struct PakArchive {
    file: BackingFile,
    mtime_nanos: u64,
    entries: FastMap<String, PakEntry>,
    #[cfg(windows)]
    lower_paths: FastMap<String, String>,
    dirs: FastMap<String, Vec<PakChild>>,
    /// Case-insensitive directory index on Windows (O(1) lookup in `has_dir`/`dir_children`, backlog C-4.2).
    #[cfg(windows)]
    lower_dirs: FastMap<String, String>,
}

impl PakArchive {
    /// Opens a `ZENGPAK2` file and parses its header and JSON index.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let file_len = meta.len();
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(1, |d| d.as_nanos() as u64)
            .max(1);

        let mut header = [0u8; 12];
        file.read_exact(&mut header)?;
        if &header[..8] != PAK_MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a ZENGPAK2 archive"));
        }
        let index_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
        if 12u64.saturating_add(index_len as u64) > file_len {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "ZENGPAK2 index truncated"));
        }
        let mut index_bytes = vec![0u8; index_len];
        file.read_exact(&mut index_bytes)?;
        let index: Vec<Json> = serde_json::from_slice(&index_bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("invalid ZENGPAK2 index: {e}")))?;

        let mut entries = FastMap::default();
        entries.reserve(index.len());
        #[cfg(windows)]
        let mut lower_paths = FastMap::default();
        #[cfg(windows)]
        lower_paths.reserve(index.len());
        let mut dir_children: FastMap<String, BTreeMap<String, PakChild>> = FastMap::default();
        dir_children.insert(String::new(), BTreeMap::new());

        let mut offset = 12u64 + index_len as u64;
        for item in &index {
            let Some(raw_path) = item.get("path").and_then(Json::as_str) else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "ZENGPAK2 entry missing path"));
            };
            let rel = raw_path.replace('\\', "/");
            let rel = rel.trim_start_matches('/').to_owned();
            let size = item.get("size").and_then(Json::as_u64).unwrap_or(0);
            let packed = item.get("packed").and_then(Json::as_u64);
            let stored = packed.unwrap_or(size);
            if offset.checked_add(stored).is_none_or(|end| end > file_len) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("ZENGPAK2 entry '{rel}' out of bounds"),
                ));
            }
            entries.insert(rel.clone(), PakEntry { offset, size, packed });
            #[cfg(windows)]
            lower_paths.insert(rel.to_ascii_lowercase(), rel.clone());

            // Populate directory tree for every ancestor of `rel`.
            let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
            if !parts.is_empty() {
                let mut parent = String::new();
                for &seg in &parts[..parts.len() - 1] {
                    dir_children.entry(parent.clone()).or_default().entry(seg.to_owned()).or_insert_with(|| PakChild {
                        name: seg.to_owned(),
                        is_dir: true,
                        size: 0,
                    });
                    if !parent.is_empty() {
                        parent.push('/');
                    }
                    parent.push_str(seg);
                    dir_children.entry(parent.clone()).or_default();
                }
                let fname = parts[parts.len() - 1];
                dir_children
                    .entry(parent)
                    .or_default()
                    .insert(fname.to_owned(), PakChild { name: fname.to_owned(), is_dir: false, size });
            }
            offset += stored;
        }

        let dirs: FastMap<String, Vec<PakChild>> =
            dir_children.into_iter().map(|(k, v)| (k, v.into_values().collect())).collect();
        #[cfg(windows)]
        let lower_dirs: FastMap<String, String> = dirs.keys().map(|k| (k.to_ascii_lowercase(), k.clone())).collect();
        Ok(Self {
            file: BackingFile::new(file),
            mtime_nanos,
            entries,
            #[cfg(windows)]
            lower_paths,
            dirs,
            #[cfg(windows)]
            lower_dirs,
        })
    }

    pub fn entry(&self, rel: &str) -> Option<&PakEntry> {
        if let Some(e) = self.entries.get(rel) {
            return Some(e);
        }
        #[cfg(windows)]
        if let Some(exact) = self.lower_paths.get(&rel.to_ascii_lowercase()) {
            return self.entries.get(exact);
        }
        None
    }

    pub fn has_file(&self, rel: &str) -> bool {
        self.entry(rel).is_some()
    }

    pub fn has_dir(&self, rel: &str) -> bool {
        let rel = rel.trim_end_matches('/');
        if self.dirs.contains_key(rel) {
            return true;
        }
        #[cfg(windows)]
        {
            self.lower_dirs.contains_key(&rel.to_ascii_lowercase())
        }
        #[cfg(not(windows))]
        false
    }

    pub fn dir_children(&self, rel: &str) -> Option<&[PakChild]> {
        let rel = rel.trim_end_matches('/');
        if let Some(children) = self.dirs.get(rel) {
            return Some(children.as_slice());
        }
        #[cfg(windows)]
        if let Some(exact) = self.lower_dirs.get(&rel.to_ascii_lowercase()) {
            return self.dirs.get(exact).map(Vec::as_slice);
        }
        None
    }

    pub fn read_file(&self, rel: &str) -> io::Result<Vec<u8>> {
        let entry = self
            .entry(rel)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("not in game.pak: {rel}")))?;
        self.read_entry(entry)
    }

    pub fn read_entry(&self, entry: &PakEntry) -> io::Result<Vec<u8>> {
        let stored = entry.stored_len() as usize;
        let mut raw = vec![0u8; stored];
        self.file.read_at_exact(entry.offset, &mut raw)?;
        if entry.packed.is_some() {
            let mut out = Vec::with_capacity(entry.size as usize);
            flate2::read::DeflateDecoder::new(&raw[..]).read_to_end(&mut out)?;
            Ok(out)
        } else {
            Ok(raw)
        }
    }

    pub fn read_head(&self, rel: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
        let entry = self
            .entry(rel)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("not in game.pak: {rel}")))?;
        if entry.packed.is_some() {
            let stored = entry.stored_len() as usize;
            let mut raw = vec![0u8; stored];
            self.file.read_at_exact(entry.offset, &mut raw)?;
            let mut out = Vec::with_capacity(max_bytes.min(entry.size as usize));
            flate2::read::DeflateDecoder::new(&raw[..]).take(max_bytes as u64).read_to_end(&mut out)?;
            Ok(out)
        } else {
            let n = (entry.size as usize).min(max_bytes);
            let mut out = vec![0u8; n];
            self.file.read_at_exact(entry.offset, &mut out)?;
            Ok(out)
        }
    }

    pub fn open_reader(&self, rel: &str) -> io::Result<FileReader> {
        let entry = self
            .entry(rel)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("not in game.pak: {rel}")))?;
        if entry.packed.is_some() {
            Ok(FileReader::Memory(Cursor::new(self.read_entry(entry)?)))
        } else {
            Ok(FileReader::PakSlice(PakSliceReader {
                file: self.file.clone(),
                start: entry.offset,
                len: entry.size,
                pos: 0,
            }))
        }
    }

    pub fn mtime_nanos(&self) -> u64 {
        self.mtime_nanos
    }

    /// Lists all entries as `(path, PakEntry)` (useful for incremental repacking and inspection).
    pub fn entries(&self) -> &FastMap<String, PakEntry> {
        &self.entries
    }
}

/// Normalizes a filesystem path lexically into forward-slash segments for prefix matching.
/// On Windows, drive letters and segments are compared ASCII case-insensitively while preserving the
/// original casing of the relative suffix.
fn normalize_abs(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|cwd| cwd.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut parts: Vec<String> = Vec::new();
    let mut prefix = String::new();
    let mut has_root = false;
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => {
                let s = p.as_os_str().to_string_lossy();
                let s = s
                    .strip_prefix(r"\\?\UNC\")
                    .map(|r| format!(r"\\{r}"))
                    .unwrap_or_else(|| s.trim_prefix(r"\\?\").to_owned());
                prefix = s.replace('\\', "/");
            }
            Component::RootDir => has_root = true,
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
        }
    }
    let mut out = prefix;
    if has_root {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    while out.len() > 1 && out.ends_with('/') {
        #[cfg(windows)]
        if out.len() == 3 && out.as_bytes()[1] == b':' {
            break;
        }
        out.pop();
    }
    out
}

fn match_root_prefix(norm_root: &str, norm_path: &str) -> Option<String> {
    #[cfg(windows)]
    let matches = {
        let r = norm_root.as_bytes();
        let p = norm_path.as_bytes();
        p.len() >= r.len() && p[..r.len()].eq_ignore_ascii_case(r)
    };
    #[cfg(not(windows))]
    let matches = norm_path.starts_with(norm_root);

    if !matches {
        return None;
    }
    let rest = &norm_path[norm_root.len()..];
    if rest.is_empty() {
        return Some(String::new());
    }
    rest.strip_prefix('/').map(str::to_owned)
}

const BASE_BUNDLE_ID: &str = "__base__";

struct MountedPak {
    root_norm: String,
    bundle_id: String,
    priority: i32,
    mount_seq: u64,
    pak_path_norm: String,
    refs: usize,
    archive: Arc<PakArchive>,
}

static MOUNT_COUNT: AtomicUsize = AtomicUsize::new(0);
static MOUNT_SEQ: AtomicU64 = AtomicU64::new(1);
static MOUNTS: LazyLock<RwLock<Vec<MountedPak>>> = LazyLock::new(|| RwLock::new(Vec::new()));

/// Mounts `pak_path` as a read-only base overlay under project folder `root` (reference-counted, priority `0`).
pub fn mount_pak(root: &Path, pak_path: &Path) -> io::Result<()> {
    mount_bundle(root, BASE_BUNDLE_ID, 0, pak_path)
}

/// Decrements the reference count for the base package mounted at `root`, unmounting when it reaches zero.
pub fn unmount_pak(root: &Path) {
    unmount_bundle(root, BASE_BUNDLE_ID);
}

/// Mounts a named content bundle `pak_path` as a read-only VFS layer under `root` (reference-counted).
/// Higher `priority` overlays win over lower priority ones; loose files on disk still take precedence over all
/// mounted bundles. Mounting the same `(root, bundle_id)` increments its ref-count (or swaps its backing archive).
pub fn mount_bundle(root: &Path, bundle_id: &str, priority: i32, pak_path: &Path) -> io::Result<()> {
    let root_norm = normalize_abs(root);
    let pak_path_norm = normalize_abs(pak_path);
    {
        let mut mounts = MOUNTS.write().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = mounts.iter_mut().find(|m| {
            same_key(&m.root_norm, &root_norm) && m.bundle_id == bundle_id && same_key(&m.pak_path_norm, &pak_path_norm)
        }) {
            m.priority = priority;
            m.refs += 1;
            return Ok(());
        }
    }
    let archive = Arc::new(PakArchive::open(pak_path)?);
    let mut mounts = MOUNTS.write().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = mounts.iter_mut().find(|m| same_key(&m.root_norm, &root_norm) && m.bundle_id == bundle_id) {
        if same_key(&m.pak_path_norm, &pak_path_norm) {
            m.priority = priority;
            m.refs += 1;
            return Ok(());
        }
        m.pak_path_norm = pak_path_norm;
        m.priority = priority;
        m.mount_seq = MOUNT_SEQ.fetch_add(1, Ordering::Relaxed);
        m.archive = archive;
        m.refs += 1;
        return Ok(());
    }
    mounts.push(MountedPak {
        root_norm,
        bundle_id: bundle_id.to_owned(),
        priority,
        mount_seq: MOUNT_SEQ.fetch_add(1, Ordering::Relaxed),
        pak_path_norm,
        refs: 1,
        archive,
    });
    MOUNT_COUNT.store(mounts.len(), Ordering::Release);
    Ok(())
}

/// Decrements the reference count for named bundle `bundle_id` mounted at `root`, unmounting when it reaches zero.
pub fn unmount_bundle(root: &Path, bundle_id: &str) {
    if MOUNT_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let root_norm = normalize_abs(root);
    let mut mounts = MOUNTS.write().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = mounts.iter().position(|m| same_key(&m.root_norm, &root_norm) && m.bundle_id == bundle_id) {
        if mounts[i].refs > 1 {
            mounts[i].refs -= 1;
        } else {
            mounts.remove(i);
            MOUNT_COUNT.store(mounts.len(), Ordering::Release);
        }
    }
}

/// Lists the ids of all bundles currently mounted at `root`, ordered from highest priority to lowest.
pub fn mounted_bundles(root: &Path) -> Vec<String> {
    if MOUNT_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    let root_norm = normalize_abs(root);
    let mounts = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<(i32, u64, String)> = mounts
        .iter()
        .filter(|m| same_key(&m.root_norm, &root_norm))
        .map(|m| (m.priority, m.mount_seq, m.bundle_id.clone()))
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    out.into_iter().map(|(_, _, id)| id).collect()
}

/// Whether any `game.pak` or content bundle overlay is currently mounted at `root`.
pub fn has_pak(root: &Path) -> bool {
    if MOUNT_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    let root_norm = normalize_abs(root);
    let mounts = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    mounts.iter().any(|m| same_key(&m.root_norm, &root_norm))
}

fn same_key(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Resolves `path` against all mounted bundles at the longest matching root, ordered highest-priority first.
pub(crate) fn resolve_mounted_all(path: &Path) -> Vec<(Arc<PakArchive>, String)> {
    if MOUNT_COUNT.load(Ordering::Acquire) == 0 {
        return Vec::new();
    }
    let norm = normalize_abs(path);
    let mounts = MOUNTS.read().unwrap_or_else(|e| e.into_inner());
    let mut best_len = 0usize;
    let mut hits: Vec<(usize, i32, u64, Arc<PakArchive>, String)> = Vec::new();
    for m in mounts.iter() {
        if let Some(rel) = match_root_prefix(&m.root_norm, &norm) {
            let len = m.root_norm.len();
            if len > best_len {
                best_len = len;
                hits.clear();
            }
            if len == best_len {
                hits.push((len, m.priority, m.mount_seq, Arc::clone(&m.archive), rel));
            }
        }
    }
    hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
    hits.into_iter().map(|(_, _, _, arc, rel)| (arc, rel)).collect()
}

/// RAII guard that unmounts a base package mounted at `root` when dropped.
pub struct PakGuard {
    root: PathBuf,
}

impl PakGuard {
    pub fn mount(root: impl AsRef<Path>, pak_path: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref().to_path_buf();
        mount_pak(&root, pak_path.as_ref())?;
        Ok(Self { root })
    }
}

impl Drop for PakGuard {
    fn drop(&mut self) {
        unmount_pak(&self.root);
    }
}

/// RAII guard that unmounts a named content bundle mounted at `root` when dropped.
pub struct BundleGuard {
    root: PathBuf,
    bundle_id: String,
}

impl BundleGuard {
    pub fn mount(
        root: impl AsRef<Path>,
        bundle_id: impl Into<String>,
        priority: i32,
        pak_path: impl AsRef<Path>,
    ) -> io::Result<Self> {
        let root = root.as_ref().to_path_buf();
        let bundle_id = bundle_id.into();
        mount_bundle(&root, &bundle_id, priority, pak_path.as_ref())?;
        Ok(Self { root, bundle_id })
    }
}

impl Drop for BundleGuard {
    fn drop(&mut self) {
        unmount_bundle(&self.root, &self.bundle_id);
    }
}

/// Reads a single file `rel` directly from `pak_path` without mounting it globally.
pub fn read_pak_entry(pak_path: &Path, rel: &str) -> io::Result<Vec<u8>> {
    let archive = PakArchive::open(pak_path)?;
    archive.read_file(rel)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek, SeekFrom, Write};

    use super::*;

    fn make_pak(path: &Path, files: &[(&str, &[u8], bool)]) {
        let mut blobs = Vec::new();
        let mut index = Vec::new();
        for &(rel, data, compress) in files {
            if compress {
                let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                z.write_all(data).unwrap();
                let packed = z.finish().unwrap();
                index.push(serde_json::json!({"path": rel, "size": data.len(), "packed": packed.len()}));
                blobs.push(packed);
            } else {
                index.push(serde_json::json!({"path": rel, "size": data.len()}));
                blobs.push(data.to_vec());
            }
        }
        let idx = serde_json::to_vec(&index).unwrap();
        let mut f = File::create(path).unwrap();
        f.write_all(PAK_MAGIC).unwrap();
        f.write_all(&(idx.len() as u32).to_le_bytes()).unwrap();
        f.write_all(&idx).unwrap();
        for b in blobs {
            f.write_all(&b).unwrap();
        }
    }

    #[test]
    fn pak_archive_reads_raw_compressed_streaming_and_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let pak_path = dir.path().join("game.pak");
        let big_text: Vec<u8> = b"hello zengine pak world! ".repeat(200);
        let raw_bin: Vec<u8> = (0..255u8).collect();
        make_pak(
            &pak_path,
            &[
                ("Assets/Scenes/Main.scene", &big_text, true),
                ("Assets/Audio/Tone.ogg", &raw_bin, false),
                ("ProjectSettings/ProjectSettings.json", b"{\"productName\":\"Test\"}", false),
            ],
        );

        let arc = PakArchive::open(&pak_path).unwrap();
        assert_eq!(arc.read_file("Assets/Scenes/Main.scene").unwrap(), big_text);
        assert_eq!(arc.read_file("Assets/Audio/Tone.ogg").unwrap(), raw_bin);
        assert_eq!(arc.read_head("Assets/Scenes/Main.scene", 12).unwrap(), &big_text[..12]);
        assert_eq!(arc.read_head("Assets/Audio/Tone.ogg", 10).unwrap(), &raw_bin[..10]);
        assert!(arc.has_dir("Assets") && arc.has_dir("Assets/Scenes") && !arc.has_dir("Nope"));

        let mut children: Vec<String> =
            arc.dir_children("Assets").unwrap().iter().map(|c| format!("{}:{}", c.name, c.is_dir)).collect();
        children.sort();
        assert_eq!(children, vec!["Audio:true", "Scenes:true"]);

        // Streaming reader over uncompressed entry supports seek & partial reads.
        let mut r = arc.open_reader("Assets/Audio/Tone.ogg").unwrap();
        assert_eq!(r.byte_len(), Some(raw_bin.len() as u64));
        r.seek(SeekFrom::Start(100)).unwrap();
        let mut chunk = [0u8; 16];
        r.read_exact(&mut chunk).unwrap();
        assert_eq!(&chunk, &raw_bin[100..116]);
        r.seek(SeekFrom::End(-4)).unwrap();
        let mut tail = [0u8; 4];
        r.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, &raw_bin[raw_bin.len() - 4..]);
    }

    #[test]
    fn mounted_overlay_prefers_disk_and_merges_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Game");
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        let pak_path = root.join("game.pak");
        make_pak(
            &pak_path,
            &[
                ("Assets/FromPak.txt", b"pak-value", true),
                ("Assets/Overridden.txt", b"pak-old", false),
                ("Library/ShaderCache/a.spv", b"spv-data", true),
            ],
        );
        std::fs::write(root.join("Assets/Overridden.txt"), b"disk-new").unwrap();
        std::fs::write(root.join("Assets/DiskOnly.txt"), b"disk-only").unwrap();

        let _guard = PakGuard::mount(&root, &pak_path).unwrap();
        assert!(has_pak(&root));
        assert_eq!(crate::files::read_text_file(root.join("Assets/FromPak.txt")).unwrap(), "pak-value");
        assert_eq!(crate::files::read_text_file(root.join("Assets/Overridden.txt")).unwrap(), "disk-new");
        assert_eq!(crate::files::read_text_file(root.join("Assets/DiskOnly.txt")).unwrap(), "disk-only");
        assert!(crate::files::is_dir(root.join("Library/ShaderCache")));
        assert!(crate::files::is_file(root.join("Library/ShaderCache/a.spv")));
        assert!(crate::files::source_stamp(root.join("Assets/FromPak.txt")) != 0);
        assert_eq!(crate::files::source_stamp(root.join("Assets/Missing.txt")), 0);

        let names: Vec<String> =
            crate::files::read_dir(root.join("Assets")).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["DiskOnly.txt", "FromPak.txt", "Overridden.txt"]);

        drop(_guard);
        assert!(!has_pak(&root));
    }

    #[test]
    fn layered_bundles_resolve_by_priority_and_merge_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("LayeredGame");
        std::fs::create_dir_all(root.join("Assets")).unwrap();

        let base_pak = dir.path().join("base.pak");
        let dlc_pak = dir.path().join("dlc.pak");
        let patch_pak = dir.path().join("patch.pak");
        make_pak(
            &base_pak,
            &[
                ("Assets/Common.txt", b"base-common", false),
                ("Assets/Shared.txt", b"from-base", false),
                ("Assets/Levels/L1.scene", b"l1-v1", true),
            ],
        );
        make_pak(&dlc_pak, &[("Assets/Levels/L2.scene", b"l2-dlc", true), ("Assets/Shared.txt", b"from-dlc", false)]);
        make_pak(&patch_pak, &[("Assets/Shared.txt", b"from-patch", false)]);

        let _g_base = BundleGuard::mount(&root, "base", 0, &base_pak).unwrap();
        let _g_dlc = BundleGuard::mount(&root, "dlc", 10, &dlc_pak).unwrap();
        let g_patch = BundleGuard::mount(&root, "patch", 100, &patch_pak).unwrap();

        assert_eq!(mounted_bundles(&root), vec!["patch", "dlc", "base"]);
        assert_eq!(crate::files::read_text_file(root.join("Assets/Common.txt")).unwrap(), "base-common");
        assert_eq!(crate::files::read_text_file(root.join("Assets/Shared.txt")).unwrap(), "from-patch");
        assert_eq!(crate::files::read_text_file(root.join("Assets/Levels/L1.scene")).unwrap(), "l1-v1");
        assert_eq!(crate::files::read_text_file(root.join("Assets/Levels/L2.scene")).unwrap(), "l2-dlc");

        let level_names: Vec<String> =
            crate::files::read_dir(root.join("Assets/Levels")).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(level_names, vec!["L1.scene", "L2.scene"]);

        // Unmounting patch falls back cleanly to dlc, preserving base and dlc.
        drop(g_patch);
        assert_eq!(mounted_bundles(&root), vec!["dlc", "base"]);
        assert_eq!(crate::files::read_text_file(root.join("Assets/Shared.txt")).unwrap(), "from-dlc");
    }
}
