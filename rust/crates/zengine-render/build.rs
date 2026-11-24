//! Flatten AMD's shader headers for the same in-memory DXC and shipped-cache paths as the other built-ins.
use std::fs;
use std::path::Path;

fn expand(dir: &Path, name: &str, out: &mut String) {
    let source = fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    for line in source.lines() {
        if let Some(path) = line.trim_start().strip_prefix("#include \"").and_then(|s| s.split('"').next()) {
            let file = path.rsplit('/').next().unwrap();
            // These includes are inside the SDK's CPU-only and GLSL-only preprocessor branches.
            if !matches!(file, "ffx_core_cpu.h" | "ffx_core_glsl.h") {
                expand(dir, file, out);
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
}

fn main() {
    let dir = Path::new("shaders/fsr3");
    println!("cargo:rerun-if-changed={}", dir.display());
    let target = std::env::var_os("OUT_DIR").unwrap();
    for file in fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("hlsl") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        let mut source = String::from(
            "#define FFX_GPU 1\n#define FFX_HLSL 1\n#define FFX_HALF 0\n#define FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT 1\n#define FFX_FSR3UPSCALER_OPTION_LOW_RESOLUTION_MOTION_VECTORS 1\n#define FFX_FSR3UPSCALER_OPTION_APPLY_SHARPENING 1\n#define FFX_SPD_NO_WAVE_OPERATIONS 1\n",
        );
        expand(dir, name, &mut source);
        fs::write(Path::new(&target).join(name), source).unwrap();
    }
}
