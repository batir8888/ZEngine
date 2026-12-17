//! Portable attachment descriptions compiled into regular engine Cloth components.
//! The authored points are in mesh-local, left-handed coordinates. A position
//! survives vertex welding, tangent/UV splits, and changes of material order.
use crate::ModelData;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zengine_core::ObjectId;
use zengine_math::Vec3;
use zengine_scene::{
    Scene,
    components::{
        CLOTH_COLLIDE_EDGE, CLOTH_MESH, CLOTH_PAINT_FIXED, CLOTH_PAINT_NONE, Cloth, ClothCapsuleCollider,
        ClothSphereCollider,
    },
};

#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    pub layers: Vec<Layer>,
    pub colliders: Vec<Body>,
}
#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Body {
    pub name: String,
    #[serde(default)]
    pub parent: String,
    #[serde(default)]
    pub center: [f32; 3],
    pub radius: f32,
    #[serde(default)]
    pub end_radius: Option<f32>,
    #[serde(default)]
    pub height: f32,
    #[serde(default = "y")]
    pub axis: i32,
}
fn y() -> i32 {
    1
}
#[cfg_attr(feature = "recipe-schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layer {
    pub part: String,
    pub pins: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f32; 3]>,
    pub fixed_bones: Vec<String>,
    pub pin_height: f32,
    /// Names of body colliders or other cloth layers. A directed dependency
    /// allows a ribbon to ride over the skirt without pulling the skirt back.
    pub colliders: Vec<String>,
    pub self_collision: bool,
    pub thickness: f32,
    pub radius: f32,
    pub friction: f32,
    pub stiffness: f32,
    pub bend: f32,
    pub gravity: f32,
    pub damping: f32,
    pub inertia: f32,
    pub restoration: f32,
    pub restoration_tip: f32,
    pub max_distance: f32,
    pub wind: f32,
    pub reduction: f32,
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            part: String::new(),
            pins: vec![],
            points: vec![],
            fixed_bones: vec![],
            pin_height: 0.,
            colliders: vec![],
            self_collision: false,
            thickness: 0.004,
            radius: 0.004,
            friction: 0.15,
            stiffness: 0.96,
            bend: 0.24,
            gravity: 1.,
            damping: 0.14,
            inertia: 0.75,
            restoration: 0.1,
            restoration_tip: 0.05,
            max_distance: 0.,
            wind: 1.,
            reduction: 0.,
        }
    }
}

fn key(p: [f32; 3]) -> [u32; 3] {
    p.map(|x| if x == 0. { 0 } else { x.to_bits() })
}
impl Setup {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.colliders.is_empty()
    }

    pub fn validate(&self, meshes: &[&str], nodes: &[&str]) -> Result<(), String> {
        if self.layers.len() > 256 || self.colliders.len() > 512 {
            return Err("too many dynamic layers or body colliders".into());
        }
        let mut names = BTreeSet::new();
        let unique = |name: &str| nodes.iter().filter(|&&n| n == name).count() == 1;
        for body in &self.colliders {
            if body.name.trim().is_empty()
                || !names.insert(&body.name)
                || (!body.parent.is_empty() && !unique(&body.parent))
                || !(0..=2).contains(&body.axis)
                || body.radius <= 0.
                || body.end_radius.is_some_and(|x| x <= 0. || !x.is_finite())
                || body.height < 0.
                || !body.height.is_finite()
                || !body.radius.is_finite()
                || body.center.iter().any(|x| !x.is_finite())
            {
                return Err(format!("invalid dynamic collider or parent '{}'", body.name));
            }
        }
        for layer in &self.layers {
            if !mesh_exists(meshes, &layer.part)
                || !unique(&layer.part)
                || !names.insert(&layer.part)
                || layer.fixed_bones.iter().any(|n| !unique(n))
                || (layer.fixed_bones.is_empty() && layer.points.is_empty() && layer.pin_height == 0.)
                || layer.points.iter().flatten().any(|x| !x.is_finite())
                || [
                    layer.stiffness,
                    layer.bend,
                    layer.damping,
                    layer.inertia,
                    layer.friction,
                    layer.restoration,
                    layer.restoration_tip,
                    layer.pin_height,
                    layer.reduction,
                ]
                .iter()
                .any(|x| !(0.0..=1.).contains(x))
                || layer.radius <= 0.
                || layer.thickness <= 0.
                || layer.max_distance < 0.
                || [layer.radius, layer.max_distance, layer.thickness, layer.gravity, layer.wind]
                    .iter()
                    .any(|x| !x.is_finite())
            {
                return Err(format!("invalid dynamic layer, attachment or duplicate '{}'", layer.part));
            }
        }
        for layer in &self.layers {
            if layer.colliders.iter().any(|name| name == &layer.part || !names.contains(name))
                || layer.colliders.iter().collect::<BTreeSet<_>>().len() != layer.colliders.len()
            {
                return Err(format!("unknown, duplicated or circular self reference on '{}'", layer.part));
            }
        }
        Ok(())
    }

    pub(crate) fn rescale(&mut self, scale: f32) {
        let s = scale.abs();
        for body in &mut self.colliders {
            body.center = body.center.map(|v| v * scale);
            body.radius *= s;
            body.end_radius = body.end_radius.map(|r| r * s);
            body.height *= s;
        }
        for layer in &mut self.layers {
            for p in &mut layer.points {
                *p = p.map(|x| x * scale);
            }
            layer.thickness *= s;
            layer.radius *= s;
            layer.max_distance *= s;
        }
    }

    pub(crate) fn instantiate(
        &self,
        model: &ModelData,
        scene: &mut Scene,
        container: ObjectId,
        objects: &[Option<ObjectId>],
        renderers: &[Vec<ObjectId>],
    ) {
        if self.is_empty() {
            return;
        }
        let index = |name: &str| model.nodes.iter().position(|node| node.name == name);
        let object = |name: &str| objects.get(index(name)?).copied().flatten();
        let mut colliders = BTreeMap::new();
        for body in &self.colliders {
            let parent = if body.parent.is_empty() {
                container
            } else if let Some(id) = object(&body.parent) {
                id
            } else {
                continue;
            };
            let id = scene.create(&body.name, Some(parent));
            let [x, y, z] = body.center;
            let center = Vec3::new(x, y, z);
            if body.height == 0. {
                scene.add(id, ClothSphereCollider { center, radius: body.radius });
            } else {
                scene.add(
                    id,
                    ClothCapsuleCollider {
                        center,
                        direction: body.axis,
                        height: body.height,
                        radius: body.radius,
                        end_radius: body.end_radius.unwrap_or(body.radius),
                    },
                );
            }
            colliders.insert(&body.name, id);
        }
        for layer in &self.layers {
            if let Some(id) = object(&layer.part) {
                colliders.insert(&layer.part, id);
            }
        }
        for layer in &self.layers {
            let Some(i) = index(&layer.part) else { continue };
            let Some(owner) = objects[i] else { continue };
            let Some(mesh) = model.nodes[i].mesh.and_then(|m| model.meshes.get(m)) else { continue };
            let Some((&renderer, extra)) = renderers[i].split_first() else { continue };
            let fixed: BTreeSet<_> = layer.points.iter().copied().map(key).collect();
            let paint_mask = if fixed.is_empty() {
                vec![]
            } else {
                mesh.primitives
                    .iter()
                    .filter_map(|p| p.mesh.as_ref())
                    .flat_map(|m| &m.vertices)
                    .map(|v| {
                        let p = v.position;
                        if fixed.contains(&key([p.x, p.y, p.z])) { CLOTH_PAINT_FIXED } else { CLOTH_PAINT_NONE }
                    })
                    .collect()
            };
            let cloth = Cloth {
                cloth_type: CLOTH_MESH,
                renderer,
                additional_renderers: extra.to_vec(),
                paint_mask,
                pin_height: layer.pin_height,
                fixed_bones: layer.fixed_bones.iter().filter_map(|s| object(s)).collect(),
                colliders: layer.colliders.iter().filter_map(|s| colliders.get(s).copied()).collect(),
                collision_mode: CLOTH_COLLIDE_EDGE,
                self_collision: layer.self_collision,
                thickness: layer.thickness,
                radius: layer.radius,
                friction: layer.friction,
                stiffness: layer.stiffness,
                bend_stiffness: layer.bend,
                gravity: layer.gravity,
                damping: layer.damping,
                inertia: layer.inertia,
                restoration: layer.restoration,
                restoration_tip: layer.restoration_tip,
                max_distance: layer.max_distance,
                wind: layer.wind,
                reduction: layer.reduction,
                ..Default::default()
            };
            scene.add(owner, cloth);
        }
    }
}
fn mesh_exists(meshes: &[&str], part: &str) -> bool {
    !part.trim().is_empty() && meshes.contains(&part)
}
