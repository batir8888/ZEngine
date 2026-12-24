//! Compiles the vendored Basis Universal sources (`basis_universal/`, Apache-2.0) and the C shim in `cpp/`.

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
    for d in OFF {
        build.define(d, "0");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("emscripten") {
        build.flag("-msimd128");
        // WebAssembly natively supports unaligned loads/stores; basisu's default disables them for legacy asm.js.
        build.define("BASISD_USE_UNALIGNED_WORD_READS", "1");
    }
    build.file("cpp/zengine_basisu.cpp");
    build.file("basis_universal/transcoder/basisu_transcoder.cpp");
    build.compile("zengine_basisu");
    // Emit explicit file paths instead of directories so unrelated directory mtime bumps do not rebuild C++ at -O3.
    emit_rerun_files(Path::new("cpp"));
    emit_rerun_files(Path::new("basis_universal/transcoder"));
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
