"""Generates rust/crates/zengine-render/src/webgpu/ffi.rs from Emdawnwebgpu's webgpu.h.

The web player's WebGPU backend (zengine-render/src/webgpu.rs) calls webgpu.h as Emscripten's `emdawnwebgpu` port
implements it. The header is regular (it is generated from Dawn's webgpu.json), so a line parser covers it: opaque
handles, enums, flags, callbacks, structs and functions. Every struct's layout is checked against the port's own
32-bit struct info (library_webgpu_generated_struct_info.js) by compile-time asserts in the output.

Usage (after the port was fetched once, e.g. by `scripts\\players.ps1 -Rid web`):
    python tools/webgpu/gen_ffi.py [path/to/emdawnwebgpu_pkg]
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DEFAULT_PKG = os.path.join(ROOT, "rust", ".emsdk", "upstream", "emscripten", "cache", "ports", "emdawnwebgpu",
                           "emdawnwebgpu_pkg")
OUT = os.path.join(ROOT, "rust", "crates", "zengine-render", "src", "webgpu", "ffi.rs")

PRIMITIVES = {
    "uint8_t": "u8", "uint16_t": "u16", "uint32_t": "u32", "uint64_t": "u64", "int8_t": "i8", "int16_t": "i16",
    "int32_t": "i32", "int64_t": "i64", "size_t": "usize", "float": "f32", "double": "f64", "int": "i32",
    "char": "c_char", "void": "c_void",
}
KEYWORDS = {"type", "ref", "use", "mod", "match", "loop", "in", "fn", "impl", "self", "move", "box"}


def rust_type(c, handles):
    """The Rust type of a C type expression such as `WGPU_NULLABLE struct WGPUChainedStruct const * const *`."""
    c = c.replace("WGPU_NULLABLE", "").replace("struct ", "").strip()
    stars = []
    # Walk the pointer levels from the outside in: `T const * *` is `*mut *const T`.
    while c.endswith("*"):
        c = c[:-1].rstrip()
        const = False
        if c.endswith("const") and not c.endswith("_const"):
            # `T const *`: the pointee is const.
            const = True
            c = c[: -len("const")].rstrip()
        stars.append(const)
    c = c.replace("const ", "").strip()
    if c.endswith(" const"):
        c = c[: -len(" const")]
    base = PRIMITIVES.get(c, c)
    if base == "c_void" and not stars:
        return "()"
    for const in stars:
        base = f"*{'const' if const else 'mut'} {base}"
    return base


def field_name(n):
    return f"r#{n}" if n in KEYWORDS else n


def parse_params(s, handles):
    s = s.strip()
    if s in ("", "void"):
        return []
    out = []
    for p in s.split(","):
        p = p.strip()
        m = re.match(r"(.*?)([A-Za-z_][A-Za-z0-9_]*)$", p)
        ty, name = m.group(1).strip(), m.group(2)
        out.append((field_name(name), rust_type(ty, handles)))
    return out


def main():
    pkg = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_PKG
    header = open(os.path.join(pkg, "webgpu", "include", "webgpu", "webgpu.h"), encoding="utf-8").read()
    info_js = open(os.path.join(pkg, "webgpu", "src", "library_webgpu_generated_struct_info.js"), encoding="utf-8").read()
    info32 = json.loads(info_js.split("const structInfo32 = (", 1)[1].split(");", 1)[0])["structs"]
    version = open(os.path.join(pkg, "VERSION.txt"), encoding="utf-8").read().split(" at ")[0].strip()

    lines = header.splitlines()
    handles, enums, flags, callbacks, structs, functions, aliases = [], [], [], [], [], [], []
    i = 0
    while i < len(lines):
        line = lines[i].strip()
        m = re.match(r"typedef struct (WGPU\w+)Impl\* (WGPU\w+) WGPU_OBJECT_ATTRIBUTE;", line)
        if m:
            handles.append(m.group(2))
            i += 1
            continue
        m = re.match(r"typedef (u?int\d+_t) (WGPU\w+);", line)
        if m:
            aliases.append((m.group(2), PRIMITIVES[m.group(1)]))
            i += 1
            continue
        m = re.match(r"typedef WGPUFlags (WGPU\w+);", line)
        if m:
            name, values = m.group(1), []
            i += 1
            while i < len(lines) and lines[i].startswith("static const"):
                v = re.match(r"static const \w+ (\w+) = (0x[0-9A-Fa-f]+);", lines[i].strip())
                values.append((v.group(1), v.group(2)))
                i += 1
            flags.append((name, values))
            continue
        m = re.match(r"typedef enum (WGPU\w+) \{", line)
        if m:
            name, values = m.group(1), []
            i += 1
            while not lines[i].strip().startswith("}"):
                v = re.match(r"(\w+) = (0x[0-9A-Fa-f]+),", lines[i].strip())
                if v:
                    values.append((v.group(1), v.group(2)))
                i += 1
            enums.append((name, values))
            i += 1
            continue
        m = re.match(r"typedef void \(\*(WGPU\w+)\)\((.*)\) WGPU_FUNCTION_ATTRIBUTE;", line)
        if m and not m.group(1).startswith("WGPUProc"):
            callbacks.append((m.group(1), parse_params(m.group(2), handles)))
            i += 1
            continue
        m = re.match(r"typedef struct (WGPU\w+) \{$", line)
        if m:
            name, fields = m.group(1), []
            i += 1
            while not lines[i].strip().startswith("}"):
                f = lines[i].strip()
                if f and not f.startswith("//"):
                    fm = re.match(r"(.*?)([A-Za-z_][A-Za-z0-9_]*);$", f)
                    fields.append((field_name(fm.group(2)), rust_type(fm.group(1).strip(), handles)))
                i += 1
            structs.append((name, fields))
            i += 1
            continue
        m = re.match(r"WGPU_EXPORT (.+?) (\w+)\((.*)\)( WGPU_FUNCTION_ATTRIBUTE)?;", line)
        if m:
            ret = rust_type(m.group(1), handles)
            functions.append((m.group(2), parse_params(m.group(3), handles), ret))
            i += 1
            continue
        i += 1

    o = []
    w = o.append
    w(f"//! webgpu.h of Emdawnwebgpu ({version}), as Emscripten's `emdawnwebgpu` port implements it for the web player.")
    w("//! Generated by `tools/webgpu/gen_ffi.py`: do not edit. Struct layouts are checked against the port's 32-bit")
    w("//! struct info at compile time.")
    w("")
    w("#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]")
    w("")
    w("use std::ffi::{c_char, c_void};")
    w("")
    w("pub type WGPUFlags = u64;")
    w("pub type WGPUProc = Option<unsafe extern \"C\" fn()>;")
    for name, ty in aliases:
        if name != "WGPUFlags":
            w(f"pub type {name} = {ty};")
    w("")
    for h in handles:
        w(f"#[repr(C)]\npub struct {h}Impl {{\n    _opaque: [u8; 0],\n}}\npub type {h} = *mut {h}Impl;")
    w("")
    for name, values in enums:
        w(f"pub type {name} = u32;")
        for v, x in values:
            w(f"pub const {v}: {name} = {x};")
        w("")
    for name, values in flags:
        w(f"pub type {name} = WGPUFlags;")
        for v, x in values:
            w(f"pub const {v}: {name} = {x};")
        w("")
    for name, params in callbacks:
        args = ", ".join(f"{n}: {t}" for n, t in params)
        w(f"pub type {name} = Option<unsafe extern \"C\" fn({args})>;")
    w("")
    for name, fields in structs:
        w("#[repr(C)]\n#[derive(Clone, Copy)]")
        w(f"pub struct {name} {{")
        for n, t in fields:
            w(f"    pub {n}: {t},")
        w("}")
        w("")
    w("unsafe extern \"C\" {")
    for name, params, ret in functions:
        args = ", ".join(f"{n}: {t}" for n, t in params)
        r = "" if ret == "()" else f" -> {ret}"
        w(f"    pub fn {name}({args}){r};")
    w("}")
    w("")
    w("/// The layouts Emdawnwebgpu's JavaScript reads and writes (wasm32).")
    w("#[cfg(target_pointer_width = \"32\")]")
    w("const _: () = {")
    w("    use std::mem::{offset_of, size_of};")
    checked = 0
    for name, fields in structs:
        si = info32.get(name)
        if si is None:
            continue
        w(f"    assert!(size_of::<{name}>() == {si['__size__']});")
        for n, _ in fields:
            key = n[2:] if n.startswith("r#") else n
            if key in si:
                w(f"    assert!(offset_of!({name}, {n}) == {si[key]});")
        checked += 1
    w("};")
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(o) + "\n")
    # In the repository's style, so that a regenerated file differs only where the header does.
    subprocess.run(["rustfmt", "--edition", "2024", "--config-path", os.path.join(ROOT, "rust", "rustfmt.toml"), OUT],
                   check=True)
    print(f"{OUT}: {len(handles)} handles, {len(enums)} enums, {len(flags)} flags, {len(callbacks)} callbacks, "
          f"{len(structs)} structs ({checked} checked), {len(functions)} functions")


if __name__ == "__main__":
    main()
