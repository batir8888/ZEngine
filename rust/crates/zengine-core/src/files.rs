//! File helpers.

use std::fs;
use std::io;
use std::path::Path;

/// Reads a UTF-8 text file, stripping a UTF-8 BOM. Invalid UTF-8 is replaced with U+FFFD.
pub fn read_text_file(path: impl AsRef<Path>) -> io::Result<String> {
    let mut bytes = fs::read(path)?;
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

pub fn read_binary_file(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    fs::read(path)
}

/// Case-insensitive ASCII ordering (`_stricmp` / `strcasecmp`).
pub fn str_icmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}
