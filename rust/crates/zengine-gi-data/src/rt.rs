//! Real-time probe ray-tracing descriptors shared between `zengine-render` and `zengine-gi`.

use std::sync::Arc;

use zengine_assets::{Material, Mesh, Texture};
use zengine_math::{Aabb, Color, Mat4, Vec3};

use crate::scene::Rgb;

/// An object rays can hit, as the renderer has it.
#[derive(Clone)]
pub struct RtObject {
    /// Stays the same over the object's life.
    pub id: u64,
    pub mesh: Arc<Mesh>,
    /// None: reflects white.
    pub material: Option<Arc<Material>>,
    pub albedo_map: Option<Arc<Texture>>,
    pub emission_map: Option<Arc<Texture>>,
    pub tint: Color,
    pub world: Mat4,
}

impl RtObject {
    /// Nothing about it that rays can see has changed.
    pub fn same(&self, o: &RtObject) -> bool {
        self.world == o.world && !self.looks_different(o)
    }

    /// Other than where it is.
    pub fn looks_different(&self, o: &RtObject) -> bool {
        !Arc::ptr_eq(&self.mesh, &o.mesh)
            || self.tint != o.tint
            || match (&self.material, &o.material) {
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                (None, None) => false,
                _ => true,
            }
    }

    pub fn bounds(&self) -> Aabb {
        if self.mesh.bounds.is_valid() { self.mesh.bounds.transformed(&self.world) } else { Aabb::default() }
    }
}

/// A light, with the conventions of the shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RtLight {
    /// 0 directional, 1 point, 2 spot.
    pub kind: i32,
    pub position: Vec3,
    /// The way the light travels (directional and spot).
    pub direction: Vec3,
    /// Colour times intensity.
    pub color: Rgb,
    pub range: f32,
    pub cos_half: f32,
    pub cos_inner: f32,
    /// By the inverse square of the distance (`SceneSettings::light_falloff`).
    pub inverse_square: bool,
    pub shadows: bool,
}

/// How much the probes have done and where they stand, for tools that measure them.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProbeStats {
    /// Updates traced so far, each of `RAYS` rays.
    pub updates: u64,
    pub rays: u64,
    pub lit: usize,
    pub empty: usize,
    pub inside: usize,
    pub new: usize,
    /// Probes waiting for light, and for a better average.
    pub pending: usize,
    pub refining: usize,
}

impl ProbeStats {
    pub fn add(&mut self, o: &ProbeStats) {
        self.updates += o.updates;
        self.rays += o.rays;
        self.lit += o.lit;
        self.empty += o.empty;
        self.inside += o.inside;
        self.new += o.new;
        self.pending += o.pending;
        self.refining += o.refining;
    }
}
