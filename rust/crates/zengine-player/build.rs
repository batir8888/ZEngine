//! The version resource and build id of the player (no FileDescription: games are copies of it under their own
//! names), and the link options of the web player (wasm32-unknown-emscripten): WebGPU through Emscripten's `emdawnwebgpu` port (webgpu.h
//! for the engine's own backend; the port is fetched into Emscripten's cache by the first link), WebGL 2 through
//! Emscripten's GL library for the own WebGL 2 backend (the fallback), a growing heap, a stack for the engine's deep
//! frames, and the runtime functions the page's loader uses to unpack the game into the virtual file system (`FS`)
//! before `main` runs.
//!
//! glow (the WebGL 2 backend's GL layer) links wasm-bindgen on every wasm32 target, but on Emscripten it calls the GL
//! functions directly and never reaches wasm-bindgen's intrinsics: those stay undefined (a warning at link time; a call
//! would abort with the symbol's name).
//!
//! The link runs Binaryen's wasm-opt (`-O2`: 18% smaller than rustc's code alone) and passes 64-bit integers to
//! JavaScript as BigInt (`WASM_BIGINT`).
//!
//! The heap stays a plain `ArrayBuffer` (`GROWABLE_ARRAYBUFFERS=0`): with a resizable one (Emscripten 6 picks it when
//! the browser has it) `TextDecoder.decode` throws on views of the heap, and Emscripten's own `UTF8ToString` uses it.
//!
//! Wasm exceptions are the standardized ones (`try_table`/`exnref`), as in .NET 11's Mono for browser-wasm (the
//! player with .NET links the same engine into Mono's module, and a module may not mix the two): rustc and its
//! prebuilt std and compiler_builtins emit the legacy instructions, and Binaryen translates them after the link
//! (`--translate-to-exnref`).

#[path = "../../build-support/exe_info.rs"]
mod exe_info;

fn main() {
    exe_info::embed(exe_info::Exe { icon: None, description: "", file_name: "zengine-player.exe" });
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("emscripten") {
        return;
    }
    let has_atomics =
        std::env::var("CARGO_CFG_TARGET_FEATURE").map(|f| f.split(',').any(|t| t == "atomics")).unwrap_or(false);
    let environment = if has_atomics { "-sENVIRONMENT=web,worker" } else { "-sENVIRONMENT=web" };
    for arg in [
        "-sUSE_WEBGL2=1",
        "-sMIN_WEBGL_VERSION=2",
        "-sMAX_WEBGL_VERSION=2",
        "-sFULL_ES3=1",
        "-lGL",
        "--use-port=emdawnwebgpu",
        "-sALLOW_MEMORY_GROWTH=1",
        "-sGROWABLE_ARRAYBUFFERS=0",
        "-sMALLOC=mimalloc",
        "-sWASM_LEGACY_EXCEPTIONS=0",
        "-sBINARYEN_EXTRA_PASSES=--translate-to-exnref",
        "-sINITIAL_MEMORY=268435456",
        "-sSTACK_SIZE=8388608",
        environment,
        "-sFORCE_FILESYSTEM=1",
        "-sERROR_ON_UNDEFINED_SYMBOLS=0",
        "-sWASM_BIGINT=1",
        "-msimd128",
        "-O2",
        "-sEXPORTED_RUNTIME_METHODS=FS,addRunDependency,removeRunDependency",
    ] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
}
