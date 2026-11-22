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

const GCC_FLAGS: &[&str] = &[
    "-Wno-unused-variable",
    "-Wno-unused-but-set-variable",
    "-Wno-unused-function",
    "-Wno-unused-parameter",
    "-Wno-unused-value",
    "-Wno-sign-compare",
    "-Wno-type-limits",
    "-Wno-misleading-indentation",
    "-Wno-array-bounds",
    "-Wno-stringop-overflow",
    "-Wno-class-memaccess",
    "-Wno-deprecated-declarations",
    "-fno-strict-aliasing",
];

fn main() {
    let encoder = std::env::var_os("CARGO_FEATURE_ENCODER").is_some();
    let mut build = cc::Build::new();
    build.cpp(true).std("c++17").warnings(false).opt_level(3);
    if build.get_compiler().is_like_msvc() {
        build.flag("/EHsc").flag("/bigobj");
    } else {
        for f in GCC_FLAGS {
            build.flag_if_supported(f);
        }
    }
    for d in OFF {
        build.define(d, "0");
    }
    build.file("cpp/zengine_basisu.cpp");
    build.file("basis_universal/transcoder/basisu_transcoder.cpp");
    if encoder {
        build.define("ZENGINE_BASISU_ENCODER", None);
        build.file("basis_universal/encoder/3rdparty/android_astc_decomp.cpp");
        let mut sources: Vec<_> = std::fs::read_dir("basis_universal/encoder")
            .expect("basis_universal/encoder")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "cpp"))
            .collect();
        sources.sort();
        build.files(sources);
    }
    build.compile("zengine_basisu");
    println!("cargo::rerun-if-changed=cpp");
    println!("cargo::rerun-if-changed={}", Path::new("basis_universal").display());
}
