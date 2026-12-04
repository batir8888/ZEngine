//! SPIR-V to WGSL (WebGPU) and GLSL ES 3.00 (WebGL 2) translation for web builds via `naga`.
//!
//! Kept in a separate crate from `zengine-render` so players never pull `naga` and `-p` vs `--workspace` builds share
//! identical `zengine-render` artifacts.

pub mod glsl;
mod locals;
pub mod wgsl;

pub(crate) use locals::fix_non_constructible_locals;

use std::path::Path;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material};
use zengine_render::precompile::{Outputs, PrecompileReport, WebTranslators, precompile_with_translators};

/// Translators passed to [`precompile_with_translators`].
pub fn translators() -> WebTranslators {
    WebTranslators { wgsl: Some(wgsl::translate), glsl: Some(glsl::translate) }
}

/// [`zengine_render::precompile::precompile_with`] wired with `naga` WGSL and GLSL ES 3.00 translators.
#[allow(clippy::too_many_arguments)]
pub fn precompile_with(
    db: &mut AssetDatabase,
    dir: &Path,
    materials: &[Arc<Material>],
    shaders: &[String],
    compute: &[String],
    effects: &[String],
    extra: &[&str],
    outputs: Outputs,
) -> PrecompileReport {
    precompile_with_translators(db, dir, materials, shaders, compute, effects, extra, outputs, translators())
}
