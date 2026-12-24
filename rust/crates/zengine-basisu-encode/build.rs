//! Compiles the vendored Basis Universal encoder (`../zengine-basisu/basis_universal/encoder/`, Apache-2.0) and its
//! C shim (`cpp/zengine_basisu_encode.cpp`). Kept in a separate crate from `zengine-basisu` so players never pull
//! the encoder and `-p` vs `--workspace` builds share identical `zengine-basisu` and `zengine-assets` artifacts.

use std::path::Path;

/// Transcoder targets nothing in ZEngine asks for, and the zstd supercompression only UASTC files use.
const OFF: &[&str] = &[
    "BASISD_SUPPORT_PVRTC1",
    "BASISD_SUPPORT_PVRTC2",
    "BASISD_SUPPORT_ATC",
    "BASISD_SUPPORT_FXT1",
    "BASISD_SUPPORT_KTX2_ZSTD",
];

const CLANG_FLAGS: &[&str] = &[
    "-Wno-unused-variable",
    "-Wno-unused-but-set-variable",
    "-Wno-unused-function",
    "-Wno-unused-parameter",
    "-Wno-unused-value",
    "-Wno-sign-compare",
    "-Wno-type-limits",
    "-Wno-misleading-indentation",
    "-Wno-array-bounds",
    "-Wno-deprecated-declarations",
    "-Wno-unknown-warning-option",
    "-fno-strict-aliasing",
];

const GCC_ONLY_FLAGS: &[&str] = &["-Wno-stringop-overflow", "-Wno-class-memaccess"];

fn main() {
    let encoder_dir = Path::new("../zengine-basisu/basis_universal/encoder");
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17").warnings(false).opt_level(3).define("NDEBUG", None);
    let compiler = build.get_compiler();
    if compiler.is_like_msvc() {
        build.flag("/EHsc").flag("/bigobj");
    } else {
        for f in CLANG_FLAGS {
            build.flag(f);
        }
        if compiler.is_like_gnu() && !compiler.is_like_clang() {
            for f in GCC_ONLY_FLAGS {
                build.flag(f);
            }
        }
    }
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        build.define("BASISU_SUPPORT_SSE", "1");
        if !compiler.is_like_msvc() {
            build.flag("-msse4.1");
        }
    }
    for d in OFF {
        build.define(d, "0");
    }
    build.file("cpp/zengine_basisu_encode.cpp");
    build.file(encoder_dir.join("3rdparty/android_astc_decomp.cpp"));
    let mut sources: Vec<_> = std::fs::read_dir(encoder_dir)
        .expect("basis_universal/encoder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "cpp"))
        .collect();
    sources.sort();
    build.files(sources);
    build.compile("zengine_basisu_encode");
    // Emit explicit source/header paths instead of directories so directory mtime changes do not trigger C++ rebuilds.
    emit_rerun_files(Path::new("cpp"));
    emit_rerun_files(encoder_dir);
    emit_rerun_files(Path::new("../zengine-basisu/basis_universal/transcoder"));
}

fn emit_rerun_files(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            emit_rerun_files(&p);
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "cpp" | "c" | "h" | "hpp" | "inc"))
        {
            println!("cargo::rerun-if-changed={}", p.display());
        }
    }
}
