//! Windows executable resource stamping for built games (FR-BLD-04): updates `VS_VERSIONINFO` and optional
//! `RT_ICON` / `RT_GROUP_ICON` resources of the copied `zengine-player.exe` using `BeginUpdateResourceW`.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat};

const ICON_GROUP_ID: u16 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExeMeta {
    pub company: String,
    pub product: String,
    pub version: String,
    pub file_name: String,
    pub icon_path: Option<PathBuf>,
}

/// Parses up to 4 numeric components from a version string like `"1.2.3"` or `"0.6.0-beta.2"`.
pub fn parse_version(version: &str) -> [u16; 4] {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let mut parts = [0u16; 4];
    for (dst, raw) in parts.iter_mut().zip(core.split('.')) {
        let digits: String = raw.chars().skip_while(|c| c.is_whitespace()).take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(v) = digits.parse::<u32>() {
            *dst = v.min(u32::from(u16::MAX)) as u16;
        }
    }
    parts
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn node(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let value_len = if text { value.len() / 2 } else { value.len() };
    let mut out = vec![0, 0];
    out.extend((value_len as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(utf16z(key));
    for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)).filter(|p| !p.is_empty()) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    let len = (out.len() as u16).to_le_bytes();
    out[..2].copy_from_slice(&len);
    out
}

/// Encodes a `VS_VERSIONINFO` resource payload (en-US, UTF-16) for `meta`.
pub fn build_version_info(meta: &ExeMeta) -> Vec<u8> {
    let [major, minor, patch, build] = parse_version(&meta.version);
    let high = (u32::from(major) << 16) | u32::from(minor);
    let low = (u32::from(patch) << 16) | u32::from(build);
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let file_ver = format!("{major}.{minor}.{patch}.{build}");
    let product_ver = if meta.version.trim().is_empty() { file_ver.clone() } else { meta.version.trim().to_owned() };
    let internal_name = Path::new(&meta.file_name).file_stem().and_then(|s| s.to_str()).unwrap_or(&meta.file_name);
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", meta.company.as_str()),
        ("FileDescription", meta.product.as_str()),
        ("FileVersion", file_ver.as_str()),
        ("InternalName", internal_name),
        ("OriginalFilename", meta.file_name.as_str()),
        ("ProductName", meta.product.as_str()),
        ("ProductVersion", product_ver.as_str()),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .map(|(key, value)| node(key, true, &utf16z(value), &[]))
    .collect();
    let table = node("040904B0", true, &[], &strings);
    let translation = node("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let children = [node("StringFileInfo", true, &[], &[table]), node("VarFileInfo", true, &[], &[translation])];
    node("VS_VERSION_INFO", false, &fixed, &children)
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

/// Converts an `.ico` or raster image (`png`, `jpg`, `bmp`, `tga`, ...) into `(RT_ICON entries, RT_GROUP_ICON payload)`.
pub fn build_icon_resources(path: &Path) -> Result<(Vec<(u16, Vec<u8>)>, Vec<u8>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() >= 6 && u16_at(&bytes, 0) == 0 && u16_at(&bytes, 2) == 1 {
        let count = u16_at(&bytes, 4) as usize;
        if count == 0 || bytes.len() < 6 + count * 16 {
            return Err(format!("{}: truncated .ico directory", path.display()));
        }
        let mut icons = Vec::with_capacity(count);
        let mut group = Vec::with_capacity(6 + count * 14);
        group.extend(0u16.to_le_bytes());
        group.extend(1u16.to_le_bytes());
        group.extend((count as u16).to_le_bytes());
        for i in 0..count {
            let e = 6 + i * 16;
            let size = u32_at(&bytes, e + 8) as usize;
            let offset = u32_at(&bytes, e + 12) as usize;
            let end = offset.checked_add(size).ok_or_else(|| format!("{}: invalid .ico entry", path.display()))?;
            if end > bytes.len() {
                return Err(format!("{}: .ico entry out of bounds", path.display()));
            }
            let id = ICON_GROUP_ID + 1 + i as u16;
            icons.push((id, bytes[offset..end].to_vec()));
            group.extend_from_slice(&bytes[e..e + 12]);
            group.extend_from_slice(&id.to_le_bytes());
        }
        return Ok((icons, group));
    }
    let img: DynamicImage = image::load_from_memory(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let sizes: [u32; 4] = [16, 32, 48, 256];
    let mut icons = Vec::with_capacity(sizes.len());
    let mut group = Vec::with_capacity(6 + sizes.len() * 14);
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes());
    group.extend((sizes.len() as u16).to_le_bytes());
    for (i, &side) in sizes.iter().enumerate() {
        let resized = img.resize_exact(side, side, FilterType::Lanczos3).to_rgba8();
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(resized)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let id = ICON_GROUP_ID + 1 + i as u16;
        let dim = if side >= 256 { 0u8 } else { side as u8 };
        group.push(dim);
        group.push(dim);
        group.push(0); // color count
        group.push(0); // reserved
        group.extend_from_slice(&1u16.to_le_bytes()); // planes
        group.extend_from_slice(&32u16.to_le_bytes()); // bpp
        group.extend_from_slice(&(png.len() as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
        icons.push((id, png));
    }
    Ok((icons, group))
}

/// Stamps `VS_VERSIONINFO` and optional `RT_ICON`/`RT_GROUP_ICON` onto a copied Windows executable.
#[cfg(windows)]
pub fn stamp_windows_exe(exe: &Path, meta: &ExeMeta) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::{BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW};

    const LANG_EN_US: u16 = 0x0409;
    const RT_ICON: *const u16 = 3 as *const u16;
    const RT_GROUP_ICON: *const u16 = 14 as *const u16;
    const RT_VERSION: *const u16 = 16 as *const u16;

    let version_bytes = build_version_info(meta);
    let icon_res = meta.icon_path.as_deref().map(build_icon_resources).transpose()?;
    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();

    // SAFETY: `wide` is NUL-terminated UTF-16; resource buffers stay alive across `UpdateResourceW` calls.
    unsafe {
        let handle = BeginUpdateResourceW(wide.as_ptr(), 0);
        if handle.is_null() {
            return Err(format!("BeginUpdateResourceW failed for {} (error {})", exe.display(), GetLastError()));
        }
        let update = |ty: *const u16, id: u16, data: &[u8]| -> Result<(), String> {
            let ok = UpdateResourceW(
                handle,
                ty,
                id as usize as *const u16,
                LANG_EN_US,
                data.as_ptr() as *const c_void,
                data.len() as u32,
            );
            if ok == 0 {
                Err(format!("UpdateResourceW (id {id}) failed for {} (error {})", exe.display(), GetLastError()))
            } else {
                Ok(())
            }
        };
        let res = (|| {
            update(RT_VERSION, 1, &version_bytes)?;
            if let Some((icons, group)) = &icon_res {
                for (id, data) in icons {
                    update(RT_ICON, *id, data)?;
                }
                update(RT_GROUP_ICON, ICON_GROUP_ID, group)?;
            }
            Ok(())
        })();
        if let Err(err) = res {
            let _ = EndUpdateResourceW(handle, 1);
            return Err(err);
        }
        if EndUpdateResourceW(handle, 0) == 0 {
            return Err(format!("EndUpdateResourceW failed for {} (error {})", exe.display(), GetLastError()));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn stamp_windows_exe(_exe: &Path, _meta: &ExeMeta) -> Result<(), String> {
    Ok(())
}
