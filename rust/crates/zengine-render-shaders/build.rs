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

fn fnv1a_source_hash(source: &str) -> u64 {
    let mut h = 1469598103934665603u64;
    for c in source.bytes() {
        h = (h ^ c as u64).wrapping_mul(1099511628211);
    }
    (h ^ 0xFF).wrapping_mul(1099511628211)
}

const FSR3_NAMES: [&str; 11] = [
    "clear_depth",
    "ffx_fsr3upscaler_prepare_inputs_pass",
    "ffx_fsr3upscaler_luma_pyramid_pass",
    "ffx_fsr3upscaler_shading_change_pyramid_pass",
    "reduce",
    "ffx_fsr3upscaler_shading_change_pass",
    "ffx_fsr3upscaler_autogen_reactive_pass",
    "ffx_fsr3upscaler_prepare_reactivity_pass",
    "ffx_fsr3upscaler_luma_instability_pass",
    "ffx_fsr3upscaler_accumulate_pass",
    "ffx_fsr3upscaler_rcas_pass",
];

const FSR3_DEFINES: &str = "#define FFX_GPU 1\n#define FFX_HLSL 1\n#define FFX_HALF 0\n\
    #define FFX_FSR3UPSCALER_OPTION_HDR_COLOR_INPUT 1\n\
    #define FFX_FSR3UPSCALER_OPTION_INVERTED_DEPTH 1\n\
    #define FFX_FSR3UPSCALER_OPTION_LOW_RESOLUTION_MOTION_VECTORS 1\n\
    #define FFX_FSR3UPSCALER_OPTION_APPLY_SHARPENING 1\n\
    #define FFX_SPD_NO_WAVE_OPERATIONS 1\n";

fn main() {
    let dir = Path::new("shaders/fsr3");
    // Watch explicit shader/header files instead of the directory so unrelated mtime bumps do not rerun build.rs.
    let mut fsr3_files: Vec<_> = fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect();
    fsr3_files.sort();
    for p in &fsr3_files {
        if p.is_file() {
            println!("cargo:rerun-if-changed={}", p.display());
        }
    }
    for file in [
        "shaders/zengine.hlsl",
        "shaders/builtin.hlsl",
        "shaders/occlusion_test.hlsl",
        "shaders/hi_z.hlsl",
        "shaders/instance_lod.hlsl",
        "shaders/instance_cull.hlsl",
        "shaders/occlusion_items.hlsl",
        "shaders/occlusion_instances.hlsl",
        "shaders/morph.hlsl",
        "shaders/radiance_cascades.hlsl",
        "shaders/radiance_cascades_2d.hlsl",
        "shaders/ddgi.hlsl",
        "shaders/deferred_lighting.hlsl",
        "shaders/gpu_particles.hlsl",
        "shaders/volumetric.hlsl",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }

    let target = std::env::var_os("OUT_DIR").unwrap();
    let out_dir = Path::new(&target);
    let mut fsr3_hashes = [0u64; 11];
    for (idx, name) in FSR3_NAMES.iter().enumerate() {
        let file = format!("{name}.hlsl");
        let mut source = String::from(FSR3_DEFINES);
        expand(dir, &file, &mut source);
        fsr3_hashes[idx] = fnv1a_source_hash(&source);
        fs::write(out_dir.join(&file), source).unwrap();
    }
    for file in fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("hlsl") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        let stem = name.trim_suffix(".hlsl");
        if FSR3_NAMES.contains(&stem) {
            continue;
        }
        let mut source = String::from(FSR3_DEFINES);
        expand(dir, name, &mut source);
        fs::write(out_dir.join(name), source).unwrap();
    }

    let read = |p: &str| fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let builtin_hash = fnv1a_source_hash(&format!("{}{}", read("shaders/zengine.hlsl"), read("shaders/builtin.hlsl")));
    let test = read("shaders/occlusion_test.hlsl");
    let culling_hi_z_hash = fnv1a_source_hash(&read("shaders/hi_z.hlsl"));
    let lod = read("shaders/instance_lod.hlsl");
    let culling_instance_hash = fnv1a_source_hash(&format!("{lod}\n{}", read("shaders/instance_cull.hlsl")));
    let culling_items_hash = fnv1a_source_hash(&format!("{test}\n{}", read("shaders/occlusion_items.hlsl")));
    let culling_instances_hash =
        fnv1a_source_hash(&format!("{test}\n#define HI_Z_BATCH\n{lod}\n{}", read("shaders/occlusion_instances.hlsl")));
    let morph_hash = fnv1a_source_hash(&read("shaders/morph.hlsl"));
    let rc_src = format!(
        "#define CASCADES 5\n#define NX 32\n#define NY 16\n#define NZ 32\n#define PROBES 16384\n#define BOXES 8\n{}",
        read("shaders/radiance_cascades.hlsl")
    );
    let radiance_cascades_hash = fnv1a_source_hash(&rc_src);
    let radiance_cascades_2d_hash = fnv1a_source_hash(&read("shaders/radiance_cascades_2d.hlsl"));
    let ddgi_src = format!(
        "#define CASCADES 5\n#define NX 32\n#define NY 16\n#define NZ 32\n#define PROBES 16384\n#define BOXES 8\n{}",
        read("shaders/ddgi.hlsl")
    );
    let ddgi_hash = fnv1a_source_hash(&ddgi_src);
    let deferred_src = format!("{}\n{}", read("shaders/zengine.hlsl"), read("shaders/deferred_lighting.hlsl"));
    let deferred_lighting_hash = fnv1a_source_hash(&deferred_src);
    let gpu_particles_hash = fnv1a_source_hash(&read("shaders/gpu_particles.hlsl"));
    let volumetric_src = format!("{}\n{}", read("shaders/zengine.hlsl"), read("shaders/volumetric.hlsl"));
    let volumetric_hash = fnv1a_source_hash(&volumetric_src);

    let hashes_rs = format!(
        "pub const BUILTIN_HASH: u64 = 0x{builtin_hash:016x};\n\
         pub const FSR3_HASHES: [u64; 11] = [\n{}\n];\n\
         pub const CULLING_HI_Z_HASH: u64 = 0x{culling_hi_z_hash:016x};\n\
         pub const CULLING_INSTANCE_HASH: u64 = 0x{culling_instance_hash:016x};\n\
         pub const CULLING_ITEMS_HASH: u64 = 0x{culling_items_hash:016x};\n\
         pub const CULLING_INSTANCES_HASH: u64 = 0x{culling_instances_hash:016x};\n\
         pub const MORPH_HASH: u64 = 0x{morph_hash:016x};\n\
         pub const RADIANCE_CASCADES_HASH: u64 = 0x{radiance_cascades_hash:016x};\n\
         pub const RADIANCE_CASCADES_2D_HASH: u64 = 0x{radiance_cascades_2d_hash:016x};\n\
         pub const DDGI_HASH: u64 = 0x{ddgi_hash:016x};\n\
         pub const DEFERRED_LIGHTING_HASH: u64 = 0x{deferred_lighting_hash:016x};\n\
         pub const GPU_PARTICLES_HASH: u64 = 0x{gpu_particles_hash:016x};\n\
         pub const VOLUMETRIC_HASH: u64 = 0x{volumetric_hash:016x};\n",
        fsr3_hashes.iter().map(|h| format!("    0x{h:016x},")).collect::<Vec<_>>().join("\n")
    );
    fs::write(out_dir.join("shader_hashes.rs"), hashes_rs).unwrap();
}
