//! Incremental `game.pak` (`ZENGPAK2`) archiving, HTML escaping, player support bundle, and `.tar.gz` packaging.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::json;
use zengine_core::Json;

/// Whether a file's extension or magic bytes indicate it is already compressed (skipping deflate in `ZENGPAK2`).
pub(super) fn is_already_compressed(rel: &str, bytes: &[u8]) -> bool {
    let ext = rel.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    if matches!(ext.as_str(), "ogg" | "mp3" | "png" | "jpg" | "jpeg" | "webp" | "lighting") {
        return true;
    }
    bytes.len() >= 4
        && (matches!(&bytes[..4], b"PTXZ" | b"PMSZ" | b"ZFLZ" | b"PMDZ")
            || bytes.starts_with(zengine_gi::data::PACKED_MAGIC_V3))
}

pub(super) struct PakBuildResult {
    pub(super) pak_size: u64,
    pub(super) stored_sizes: BTreeMap<String, u64>,
    pub(super) copied: usize,
    pub(super) skipped: usize,
}

/// Packs `entries` (`rel_path -> src_path`) into a `ZENGPAK2` archive at `pak`.
/// When `stamp_path` is provided and an existing `pak` is present, unchanged files (matching source size and mtime)
/// reuse their already-compressed bytes verbatim from the previous `pak`, skipping both recompression and disk writes
/// altogether if every entry matches. New/changed entries are compressed in bounded parallel chunks and streamed to
/// a temporary payload file so peak RAM stays bounded regardless of total game size.
pub(super) fn write_pak_incremental(
    entries: &BTreeMap<String, PathBuf>,
    pak: &Path,
    stamp_path: Option<&Path>,
) -> Result<PakBuildResult, String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let meta_sig = |p: &Path| -> Option<(u64, u64)> {
        let m = std::fs::metadata(p).ok()?;
        let t = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        Some((m.len(), t))
    };

    let items: Vec<(&String, &PathBuf, Option<(u64, u64)>)> =
        entries.iter().map(|(rel, src)| (rel, src, meta_sig(src))).collect();

    let prev_stamps: BTreeMap<String, (u64, u64)> = stamp_path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let prev_pak =
        if stamp_path.is_some() && pak.is_file() { zengine_core::pak::PakArchive::open(pak).ok() } else { None };

    enum Plan {
        Reuse { offset: u64, size: u64, packed: Option<u64> },
        Compress,
    }

    let mut plans = Vec::with_capacity(items.len());
    let mut reused = 0usize;
    let mut need_compress = Vec::new();
    for (i, (rel, _, sig)) in items.iter().enumerate() {
        if let (Some(arc), Some(cur_sig)) = (&prev_pak, *sig)
            && prev_stamps.get(*rel).copied() == Some(cur_sig)
            && let Some(entry) = arc.entry(rel)
        {
            plans.push(Plan::Reuse { offset: entry.offset, size: entry.size, packed: entry.packed });
            reused += 1;
        } else {
            plans.push(Plan::Compress);
            need_compress.push(i);
        }
    }

    // Fast path: every single entry matches the existing game.pak.
    if need_compress.is_empty()
        && let Some(arc) = &prev_pak
        && arc.entries().len() == items.len()
        && let Ok(pak_meta) = std::fs::metadata(pak)
    {
        let stored_sizes =
            items.iter().filter_map(|(rel, _, _)| Some(((*rel).clone(), arc.entry(rel)?.stored_len()))).collect();
        return Ok(PakBuildResult { pak_size: pak_meta.len(), stored_sizes, copied: 0, skipped: reused });
    }

    if let Some(dir) = pak.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let write_err = |e: std::io::Error| format!("{}: {e}", pak.display());

    // Stream compressed entries in bounded parallel batches to a temporary payload file so we never retain the
    // entire compressed game archive in RAM.
    let mut payload_tmp_path = pak.as_os_str().to_owned();
    payload_tmp_path.push(".payload.tmp");
    let payload_tmp_path = PathBuf::from(payload_tmp_path);

    struct PayloadEntry {
        offset: u64,
        stored: u64,
        size: u64,
        deflated: bool,
    }
    let mut new_meta: Vec<Option<PayloadEntry>> = (0..items.len()).map(|_| None).collect();

    let pack = |rel: &str, src: &Path| -> Result<(Vec<u8>, u64, bool), String> {
        let bytes = std::fs::read(src).map_err(|e| format!("{rel}: {e}"))?;
        let size = bytes.len() as u64;
        if bytes.len() >= 1024 && !is_already_compressed(rel, &bytes) {
            let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            if let Ok(d) = z.write_all(&bytes).and_then(|_| z.finish())
                && d.len() * 10 <= bytes.len() * 9
            {
                return Ok((d, size, true));
            }
        }
        Ok((bytes, size, false))
    };

    if !need_compress.is_empty() {
        let payload_file = std::fs::File::create(&payload_tmp_path).map_err(write_err)?;
        let mut payload_writer = std::io::BufWriter::new(payload_file);
        let mut payload_cursor = 0u64;
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let batch_len = (workers * 2).max(4);
        let write_res: Result<(), String> = (|| {
            for batch in need_compress.chunks(batch_len) {
                let next = AtomicUsize::new(0);
                let w = workers.min(batch.len().max(1));
                let mut done: Vec<(usize, Result<(Vec<u8>, u64, bool), String>)> = std::thread::scope(|s| {
                    let handles: Vec<_> = (0..w)
                        .map(|_| {
                            s.spawn(|| {
                                let mut out = Vec::new();
                                loop {
                                    let k = next.fetch_add(1, Ordering::Relaxed);
                                    let Some(&idx) = batch.get(k) else { break out };
                                    let (rel, src, _) = items[idx];
                                    out.push((idx, pack(rel, src)));
                                }
                            })
                        })
                        .collect();
                    handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
                });
                done.sort_by_key(|(idx, _)| *idx);
                for (idx, res) in done {
                    let (data, size, deflated) = res?;
                    let stored = data.len() as u64;
                    payload_writer.write_all(&data).map_err(write_err)?;
                    new_meta[idx] = Some(PayloadEntry { offset: payload_cursor, stored, size, deflated });
                    payload_cursor += stored;
                }
            }
            payload_writer.flush().map_err(write_err)?;
            Ok(())
        })();
        drop(payload_writer);
        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&payload_tmp_path);
            return Err(e);
        }
    }

    let mut index: Vec<Json> = Vec::with_capacity(items.len());
    let mut stored_sizes: BTreeMap<String, u64> = BTreeMap::new();
    let mut payload_total = 0u64;
    for (i, (rel, _, _)) in items.iter().enumerate() {
        match &plans[i] {
            Plan::Reuse { size, packed, .. } => {
                let mut e = json!({"path": rel, "size": size});
                let stored = packed.unwrap_or(*size);
                if let Some(p) = packed {
                    e["packed"] = (*p).into();
                }
                index.push(e);
                stored_sizes.insert((*rel).clone(), stored);
                payload_total += stored;
            }
            Plan::Compress => {
                let m = new_meta[i].as_ref().expect("packed entry metadata");
                let mut e = json!({"path": rel, "size": m.size});
                if m.deflated {
                    e["packed"] = m.stored.into();
                }
                index.push(e);
                stored_sizes.insert((*rel).clone(), m.stored);
                payload_total += m.stored;
            }
        }
    }
    let index_bytes = match serde_json::to_vec(&index) {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_file(&payload_tmp_path);
            return Err(e.to_string());
        }
    };

    // Drop the cached archive handle before writing/renaming; open fresh readers for streaming copies.
    drop(prev_pak);
    let mut old_file =
        if reused > 0 { Some(std::fs::File::open(pak).map_err(|e| format!("{}: {e}", pak.display()))?) } else { None };
    let mut new_file =
        if !need_compress.is_empty() { Some(std::fs::File::open(&payload_tmp_path).map_err(write_err)?) } else { None };

    let mut tmp = pak.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let finalize_res: Result<(), String> = (|| {
        let file = std::fs::File::create(&tmp).map_err(write_err)?;
        let mut out = std::io::BufWriter::new(file);
        out.write_all(zengine_core::pak::PAK_MAGIC).map_err(write_err)?;
        out.write_all(&(index_bytes.len() as u32).to_le_bytes()).map_err(write_err)?;
        out.write_all(&index_bytes).map_err(write_err)?;
        let mut copy_buf = vec![0u8; 64 * 1024];
        let mut new_pos = 0u64;
        for (i, plan) in plans.iter().enumerate() {
            match plan {
                Plan::Reuse { offset, size, packed } => {
                    let src = old_file.as_mut().expect("old pak open");
                    src.seek(SeekFrom::Start(*offset)).map_err(write_err)?;
                    let mut left = packed.unwrap_or(*size);
                    while left > 0 {
                        let chunk = (left as usize).min(copy_buf.len());
                        src.read_exact(&mut copy_buf[..chunk]).map_err(write_err)?;
                        out.write_all(&copy_buf[..chunk]).map_err(write_err)?;
                        left -= chunk as u64;
                    }
                }
                Plan::Compress => {
                    let m = new_meta[i].as_ref().expect("packed entry metadata");
                    let src = new_file.as_mut().expect("payload tmp open");
                    if new_pos != m.offset {
                        src.seek(SeekFrom::Start(m.offset)).map_err(write_err)?;
                        new_pos = m.offset;
                    }
                    let mut left = m.stored;
                    while left > 0 {
                        let chunk = (left as usize).min(copy_buf.len());
                        src.read_exact(&mut copy_buf[..chunk]).map_err(write_err)?;
                        out.write_all(&copy_buf[..chunk]).map_err(write_err)?;
                        left -= chunk as u64;
                        new_pos += chunk as u64;
                    }
                }
            }
        }
        out.flush().map_err(write_err)?;
        Ok(())
    })();
    drop(old_file);
    drop(new_file);
    let _ = std::fs::remove_file(&payload_tmp_path);
    if let Err(e) = finalize_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if std::fs::rename(&tmp, pak).is_err() {
        std::fs::copy(&tmp, pak).map_err(write_err)?;
        let _ = std::fs::remove_file(&tmp);
    }

    if let Some(sp) = stamp_path {
        let new_stamps: BTreeMap<&str, (u64, u64)> =
            items.iter().filter_map(|(rel, _, sig)| sig.map(|s| (rel.as_str(), s))).collect();
        if let Some(dir) = sp.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string(&new_stamps) {
            let _ = std::fs::write(sp, text);
        }
    }

    Ok(PakBuildResult {
        pak_size: 12 + index_bytes.len() as u64 + payload_total,
        stored_sizes,
        copied: need_compress.len(),
        skipped: reused,
    })
}

/// `text` with the HTML special characters escaped.
pub(super) fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// What a player build of one platform takes from the editor's installation.
pub(crate) struct PlayerSupport {
    pub(super) exe: PathBuf,
    /// The folder whose files go to the build's `managed/` (CoreCLR builds).
    pub(super) managed: PathBuf,
    /// The `dotnet/` files (source, path below `dotnet/`), or why there are none.
    pub(super) dotnet: Result<Vec<(PathBuf, String)>, String>,
    /// The shader compiler's installation (`bin/<arch>` of the Windows release, `bin` + `lib` on Linux).
    pub(super) dxc: Option<PathBuf>,
}

/// Combines two IEEE 802.3 CRC-32 values (`crc1` of first segment, `crc2` of second segment of length `len2`).
pub(super) fn crc32_combine(mut crc1: u32, crc2: u32, mut len2: u64) -> u32 {
    if len2 == 0 {
        return crc1;
    }
    fn gf2_matrix_times(mat: &[u32; 32], mut vec: u32) -> u32 {
        let mut sum = 0u32;
        let mut i = 0;
        while vec != 0 {
            if (vec & 1) != 0 {
                sum ^= mat[i];
            }
            vec >>= 1;
            i += 1;
        }
        sum
    }
    fn gf2_matrix_square(square: &mut [u32; 32], mat: &[u32; 32]) {
        for n in 0..32 {
            square[n] = gf2_matrix_times(mat, mat[n]);
        }
    }
    let mut even = [0u32; 32];
    let mut odd = [0u32; 32];
    odd[0] = 0xedb8_8320;
    let mut row = 1u32;
    for slot in &mut odd[1..] {
        *slot = row;
        row <<= 1;
    }
    gf2_matrix_square(&mut even, &odd);
    gf2_matrix_square(&mut odd, &even);
    loop {
        gf2_matrix_square(&mut even, &odd);
        if (len2 & 1) != 0 {
            crc1 = gf2_matrix_times(&even, crc1);
        }
        len2 >>= 1;
        if len2 == 0 {
            break;
        }
        gf2_matrix_square(&mut odd, &even);
        if (len2 & 1) != 0 {
            crc1 = gf2_matrix_times(&odd, crc1);
        }
        len2 >>= 1;
        if len2 == 0 {
            break;
        }
    }
    crc1 ^ crc2
}

/// Compresses one independent uncompressed chunk into a byte-aligned non-final raw deflate block (`FlushCompress::Sync`)
/// and computes its IEEE CRC-32. Because each chunk starts with an empty LZ77 dictionary, chunks can be compressed in
/// parallel and freely interleaved with raw stored blocks inside one single-member gzip stream.
pub(super) fn compress_sync_chunk(data: &[u8]) -> std::io::Result<(Vec<u8>, u32)> {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    let mut compress = flate2::Compress::new(flate2::Compression::fast(), false);
    let mut out = Vec::with_capacity(data.len() / 2 + 64);
    let mut buf = [0u8; 32 * 1024];
    let mut input = data;
    while !input.is_empty() {
        let in_before = compress.total_in();
        let out_before = compress.total_out();
        compress.compress(input, &mut buf, flate2::FlushCompress::None).map_err(std::io::Error::other)?;
        let consumed = (compress.total_in() - in_before) as usize;
        let produced = (compress.total_out() - out_before) as usize;
        if produced > 0 {
            out.extend_from_slice(&buf[..produced]);
        }
        input = &input[consumed..];
    }
    loop {
        let before = compress.total_out();
        let status = compress.compress(&[], &mut buf, flate2::FlushCompress::Sync).map_err(std::io::Error::other)?;
        let wrote = (compress.total_out() - before) as usize;
        if wrote > 0 {
            out.extend_from_slice(&buf[..wrote]);
        }
        match status {
            flate2::Status::StreamEnd => break,
            flate2::Status::Ok | flate2::Status::BufError if wrote == 0 => break,
            _ => {}
        }
    }
    Ok((out, crc.sum()))
}

/// Single-member RFC 1952 gzip writer that compresses normal files across parallel `Sync`-flushed deflate chunks and
/// streams already-compressed payloads (such as `game.pak`) as raw RFC 1951 stored blocks with zero re-compression.
pub(super) struct SmartGzWriter<W: std::io::Write> {
    inner: W,
    pending: Vec<Vec<u8>>,
    current: Vec<u8>,
    batch_limit: usize,
    crc: u32,
    total_in: u32,
}

impl<W: std::io::Write> SmartGzWriter<W> {
    const CHUNK_SIZE: usize = 512 * 1024;

    pub(super) fn new(mut inner: W) -> std::io::Result<Self> {
        // Minimal 10-byte RFC 1952 gzip header (DEFLATE, no flags, mtime=0, xfl=0, OS=unknown).
        inner.write_all(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff])?;
        let batch_limit = zengine_platform::JobSystem::get().worker_count().clamp(1, 16);
        Ok(Self { inner, pending: Vec::new(), current: Vec::new(), batch_limit, crc: 0, total_in: 0 })
    }

    fn flush_pending(&mut self) -> std::io::Result<()> {
        if !self.current.is_empty() {
            self.pending.push(std::mem::take(&mut self.current));
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        let chunks = std::mem::take(&mut self.pending);
        let results: Vec<std::io::Result<(Vec<u8>, u32, usize)>> = if chunks.len() == 1 {
            let len = chunks[0].len();
            vec![compress_sync_chunk(&chunks[0]).map(|(out, c)| (out, c, len))]
        } else {
            let slots: Vec<std::sync::Mutex<Option<std::io::Result<(Vec<u8>, u32, usize)>>>> =
                (0..chunks.len()).map(|_| std::sync::Mutex::new(None)).collect();
            zengine_platform::JobSystem::get().parallel_for(chunks.len(), |i| {
                let len = chunks[i].len();
                let res = compress_sync_chunk(&chunks[i]).map(|(out, c)| (out, c, len));
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(res);
            });
            slots
                .into_iter()
                .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()).expect("chunk result"))
                .collect()
        };
        for res in results {
            let (compressed, chunk_crc, len) = res?;
            self.inner.write_all(&compressed)?;
            self.crc = crc32_combine(self.crc, chunk_crc, len as u64);
            self.total_in = self.total_in.wrapping_add(len as u32);
        }
        Ok(())
    }

    /// Streams `len` raw bytes from `reader` directly into the deflate stream as uncompressed RFC 1951 stored blocks
    /// (bypassing deflate compression for already-compressed files like `game.pak`).
    pub(super) fn write_stored_reader(&mut self, reader: &mut impl std::io::Read, mut len: u64) -> std::io::Result<()> {
        // Emit all pending compressed chunks first so the deflate stream is byte-aligned.
        self.flush_pending()?;
        let mut buf = vec![0u8; 65535];
        let mut local_crc = flate2::Crc::new();
        let total = len;
        while len > 0 {
            let chunk = (len as usize).min(65535);
            reader.read_exact(&mut buf[..chunk])?;
            local_crc.update(&buf[..chunk]);
            let l = chunk as u16;
            let nl = !l;
            let hdr = [0x00u8, (l & 0xff) as u8, (l >> 8) as u8, (nl & 0xff) as u8, (nl >> 8) as u8];
            self.inner.write_all(&hdr)?;
            self.inner.write_all(&buf[..chunk])?;
            len -= chunk as u64;
        }
        self.crc = crc32_combine(self.crc, local_crc.sum(), total);
        self.total_in = self.total_in.wrapping_add(total as u32);
        Ok(())
    }

    pub(super) fn finish(mut self) -> std::io::Result<W> {
        self.flush_pending()?;
        // Emit a minimal final (BFINAL=1) empty deflate block to close the stream cleanly.
        let mut final_c = flate2::Compress::new(flate2::Compression::fast(), false);
        let mut tail = [0u8; 64];
        loop {
            let before = final_c.total_out();
            let status =
                final_c.compress(&[], &mut tail, flate2::FlushCompress::Finish).map_err(std::io::Error::other)?;
            let wrote = (final_c.total_out() - before) as usize;
            if wrote > 0 {
                self.inner.write_all(&tail[..wrote])?;
            }
            if matches!(status, flate2::Status::StreamEnd) || wrote == 0 {
                break;
            }
        }
        self.inner.write_all(&self.crc.to_le_bytes())?;
        self.inner.write_all(&self.total_in.to_le_bytes())?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: std::io::Write> std::io::Write for SmartGzWriter<W> {
    fn write(&mut self, mut input: &[u8]) -> std::io::Result<usize> {
        let total = input.len();
        while !input.is_empty() {
            let space = Self::CHUNK_SIZE.saturating_sub(self.current.len());
            let take = space.min(input.len());
            self.current.extend_from_slice(&input[..take]);
            input = &input[take..];
            if self.current.len() >= Self::CHUNK_SIZE {
                self.pending.push(std::mem::take(&mut self.current));
                if self.pending.len() >= self.batch_limit {
                    self.flush_pending()?;
                }
            }
        }
        Ok(total)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_pending()?;
        self.inner.flush()
    }
}

/// Packs the build folder `out_dir` (its files `rels`) into `<out_dir>.tar.gz`, below a folder named like it, with
/// the executable bit on `executables`. Already-compressed `game.pak` is streamed via raw deflate stored blocks.
pub(super) fn write_tar_gz(out_dir: &Path, rels: &BTreeSet<String>, executables: &[&str]) -> Result<PathBuf, String> {
    let name = out_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Build".into());
    let archive = out_dir.with_file_name(format!("{name}.tar.gz"));
    let file = std::fs::File::create(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let mut gz = SmartGzWriter::new(std::io::BufWriter::new(file)).map_err(|e| e.to_string())?;
    for rel in rels {
        let src = out_dir.join(rel);
        let mut f = std::fs::File::open(&src).map_err(|e| format!("{}: {e}", src.display()))?;
        let meta = f.metadata().map_err(|e| e.to_string())?;
        let mode = if executables.contains(&rel.as_str()) { 0o755 } else { 0o644 };
        let mtime =
            meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let tar_path = format!("{name}/{rel}");
        zengine_core::archive::write_tar_header(&mut gz, &tar_path, meta.len(), mode, mtime)
            .map_err(|e| e.to_string())?;
        if rel == "game.pak" {
            gz.write_stored_reader(&mut f, meta.len()).map_err(|e| e.to_string())?;
        } else {
            std::io::copy(&mut f, &mut gz).map_err(|e| e.to_string())?;
        }
        zengine_core::archive::write_tar_padding(&mut gz, meta.len()).map_err(|e| e.to_string())?;
    }
    zengine_core::archive::write_tar_trailer(&mut gz).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())?;
    Ok(archive)
}

/// Packs named asset groups into individual `ZENGPAK2` bundles under `<out_dir>/bundles/<id>.pak` incrementally
/// and writes `<out_dir>/content-manifest.json` with SHA-256 hashes, sizes, priorities, dependencies and asset lists.
///
/// Unchanged bundles reuse their already-compressed bytes verbatim (preserving identical SHA-256 digests across
/// builds), enabling incremental delta patches via [`zengine_assets::bundles::ContentManifest::diff`].
pub fn pack_content_bundles(
    groups: &BTreeMap<String, BTreeMap<String, PathBuf>>,
    dependencies: &BTreeMap<String, Vec<String>>,
    priorities: &BTreeMap<String, i32>,
    out_dir: &Path,
    build_id: &str,
    stamp_dir: Option<&Path>,
) -> Result<zengine_assets::bundles::ContentManifest, String> {
    use zengine_assets::bundles::{BundleEntry, CONTENT_MANIFEST_FILE, ContentManifest};

    let bundles_dir = out_dir.join("bundles");
    std::fs::create_dir_all(&bundles_dir).map_err(|e| format!("{}: {e}", bundles_dir.display()))?;

    let mut manifest = ContentManifest::new(build_id);
    for (id, entries) in groups {
        let rel_file = format!("bundles/{id}.pak");
        let pak_path = out_dir.join(&rel_file);
        let stamp_path = stamp_dir.map(|d| d.join(format!("{id}.stamps.json")));
        let res = write_pak_incremental(entries, &pak_path, stamp_path.as_deref())?;
        let sha256 =
            zengine_core::hash::sha256_file_hex(&pak_path).map_err(|e| format!("{}: {e}", pak_path.display()))?;
        let mut assets: Vec<String> = entries.keys().filter(|k| !k.ends_with(".meta")).cloned().collect();
        assets.sort();
        manifest.bundles.push(BundleEntry {
            id: id.clone(),
            file: rel_file,
            sha256,
            size: res.pak_size,
            priority: priorities.get(id).copied().unwrap_or(0),
            dependencies: dependencies.get(id).cloned().unwrap_or_default(),
            assets,
        });
    }

    manifest.write_to_file(&out_dir.join(CONTENT_MANIFEST_FILE))?;
    Ok(manifest)
}

#[cfg(test)]
mod bundle_pack_tests {
    use super::*;
    use zengine_assets::bundles::{CONTENT_MANIFEST_FILE, ContentManifest};

    #[test]
    fn pack_content_bundles_keeps_unchanged_bundle_hashes_stable_for_delta_patch() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let out_v1 = dir.path().join("out_v1");
        let out_v2 = dir.path().join("out_v2");
        let stamps = dir.path().join("stamps");
        std::fs::create_dir_all(&src).unwrap();

        let base_file = src.join("hero.obj");
        let l1_file = src.join("l1.scene");
        let l2_file = src.join("l2.scene");
        std::fs::write(&base_file, b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        std::fs::write(&l1_file, b"{\"name\":\"Level1\",\"objects\":[]}").unwrap();
        std::fs::write(&l2_file, b"{\"name\":\"Level2\",\"objects\":[]}").unwrap();

        let mut groups: BTreeMap<String, BTreeMap<String, PathBuf>> = BTreeMap::new();
        groups.insert("base".into(), BTreeMap::from([("Assets/Hero.obj".into(), base_file.clone())]));
        groups.insert("level1".into(), BTreeMap::from([("Assets/Scenes/L1.scene".into(), l1_file.clone())]));
        groups.insert("level2".into(), BTreeMap::from([("Assets/Scenes/L2.scene".into(), l2_file.clone())]));

        let deps = BTreeMap::from([("level1".into(), vec!["base".into()]), ("level2".into(), vec!["base".into()])]);
        let prio = BTreeMap::from([("base".into(), 0), ("level1".into(), 10), ("level2".into(), 10)]);

        let m1 = pack_content_bundles(&groups, &deps, &prio, &out_v1, "v1", Some(&stamps)).unwrap();
        assert!(out_v1.join(CONTENT_MANIFEST_FILE).is_file());
        assert_eq!(m1.bundles.len(), 3);

        // Modify ONLY level2 and repack into out_v2 (simulating a game update touching one level).
        std::fs::write(&l2_file, b"{\"name\":\"Level2_Updated\",\"objects\":[{\"id\":1}]}").unwrap();
        let m2 = pack_content_bundles(&groups, &deps, &prio, &out_v2, "v2", None).unwrap();

        let plan = ContentManifest::diff(Some(&m1), &m2);
        assert_eq!(plan.unchanged, vec!["base", "level1"]);
        assert_eq!(plan.download.len(), 1);
        assert_eq!(plan.download[0].id, "level2");
        assert!(plan.remove.is_empty());
    }
}
