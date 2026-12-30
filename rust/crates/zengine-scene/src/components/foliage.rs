//! Foliage / scatter instancer component: renders many compact mesh instances with per-instance tint variation in
//! both Edit Mode and Play Mode without creating thousands of `GameObject`s in the hierarchy.

use serde_json::json;
use zengine_core::Json;
use zengine_math::{Color, Mat4, Quat, Vec3, lerp};

use crate::{Component, InstanceBatch, describe_fields, p, p_asset, p_range};

/// One scattered instance inside a [`FoliageInstancer`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoliageInstance {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub tint: Color,
}

impl Default for FoliageInstance {
    fn default() -> Self {
        Self { position: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE, tint: Color::WHITE }
    }
}

/// Editor-visible foliage/scatter instancer backed by GPU instancing (`InstanceBatch`) without per-instance
/// `GameObject` overhead.
#[derive(Clone, Debug)]
pub struct FoliageInstancer {
    pub mesh: String,
    pub material: String,
    pub cast_shadows: bool,
    pub receive_shadows: bool,
    /// Optional per-batch shadow draw distance (`<= 0.0`: use global shadow distance).
    pub shadow_distance: f32,
    /// Optional shadow-pass LOD bias (`> 0` shifts shadow casters toward coarser LODs).
    pub shadow_lod_bias: i32,
    /// Optional opaque simplified mesh used in shadow passes instead of two-sided `Cutout` alpha-test foliage.
    pub shadow_proxy_mesh: String,
    pub seed: i32,
    pub radius: f32,
    pub count: i32,
    pub scale_min: f32,
    pub scale_max: f32,
    pub color_min: Color,
    pub color_max: Color,
    pub random_yaw: bool,
    pub instances: Vec<FoliageInstance>,
}

impl Default for FoliageInstancer {
    fn default() -> Self {
        Self {
            mesh: "builtin:Cube".into(),
            material: "builtin:Default".into(),
            cast_shadows: true,
            receive_shadows: true,
            shadow_distance: 0.0,
            shadow_lod_bias: 0,
            shadow_proxy_mesh: String::new(),
            seed: 1,
            radius: 10.0,
            count: 100,
            scale_min: 0.8,
            scale_max: 1.2,
            color_min: Color::rgba(0.8, 0.9, 0.7, 1.0),
            color_max: Color::WHITE,
            random_yaw: true,
            instances: Vec::new(),
        }
    }
}

struct Rng(u64);

impl Rng {
    fn new(seed: i32) -> Self {
        let s = (seed as u32 as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
        Self(if s == 0 { 1 } else { s })
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / ((1u32 << 24) as f32))
    }
}

impl FoliageInstancer {
    /// Number of instances stored in this component.
    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }

    /// Removes all instances.
    pub fn clear(&mut self) {
        self.instances.clear();
    }

    /// Appends a single instance in owner-local space.
    pub fn add_instance(&mut self, position: Vec3, rotation: Quat, scale: Vec3, tint: Color) {
        self.instances.push(FoliageInstance { position, rotation, scale, tint });
    }

    /// Removes all instances within `radius` of `center` (owner-local space) and returns how many were removed.
    pub fn remove_in_radius(&mut self, center: Vec3, radius: f32) -> usize {
        let r2 = radius.max(0.0) * radius.max(0.0);
        let before = self.instances.len();
        self.instances.retain(|inst| {
            let d = inst.position - center;
            d.dot(d) > r2
        });
        before - self.instances.len()
    }

    /// Deterministically scatters `count` instances inside a horizontal disc of `radius` around the owner origin.
    pub fn scatter(&mut self) {
        self.scatter_on(|_, _| Some((0.0, Vec3::UP)));
    }

    /// Deterministically scatters `count` instances using `sample_surface(x, z) -> Option<(y, normal)>` for height
    /// placement and optional rejection.
    pub fn scatter_on(&mut self, mut sample_surface: impl FnMut(f32, f32) -> Option<(f32, Vec3)>) {
        self.instances.clear();
        let target = self.count.max(0) as usize;
        if target == 0 {
            return;
        }
        let radius = self.radius.max(0.0);
        let (s_min, s_max) =
            (self.scale_min.min(self.scale_max).max(0.001), self.scale_min.max(self.scale_max).max(0.001));
        let mut rng = Rng::new(self.seed);
        let max_attempts = target.saturating_mul(4).max(target);
        self.instances.reserve(target);
        for _ in 0..max_attempts {
            if self.instances.len() >= target {
                break;
            }
            let r = radius * rng.next_f32().sqrt();
            let angle = rng.next_f32() * std::f32::consts::TAU;
            let x = r * angle.cos();
            let z = r * angle.sin();
            let Some((y, _normal)) = sample_surface(x, z) else { continue };
            let yaw = if self.random_yaw { rng.next_f32() * 360.0 } else { 0.0 };
            let scale = lerp(s_min, s_max, rng.next_f32());
            let ct = rng.next_f32();
            let tint = Color::rgba(
                lerp(self.color_min.r, self.color_max.r, ct),
                lerp(self.color_min.g, self.color_max.g, ct),
                lerp(self.color_min.b, self.color_max.b, ct),
                lerp(self.color_min.a, self.color_max.a, ct),
            );
            self.instances.push(FoliageInstance {
                position: Vec3::new(x, y, z),
                rotation: Quat::euler(Vec3::new(0.0, yaw, 0.0)),
                scale: Vec3::new(scale, scale, scale),
                tint,
            });
        }
    }

    /// Builds an [`InstanceBatch`] in world space transformed by `owner_world`.
    pub fn build_batch(&self, owner_world: &Mat4, layer: i32) -> InstanceBatch {
        let mut matrices = Vec::with_capacity(self.instances.len());
        let mut tints = Vec::with_capacity(self.instances.len());
        let mut any_non_white = false;
        for inst in &self.instances {
            // Row-vector convention (v * M): local TRS first, then owner world transform.
            let local = Mat4::trs(inst.position, inst.rotation, inst.scale);
            matrices.push(local * *owner_world);
            if inst.tint != Color::WHITE {
                any_non_white = true;
            }
            tints.push(inst.tint);
        }
        if !any_non_white {
            tints.clear();
        }
        InstanceBatch {
            mesh: self.mesh.clone(),
            material: self.material.clone(),
            matrices,
            tints,
            lods: Vec::new(),
            layer,
            cast_shadows: self.cast_shadows,
            receive_shadows: self.receive_shadows,
            shadow_distance: self.shadow_distance,
            shadow_lod_bias: self.shadow_lod_bias,
            shadow_proxy_mesh: self.shadow_proxy_mesh.clone(),
        }
    }
}

impl Component for FoliageInstancer {
    fn type_name(&self) -> &'static str {
        "FoliageInstancer"
    }

    describe_fields!(self, ar => {
        asset_ref(p_asset("mesh", "Mesh"), self.mesh);
        asset_ref(p_asset("material", "Material"), self.material);
        bool(p("castShadows"), self.cast_shadows);
        bool(p("receiveShadows"), self.receive_shadows);
        float(p_range("shadowDistance", 0.0, 10_000.0), self.shadow_distance);
        int(p_range("shadowLodBias", 0.0, 3.0), self.shadow_lod_bias);
        asset_ref(p_asset("shadowProxyMesh", "Mesh"), self.shadow_proxy_mesh);
        int(p("seed"), self.seed);
        float(p_range("radius", 0.0, 10_000.0), self.radius);
        int(p_range("count", 0.0, 100_000.0), self.count);
        float(p_range("scaleMin", 0.01, 100.0), self.scale_min);
        float(p_range("scaleMax", 0.01, 100.0), self.scale_max);
        colour(p("colorMin"), self.color_min);
        colour(p("colorMax"), self.color_max);
        bool(p("randomYaw"), self.random_yaw);
        custom {
            read => {
                if ar.wants_raw() && !self.instances.is_empty() {
                    let raw = Json::Array(
                        self.instances
                            .iter()
                            .map(|i| {
                                json!([
                                    i.position.x,
                                    i.position.y,
                                    i.position.z,
                                    i.rotation.x,
                                    i.rotation.y,
                                    i.rotation.z,
                                    i.rotation.w,
                                    i.scale.x,
                                    i.scale.y,
                                    i.scale.z,
                                    i.tint.r,
                                    i.tint.g,
                                    i.tint.b,
                                    i.tint.a
                                ])
                            })
                            .collect(),
                    );
                    ar.raw(&p("instances").hidden(), &raw);
                }
            },
            write => {
                if ar.wants_raw() && (ar.reading() || !self.instances.is_empty()) {
                    let mut raw = if ar.reading() {
                        Json::Null
                    } else {
                        Json::Array(
                            self.instances
                                .iter()
                                .map(|i| {
                                    json!([
                                        i.position.x,
                                        i.position.y,
                                        i.position.z,
                                        i.rotation.x,
                                        i.rotation.y,
                                        i.rotation.z,
                                        i.rotation.w,
                                        i.scale.x,
                                        i.scale.y,
                                        i.scale.z,
                                        i.tint.r,
                                        i.tint.g,
                                        i.tint.b,
                                        i.tint.a
                                    ])
                                })
                                .collect(),
                        )
                    };
                    ar.raw(&p("instances").hidden(), &mut raw);
                    if ar.reading() {
                        self.instances = raw
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|item| {
                                        let a = item.as_array()?;
                                        if a.len() < 14 {
                                            return None;
                                        }
                                        let f = |idx: usize| a[idx].as_f64().unwrap_or(0.0) as f32;
                                        Some(FoliageInstance {
                                            position: Vec3::new(f(0), f(1), f(2)),
                                            rotation: Quat::new(f(3), f(4), f(5), f(6)),
                                            scale: Vec3::new(f(7), f(8), f(9)),
                                            tint: Color::rgba(f(10), f(11), f(12), f(13)),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                    }
                }
            }
        };
    });
}
