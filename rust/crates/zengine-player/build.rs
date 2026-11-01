//! Link options of the web player (wasm32-unknown-emscripten): WebGL 2 through EGL for wgpu's GL backend, a growing
//! heap, a stack for the engine's deep frames, and the runtime functions the page's loader uses to unpack the game
//! into the virtual file system (`FS`) before `main` runs.
//!
//! glow (wgpu's GL layer) links wasm-bindgen on every wasm32 target, but on Emscripten it calls the GL functions
//! directly and never reaches wasm-bindgen's intrinsics: those stay undefined (a warning at link time; a call would
//! abort with the symbol's name).
//!
//! The link does not run Binaryen's wasm-opt (`-O0`, and `WASM_BIGINT` so no i64 legalization pass is needed): the
//! code is already optimized by rustc, and Emscripten 3.1.56's wasm-opt rejects the target features newer LLVM
//! records (`--enable-bulk-memory-opt`).
//!
//! `eglGetProcAddress` is wrapped: zengine-render's `egl_web` gives glow the GL sync functions with the signature
//! it calls them with.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("emscripten") {
        return;
    }
    for arg in [
        "-sUSE_WEBGL2=1",
        "-sMIN_WEBGL_VERSION=2",
        "-sMAX_WEBGL_VERSION=2",
        "-sFULL_ES3=1",
        "-lEGL",
        "-lGL",
        "-sALLOW_MEMORY_GROWTH=1",
        "-sINITIAL_MEMORY=268435456",
        "-sSTACK_SIZE=8388608",
        "-sENVIRONMENT=web",
        "-sFORCE_FILESYSTEM=1",
        "-sERROR_ON_UNDEFINED_SYMBOLS=0",
        "-sWASM_BIGINT=1",
        "-O0",
        "-sEXPORTED_RUNTIME_METHODS=FS,addRunDependency,removeRunDependency",
        "-Wl,--wrap=eglGetProcAddress",
    ] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
