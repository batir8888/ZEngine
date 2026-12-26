//! Declarative primitive recipes, including implicit volumes.
use crate::{BMesh, Result};
use serde::{Deserialize, Serialize};
pub use zengine_geometry::primitives::*;
use zengine_math::Vec3;

/// Declarative specification for creating a base primitive mesh.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrimitiveSpec {
    Sweep {
        #[serde(flatten)]
        path: crate::sweep::Sweep,
    },
    Volume {
        #[serde(flatten)]
        field: crate::volume::Volume,
    },
    Cube {
        #[serde(default = "default_one3")]
        size: [f32; 3],
        #[serde(default)]
        center: [f32; 3],
        #[serde(default = "default_one_u32")]
        subdivisions: u32,
    },
    Quadsphere {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_two")]
        subdivisions: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    UvSphere {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default = "default_8")]
        rings: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    Cylinder {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default)]
        radius_top: Option<f32>,
        #[serde(default = "default_one")]
        height: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default = "default_one_u32")]
        height_segments: u32,
        #[serde(default)]
        cap_bottom: CapMode,
        #[serde(default)]
        cap_top: CapMode,
        #[serde(default)]
        center: [f32; 3],
    },
    Cone {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_one")]
        height: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default)]
        cap_bottom: CapMode,
        #[serde(default)]
        center: [f32; 3],
    },
    Plane {
        #[serde(default = "default_one")]
        width: f32,
        #[serde(default = "default_one")]
        depth: f32,
        #[serde(default = "default_one_u32")]
        segs_x: u32,
        #[serde(default = "default_one_u32")]
        segs_z: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    Torus {
        #[serde(default = "default_half")]
        major_radius: f32,
        #[serde(default = "default_quarter")]
        minor_radius: f32,
        #[serde(default = "default_16")]
        major_segments: u32,
        #[serde(default = "default_8")]
        minor_segments: u32,
        #[serde(default)]
        center: [f32; 3],
    },
    Circle {
        #[serde(default = "default_half")]
        radius: f32,
        #[serde(default = "default_16")]
        segments: u32,
        #[serde(default)]
        cap: CapMode,
        #[serde(default)]
        center: [f32; 3],
    },
    Profile {
        points: Vec<[f32; 3]>,
        #[serde(default)]
        closed: bool,
    },
}

fn default_one() -> f32 {
    1.0
}
fn default_half() -> f32 {
    0.5
}
fn default_quarter() -> f32 {
    0.25
}
fn default_one3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}
fn default_one_u32() -> u32 {
    1
}
fn default_two() -> u32 {
    2
}
fn default_8() -> u32 {
    8
}
fn default_16() -> u32 {
    16
}

pub fn build_primitive(spec: &PrimitiveSpec) -> Result<BMesh> {
    match *spec {
        PrimitiveSpec::Sweep { ref path } => path.build(),
        PrimitiveSpec::Volume { ref field } => field.build(),
        PrimitiveSpec::Cube { size, center, subdivisions } => {
            Ok(cube(Vec3::new(size[0], size[1], size[2]), Vec3::new(center[0], center[1], center[2]), subdivisions))
        }
        PrimitiveSpec::Quadsphere { radius, subdivisions, center } => {
            Ok(quadsphere(radius, subdivisions, Vec3::new(center[0], center[1], center[2])))
        }
        PrimitiveSpec::UvSphere { radius, segments, rings, center } => {
            uv_sphere(radius, segments, rings, Vec3::new(center[0], center[1], center[2]))
        }
        PrimitiveSpec::Cylinder {
            radius,
            radius_top,
            height,
            segments,
            height_segments,
            cap_bottom,
            cap_top,
            center,
        } => cylinder(
            radius,
            radius_top.unwrap_or(radius),
            height,
            segments,
            height_segments,
            cap_bottom,
            cap_top,
            Vec3::new(center[0], center[1], center[2]),
        ),
        PrimitiveSpec::Cone { radius, height, segments, cap_bottom, center } => {
            cone(radius, height, segments, cap_bottom, Vec3::new(center[0], center[1], center[2]))
        }
        PrimitiveSpec::Plane { width, depth, segs_x, segs_z, center } => {
            Ok(plane(width, depth, segs_x, segs_z, Vec3::new(center[0], center[1], center[2])))
        }
        PrimitiveSpec::Torus { major_radius, minor_radius, major_segments, minor_segments, center } => torus(
            major_radius,
            minor_radius,
            major_segments,
            minor_segments,
            Vec3::new(center[0], center[1], center[2]),
        ),
        PrimitiveSpec::Circle { radius, segments, cap, center } => {
            circle(radius, segments, cap, Vec3::new(center[0], center[1], center[2]))
        }
        PrimitiveSpec::Profile { ref points, closed } => {
            let pts: Vec<Vec3> = points.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect();
            profile(&pts, closed)
        }
    }
}
