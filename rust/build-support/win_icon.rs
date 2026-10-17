//! Shared by the executables' `build.rs`: embeds an `.ico` as the program icon (Windows resource `1`).
//!
//! Writes the compiled resource (`.res`) directly instead of running `rc.exe`, so it needs neither the Windows SDK
//! tools nor a build dependency; the MSVC linker (and `lld-link`) take a `.res` file as a regular input.

use std::path::Path;

/// The icon group's resource name; `zengine_platform::Window` loads it as the window icon.
const ICON_GROUP_ID: u16 = 1;
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

pub fn embed(ico: &Path) {
    println!("cargo:rerun-if-changed={}", ico.display());
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if !windows || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let data = std::fs::read(ico).unwrap_or_else(|e| panic!("cannot read {}: {e}", ico.display()));
    let res = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&res, compile(&data)).unwrap();
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

/// One `.res` entry with numeric type and name.
fn entry(out: &mut Vec<u8>, ty: u16, name: u16, flags: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // header size
    out.extend([0xFF, 0xFF]);
    out.extend(ty.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(name.to_le_bytes());
    out.extend(0u32.to_le_bytes()); // data version
    out.extend(flags.to_le_bytes());
    out.extend(0x0409u16.to_le_bytes()); // language: en-US
    out.extend(0u32.to_le_bytes()); // version
    out.extend(0u32.to_le_bytes()); // characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// `.ico` file -> `.res`: each image becomes an `RT_ICON`, the directory an `RT_GROUP_ICON` that refers to them by id.
fn compile(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6 && u16_at(ico, 0) == 0 && u16_at(ico, 2) == 1, "not an .ico file");
    let count = u16_at(ico, 4) as usize;
    let mut out = Vec::new();
    entry(&mut out, 0, 0, 0, &[]); // the empty entry every .res starts with
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes());
    group.extend((count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + i * 16;
        let (size, offset) = (u32_at(ico, e + 8) as usize, u32_at(ico, e + 12) as usize);
        let id = ICON_GROUP_ID + 1 + i as u16;
        entry(&mut out, RT_ICON, id, 0x1010, &ico[offset..offset + size]); // moveable | discardable
        group.extend(&ico[e..e + 12]); // width, height, colors, reserved, planes, bit count, size
        group.extend(id.to_le_bytes());
    }
    entry(&mut out, RT_GROUP_ICON, ICON_GROUP_ID, 0x1030, &group); // + pure
    out
}
