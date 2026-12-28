//! Shared by the executables' `build.rs` and zengine-stamp: the build id and Windows resources.
//!
//! * `ZENGINE_BUILD` (read with `env!`): `533, 7ea07e2, 2026-11-30`, that is the number of commits, the commit and its
//!   date; `7ea07e2+dirty` when the dist scripts say the sources had uncommitted changes (`ZENGINE_BUILD_DIRTY=1`),
//!   `unknown` without git. The version itself is `CARGO_PKG_VERSION`, set by hand in `rust/Cargo.toml`.
//! * The program icon (an `.ico`, Windows resource `1`) and the version resource (Explorer: Properties > Details).
//!
//! Writes the compiled resource (`.res`) directly instead of running `rc.exe`, so it needs neither the Windows SDK
//! tools nor a build dependency; the MSVC linker (and `lld-link`) take a `.res` file as a regular input.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The icon group's resource name; `zengine_platform::Window` loads it as the window icon.
const ICON_GROUP_ID: u16 = 1;
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;

/// What differs between the executables.
pub struct Exe {
    /// The `.ico`, relative to the package folder.
    pub icon: Option<&'static str>,
    /// FileDescription; empty: none, so that Windows names the process by its file (builds rename the player after the
    /// game).
    pub description: &'static str,
    /// The file name the program is built as.
    pub file_name: &'static str,
}

#[allow(dead_code)]
pub const EDITOR: Exe = Exe {
    icon: Some("../../../assets/branding/zengine-editor.ico"),
    description: "ZEngine Editor",
    file_name: "zengine-editor.exe",
};
#[allow(dead_code)]
pub const PLAYER: Exe = Exe { icon: None, description: "", file_name: "zengine-player.exe" };
#[allow(dead_code)]
pub const CLI: Exe = Exe { icon: None, description: "ZEngine Command Line", file_name: "zengine.exe" };

/// The commit the program is built from.
pub struct Commit {
    count: u32,
    hash: String,
    date: String,
    dirty: bool,
}

pub fn build_id(commit: Option<&Commit>) -> String {
    commit.map_or_else(
        || "unknown".to_owned(),
        |c| format!("{}, {}{}, {}", c.count, c.hash, if c.dirty { "+dirty" } else { "" }, c.date),
    )
}

fn stamp_at_compile_time() -> bool {
    if cfg!(feature = "dist-stamp") && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Also disable Cargo's default whole-package watch when there are no other inputs.
        println!("cargo:rerun-if-changed=build.rs");
        return false;
    }
    println!("cargo:rerun-if-env-changed=ZENGINE_BUILD_DIRTY");
    std::env::var("PROFILE").as_deref() != Ok("debug") || std::env::var("ZENGINE_BUILD_DIRTY").as_deref() == Ok("1")
}

/// Emits `ZENGINE_BUILD` for the `zengine-build` crate.
/// In `debug` builds without `ZENGINE_BUILD_DIRTY=1`, skips watching `.git/HEAD` so commits, pulls and rebases do not
/// cascade-rebuild `zengine-editor-core`, `zengine-cli` and `zengine-player` (backlog I-5.1).
#[allow(dead_code)]
pub fn emit_build_id() {
    let id = if stamp_at_compile_time() {
        watch_head();
        build_id(head_commit().as_ref())
    } else {
        "dev".to_owned()
    };
    println!("cargo:rustc-env=ZENGINE_BUILD={id}");
}

/// Embeds the Windows icon and version resource. In `debug` builds without `ZENGINE_BUILD_DIRTY`, skips watching git
/// `HEAD` so commits do not trigger `build.rs` and recompile heavy crates; runtime build ids come from `zengine-build`.
#[allow(dead_code)]
pub fn embed(exe: Exe) {
    let stamp_resource = stamp_at_compile_time();
    if let Some(ico) = exe.icon {
        println!("cargo:rerun-if-changed={ico}");
    }
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if !windows || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let commit = stamp_resource
        .then(|| {
            watch_head();
            head_commit()
        })
        .flatten();
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]); // the empty entry every .res starts with
    if let Some(ico) = exe.icon {
        let data = std::fs::read(ico).unwrap_or_else(|e| panic!("cannot read {}: {e}", Path::new(ico).display()));
        icon(&mut res, &data);
    }
    entry(&mut res, RT_VERSION, 1, 0x0030, &version_info(&exe, commit.as_ref())); // moveable | pure
    let path = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("exe.res");
    std::fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn watch_head() {
    // Rerun when HEAD moves. Only existing files: a missing one would rerun the script, and rebuild the program, on
    // every build.
    let mut watched = vec!["HEAD".to_owned(), "logs/HEAD".to_owned(), "packed-refs".to_owned()];
    watched.extend(git(&["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        let path = git(&["rev-parse", "--path-format=absolute", "--git-path", &name]);
        if let Some(path) = path.filter(|p| Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

pub fn head_commit() -> Option<Commit> {
    let head = git(&["log", "-1", "--abbrev=7", "--format=%h %cs"])?;
    let (hash, date) = head.split_once(' ')?;
    Some(Commit {
        count: git(&["rev-list", "--count", "HEAD"])?.parse().ok()?,
        hash: hash.to_owned(),
        date: date.to_owned(),
        dirty: std::env::var("ZENGINE_BUILD_DIRTY").as_deref() == Ok("1"),
    })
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
fn icon(out: &mut Vec<u8>, ico: &[u8]) {
    assert!(ico.len() >= 6 && u16_at(ico, 0) == 0 && u16_at(ico, 2) == 1, "not an .ico file");
    let count = u16_at(ico, 4) as usize;
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes());
    group.extend((count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + i * 16;
        let (size, offset) = (u32_at(ico, e + 8) as usize, u32_at(ico, e + 12) as usize);
        let id = ICON_GROUP_ID + 1 + i as u16;
        entry(out, RT_ICON, id, 0x1010, &ico[offset..offset + size]); // moveable | discardable
        group.extend(&ico[e..e + 12]); // width, height, colors, reserved, planes, bit count, size
        group.extend(id.to_le_bytes());
    }
    entry(out, RT_GROUP_ICON, ICON_GROUP_ID, 0x1030, &group); // + pure
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// A node of the version resource: length, value length (in characters for text), type (1: text), the key, then the
/// value and the children, each on a 32-bit boundary.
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

/// `VS_VERSIONINFO`: the file version is `major.minor.patch.<commit count>`, the product version
/// `major.minor.patch+<commit count>.<commit>`.
pub fn version_info(exe: &Exe, commit: Option<&Commit>) -> Vec<u8> {
    let part = |value: &str| value.parse::<u16>().map(u32::from).unwrap();
    let version = env!("CARGO_PKG_VERSION");
    let build = commit.map_or(0, |c| c.count.min(u32::from(u16::MAX)));
    let (major, minor) = (part(env!("CARGO_PKG_VERSION_MAJOR")), part(env!("CARGO_PKG_VERSION_MINOR")));
    let patch = part(env!("CARGO_PKG_VERSION_PATCH"));
    let (high, low) = (major << 16 | minor, patch << 16 | build);
    // VS_FIXEDFILEINFO: signature, structure version, file and product versions, flag mask, flags, OS (NT, 32-bit
    // Windows), type (application), subtype, date.
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000, high, low, high, low, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let product_version = commit.map_or_else(
        || version.to_owned(),
        |c| format!("{version}+{}.{}{}", c.count, c.hash, if c.dirty { ".dirty" } else { "" }),
    );
    let strings: Vec<Vec<u8>> = [
        ("CompanyName", "ZEngine"),
        ("FileDescription", exe.description),
        ("FileVersion", &format!("{major}.{minor}.{patch}.{build}")),
        ("OriginalFilename", exe.file_name),
        ("ProductName", "ZEngine"),
        ("ProductVersion", &product_version),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .map(|(key, value)| node(key, true, &utf16z(value), &[]))
    .collect();
    // "040904B0" and the translation below: English (US), UTF-16.
    let table = node("040904B0", true, &[], &strings);
    let translation = node("Translation", false, &[0x09, 0x04, 0xB0, 0x04], &[]);
    let children = [node("StringFileInfo", true, &[], &[table]), node("VarFileInfo", true, &[], &[translation])];
    node("VS_VERSION_INFO", false, &fixed, &children)
}
