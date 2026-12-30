//! Minimal ZIP and TAR archive helpers backed by `flate2`.
//!
//! Replaces the third-party `zip` (which also pulled `zopfli`) and `tar` crates across package extraction and Linux
//! build packaging so players and WebAssembly builds stay free of archive crates.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

/// Sanitizes an archive member path: normalizes separators, rejects absolute paths and `..` traversal.
fn sanitize_rel_path(raw: &str) -> Option<PathBuf> {
    let norm = raw.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in Path::new(&norm).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

// ------------------------------------------------------------------ ZIP

const ZIP_LOCAL_SIG: [u8; 4] = *b"PK\x03\x04";
const ZIP_CD_SIG: [u8; 4] = *b"PK\x01\x02";
const ZIP_EOCD_SIG: [u8; 4] = *b"PK\x05\x06";

fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Extracts a ZIP archive (Stored and Deflate entries) into `dest`. Entries outside `dest` are skipped.
pub fn extract_zip<R: Read + Seek>(mut r: R, dest: &Path) -> Result<(), String> {
    let file_len = r.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    if file_len < 22 {
        return Err("ZIP archive is truncated".into());
    }
    let tail_len = file_len.min(65_557) as usize;
    r.seek(SeekFrom::End(-(tail_len as i64))).map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; tail_len];
    r.read_exact(&mut tail).map_err(|e| e.to_string())?;

    let mut eocd_pos = None;
    for i in (0..=tail.len() - 22).rev() {
        if tail[i..i + 4] == ZIP_EOCD_SIG {
            let comment_len = u16_le(&tail, i + 20) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or("Invalid ZIP archive: missing end-of-central-directory")?;
    let entries = u16_le(&tail, eocd + 10) as usize;
    let cd_size = u32_le(&tail, eocd + 12) as usize;
    let cd_offset = u32_le(&tail, eocd + 16) as u64;

    r.seek(SeekFrom::Start(cd_offset)).map_err(|e| e.to_string())?;
    let mut cd = vec![0u8; cd_size];
    r.read_exact(&mut cd).map_err(|e| e.to_string())?;

    fs::create_dir_all(dest).map_err(|e| e.to_string())?;

    let mut pos = 0usize;
    for _ in 0..entries {
        if pos + 46 > cd.len() || cd[pos..pos + 4] != ZIP_CD_SIG {
            return Err("Invalid ZIP central directory entry".into());
        }
        let method = u16_le(&cd, pos + 10);
        let comp_size = u32_le(&cd, pos + 20) as u64;
        let name_len = u16_le(&cd, pos + 28) as usize;
        let extra_len = u16_le(&cd, pos + 30) as usize;
        let comment_len = u16_le(&cd, pos + 32) as usize;
        let local_offset = u32_le(&cd, pos + 42) as u64;
        let name_end = pos + 46 + name_len;
        if name_end + extra_len + comment_len > cd.len() {
            return Err("Truncated ZIP central directory entry".into());
        }
        let name = String::from_utf8_lossy(&cd[pos + 46..name_end]).into_owned();
        pos = name_end + extra_len + comment_len;

        let is_dir = name.ends_with('/') || name.ends_with('\\');
        let Some(rel) = sanitize_rel_path(&name) else { continue };
        let target = dest.join(&rel);
        if is_dir {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }

        r.seek(SeekFrom::Start(local_offset)).map_err(|e| e.to_string())?;
        let mut lfh = [0u8; 30];
        r.read_exact(&mut lfh).map_err(|e| e.to_string())?;
        if lfh[0..4] != ZIP_LOCAL_SIG {
            return Err(format!("Invalid ZIP local header for '{name}'"));
        }
        let skip = (u16_le(&lfh, 26) as i64) + (u16_le(&lfh, 28) as i64);
        r.seek(SeekFrom::Current(skip)).map_err(|e| e.to_string())?;

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = fs::File::create(&target).map_err(|e| e.to_string())?;
        let mut limited = r.by_ref().take(comp_size);
        match method {
            0 => {
                io::copy(&mut limited, &mut out).map_err(|e| e.to_string())?;
            }
            8 => {
                let mut dec = flate2::read::DeflateDecoder::new(limited);
                io::copy(&mut dec, &mut out).map_err(|e| e.to_string())?;
            }
            other => return Err(format!("Unsupported ZIP compression method {other} for '{name}'")),
        }
    }
    Ok(())
}

/// Writes a valid Deflate-compressed ZIP archive from `(name, bytes)` entries.
pub fn write_zip_entries<W: Write>(mut w: W, entries: &[(&str, &[u8])]) -> io::Result<()> {
    struct CdRec {
        name: Vec<u8>,
        crc: u32,
        comp_size: u32,
        uncomp_size: u32,
        offset: u32,
    }
    let mut records = Vec::with_capacity(entries.len());
    let mut offset = 0u64;
    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc_val = crc.sum();

        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(data)?;
        let comp = enc.finish()?;

        let comp_size = u32::try_from(comp.len()).map_err(|_| io::Error::other("ZIP entry exceeds 4 GiB"))?;
        let uncomp_size = u32::try_from(data.len()).map_err(|_| io::Error::other("ZIP entry exceeds 4 GiB"))?;
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| io::Error::other("ZIP path too long"))?;
        let entry_offset = u32::try_from(offset).map_err(|_| io::Error::other("ZIP archive exceeds 4 GiB"))?;

        let mut lfh = [0u8; 30];
        lfh[0..4].copy_from_slice(&ZIP_LOCAL_SIG);
        lfh[4..6].copy_from_slice(&20u16.to_le_bytes()); // version 2.0
        lfh[8..10].copy_from_slice(&8u16.to_le_bytes()); // deflate
        lfh[14..18].copy_from_slice(&crc_val.to_le_bytes());
        lfh[18..22].copy_from_slice(&comp_size.to_le_bytes());
        lfh[22..26].copy_from_slice(&uncomp_size.to_le_bytes());
        lfh[26..28].copy_from_slice(&name_len.to_le_bytes());
        w.write_all(&lfh)?;
        w.write_all(name_bytes)?;
        w.write_all(&comp)?;
        offset += 30 + name_bytes.len() as u64 + comp.len() as u64;

        records.push(CdRec { name: name_bytes.to_vec(), crc: crc_val, comp_size, uncomp_size, offset: entry_offset });
    }

    let cd_offset = u32::try_from(offset).map_err(|_| io::Error::other("ZIP archive exceeds 4 GiB"))?;
    let mut cd_size = 0u64;
    for rec in &records {
        let name_len = rec.name.len() as u16;
        let mut cdh = [0u8; 46];
        cdh[0..4].copy_from_slice(&ZIP_CD_SIG);
        cdh[4..6].copy_from_slice(&20u16.to_le_bytes());
        cdh[6..8].copy_from_slice(&20u16.to_le_bytes());
        cdh[10..12].copy_from_slice(&8u16.to_le_bytes());
        cdh[16..20].copy_from_slice(&rec.crc.to_le_bytes());
        cdh[20..24].copy_from_slice(&rec.comp_size.to_le_bytes());
        cdh[24..28].copy_from_slice(&rec.uncomp_size.to_le_bytes());
        cdh[28..30].copy_from_slice(&name_len.to_le_bytes());
        cdh[42..46].copy_from_slice(&rec.offset.to_le_bytes());
        w.write_all(&cdh)?;
        w.write_all(&rec.name)?;
        cd_size += 46 + rec.name.len() as u64;
    }

    let count = u16::try_from(records.len()).map_err(|_| io::Error::other("Too many ZIP entries"))?;
    let cd_size_u32 = u32::try_from(cd_size).map_err(|_| io::Error::other("ZIP central directory exceeds 4 GiB"))?;
    let mut eocd = [0u8; 22];
    eocd[0..4].copy_from_slice(&ZIP_EOCD_SIG);
    eocd[8..10].copy_from_slice(&count.to_le_bytes());
    eocd[10..12].copy_from_slice(&count.to_le_bytes());
    eocd[12..16].copy_from_slice(&cd_size_u32.to_le_bytes());
    eocd[16..20].copy_from_slice(&cd_offset.to_le_bytes());
    w.write_all(&eocd)?;
    Ok(())
}

// ------------------------------------------------------------------ TAR

fn parse_tar_number(field: &[u8]) -> Result<u64, String> {
    if field.first().is_some_and(|&b| b & 0x80 != 0) {
        // GNU base-256 big-endian encoding.
        let mut val = (field[0] & 0x7F) as u64;
        for &b in &field[1..] {
            val = val.checked_shl(8).ok_or("TAR numeric field overflow")? | b as u64;
        }
        return Ok(val);
    }
    let s = std::str::from_utf8(field).map_err(|_| "Invalid TAR numeric field")?.trim_matches(['\0', ' ']);
    if s.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(s, 8).map_err(|_| format!("Invalid TAR octal value '{s}'"))
}

fn cstr_lossy(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn verify_tar_checksum(hdr: &[u8; 512]) -> Result<(), String> {
    let want = parse_tar_number(&hdr[148..156])?;
    let mut unsigned_sum = 0u64;
    let mut signed_sum = 0i64;
    for (i, &b) in hdr.iter().enumerate() {
        let v = if (148..156).contains(&i) { b' ' } else { b };
        unsigned_sum += v as u64;
        signed_sum += (v as i8) as i64;
    }
    if unsigned_sum == want || (signed_sum >= 0 && signed_sum as u64 == want) {
        Ok(())
    } else {
        Err("Invalid TAR header checksum".into())
    }
}

fn parse_pax_records(data: &[u8]) -> (Option<String>, Option<u64>) {
    let mut path = None;
    let mut size = None;
    let mut i = 0;
    while i < data.len() {
        let Some(sp) = data[i..].iter().position(|&b| b == b' ') else { break };
        let Ok(len_str) = std::str::from_utf8(&data[i..i + sp]) else { break };
        let Ok(rec_len) = len_str.parse::<usize>() else { break };
        if rec_len == 0 || i + rec_len > data.len() {
            break;
        }
        let body = &data[i + sp + 1..i + rec_len];
        let body = body.strip_suffix(b"\n").unwrap_or(body);
        if let Some(eq) = body.iter().position(|&b| b == b'=') {
            let key = &body[..eq];
            let val = &body[eq + 1..];
            if key == b"path" {
                path = Some(String::from_utf8_lossy(val).into_owned());
            } else if key == b"size"
                && let Ok(s) = std::str::from_utf8(val)
                && let Ok(n) = s.parse::<u64>()
            {
                size = Some(n);
            }
        }
        i += rec_len;
    }
    (path, size)
}

fn read_exact_or_eof<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut read = 0;
    while read < buf.len() {
        match r.read(&mut buf[read..])? {
            0 if read == 0 => return Ok(false),
            0 => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "truncated TAR archive")),
            n => read += n,
        }
    }
    Ok(true)
}

fn skip_bytes<R: Read>(r: &mut R, mut n: u64) -> io::Result<()> {
    let mut buf = [0u8; 4096];
    while n > 0 {
        let chunk = n.min(buf.len() as u64) as usize;
        r.read_exact(&mut buf[..chunk])?;
        n -= chunk as u64;
    }
    Ok(())
}

/// Visits every file/directory entry in a TAR stream, invoking `on_entry(path, mode, is_dir, size, reader)`.
fn visit_tar<R: Read, F>(mut r: R, mut on_entry: F) -> Result<(), String>
where
    F: FnMut(&str, u32, bool, u64, &mut io::Take<&mut R>) -> Result<(), String>,
{
    let mut next_long_name: Option<String> = None;
    let mut next_pax_size: Option<u64> = None;
    let mut hdr = [0u8; 512];
    loop {
        if !read_exact_or_eof(&mut r, &mut hdr).map_err(|e| e.to_string())? {
            break;
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        verify_tar_checksum(&hdr)?;
        let raw_size = parse_tar_number(&hdr[124..136])?;
        let mode = parse_tar_number(&hdr[100..108])? as u32;
        let typeflag = hdr[156];
        let size = next_pax_size.take().unwrap_or(raw_size);
        let pad = (512 - (size % 512)) % 512;

        if typeflag == b'L' {
            let mut data = vec![0u8; size as usize];
            r.read_exact(&mut data).map_err(|e| e.to_string())?;
            skip_bytes(&mut r, pad).map_err(|e| e.to_string())?;
            while data.last() == Some(&0) {
                data.pop();
            }
            next_long_name = Some(String::from_utf8_lossy(&data).into_owned());
            continue;
        }
        if typeflag == b'x' || typeflag == b'g' {
            let mut data = vec![0u8; size as usize];
            r.read_exact(&mut data).map_err(|e| e.to_string())?;
            skip_bytes(&mut r, pad).map_err(|e| e.to_string())?;
            if typeflag == b'x' {
                let (p, s) = parse_pax_records(&data);
                if p.is_some() {
                    next_long_name = p;
                }
                if s.is_some() {
                    next_pax_size = s;
                }
            }
            continue;
        }

        let name = if let Some(long) = next_long_name.take() {
            long
        } else {
            let base = cstr_lossy(&hdr[0..100]);
            let prefix = if &hdr[257..262] == b"ustar" { cstr_lossy(&hdr[345..500]) } else { String::new() };
            if prefix.is_empty() { base } else { format!("{prefix}/{base}") }
        };

        let is_dir = typeflag == b'5' || name.ends_with('/');
        let is_file = typeflag == b'0' || typeflag == 0;
        if is_dir || is_file {
            let remaining = {
                let mut limited = r.by_ref().take(size);
                on_entry(&name, mode, is_dir, size, &mut limited)?;
                limited.limit()
            };
            skip_bytes(&mut r, remaining + pad).map_err(|e| e.to_string())?;
        } else {
            skip_bytes(&mut r, size + pad).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Extracts a TAR archive (USTAR / GNU / PAX) into `dest`. Entries outside `dest` are skipped.
pub fn extract_tar<R: Read>(r: R, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    visit_tar(r, |name, _mode, is_dir, _size, reader| {
        let Some(rel) = sanitize_rel_path(name) else { return Ok(()) };
        let target = dest.join(&rel);
        if is_dir {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out = fs::File::create(&target).map_err(|e| e.to_string())?;
            io::copy(reader, &mut out).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

/// Lists `(normalized_path, mode)` for every entry in a TAR stream.
pub fn tar_entry_modes<R: Read>(r: R) -> Result<Vec<(String, u32)>, String> {
    let mut out = Vec::new();
    visit_tar(r, |name, mode, _is_dir, _size, _reader| {
        out.push((name.replace('\\', "/"), mode));
        Ok(())
    })?;
    Ok(out)
}

fn format_gnu_header(path: &str, size: u64, mode: u32, mtime: u64, typeflag: u8) -> [u8; 512] {
    fn put_octal(dst: &mut [u8], val: u64) {
        let mut s = dst;
        let width = s.len() - 1;
        let _ = write!(s, "{val:0width$o}\0");
    }
    let mut h = [0u8; 512];
    let bytes = path.as_bytes();
    let n = bytes.len().min(100);
    h[..n].copy_from_slice(&bytes[..n]);
    put_octal(&mut h[100..108], (mode & 0o7777) as u64);
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    if size < (1u64 << 33) {
        put_octal(&mut h[124..136], size);
    } else {
        h[124] = 0x80;
        h[128..136].copy_from_slice(&size.to_be_bytes());
    }
    put_octal(&mut h[136..148], mtime);
    h[148..156].fill(b' ');
    h[156] = typeflag;
    h[257..265].copy_from_slice(b"ustar  \0");
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let mut chk = &mut h[148..156];
    let _ = write!(chk, "{sum:06o}\0 ");
    h
}

/// Writes a GNU TAR header (preceded by a GNU LongName `'L'` entry when `path` exceeds 100 bytes).
pub fn write_tar_header<W: Write>(w: &mut W, path: &str, size: u64, mode: u32, mtime: u64) -> io::Result<()> {
    let path_bytes = path.as_bytes();
    if path_bytes.len() > 100 {
        let long_size = (path_bytes.len() + 1) as u64;
        let long_hdr = format_gnu_header("././@LongLink", long_size, 0o644, 0, b'L');
        w.write_all(&long_hdr)?;
        w.write_all(path_bytes)?;
        w.write_all(&[0])?;
        write_tar_padding(w, long_size)?;
    }
    let hdr = format_gnu_header(path, size, mode, mtime, b'0');
    w.write_all(&hdr)
}

/// Writes zero padding to align `size` bytes up to the next 512-byte TAR block boundary.
pub fn write_tar_padding<W: Write>(w: &mut W, size: u64) -> io::Result<()> {
    let rem = (size % 512) as usize;
    if rem != 0 {
        w.write_all(&[0u8; 512][..512 - rem])?;
    }
    Ok(())
}

/// Writes a complete TAR file entry (header + bytes + 512-byte padding).
pub fn write_tar_entry<W: Write>(w: &mut W, path: &str, data: &[u8], mode: u32, mtime: u64) -> io::Result<()> {
    write_tar_header(w, path, data.len() as u64, mode, mtime)?;
    w.write_all(data)?;
    write_tar_padding(w, data.len() as u64)
}

/// Writes the two 512-byte zero blocks that terminate a TAR archive.
pub fn write_tar_trailer<W: Write>(w: &mut W) -> io::Result<()> {
    w.write_all(&[0u8; 1024])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_roundtrip_and_traversal_blocked() {
        let mut buf = Vec::new();
        write_zip_entries(&mut buf, &[("pkg/package.json", b"{\"name\":\"a\"}"), ("../escape.txt", b"bad")]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        extract_zip(io::Cursor::new(&buf), dir.path()).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("pkg/package.json")).unwrap(), "{\"name\":\"a\"}");
        assert!(!dir.path().parent().unwrap().join("escape.txt").exists());
    }

    #[test]
    fn tar_roundtrip_long_path_and_modes() {
        let long_path = format!("{}/file.bin", "a".repeat(120));
        let mut buf = Vec::new();
        write_tar_entry(&mut buf, "dir/app", b"elf", 0o755, 123).unwrap();
        write_tar_entry(&mut buf, &long_path, b"payload", 0o644, 456).unwrap();
        write_tar_trailer(&mut buf).unwrap();

        let modes = tar_entry_modes(io::Cursor::new(&buf)).unwrap();
        assert_eq!(modes, vec![("dir/app".into(), 0o755), (long_path.clone(), 0o644)]);

        let dir = tempfile::tempdir().unwrap();
        extract_tar(io::Cursor::new(&buf), dir.path()).unwrap();
        assert_eq!(fs::read(dir.path().join("dir/app")).unwrap(), b"elf");
        assert_eq!(fs::read(dir.path().join(&long_path)).unwrap(), b"payload");
    }
}
