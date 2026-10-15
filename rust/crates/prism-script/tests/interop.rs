//! The Rust interop tables list the same members in the same order as the managed mirror
//! (managed/PrismEngine/Interop/NativeApi.cs). Sizes and offsets are checked at compile time in src/interop.rs.

use std::path::Path;

use prism_script::{ManagedApi, NativeApi};

/// Member names of `struct <name>` in a Rust or C# source, in order.
fn members(src: &str, name: &str, csharp: bool) -> Vec<String> {
    let start = src.find(&format!("struct {name}")).unwrap_or_else(|| panic!("struct {name} not found"));
    let body = &src[start..];
    let body = &body[body.find('{').unwrap() + 1..];
    let mut out = Vec::new();
    let mut depth = 0i32;
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        if depth == 0 && t.starts_with('}') {
            break;
        }
        if depth == 0 && t.starts_with("pub") {
            let name = if csharp {
                // "public delegate* unmanaged[Cdecl]<...> Name;" / "public ulong Size;"
                t.trim_end_matches(';').rsplit(' ').next().unwrap().to_owned()
            } else {
                // "pub name: Option<...>": snake_case -> PascalCase
                let field = t["pub ".len()..].split(':').next().unwrap();
                field.split('_').map(|w| w[..1].to_uppercase() + &w[1..]).collect()
            };
            out.push(name);
        }
        depth += t.matches(['<', '(']).count() as i32 - t.matches(['>', ')']).count() as i32;
        depth += t.matches("->").count() as i32; // "->" is not a closing bracket
    }
    out
}

#[test]
fn member_order_matches_managed_mirror() {
    let rust = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/interop.rs")).unwrap();
    let cs_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../managed/PrismEngine/Interop/NativeApi.cs");
    let Ok(cs) = std::fs::read_to_string(&cs_path) else {
        eprintln!("skipped: {} not found", cs_path.display());
        return;
    };
    for name in ["NativeApi", "ManagedApi"] {
        let r = members(&rust, name, false);
        let c = members(&cs, name, true);
        assert_eq!(r, c, "{name}");
    }
    let n = members(&rust, "NativeApi", false).len();
    assert_eq!(size_of::<NativeApi>(), n * size_of::<usize>());
    let m = members(&rust, "ManagedApi", false).len();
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
