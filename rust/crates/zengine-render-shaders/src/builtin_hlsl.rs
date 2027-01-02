//! Built-in HLSL shader sources bundled with `zengine-render-shaders`.

pub const DDGI: &str = include_str!("../shaders/ddgi.hlsl");
pub const DEFERRED_LIGHTING: &str = include_str!("../shaders/deferred_lighting.hlsl");
pub const GPU_PARTICLES: &str = include_str!("../shaders/gpu_particles.hlsl");
pub const HI_Z: &str = include_str!("../shaders/hi_z.hlsl");
pub const INSTANCE_CULL: &str = include_str!("../shaders/instance_cull.hlsl");
pub const INSTANCE_LOD: &str = include_str!("../shaders/instance_lod.hlsl");
pub const MESHLET_GRAPH: &str = include_str!("../shaders/meshlet_graph.hlsl");
pub const MESHLET_GRAPH_COMBINED: &str = concat!(
    include_str!("../shaders/instance_lod.hlsl"),
    "\n",
    include_str!("../shaders/occlusion_test.hlsl"),
    "\n",
    include_str!("../shaders/meshlet_graph.hlsl")
);
pub const MESHLETS: &str = include_str!("../shaders/meshlets.hlsl");
pub const MORPH: &str = include_str!("../shaders/morph.hlsl");
pub const MSAA: &str = include_str!("../shaders/msaa.hlsl");
pub const OCCLUSION_INSTANCES: &str = include_str!("../shaders/occlusion_instances.hlsl");
pub const OCCLUSION_ITEMS: &str = include_str!("../shaders/occlusion_items.hlsl");
pub const OCCLUSION_TEST: &str = include_str!("../shaders/occlusion_test.hlsl");
pub const RADIANCE_CASCADES: &str = include_str!("../shaders/radiance_cascades.hlsl");
pub const RADIANCE_CASCADES_2D: &str = include_str!("../shaders/radiance_cascades_2d.hlsl");
pub const RESTIR_GI: &str = include_str!("../shaders/restir_gi.hlsl");
pub const RT_REFLECTIONS: &str = include_str!("../shaders/rt_reflections.hlsl");
pub const VOLUMETRIC: &str = include_str!("../shaders/volumetric.hlsl");

#[cfg(not(target_os = "emscripten"))]
macro_rules! fsr3_shader {
    ($name:literal) => {
        include_str!(concat!(env!("OUT_DIR"), "/", $name, ".hlsl"))
    };
}

#[cfg(not(target_os = "emscripten"))]
pub const FSR3_KERNELS: [&str; 11] = [
    fsr3_shader!("clear_depth"),
    fsr3_shader!("ffx_fsr3upscaler_prepare_inputs_pass"),
    fsr3_shader!("ffx_fsr3upscaler_luma_pyramid_pass"),
    fsr3_shader!("ffx_fsr3upscaler_shading_change_pyramid_pass"),
    fsr3_shader!("reduce"),
    fsr3_shader!("ffx_fsr3upscaler_shading_change_pass"),
    fsr3_shader!("ffx_fsr3upscaler_autogen_reactive_pass"),
    fsr3_shader!("ffx_fsr3upscaler_prepare_reactivity_pass"),
    fsr3_shader!("ffx_fsr3upscaler_luma_instability_pass"),
    fsr3_shader!("ffx_fsr3upscaler_accumulate_pass"),
    fsr3_shader!("ffx_fsr3upscaler_rcas_pass"),
];
