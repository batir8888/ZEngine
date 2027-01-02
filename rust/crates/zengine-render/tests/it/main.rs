//! The integration tests of zengine-render in one executable: each file here is a module, so the dependencies
//! are linked once rather than once per file (cargo makes every top-level file of `tests/` its own binary).

mod antialiasing;
mod async_compute;
mod auto_lighting;
mod bindless;
mod builtin_shaders;
mod cameras;
mod common;
mod custom_instancing;
#[cfg(windows)]
mod d3d12;
mod draw_list;
mod dxil_reflect;
mod frame_debugger;
mod gpu_particles;
mod isolated;
mod lighting;
mod lights2d;
mod many_lights;
mod occlusion;
mod particles;
mod pipeline_states;
mod precompile;
mod probe_rays;
mod probes;
mod raytracing;
mod render;
mod render_graph;
mod render_thread;
mod rt_reflections;
mod shader_passes;
mod shadergraph;
mod shaders;
mod skinning;
mod sprites;
mod ssr;
mod ssrtgi;
mod streaming;
mod texture3d;
mod tilemap;
mod ui_batching;
mod vfx;
mod virtual_geometry;
mod virtual_textures;
mod volumetric;
mod vsm;
#[cfg(not(target_os = "emscripten"))]
mod vulkan;
