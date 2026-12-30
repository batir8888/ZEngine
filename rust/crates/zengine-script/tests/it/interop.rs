//! The Rust interop tables list the same members in the same order AND with matching C ABI signatures as the managed
//! mirror (`managed/ZEngine/Interop/NativeApi.cs`). Sizes and offsets are checked at compile time in `src/interop.rs`.

use std::collections::HashMap;
use std::path::Path;

use zengine_script::{ManagedApi, NativeApi};

/// Canonical ABI type tokens shared by Rust and C# (`*const`/`*mut` collapse to pointer type since C# `delegate*`
/// has no constness).
fn normalize_rust_ty(raw: &str) -> String {
    let s: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.as_str() {
        "i64" => "i64".into(),
        "u64" => "u64".into(),
        "i32" => "i32".into(),
        "u32" => "u32".into(),
        "f32" => "f32".into(),
        "isize" => "isize".into(),
        "Str" | "Buf" | "*const c_char" | "*mut c_char" | "*const u8" | "*mut u8" => "*u8".into(),
        "*mut *mut u8" | "*const *const u8" => "**u8".into(),
        "*const f32" | "*mut f32" => "*f32".into(),
        "*const i32" | "*mut i32" => "*i32".into(),
        "*const u32" | "*mut u32" => "*u32".into(),
        "*const isize" | "*mut isize" => "*isize".into(),
        "*const UitkEventData" | "*mut UitkEventData" => "*UitkEventData".into(),
        "*const c_void" | "*mut c_void" => "*void".into(),
        "" | "()" => "void".into(),
        other => panic!("unmapped Rust ABI type: {other:?}"),
    }
}

fn normalize_cs_ty(raw: &str) -> String {
    let s: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.as_str() {
        "long" => "i64".into(),
        "ulong" => "u64".into(),
        "int" => "i32".into(),
        "uint" => "u32".into(),
        "float" => "f32".into(),
        "nint" => "isize".into(),
        "byte*" => "*u8".into(),
        "byte**" => "**u8".into(),
        "float*" => "*f32".into(),
        "int*" => "*i32".into(),
        "uint*" => "*u32".into(),
        "nint*" => "*isize".into(),
        "UitkEventData*" => "*UitkEventData".into(),
        "void*" => "*void".into(),
        "void" => "void".into(),
        other => panic!("unmapped C# ABI type: {other:?}"),
    }
}

/// Collects `pub type FooFn = unsafe extern "C" fn(...) -> ...;` aliases from `src/interop.rs`.
fn rust_fn_aliases(src: &str) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    let mut pos = 0;
    while let Some(rel) = src[pos..].find("pub type ") {
        let start = pos + rel;
        let semi = src[start..].find(';').unwrap() + start;
        let decl = &src[start + "pub type ".len()..semi];
        if let Some((name, rhs)) = decl.split_once('=')
            && rhs.contains("extern \"C\" fn")
        {
            map.insert(name.trim().to_owned(), parse_rust_fn_sig(rhs));
        }
        pos = semi + 1;
    }
    map
}

/// Parses `unsafe extern "C" fn(a: T1, b: T2) -> R` into `[T1, T2, R]` (last element is return type, matching C#
/// `delegate*<T1, T2, R>`).
fn parse_rust_fn_sig(sig: &str) -> Vec<String> {
    let fn_pos = sig.find("fn(").unwrap_or_else(|| panic!("expected fn(...) in {sig:?}"));
    let after = &sig[fn_pos + 3..];
    let close = after.find(')').unwrap();
    let params_str = &after[..close];
    let rest = after[close + 1..].trim();
    let ret_str = rest.strip_prefix("->").map_or("()", |s| s.trim().trim_end_matches(',').trim());

    let mut out = Vec::new();
    for p in params_str.split(',') {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        let ty = p.split_once(':').map_or(p, |(_, t)| t).trim();
        out.push(normalize_rust_ty(ty));
    }
    out.push(normalize_rust_ty(ret_str));
    out
}

/// Parses `struct <name>` from Rust `src/interop.rs` into `(PascalCaseName, sig_types)`.
fn rust_members(src: &str, name: &str, aliases: &HashMap<String, Vec<String>>) -> Vec<(String, Vec<String>)> {
    let start = src.find(&format!("pub struct {name}")).unwrap_or_else(|| panic!("struct {name} not found"));
    let body = &src[start..];
    let body = &body[body.find('{').unwrap() + 1..];
    // Strip `//` comments and collect up to matching `}`.
    let mut clean = String::new();
    for line in body.lines() {
        let no_comment = line.split("//").next().unwrap_or("");
        if no_comment.trim().starts_with('}') {
            break;
        }
        clean.push_str(no_comment);
        clean.push(' ');
    }
    // Split top-level `pub field: Type,` entries.
    let mut out = Vec::new();
    let mut cur = clean.as_str().trim();
    while !cur.is_empty() {
        let rest = cur.strip_prefix("pub ").unwrap_or_else(|| panic!("expected pub field at {cur:?}"));
        let (field_name, after_colon) = rest.split_once(':').unwrap();
        // Find comma at paren/angle depth 0.
        let mut depth = 0i32;
        let mut end = after_colon.len();
        let bytes = after_colon.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'(' | b'<' => depth += 1,
                b')' | b'>' => depth -= 1,
                b'-' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                    i += 1; // skip `->`
                }
                b',' if depth == 0 => {
                    end = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        let ty_str = after_colon[..end].trim();
        let pascal: String = field_name.trim().split('_').map(|w| w[..1].to_uppercase() + &w[1..]).collect();
        let sig = if let Some(inner) = ty_str.strip_circumfix("Option<", '>') {
            let inner = inner.trim();
            if let Some(a) = aliases.get(inner) { a.clone() } else { parse_rust_fn_sig(inner) }
        } else {
            vec![normalize_rust_ty(ty_str)]
        };
        out.push((pascal, sig));
        cur = if end < after_colon.len() { after_colon[end + 1..].trim() } else { "" };
    }
    out
}

/// Parses `struct <name>` from C# `NativeApi.cs` into `(Name, sig_types)`.
fn cs_members(src: &str, name: &str) -> Vec<(String, Vec<String>)> {
    let start = src.find(&format!("struct {name}")).unwrap_or_else(|| panic!("struct {name} not found"));
    let body = &src[start..];
    let body = &body[body.find('{').unwrap() + 1..];
    let mut out = Vec::new();
    for line in body.lines() {
        let t = line.split("//").next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('}') {
            break;
        }
        if let Some(rest) = t.strip_prefix("public ") {
            let rest = rest.trim_end_matches(';').trim();
            let (ty_part, field_name) = rest.rsplit_once(' ').unwrap();
            let sig = if let Some(lt) = ty_part.find('<') {
                let gt = ty_part.rfind('>').unwrap();
                ty_part[lt + 1..gt].split(',').map(|p| normalize_cs_ty(p.trim())).collect()
            } else {
                vec![normalize_cs_ty(ty_part.trim())]
            };
            out.push((field_name.to_owned(), sig));
        }
    }
    out
}

#[test]
fn member_order_and_signatures_match_managed_mirror() {
    let rust = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/interop.rs")).unwrap();
    let cs_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/ZEngine/Interop/NativeApi.cs");
    let Ok(cs) = std::fs::read_to_string(&cs_path) else {
        eprintln!("skipped: {} not found", cs_path.display());
        return;
    };
    let aliases = rust_fn_aliases(&rust);
    for name in ["NativeApi", "ManagedApi"] {
        let r = rust_members(&rust, name, &aliases);
        let c = cs_members(&cs, name);
        assert_eq!(r.len(), c.len(), "{name}: member count mismatch (Rust {}, C# {})", r.len(), c.len());
        for (idx, ((rn, rs), (cn, cs_sig))) in r.iter().zip(c.iter()).enumerate() {
            assert_eq!(rn, cn, "{name}[{idx}]: field name mismatch (Rust {rn} vs C# {cn})");
            assert_eq!(rs, cs_sig, "{name}.{rn}: ABI signature mismatch (Rust {rs:?} vs C# {cs_sig:?})");
        }
    }
    let n = rust_members(&rust, "NativeApi", &aliases).len();
    assert_eq!(size_of::<NativeApi>(), n * size_of::<usize>());
    let m = rust_members(&rust, "ManagedApi", &aliases).len();
    assert_eq!(size_of::<ManagedApi>(), m * size_of::<usize>());
}

#[test]
fn tables_start_empty_with_their_size() {
    let n = NativeApi::new();
    assert_eq!(n.size as usize, size_of::<NativeApi>());
    assert!(n.log.is_none() && n.compute_call.is_none());
    let m = ManagedApi::default();
    assert_eq!(m.size as usize, size_of::<ManagedApi>());
    assert!(m.create_script.is_none() && m.editor_tick.is_none());
}
