//! Core part, modifier, and skeleton data types independent of `ModelDocument`.

use serde::{Deserialize, Serialize};
use zengine_math::{Mat4, Quat, Vec3};

use crate::bmesh::BMesh;
use crate::ops::Axis;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartRole {
    #[default]
    Main,
    Highpoly,
    Lowpoly,
    Cage,
    Cutter,
    Lod(u8),
}

/// Non-destructive modifier stack entries (evaluated in Stage 2 `modifiers.rs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Modifier {
    Multires {
        #[serde(flatten)]
        stack: crate::multires::Stack,
    },
    Mirror {
        #[serde(default = "default_axis_x")]
        axis: Axis,
        #[serde(default = "default_true")]
        clip: bool,
        #[serde(default = "default_merge_dist")]
        merge_dist: f32,
    },
    Subdivision {
        #[serde(default = "default_subdiv_levels")]
        levels: u32,
        #[serde(default = "default_true")]
        use_creases: bool,
    },
    Solidify {
        thickness: f32,
        #[serde(default)]
        offset: f32,
        #[serde(default = "default_true")]
        fill_rim: bool,
    },
    Bevel {
        width: f32,
        #[serde(default = "default_two_u32")]
        segments: u32,
        #[serde(default = "default_half")]
        profile: f32,
        #[serde(default = "default_angle_30")]
        angle_deg: f32,
        #[serde(default)]
        edge_tag: Option<String>,
    },
    Array {
        count: u32,
        #[serde(default)]
        offset: [f32; 3],
        #[serde(default)]
        rotate_deg: [f32; 3],
        #[serde(default)]
        pivot: [f32; 3],
        #[serde(default)]
        merge_dist: f32,
    },
    Decimate {
        /// Target triangle ratio in `(0, 1]` or explicit `target_tris`.
        #[serde(default = "default_half")]
        ratio: f32,
        #[serde(default)]
        target_tris: Option<usize>,
        #[serde(default = "default_true")]
        preserve_boundaries: bool,
        #[serde(default = "default_true")]
        preserve_uv_seams: bool,
    },
    WeightedNormals {
        #[serde(default = "default_angle_60")]
        auto_smooth_deg: f32,
    },
}

fn default_axis_x() -> Axis {
    Axis::X
}
fn default_true() -> bool {
    true
}
fn default_merge_dist() -> f32 {
    1e-4
}
fn default_subdiv_levels() -> u32 {
    2
}
fn default_two_u32() -> u32 {
    2
}
fn default_half() -> f32 {
    0.5
}
fn default_angle_30() -> f32 {
    30.0
}
fn default_angle_60() -> f32 {
    60.0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SkeletonBone {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    pub head: [f32; 3],
    pub tail: [f32; 3],
    #[serde(default)]
    pub roll_deg: f32,
    /// Optional explicit inverse bind matrix (row-major 4x4, ZEngine convention); computed from `head` if omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse_bind_matrix: Option<[f32; 16]>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Skeleton {
    #[serde(default)]
    pub bones: Vec<SkeletonBone>,
}

impl Skeleton {
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    pub fn find_bone(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    /// Computes inverse bind matrices for all bones (ZEngine row-vector `v * M`).
    pub fn bind_poses(&self) -> Vec<Mat4> {
        self.bones
            .iter()
            .map(|b| {
                if let Some(m) = b.inverse_bind_matrix {
                    Mat4 {
                        m: [
                            [m[0], m[1], m[2], m[3]],
                            [m[4], m[5], m[6], m[7]],
                            [m[8], m[9], m[10], m[11]],
                            [m[12], m[13], m[14], m[15]],
                        ],
                    }
                } else {
                    // Rest pose bone at `head` with identity rotation: inverse bind translates by `-head`.
                    let mut m = Mat4::IDENTITY;
                    m.m[3][0] = -b.head[0];
                    m.m[3][1] = -b.head[1];
                    m.m[3][2] = -b.head[2];
                    m
                }
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct ModelPart {
    pub name: String,
    pub parent: Option<String>,
    pub position: Vec3,
    pub rotation_deg: Vec3,
    pub scale: Vec3,
    pub visible: bool,
    pub role: PartRole,
    pub mesh: BMesh,
    pub modifiers: Vec<Modifier>,
}

impl ModelPart {
    pub fn new(name: impl Into<String>, mesh: BMesh) -> Self {
        Self {
            name: name.into(),
            parent: None,
            position: Vec3::ZERO,
            rotation_deg: Vec3::ZERO,
            scale: Vec3::ONE,
            visible: true,
            role: PartRole::Main,
            mesh,
            modifiers: Vec::new(),
        }
    }

    pub fn rotation_quat(&self) -> Quat {
        Quat::euler(self.rotation_deg)
    }
}
