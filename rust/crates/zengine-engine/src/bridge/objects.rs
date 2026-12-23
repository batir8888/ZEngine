//! Game objects, components, serialized properties, transforms and the scene.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_char;
use std::sync::{Mutex, OnceLock};

use zengine_core::ObjectId;
use zengine_math::{Color, Mat4, Quat, Vec2, Vec3};
use zengine_scene::components::{
    Animator, AudioSource, BoxCollider, Camera, CameraClear, Canvas, CapsuleCollider, CharacterController, Light,
    MeshCollider, MeshRenderer, NavMeshAgent, ParticleSystem, RectTransform, Rigidbody, ScriptComponent,
    SkinnedMeshRenderer, SphereCollider, SpriteRenderer, UIImage, UIText, add_primitive_collider,
};
use zengine_scene::{Archive, Component, InstanceBatch, PropInfo, Scene, SceneSerializer, Transform};
use zengine_script::NativeApi;

use super::{arg, bridge, copy_str, read_color, read_quat, read3, text, write, write3};
use crate::Engine;

// ---- property access -------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum PropKind {
    Float,
    Int,
    Bool,
    Vec3,
    Color,
    Str,
}

/// Reads or writes one named property of a component through its `describe` method (C++ `PropAccess`).
struct PropAccess<'a> {
    target: &'a str,
    kind: PropKind,
    set: bool,
    found: bool,
    f: f32,
    i: i32,
    v: Vec3,
    c: Color,
    s: String,
}

impl<'a> PropAccess<'a> {
    fn new(name: &'a str, kind: PropKind, set: bool) -> Self {
        Self { target: name, kind, set, found: false, f: 0.0, i: 0, v: Vec3::ZERO, c: Color::WHITE, s: String::new() }
    }

    /// Ints and bools are interchangeable; every other kind must match exactly.
    fn matches(&mut self, p: &PropInfo, k: PropKind) -> bool {
        if self.found
            || self.target.len() != p.name.len()
            || (!std::ptr::eq(self.target.as_ptr(), p.name.as_ptr()) && self.target != p.name)
        {
            return false;
        }
        let int_like = |x: PropKind| x == PropKind::Int || x == PropKind::Bool;
        if k != self.kind && !(int_like(k) && int_like(self.kind)) {
            return false;
        }
        self.found = true;
        true
    }
}

struct PropKeyTable {
    names: Vec<&'static str>,
    by_name: HashMap<&'static str, i32>,
}

static PROP_KEYS: OnceLock<Mutex<PropKeyTable>> = OnceLock::new();

thread_local! {
    /// Thread-local mirror of `PROP_KEYS.names` so hot `prop_get_k`/`prop_set_k` calls avoid locking the global mutex.
    static LOCAL_PROP_NAMES: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

fn prop_key_table() -> &'static Mutex<PropKeyTable> {
    PROP_KEYS.get_or_init(|| Mutex::new(PropKeyTable { names: Vec::new(), by_name: HashMap::new() }))
}

fn intern_prop_key(name: &str) -> i32 {
    if name.is_empty() {
        return -1;
    }
    let mut table = prop_key_table().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&key) = table.by_name.get(name) {
        return key;
    }
    let Ok(key) = i32::try_from(table.names.len()) else {
        return -1;
    };
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    table.names.push(leaked);
    table.by_name.insert(leaked, key);
    key
}

#[inline]
fn resolve_prop_key(key: i32) -> Option<&'static str> {
    let idx = usize::try_from(key).ok()?;
    LOCAL_PROP_NAMES.with(|cache| {
        if let Some(&name) = cache.borrow().get(idx) {
            return Some(name);
        }
        let table = prop_key_table().lock().unwrap_or_else(|e| e.into_inner());
        let name = table.names.get(idx).copied()?;
        let mut local = cache.borrow_mut();
        let have = local.len();
        if have < table.names.len() {
            local.extend_from_slice(&table.names[have..]);
        }
        Some(name)
    })
}

fn prop_kind_from_code(kind: i32) -> Option<PropKind> {
    match kind {
        0 => Some(PropKind::Float),
        1 => Some(PropKind::Int),
        2 => Some(PropKind::Bool),
        3 => Some(PropKind::Vec3),
        4 => Some(PropKind::Color),
        5 => Some(PropKind::Str),
        _ => None,
    }
}

impl Archive for PropAccess<'_> {
    fn reading(&self) -> bool {
        self.set
    }
    fn bool(&mut self, p: &PropInfo, x: &mut bool) {
        if self.matches(p, PropKind::Bool) {
            if self.set {
                *x = self.i != 0;
            } else {
                self.i = *x as i32;
            }
        }
    }
    fn int(&mut self, p: &PropInfo, x: &mut i32) {
        if self.matches(p, PropKind::Int) {
            if self.set {
                *x = self.i;
            } else {
                self.i = *x;
            }
        }
    }
    fn float(&mut self, p: &PropInfo, x: &mut f32) {
        if self.matches(p, PropKind::Float) {
            if self.set {
                *x = self.f;
            } else {
                self.f = *x;
            }
        }
    }
    fn text(&mut self, p: &PropInfo, x: &mut String) {
        if self.matches(p, PropKind::Str) {
            if self.set {
                x.clone_from(&self.s);
            } else {
                self.s.clone_from(x);
            }
        }
    }
    fn vector(&mut self, p: &PropInfo, x: &mut Vec3) {
        if self.matches(p, PropKind::Vec3) {
            if self.set {
                *x = self.v;
            } else {
                self.v = *x;
            }
        }
    }
    fn rotation(&mut self, _p: &PropInfo, _x: &mut Quat) {}
    fn colour(&mut self, p: &PropInfo, x: &mut Color) {
        if self.matches(p, PropKind::Color) {
            if self.set {
                *x = self.c;
            } else {
                self.c = *x;
            }
        }
    }
    fn choice(&mut self, p: &PropInfo, x: &mut i32, _names: &[&str]) {
        self.int(p, x);
    }
    fn asset_ref(&mut self, p: &PropInfo, x: &mut String) {
        self.text(p, x);
    }
    fn raw(&mut self, _p: &PropInfo, _x: &mut zengine_core::Json) {}
    fn wants_raw(&self) -> bool {
        false
    }
}

// ---- O(1) direct property dispatch for hot components ----------------------------------------------------------

#[inline]
fn fast_get_float(a: &mut PropAccess<'_>, v: f32) -> bool {
    if a.kind == PropKind::Float {
        a.f = v;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_get_int(a: &mut PropAccess<'_>, v: i32) -> bool {
    if matches!(a.kind, PropKind::Int | PropKind::Bool) {
        a.i = v;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_get_bool(a: &mut PropAccess<'_>, v: bool) -> bool {
    fast_get_int(a, v as i32)
}
#[inline]
fn fast_get_vec3(a: &mut PropAccess<'_>, v: Vec3) -> bool {
    if a.kind == PropKind::Vec3 {
        a.v = v;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_get_vec2(a: &mut PropAccess<'_>, v: Vec2) -> bool {
    fast_get_vec3(a, Vec3::new(v.x, v.y, 0.0))
}
#[inline]
fn fast_get_color(a: &mut PropAccess<'_>, c: Color) -> bool {
    if a.kind == PropKind::Color {
        a.c = c;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_get_str(a: &mut PropAccess<'_>, s: &str) -> bool {
    if a.kind == PropKind::Str {
        a.s.clear();
        a.s.push_str(s);
        a.found = true;
        true
    } else {
        false
    }
}

#[inline]
fn fast_set_float(a: &mut PropAccess<'_>, dst: &mut f32) -> bool {
    if a.kind == PropKind::Float {
        *dst = a.f;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_set_int(a: &mut PropAccess<'_>, dst: &mut i32) -> bool {
    if matches!(a.kind, PropKind::Int | PropKind::Bool) {
        *dst = a.i;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_set_bool(a: &mut PropAccess<'_>, dst: &mut bool) -> bool {
    if matches!(a.kind, PropKind::Int | PropKind::Bool) {
        *dst = a.i != 0;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_set_vec3(a: &mut PropAccess<'_>, dst: &mut Vec3) -> bool {
    if a.kind == PropKind::Vec3 {
        *dst = a.v;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_set_vec2(a: &mut PropAccess<'_>, dst: &mut Vec2) -> bool {
    if a.kind == PropKind::Vec3 {
        *dst = Vec2::new(a.v.x, a.v.y);
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_set_color(a: &mut PropAccess<'_>, dst: &mut Color) -> bool {
    if a.kind == PropKind::Color {
        *dst = a.c;
        a.found = true;
        true
    } else {
        false
    }
}
#[inline]
fn fast_set_str(a: &mut PropAccess<'_>, dst: &mut String) -> bool {
    if a.kind == PropKind::Str {
        dst.clone_from(&a.s);
        a.found = true;
        true
    } else {
        false
    }
}

/// Zero-allocation borrowed string property read for hot built-in components.
fn fast_prop_get_str<'a>(c: &'a dyn Component, name: &str) -> Option<&'a str> {
    if let Some(x) = c.downcast_ref::<MeshRenderer>() {
        return match name {
            "mesh" => Some(&x.mesh),
            "material" => Some(&x.material),
            _ => None,
        };
    }
    if let Some(x) = c.downcast_ref::<Camera>() {
        return (name == "targetTexture").then_some(x.target_texture.as_str());
    }
    if let Some(x) = c.downcast_ref::<SpriteRenderer>() {
        return match name {
            "sprite" => Some(&x.sprite),
            "sortingLayer" => Some(&x.sorting_layer),
            "material" => Some(&x.material),
            _ => None,
        };
    }
    if let Some(x) = c.downcast_ref::<UIImage>() {
        return (name == "sprite").then_some(x.sprite.as_str());
    }
    if let Some(x) = c.downcast_ref::<UIText>() {
        return match name {
            "text" => Some(&x.text),
            "font" => Some(&x.font),
            _ => None,
        };
    }
    if let Some(x) = c.downcast_ref::<AudioSource>() {
        return match name {
            "clip" => Some(&x.clip),
            "group" => Some(&x.group),
            _ => None,
        };
    }
    if let Some(x) = c.downcast_ref::<Animator>() {
        return match name {
            "controller" => Some(&x.controller),
            "clip" => Some(&x.clip),
            "character" => Some(&x.character),
            _ => None,
        };
    }
    if let Some(x) = c.downcast_ref::<SkinnedMeshRenderer>() {
        return match name {
            "mesh" => Some(&x.mesh),
            "material" => Some(&x.material),
            _ => None,
        };
    }
    if let Some(x) = c.downcast_ref::<ParticleSystem>() {
        return (name == "texture").then_some(x.texture.as_str());
    }
    if let Some(x) = c.downcast_ref::<Canvas>() {
        return (name == "sortingLayer").then_some(x.sorting_layer.as_str());
    }
    if let Some(x) = c.downcast_ref::<MeshCollider>() {
        return (name == "mesh").then_some(x.mesh.as_str());
    }
    None
}

/// Direct O(1) read for hot built-in components (immutable borrow, zero `describe()` traversal).
fn fast_prop_get(c: &dyn Component, a: &mut PropAccess<'_>) -> bool {
    let name = a.target;
    if let Some(x) = c.downcast_ref::<Camera>() {
        return match name {
            "fieldOfView" => fast_get_float(a, x.field_of_view),
            "nearClip" => fast_get_float(a, x.near_clip),
            "farClip" => fast_get_float(a, x.far_clip),
            "orthographic" => fast_get_bool(a, x.orthographic),
            "orthoSize" => fast_get_float(a, x.ortho_size),
            "background" => fast_get_color(a, x.background),
            "useSkybox" => fast_get_bool(a, x.clear_flags == CameraClear::Skybox as i32),
            "depth" => fast_get_int(a, x.depth),
            "cullingMask" => fast_get_int(a, x.culling_mask),
            "clearFlags" => fast_get_int(a, x.clear_flags),
            "viewportPosition" => fast_get_vec2(a, x.viewport_position),
            "viewportSize" => fast_get_vec2(a, x.viewport_size),
            "targetTexture" => fast_get_str(a, &x.target_texture),
            "targetDisplay" => fast_get_int(a, x.target_display),
            "useOcclusionCulling" => fast_get_bool(a, x.use_occlusion_culling),
            "antialiasing" => fast_get_int(a, x.antialiasing),
            "physicalCamera" => fast_get_bool(a, x.physical),
            "focalLength" => fast_get_float(a, x.focal_length),
            "sensorSize" => fast_get_vec2(a, x.sensor_size),
            "lensShift" => fast_get_vec2(a, x.lens_shift),
            "gateFit" => fast_get_int(a, x.gate_fit),
            "aperture" => fast_get_float(a, x.aperture),
            "focusDistance" => fast_get_float(a, x.focus_distance),
            "iso" => fast_get_int(a, x.iso),
            "shutterSpeed" => fast_get_float(a, x.shutter_speed),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<Light>() {
        return match name {
            "type" => fast_get_int(a, x.light_type),
            "color" => fast_get_color(a, x.color),
            "intensity" => fast_get_float(a, x.intensity),
            "range" => fast_get_float(a, x.range),
            "spotAngle" => fast_get_float(a, x.spot_angle),
            "innerSpotAngle" => fast_get_float(a, x.inner_spot_angle),
            "shadows" => fast_get_bool(a, x.shadows),
            "shadowStrength" => fast_get_float(a, x.shadow_strength),
            "shadowBias" => fast_get_float(a, x.shadow_bias),
            "lightmapping" => fast_get_int(a, x.lightmapping),
            "areaSize" => fast_get_vec2(a, x.area_size),
            "shadowRadius" => fast_get_float(a, x.shadow_radius),
            "shadowAngle" => fast_get_float(a, x.shadow_angle),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<MeshRenderer>() {
        return match name {
            "mesh" => fast_get_str(a, &x.mesh),
            "material" => fast_get_str(a, &x.material),
            "tint" => fast_get_color(a, x.tint),
            "castShadows" => fast_get_bool(a, x.cast_shadows),
            "receiveShadows" => fast_get_bool(a, x.receive_shadows),
            "scaleInLightmap" => fast_get_float(a, x.lightmap_scale),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<SkinnedMeshRenderer>() {
        return match name {
            "mesh" => fast_get_str(a, &x.mesh),
            "material" => fast_get_str(a, &x.material),
            "tint" => fast_get_color(a, x.tint),
            "castShadows" => fast_get_bool(a, x.cast_shadows),
            "receiveShadows" => fast_get_bool(a, x.receive_shadows),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<SpriteRenderer>() {
        return match name {
            "sprite" => fast_get_str(a, &x.sprite),
            "color" => fast_get_color(a, x.color),
            "flipX" => fast_get_bool(a, x.flip_x),
            "flipY" => fast_get_bool(a, x.flip_y),
            "sortingLayer" => fast_get_str(a, &x.sorting_layer),
            "sortingOrder" => fast_get_int(a, x.sorting_order),
            "pixelsPerUnit" => fast_get_float(a, x.pixels_per_unit),
            "columns" => fast_get_int(a, x.columns),
            "rows" => fast_get_int(a, x.rows),
            "frame" => fast_get_int(a, x.frame),
            "pointFilter" => fast_get_bool(a, x.point_filter),
            "drawMode" => fast_get_int(a, x.draw_mode),
            "size" => fast_get_vec2(a, x.size),
            "unlit" => fast_get_bool(a, x.unlit),
            "material" => fast_get_str(a, &x.material),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<Rigidbody>() {
        return match name {
            "mass" => fast_get_float(a, x.mass),
            "drag" => fast_get_float(a, x.drag),
            "angularDrag" => fast_get_float(a, x.angular_drag),
            "useGravity" => fast_get_bool(a, x.use_gravity),
            "isKinematic" => fast_get_bool(a, x.is_kinematic),
            "freezeRotation" => fast_get_bool(a, x.freeze_rotation),
            "continuous" => fast_get_bool(a, x.continuous),
            "freezePosX" => fast_get_bool(a, x.freeze_position[0]),
            "freezePosY" => fast_get_bool(a, x.freeze_position[1]),
            "freezePosZ" => fast_get_bool(a, x.freeze_position[2]),
            "freezeRotX" => fast_get_bool(a, x.freeze_rotation_axis[0]),
            "freezeRotY" => fast_get_bool(a, x.freeze_rotation_axis[1]),
            "freezeRotZ" => fast_get_bool(a, x.freeze_rotation_axis[2]),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<BoxCollider>() {
        return match name {
            "isTrigger" => fast_get_bool(a, x.base.is_trigger),
            "center" => fast_get_vec3(a, x.base.center),
            "friction" => fast_get_float(a, x.base.friction),
            "bounciness" => fast_get_float(a, x.base.bounciness),
            "size" => fast_get_vec3(a, x.size),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<SphereCollider>() {
        return match name {
            "isTrigger" => fast_get_bool(a, x.base.is_trigger),
            "center" => fast_get_vec3(a, x.base.center),
            "friction" => fast_get_float(a, x.base.friction),
            "bounciness" => fast_get_float(a, x.base.bounciness),
            "radius" => fast_get_float(a, x.radius),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<CapsuleCollider>() {
        return match name {
            "isTrigger" => fast_get_bool(a, x.base.is_trigger),
            "center" => fast_get_vec3(a, x.base.center),
            "friction" => fast_get_float(a, x.base.friction),
            "bounciness" => fast_get_float(a, x.base.bounciness),
            "radius" => fast_get_float(a, x.radius),
            "height" => fast_get_float(a, x.height),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<MeshCollider>() {
        return match name {
            "isTrigger" => fast_get_bool(a, x.base.is_trigger),
            "center" => fast_get_vec3(a, x.base.center),
            "friction" => fast_get_float(a, x.base.friction),
            "bounciness" => fast_get_float(a, x.base.bounciness),
            "mesh" => fast_get_str(a, &x.mesh),
            "convex" => fast_get_bool(a, x.convex),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<CharacterController>() {
        return match name {
            "height" => fast_get_float(a, x.height),
            "radius" => fast_get_float(a, x.radius),
            "center" => fast_get_vec3(a, x.center),
            "slopeLimit" => fast_get_float(a, x.slope_limit),
            "stepOffset" => fast_get_float(a, x.step_offset),
            "skinWidth" => fast_get_float(a, x.skin_width),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<AudioSource>() {
        return match name {
            "clip" => fast_get_str(a, &x.clip),
            "volume" => fast_get_float(a, x.volume),
            "pitch" => fast_get_float(a, x.pitch),
            "loop" => fast_get_bool(a, x.looping),
            "playOnAwake" => fast_get_bool(a, x.play_on_awake),
            "group" => fast_get_str(a, &x.group),
            "spatialBlend" => fast_get_float(a, x.spatial_blend),
            "minDistance" => fast_get_float(a, x.min_distance),
            "maxDistance" => fast_get_float(a, x.max_distance),
            "mute" => fast_get_bool(a, x.mute),
            "priority" => fast_get_int(a, x.priority),
            "dopplerLevel" => fast_get_float(a, x.doppler_level),
            "rolloffMode" => fast_get_int(a, x.rolloff_mode),
            "ignoreListenerPause" => fast_get_bool(a, x.ignore_listener_pause),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<ParticleSystem>() {
        return match name {
            "duration" => fast_get_float(a, x.duration),
            "looping" => fast_get_bool(a, x.looping),
            "playOnAwake" => fast_get_bool(a, x.play_on_awake),
            "rate" => fast_get_float(a, x.rate),
            "burst" => fast_get_int(a, x.burst),
            "maxParticles" => fast_get_int(a, x.max_particles),
            "shape" => fast_get_int(a, x.shape),
            "angle" => fast_get_float(a, x.angle),
            "radius" => fast_get_float(a, x.radius),
            "boxSize" => fast_get_vec3(a, x.box_size),
            "lifetimeMin" => fast_get_float(a, x.lifetime_min),
            "lifetimeMax" => fast_get_float(a, x.lifetime_max),
            "speedMin" => fast_get_float(a, x.speed_min),
            "speedMax" => fast_get_float(a, x.speed_max),
            "sizeMin" => fast_get_float(a, x.size_min),
            "sizeMax" => fast_get_float(a, x.size_max),
            "rotationSpeed" => fast_get_float(a, x.rotation_speed),
            "randomRotation" => fast_get_bool(a, x.random_rotation),
            "startColor" => fast_get_color(a, x.start_color),
            "endColor" => fast_get_color(a, x.end_color),
            "sizeEnd" => fast_get_float(a, x.size_end),
            "gravity" => fast_get_float(a, x.gravity),
            "externalForces" => fast_get_float(a, x.external_forces),
            "worldSpace" => fast_get_bool(a, x.world_space),
            "texture" => fast_get_str(a, &x.texture),
            "blend" => fast_get_int(a, x.blend),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<Animator>() {
        return match name {
            "controller" => fast_get_str(a, &x.controller),
            "clip" => fast_get_str(a, &x.clip),
            "character" => fast_get_str(a, &x.character),
            "speed" => fast_get_float(a, x.speed),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<RectTransform>() {
        return match name {
            "anchorMin" => fast_get_vec2(a, x.anchor_min),
            "anchorMax" => fast_get_vec2(a, x.anchor_max),
            "pivot" => fast_get_vec2(a, x.pivot),
            "anchoredPosition" => fast_get_vec2(a, x.anchored_position),
            "sizeDelta" => fast_get_vec2(a, x.size_delta),
            "rotation" => fast_get_float(a, x.rotation),
            "scale" => fast_get_vec2(a, x.scale),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<UIImage>() {
        return match name {
            "sprite" => fast_get_str(a, &x.sprite),
            "color" => fast_get_color(a, x.color),
            "raycastTarget" => fast_get_bool(a, x.raycast_target),
            "type" => fast_get_int(a, x.image_type),
            "fillCenter" => fast_get_bool(a, x.fill_center),
            "pixelsPerUnitMultiplier" => fast_get_float(a, x.pixels_per_unit_multiplier),
            "fillAmount" => fast_get_float(a, x.fill_amount),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<UIText>() {
        return match name {
            "text" => fast_get_str(a, &x.text),
            "font" => fast_get_str(a, &x.font),
            "fontSize" => fast_get_float(a, x.font_size),
            "color" => fast_get_color(a, x.color),
            "alignment" => fast_get_int(a, x.alignment),
            "wrap" => fast_get_bool(a, x.wrap),
            "raycastTarget" => fast_get_bool(a, x.raycast_target),
            "richText" => fast_get_bool(a, x.rich_text),
            "outlineEnabled" => fast_get_bool(a, x.outline_enabled),
            "outlineColor" => fast_get_color(a, x.outline_color),
            "outlineDistance" => fast_get_vec2(a, x.outline_distance),
            "shadowEnabled" => fast_get_bool(a, x.shadow_enabled),
            "shadowColor" => fast_get_color(a, x.shadow_color),
            "shadowDistance" => fast_get_vec2(a, x.shadow_distance),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<NavMeshAgent>() {
        return match name {
            "speed" => fast_get_float(a, x.speed),
            "angularSpeed" => fast_get_float(a, x.angular_speed),
            "acceleration" => fast_get_float(a, x.acceleration),
            "stoppingDistance" => fast_get_float(a, x.stopping_distance),
            "autoBraking" => fast_get_bool(a, x.auto_braking),
            "radius" => fast_get_float(a, x.radius),
            "height" => fast_get_float(a, x.height),
            "baseOffset" => fast_get_float(a, x.base_offset),
            "avoidancePriority" => fast_get_int(a, x.avoidance_priority),
            "areaMask" => fast_get_int(a, x.area_mask),
            "updatePosition" => fast_get_bool(a, x.update_position),
            "updateRotation" => fast_get_bool(a, x.update_rotation),
            "updateUpAxis" => fast_get_bool(a, x.update_up_axis),
            "autoTraverseOffMeshLink" => fast_get_bool(a, x.auto_traverse_off_mesh_link),
            "autoRepath" => fast_get_bool(a, x.auto_repath),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_ref::<Canvas>() {
        return match name {
            "renderMode" => fast_get_int(a, x.render_mode),
            "worldCamera" => fast_get_int(a, x.world_camera as i32),
            "planeDistance" => fast_get_float(a, x.plane_distance),
            "sortingLayer" => fast_get_str(a, &x.sorting_layer),
            "sortOrder" => fast_get_int(a, x.sort_order),
            "scaleMode" => fast_get_int(a, x.scale_mode),
            "scaleFactor" => fast_get_float(a, x.scale_factor),
            "referenceResolution" => fast_get_vec2(a, x.reference_resolution),
            "screenMatchMode" => fast_get_int(a, x.screen_match_mode),
            "match" => fast_get_float(a, x.match_),
            _ => false,
        };
    }
    false
}

/// Direct O(1) write for hot built-in components (avoids full `describe()` traversal).
fn fast_prop_set(c: &mut dyn Component, a: &mut PropAccess<'_>) -> bool {
    let name = a.target;
    if let Some(x) = c.downcast_mut::<Camera>() {
        return match name {
            "fieldOfView" => fast_set_float(a, &mut x.field_of_view),
            "nearClip" => fast_set_float(a, &mut x.near_clip),
            "farClip" => fast_set_float(a, &mut x.far_clip),
            "orthographic" => fast_set_bool(a, &mut x.orthographic),
            "orthoSize" => fast_set_float(a, &mut x.ortho_size),
            "background" => fast_set_color(a, &mut x.background),
            "useSkybox" => {
                if matches!(a.kind, PropKind::Int | PropKind::Bool) {
                    let was_sky = x.clear_flags == CameraClear::Skybox as i32;
                    let sky = a.i != 0;
                    if sky != was_sky {
                        x.clear_flags = if sky { CameraClear::Skybox } else { CameraClear::SolidColor } as i32;
                    }
                    a.found = true;
                    true
                } else {
                    false
                }
            }
            "depth" => fast_set_int(a, &mut x.depth),
            "cullingMask" => fast_set_int(a, &mut x.culling_mask),
            "clearFlags" => fast_set_int(a, &mut x.clear_flags),
            "viewportPosition" => fast_set_vec2(a, &mut x.viewport_position),
            "viewportSize" => fast_set_vec2(a, &mut x.viewport_size),
            "targetTexture" => fast_set_str(a, &mut x.target_texture),
            "targetDisplay" => fast_set_int(a, &mut x.target_display),
            "useOcclusionCulling" => fast_set_bool(a, &mut x.use_occlusion_culling),
            "antialiasing" => fast_set_int(a, &mut x.antialiasing),
            "physicalCamera" => fast_set_bool(a, &mut x.physical),
            "focalLength" => fast_set_float(a, &mut x.focal_length),
            "sensorSize" => fast_set_vec2(a, &mut x.sensor_size),
            "lensShift" => fast_set_vec2(a, &mut x.lens_shift),
            "gateFit" => fast_set_int(a, &mut x.gate_fit),
            "aperture" => fast_set_float(a, &mut x.aperture),
            "focusDistance" => fast_set_float(a, &mut x.focus_distance),
            "iso" => fast_set_int(a, &mut x.iso),
            "shutterSpeed" => fast_set_float(a, &mut x.shutter_speed),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<Light>() {
        return match name {
            "type" => fast_set_int(a, &mut x.light_type),
            "color" => fast_set_color(a, &mut x.color),
            "intensity" => fast_set_float(a, &mut x.intensity),
            "range" => fast_set_float(a, &mut x.range),
            "spotAngle" => fast_set_float(a, &mut x.spot_angle),
            "innerSpotAngle" => fast_set_float(a, &mut x.inner_spot_angle),
            "shadows" => fast_set_bool(a, &mut x.shadows),
            "shadowStrength" => fast_set_float(a, &mut x.shadow_strength),
            "shadowBias" => fast_set_float(a, &mut x.shadow_bias),
            "lightmapping" => fast_set_int(a, &mut x.lightmapping),
            "areaSize" => fast_set_vec2(a, &mut x.area_size),
            "shadowRadius" => fast_set_float(a, &mut x.shadow_radius),
            "shadowAngle" => fast_set_float(a, &mut x.shadow_angle),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<MeshRenderer>() {
        return match name {
            "mesh" => fast_set_str(a, &mut x.mesh),
            "material" => fast_set_str(a, &mut x.material),
            "tint" => fast_set_color(a, &mut x.tint),
            "castShadows" => fast_set_bool(a, &mut x.cast_shadows),
            "receiveShadows" => fast_set_bool(a, &mut x.receive_shadows),
            "scaleInLightmap" => fast_set_float(a, &mut x.lightmap_scale),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<SkinnedMeshRenderer>() {
        return match name {
            "mesh" => fast_set_str(a, &mut x.mesh),
            "material" => fast_set_str(a, &mut x.material),
            "tint" => fast_set_color(a, &mut x.tint),
            "castShadows" => fast_set_bool(a, &mut x.cast_shadows),
            "receiveShadows" => fast_set_bool(a, &mut x.receive_shadows),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<SpriteRenderer>() {
        return match name {
            "sprite" => fast_set_str(a, &mut x.sprite),
            "color" => fast_set_color(a, &mut x.color),
            "flipX" => fast_set_bool(a, &mut x.flip_x),
            "flipY" => fast_set_bool(a, &mut x.flip_y),
            "sortingLayer" => fast_set_str(a, &mut x.sorting_layer),
            "sortingOrder" => fast_set_int(a, &mut x.sorting_order),
            "pixelsPerUnit" => fast_set_float(a, &mut x.pixels_per_unit),
            "columns" => fast_set_int(a, &mut x.columns),
            "rows" => fast_set_int(a, &mut x.rows),
            "frame" => fast_set_int(a, &mut x.frame),
            "pointFilter" => fast_set_bool(a, &mut x.point_filter),
            "drawMode" => fast_set_int(a, &mut x.draw_mode),
            "size" => fast_set_vec2(a, &mut x.size),
            "unlit" => fast_set_bool(a, &mut x.unlit),
            "material" => fast_set_str(a, &mut x.material),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<Rigidbody>() {
        return match name {
            "mass" => fast_set_float(a, &mut x.mass),
            "drag" => fast_set_float(a, &mut x.drag),
            "angularDrag" => fast_set_float(a, &mut x.angular_drag),
            "useGravity" => fast_set_bool(a, &mut x.use_gravity),
            "isKinematic" => fast_set_bool(a, &mut x.is_kinematic),
            "freezeRotation" => fast_set_bool(a, &mut x.freeze_rotation),
            "continuous" => fast_set_bool(a, &mut x.continuous),
            "freezePosX" => fast_set_bool(a, &mut x.freeze_position[0]),
            "freezePosY" => fast_set_bool(a, &mut x.freeze_position[1]),
            "freezePosZ" => fast_set_bool(a, &mut x.freeze_position[2]),
            "freezeRotX" => fast_set_bool(a, &mut x.freeze_rotation_axis[0]),
            "freezeRotY" => fast_set_bool(a, &mut x.freeze_rotation_axis[1]),
            "freezeRotZ" => fast_set_bool(a, &mut x.freeze_rotation_axis[2]),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<BoxCollider>() {
        return match name {
            "isTrigger" => fast_set_bool(a, &mut x.base.is_trigger),
            "center" => fast_set_vec3(a, &mut x.base.center),
            "friction" => fast_set_float(a, &mut x.base.friction),
            "bounciness" => fast_set_float(a, &mut x.base.bounciness),
            "size" => fast_set_vec3(a, &mut x.size),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<SphereCollider>() {
        return match name {
            "isTrigger" => fast_set_bool(a, &mut x.base.is_trigger),
            "center" => fast_set_vec3(a, &mut x.base.center),
            "friction" => fast_set_float(a, &mut x.base.friction),
            "bounciness" => fast_set_float(a, &mut x.base.bounciness),
            "radius" => fast_set_float(a, &mut x.radius),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<CapsuleCollider>() {
        return match name {
            "isTrigger" => fast_set_bool(a, &mut x.base.is_trigger),
            "center" => fast_set_vec3(a, &mut x.base.center),
            "friction" => fast_set_float(a, &mut x.base.friction),
            "bounciness" => fast_set_float(a, &mut x.base.bounciness),
            "radius" => fast_set_float(a, &mut x.radius),
            "height" => fast_set_float(a, &mut x.height),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<MeshCollider>() {
        return match name {
            "isTrigger" => fast_set_bool(a, &mut x.base.is_trigger),
            "center" => fast_set_vec3(a, &mut x.base.center),
            "friction" => fast_set_float(a, &mut x.base.friction),
            "bounciness" => fast_set_float(a, &mut x.base.bounciness),
            "mesh" => fast_set_str(a, &mut x.mesh),
            "convex" => fast_set_bool(a, &mut x.convex),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<CharacterController>() {
        return match name {
            "height" => fast_set_float(a, &mut x.height),
            "radius" => fast_set_float(a, &mut x.radius),
            "center" => fast_set_vec3(a, &mut x.center),
            "slopeLimit" => fast_set_float(a, &mut x.slope_limit),
            "stepOffset" => fast_set_float(a, &mut x.step_offset),
            "skinWidth" => fast_set_float(a, &mut x.skin_width),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<AudioSource>() {
        return match name {
            "clip" => fast_set_str(a, &mut x.clip),
            "volume" => fast_set_float(a, &mut x.volume),
            "pitch" => fast_set_float(a, &mut x.pitch),
            "loop" => fast_set_bool(a, &mut x.looping),
            "playOnAwake" => fast_set_bool(a, &mut x.play_on_awake),
            "group" => fast_set_str(a, &mut x.group),
            "spatialBlend" => fast_set_float(a, &mut x.spatial_blend),
            "minDistance" => fast_set_float(a, &mut x.min_distance),
            "maxDistance" => fast_set_float(a, &mut x.max_distance),
            "mute" => fast_set_bool(a, &mut x.mute),
            "priority" => fast_set_int(a, &mut x.priority),
            "dopplerLevel" => fast_set_float(a, &mut x.doppler_level),
            "rolloffMode" => fast_set_int(a, &mut x.rolloff_mode),
            "ignoreListenerPause" => fast_set_bool(a, &mut x.ignore_listener_pause),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<ParticleSystem>() {
        return match name {
            "duration" => fast_set_float(a, &mut x.duration),
            "looping" => fast_set_bool(a, &mut x.looping),
            "playOnAwake" => fast_set_bool(a, &mut x.play_on_awake),
            "rate" => fast_set_float(a, &mut x.rate),
            "burst" => fast_set_int(a, &mut x.burst),
            "maxParticles" => fast_set_int(a, &mut x.max_particles),
            "shape" => fast_set_int(a, &mut x.shape),
            "angle" => fast_set_float(a, &mut x.angle),
            "radius" => fast_set_float(a, &mut x.radius),
            "boxSize" => fast_set_vec3(a, &mut x.box_size),
            "lifetimeMin" => fast_set_float(a, &mut x.lifetime_min),
            "lifetimeMax" => fast_set_float(a, &mut x.lifetime_max),
            "speedMin" => fast_set_float(a, &mut x.speed_min),
            "speedMax" => fast_set_float(a, &mut x.speed_max),
            "sizeMin" => fast_set_float(a, &mut x.size_min),
            "sizeMax" => fast_set_float(a, &mut x.size_max),
            "rotationSpeed" => fast_set_float(a, &mut x.rotation_speed),
            "randomRotation" => fast_set_bool(a, &mut x.random_rotation),
            "startColor" => fast_set_color(a, &mut x.start_color),
            "endColor" => fast_set_color(a, &mut x.end_color),
            "sizeEnd" => fast_set_float(a, &mut x.size_end),
            "gravity" => fast_set_float(a, &mut x.gravity),
            "externalForces" => fast_set_float(a, &mut x.external_forces),
            "worldSpace" => fast_set_bool(a, &mut x.world_space),
            "texture" => fast_set_str(a, &mut x.texture),
            "blend" => fast_set_int(a, &mut x.blend),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<Animator>() {
        return match name {
            "controller" => fast_set_str(a, &mut x.controller),
            "clip" => fast_set_str(a, &mut x.clip),
            "character" => fast_set_str(a, &mut x.character),
            "speed" => fast_set_float(a, &mut x.speed),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<RectTransform>() {
        return match name {
            "anchorMin" => fast_set_vec2(a, &mut x.anchor_min),
            "anchorMax" => fast_set_vec2(a, &mut x.anchor_max),
            "pivot" => fast_set_vec2(a, &mut x.pivot),
            "anchoredPosition" => fast_set_vec2(a, &mut x.anchored_position),
            "sizeDelta" => fast_set_vec2(a, &mut x.size_delta),
            "rotation" => fast_set_float(a, &mut x.rotation),
            "scale" => fast_set_vec2(a, &mut x.scale),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<UIImage>() {
        return match name {
            "sprite" => fast_set_str(a, &mut x.sprite),
            "color" => fast_set_color(a, &mut x.color),
            "raycastTarget" => fast_set_bool(a, &mut x.raycast_target),
            "type" => fast_set_int(a, &mut x.image_type),
            "fillCenter" => fast_set_bool(a, &mut x.fill_center),
            "pixelsPerUnitMultiplier" => fast_set_float(a, &mut x.pixels_per_unit_multiplier),
            "fillAmount" => fast_set_float(a, &mut x.fill_amount),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<UIText>() {
        return match name {
            "text" => fast_set_str(a, &mut x.text),
            "font" => fast_set_str(a, &mut x.font),
            "fontSize" => fast_set_float(a, &mut x.font_size),
            "color" => fast_set_color(a, &mut x.color),
            "alignment" => fast_set_int(a, &mut x.alignment),
            "wrap" => fast_set_bool(a, &mut x.wrap),
            "raycastTarget" => fast_set_bool(a, &mut x.raycast_target),
            "richText" => fast_set_bool(a, &mut x.rich_text),
            "outlineEnabled" => fast_set_bool(a, &mut x.outline_enabled),
            "outlineColor" => fast_set_color(a, &mut x.outline_color),
            "outlineDistance" => fast_set_vec2(a, &mut x.outline_distance),
            "shadowEnabled" => fast_set_bool(a, &mut x.shadow_enabled),
            "shadowColor" => fast_set_color(a, &mut x.shadow_color),
            "shadowDistance" => fast_set_vec2(a, &mut x.shadow_distance),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<NavMeshAgent>() {
        return match name {
            "speed" => fast_set_float(a, &mut x.speed),
            "angularSpeed" => fast_set_float(a, &mut x.angular_speed),
            "acceleration" => fast_set_float(a, &mut x.acceleration),
            "stoppingDistance" => fast_set_float(a, &mut x.stopping_distance),
            "autoBraking" => fast_set_bool(a, &mut x.auto_braking),
            "radius" => fast_set_float(a, &mut x.radius),
            "height" => fast_set_float(a, &mut x.height),
            "baseOffset" => fast_set_float(a, &mut x.base_offset),
            "avoidancePriority" => fast_set_int(a, &mut x.avoidance_priority),
            "areaMask" => fast_set_int(a, &mut x.area_mask),
            "updatePosition" => fast_set_bool(a, &mut x.update_position),
            "updateRotation" => fast_set_bool(a, &mut x.update_rotation),
            "updateUpAxis" => fast_set_bool(a, &mut x.update_up_axis),
            "autoTraverseOffMeshLink" => fast_set_bool(a, &mut x.auto_traverse_off_mesh_link),
            "autoRepath" => fast_set_bool(a, &mut x.auto_repath),
            _ => false,
        };
    }
    if let Some(x) = c.downcast_mut::<Canvas>() {
        return match name {
            "renderMode" => fast_set_int(a, &mut x.render_mode),
            "worldCamera" => {
                let mut v = x.world_camera as i32;
                let ok = fast_set_int(a, &mut v);
                if ok {
                    x.world_camera = v as ObjectId;
                }
                ok
            }
            "planeDistance" => fast_set_float(a, &mut x.plane_distance),
            "sortingLayer" => fast_set_str(a, &mut x.sorting_layer),
            "sortOrder" => fast_set_int(a, &mut x.sort_order),
            "scaleMode" => fast_set_int(a, &mut x.scale_mode),
            "scaleFactor" => fast_set_float(a, &mut x.scale_factor),
            "referenceResolution" => fast_set_vec2(a, &mut x.reference_resolution),
            "screenMatchMode" => fast_set_int(a, &mut x.screen_match_mode),
            "match" => fast_set_float(a, &mut x.match_),
            _ => false,
        };
    }
    false
}

/// Runs the access on component (or Transform) `id`; false when there is no such component.
fn access(e: &Engine, id: ObjectId, a: &mut PropAccess<'_>) -> bool {
    if !a.set {
        let scene = e.scene().borrow();
        if let Some(entry) = scene.component(id) {
            if fast_prop_get(&entry.data, a) {
                return true;
            }
        } else if let Some(owner) = scene.component_owner(id) {
            let mut copy = *scene.transform(owner);
            copy.describe(a);
            return true;
        } else {
            return false;
        }
        drop(scene);
        // Fallback for uncommon/custom component types that only implement `describe`.
        let mut scene = e.scene().borrow_mut();
        return scene.inspect_component_untracked(id, |entry| entry.data.describe(a)).is_some();
    }
    let mut scene = e.scene().borrow_mut();
    if let Some(entry) = scene.component_mut(id) {
        if !fast_prop_set(&mut entry.data, a) {
            entry.data.describe(a);
        }
        return true;
    }
    let Some(owner) = scene.component_owner(id) else { return false };
    scene.transform_mut(owner).describe(a);
    true
}

/// Zero-allocation string property read (borrows directly from component without cloning into `PropAccess.s`).
unsafe fn get_str_into(e: &Engine, id: ObjectId, name: &str, buf: *mut c_char, cap: i32) -> i32 {
    {
        let scene = e.scene().borrow();
        if let Some(entry) = scene.component(id) {
            if let Some(s) = fast_prop_get_str(&entry.data, name) {
                // SAFETY: caller provides `cap` bytes.
                return unsafe { copy_str(s, buf, cap) };
            }
        } else {
            return -1;
        }
    }
    match get_by_name(e, id, name, PropKind::Str) {
        // SAFETY: caller provides `cap` bytes.
        Some(a) if a.found => unsafe { copy_str(&a.s, buf, cap) },
        _ => -1,
    }
}

/// Borrowed UTF-8 slice of a NUL-terminated C string without heap allocation (empty on null/invalid UTF-8).
unsafe fn cstr_borrowed<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    // SAFETY: caller guarantees NUL-terminated C string valid for `'a`.
    unsafe { std::ffi::CStr::from_ptr(p) }.to_str().unwrap_or("")
}

/// Get: the filled access when the component exists (`found` tells whether the property does).
fn get_by_name<'a>(e: &Engine, id: ObjectId, name: &'a str, kind: PropKind) -> Option<PropAccess<'a>> {
    let mut a = PropAccess::new(name, kind, false);
    access(e, id, &mut a).then_some(a)
}

fn set_by_name(e: &Engine, id: ObjectId, name: &str, kind: PropKind, fill: impl FnOnce(&mut PropAccess<'_>)) -> i32 {
    let mut a = PropAccess::new(name, kind, true);
    fill(&mut a);
    (access(e, id, &mut a) && a.found) as i32
}

/// Get: the filled access when the component exists (`found` tells whether the property does).
fn get<'a>(e: &Engine, id: ObjectId, name: *const c_char, kind: PropKind) -> Option<PropAccess<'a>> {
    // SAFETY: NUL-terminated property name.
    get_by_name(e, id, unsafe { cstr_borrowed(name) }, kind)
}

fn set(e: &Engine, id: ObjectId, name: *const c_char, kind: PropKind, fill: impl FnOnce(&mut PropAccess<'_>)) -> i32 {
    // SAFETY: NUL-terminated property name.
    set_by_name(e, id, unsafe { cstr_borrowed(name) }, kind, fill)
}

unsafe extern "C" fn prop_key(name: *const c_char) -> i32 {
    // SAFETY: NUL-terminated property name.
    intern_prop_key(unsafe { cstr_borrowed(name) })
}

unsafe extern "C" fn prop_get_k(
    comp: u32,
    key: i32,
    kind: i32,
    out_f: *mut f32,
    out_i: *mut i32,
    buf: *mut c_char,
    cap: i32,
) -> i32 {
    let fallback = if kind == 5 { -1 } else { 0 };
    let Some(prop_kind) = prop_kind_from_code(kind) else {
        return fallback;
    };
    let Some(name) = resolve_prop_key(key) else {
        return fallback;
    };
    bridge("prop_get_k", fallback, |e| {
        if prop_kind == PropKind::Str {
            // SAFETY: `cap` bytes.
            return unsafe { get_str_into(e, comp, name, buf, cap) };
        }
        match get_by_name(e, comp, name, prop_kind) {
            Some(a) if a.found => match prop_kind {
                PropKind::Float => {
                    // SAFETY: one float or null.
                    unsafe { write(out_f, &[a.f]) };
                    1
                }
                PropKind::Int | PropKind::Bool => {
                    if !out_i.is_null() {
                        // SAFETY: one int.
                        unsafe { *out_i = a.i };
                    }
                    1
                }
                PropKind::Vec3 => {
                    // SAFETY: three floats or null.
                    unsafe { write3(out_f, a.v) };
                    1
                }
                PropKind::Color => {
                    // SAFETY: four floats or null.
                    unsafe { write(out_f, &[a.c.r, a.c.g, a.c.b, a.c.a]) };
                    1
                }
                PropKind::Str => unreachable!(),
            },
            _ => fallback,
        }
    })
}

unsafe extern "C" fn prop_set_k(
    comp: u32,
    key: i32,
    kind: i32,
    val_f: *const f32,
    val_i: i32,
    s: *const c_char,
) -> i32 {
    let Some(prop_kind) = prop_kind_from_code(kind) else {
        return 0;
    };
    let Some(name) = resolve_prop_key(key) else {
        return 0;
    };
    bridge("prop_set_k", 0, |e| match prop_kind {
        PropKind::Float => {
            if val_f.is_null() {
                return 0;
            }
            // SAFETY: one float.
            let v = unsafe { *val_f };
            set_by_name(e, comp, name, PropKind::Float, |a| a.f = v)
        }
        PropKind::Int | PropKind::Bool => set_by_name(e, comp, name, prop_kind, |a| a.i = val_i),
        PropKind::Vec3 => {
            // SAFETY: three floats.
            let v = unsafe { read3(val_f) };
            set_by_name(e, comp, name, PropKind::Vec3, |a| a.v = v)
        }
        PropKind::Color => {
            // SAFETY: four floats.
            let c = unsafe { read_color(val_f) };
            set_by_name(e, comp, name, PropKind::Color, |a| a.c = c)
        }
        PropKind::Str => {
            // SAFETY: NUL-terminated value.
            let val = unsafe { text(s) };
            set_by_name(e, comp, name, PropKind::Str, |a| a.s = val)
        }
    })
}

unsafe extern "C" fn prop_get_float(comp: u32, name: *const c_char, out: *mut f32) -> i32 {
    bridge("prop_get_float", 0, |e| match get(e, comp, name, PropKind::Float) {
        Some(a) if a.found => {
            // SAFETY: one float.
            unsafe { write(out, &[a.f]) };
            1
        }
        _ => 0,
    })
}
unsafe extern "C" fn prop_set_float(comp: u32, name: *const c_char, v: f32) -> i32 {
    bridge("prop_set_float", 0, |e| set(e, comp, name, PropKind::Float, |a| a.f = v))
}
unsafe extern "C" fn prop_get_int(comp: u32, name: *const c_char, out: *mut i32) -> i32 {
    bridge("prop_get_int", 0, |e| match get(e, comp, name, PropKind::Int) {
        Some(a) if a.found => {
            if !out.is_null() {
                // SAFETY: one int.
                unsafe { *out = a.i };
            }
            1
        }
        _ => 0,
    })
}
unsafe extern "C" fn prop_set_int(comp: u32, name: *const c_char, v: i32) -> i32 {
    bridge("prop_set_int", 0, |e| set(e, comp, name, PropKind::Int, |a| a.i = v))
}
unsafe extern "C" fn prop_get_bool(comp: u32, name: *const c_char, out: *mut i32) -> i32 {
    bridge("prop_get_bool", 0, |e| match get(e, comp, name, PropKind::Bool) {
        Some(a) if a.found => {
            if !out.is_null() {
                // SAFETY: one int.
                unsafe { *out = a.i };
            }
            1
        }
        _ => 0,
    })
}
unsafe extern "C" fn prop_set_bool(comp: u32, name: *const c_char, v: i32) -> i32 {
    bridge("prop_set_bool", 0, |e| set(e, comp, name, PropKind::Bool, |a| a.i = v))
}
unsafe extern "C" fn prop_get_vec3(comp: u32, name: *const c_char, out: *mut f32) -> i32 {
    bridge("prop_get_vec3", 0, |e| match get(e, comp, name, PropKind::Vec3) {
        Some(a) if a.found => {
            // SAFETY: three floats.
            unsafe { write3(out, a.v) };
            1
        }
        _ => 0,
    })
}
unsafe extern "C" fn prop_set_vec3(comp: u32, name: *const c_char, v: *const f32) -> i32 {
    bridge("prop_set_vec3", 0, |e| {
        // SAFETY: three floats.
        let v = unsafe { read3(v) };
        set(e, comp, name, PropKind::Vec3, |a| a.v = v)
    })
}
unsafe extern "C" fn prop_get_color(comp: u32, name: *const c_char, out: *mut f32) -> i32 {
    bridge("prop_get_color", 0, |e| match get(e, comp, name, PropKind::Color) {
        Some(a) if a.found => {
            // SAFETY: four floats.
            unsafe { write(out, &[a.c.r, a.c.g, a.c.b, a.c.a]) };
            1
        }
        _ => 0,
    })
}
unsafe extern "C" fn prop_set_color(comp: u32, name: *const c_char, v: *const f32) -> i32 {
    bridge("prop_set_color", 0, |e| {
        // SAFETY: four floats.
        let c = unsafe { read_color(v) };
        set(e, comp, name, PropKind::Color, |a| a.c = c)
    })
}
/// The string length, -1 when the component or the property does not exist.
unsafe extern "C" fn prop_get_string(comp: u32, name: *const c_char, buf: *mut c_char, cap: i32) -> i32 {
    bridge("prop_get_string", -1, |e| {
        // SAFETY: NUL-terminated property name and `cap` output bytes.
        unsafe { get_str_into(e, comp, cstr_borrowed(name), buf, cap) }
    })
}
unsafe extern "C" fn prop_set_string(comp: u32, name: *const c_char, v: *const c_char) -> i32 {
    bridge("prop_set_string", 0, |e| {
        // SAFETY: NUL-terminated value.
        let s = unsafe { text(v) };
        set(e, comp, name, PropKind::Str, |a| a.s = s)
    })
}

// ---- game objects ----------------------------------------------------------------------------------------------

fn alive(s: &Scene, id: ObjectId) -> Option<ObjectId> {
    (id != 0 && s.is_alive(id)).then_some(id)
}

unsafe extern "C" fn go_create(name: *const c_char, parent: u32) -> u32 {
    bridge("go_create", 0, |e| {
        // SAFETY: NUL-terminated name (or null).
        let name = unsafe { arg(name) }.map_or_else(|| "GameObject".to_owned(), |s| s.into_owned());
        let mut s = e.scene().borrow_mut();
        let p = alive(&s, parent);
        s.create(&name, p)
    })
}

unsafe extern "C" fn go_create_primitive(kind: i32) -> u32 {
    const NAMES: [&str; 6] = ["Cube", "Sphere", "Capsule", "Cylinder", "Plane", "Quad"];
    bridge("go_create_primitive", 0, |e| {
        let Some(&name) = usize::try_from(kind).ok().and_then(|i| NAMES.get(i)) else { return 0 };
        let mut s = e.scene().borrow_mut();
        let go = s.create(name, None);
        if let Some(mr) = s.add_component(go, "MeshRenderer")
            && let Some(m) = s.get_as_mut::<MeshRenderer>(mr)
        {
            m.mesh = format!("builtin:{name}");
        }
        add_primitive_collider(&mut s, go, name);
        go
    })
}

unsafe extern "C" fn go_destroy(id: u32) {
    bridge("go_destroy", (), |e| {
        let mut s = e.scene().borrow_mut();
        if s.is_alive(id) {
            s.destroy(id);
        }
    })
}

unsafe extern "C" fn go_exists(id: u32) -> i32 {
    bridge("go_exists", 0, |e| e.scene().borrow().is_alive(id) as i32)
}

unsafe extern "C" fn go_get_name(id: u32, buf: *mut c_char, cap: i32) -> i32 {
    bridge("go_get_name", 0, |e| {
        let s = e.scene().borrow();
        // SAFETY: `cap` bytes.
        unsafe { copy_str(s.get(id).map_or("", |g| g.name.as_str()), buf, cap) }
    })
}
unsafe extern "C" fn go_set_name(id: u32, name: *const c_char) {
    bridge("go_set_name", (), |e| {
        // SAFETY: NUL-terminated name.
        let n = unsafe { text(name) };
        if let Some(g) = e.scene().borrow_mut().get_mut(id) {
            g.name = n;
        }
    })
}
unsafe extern "C" fn go_get_tag(id: u32, buf: *mut c_char, cap: i32) -> i32 {
    bridge("go_get_tag", 0, |e| {
        let s = e.scene().borrow();
        // SAFETY: `cap` bytes.
        unsafe { copy_str(s.get(id).map_or("", |g| g.tag.as_str()), buf, cap) }
    })
}
unsafe extern "C" fn go_set_tag(id: u32, tag: *const c_char) {
    bridge("go_set_tag", (), |e| {
        // SAFETY: NUL-terminated tag (or null).
        let t = unsafe { arg(tag) }.map_or_else(|| "Untagged".to_owned(), |s| s.into_owned());
        if let Some(g) = e.scene().borrow_mut().get_mut(id) {
            g.tag = t;
        }
    })
}
unsafe extern "C" fn go_get_layer(id: u32) -> i32 {
    bridge("go_get_layer", 0, |e| e.scene().borrow().get(id).map_or(0, |g| g.layer))
}
unsafe extern "C" fn go_set_layer(id: u32, layer: i32) {
    bridge("go_set_layer", (), |e| {
        if let Some(g) = e.scene().borrow_mut().get_mut(id) {
            g.layer = layer;
        }
    })
}
unsafe extern "C" fn go_get_active_self(id: u32) -> i32 {
    bridge("go_get_active_self", 0, |e| e.scene().borrow().get(id).is_some_and(|g| g.active_self()) as i32)
}
unsafe extern "C" fn go_get_active_in_hierarchy(id: u32) -> i32 {
    bridge("go_get_active_in_hierarchy", 0, |e| e.scene().borrow().active_in_hierarchy(id) as i32)
}
/// While playing, the scripts below `id` get Awake / OnEnable / OnDisable before this returns (Start waits for the
/// next frame), as in Unity.
unsafe extern "C" fn go_set_active(id: u32, active: i32) {
    bridge("go_set_active", (), |e| {
        let scripts = {
            let mut s = e.scene().borrow_mut();
            if s.get(id).is_none_or(|g| g.active_self() == (active != 0)) {
                return;
            }
            s.set_active(id, active != 0);
            scripts_below(&s, id)
        };
        e.scripts().sync_components(e.scene(), &scripts);
    })
}

/// Script components of `root` and its descendants.
fn scripts_below(s: &Scene, root: ObjectId) -> Vec<ObjectId> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(go) = stack.pop() {
        let Some(g) = s.get(go) else { continue };
        out.extend(g.components().iter().copied().filter(|&c| s.get_as::<ScriptComponent>(c).is_some()));
        stack.extend(g.children().iter().copied());
    }
    out
}

unsafe extern "C" fn go_find(name: *const c_char) -> u32 {
    bridge("go_find", 0, |e| {
        // SAFETY: NUL-terminated name.
        let Some(n) = (unsafe { arg(name) }) else { return 0 };
        e.scene().borrow().find_by_name(&n).unwrap_or(0)
    })
}

unsafe extern "C" fn go_find_with_tag(tag: *const c_char) -> u32 {
    bridge("go_find_with_tag", 0, |e| {
        // SAFETY: NUL-terminated tag.
        let Some(t) = (unsafe { arg(tag) }) else { return 0 };
        let s = e.scene().borrow();
        s.objects()
            .iter()
            .copied()
            .find(|&g| s.get(g).is_some_and(|o| o.tag == t) && s.active_in_hierarchy(g))
            .unwrap_or(0)
    })
}

/// Clones `id` with its subtree. A clone at the scene root keeps the original's world pose. Scripts on the clone
/// get Awake / OnEnable before this returns.
unsafe extern "C" fn go_instantiate(id: u32, parent: u32) -> u32 {
    bridge("go_instantiate", 0, |e| {
        let clone = {
            let mut s = e.scene().borrow_mut();
            if !s.is_alive(id) {
                return 0;
            }
            let p = alive(&s, parent);
            let world = s.local_to_world(id);
            let Some(clone) = SceneSerializer::clone_subtree(&mut s, id, p, true) else { return 0 };
            if p.is_none() {
                let (t, q, sc) = world.decompose();
                let mut tr = s.transform_mut(clone);
                tr.local_position = t;
                tr.local_rotation = q;
                tr.local_scale = sc;
            }
            clone
        };
        e.scripts().flush_pending(e.scene());
        clone
    })
}

/// The Transform counts as the first component.
unsafe extern "C" fn go_component_count(id: u32) -> i32 {
    bridge("go_component_count", 0, |e| e.scene().borrow().get(id).map_or(0, |g| g.components().len() as i32 + 1))
}

unsafe extern "C" fn go_component_at(id: u32, index: i32) -> u32 {
    bridge("go_component_at", 0, |e| {
        let s = e.scene().borrow();
        let Some(g) = s.get(id) else { return 0 };
        match index {
            0 => s.transform(id).id,
            i if i > 0 => g.components().get(i as usize - 1).copied().unwrap_or(0),
            _ => 0,
        }
    })
}

unsafe extern "C" fn go_add_component(id: u32, type_name: *const c_char) -> u32 {
    bridge("go_add_component", 0, |e| {
        // SAFETY: NUL-terminated type name.
        let Some(t) = (unsafe { arg(type_name) }) else { return 0 };
        let mut s = e.scene().borrow_mut();
        if !s.is_alive(id) {
            return 0;
        }
        s.add_component(id, &t).unwrap_or(0)
    })
}

/// Adds a script component; while playing, its Awake / OnEnable run before this returns.
unsafe extern "C" fn go_add_script(id: u32, script_type: *const c_char) -> u32 {
    bridge("go_add_script", 0, |e| {
        // SAFETY: NUL-terminated type name.
        let Some(t) = (unsafe { arg(script_type) }) else { return 0 };
        let comp = {
            let mut s = e.scene().borrow_mut();
            if !s.is_alive(id) {
                return 0;
            }
            let Some(c) = s.add_component(id, "Script") else { return 0 };
            if let Some(sc) = s.get_as_mut::<ScriptComponent>(c) {
                sc.script_type = t.into_owned();
            }
            c
        };
        e.scripts().flush_pending(e.scene());
        comp
    })
}

// ---- components ------------------------------------------------------------------------------------------------

unsafe extern "C" fn comp_get_type(comp: u32, buf: *mut c_char, cap: i32) -> i32 {
    bridge("comp_get_type", 0, |e| {
        let s = e.scene().borrow();
        let name = match s.component(comp) {
            Some(c) => c.data.type_name(),
            None if s.component_owner(comp).is_some() => Transform::TYPE_NAME,
            None => "",
        };
        // SAFETY: `cap` bytes.
        unsafe { copy_str(name, buf, cap) }
    })
}

unsafe extern "C" fn comp_get_script_type(comp: u32, buf: *mut c_char, cap: i32) -> i32 {
    bridge("comp_get_script_type", 0, |e| {
        let s = e.scene().borrow();
        let t = s.get_as::<ScriptComponent>(comp).map_or("", |sc| sc.script_type.as_str());
        // SAFETY: `cap` bytes.
        unsafe { copy_str(t, buf, cap) }
    })
}

unsafe extern "C" fn comp_get_game_object(comp: u32) -> u32 {
    bridge("comp_get_game_object", 0, |e| e.scene().borrow().component_owner(comp).unwrap_or(0))
}

/// Removes a component (not the Transform).
unsafe extern "C" fn comp_destroy(comp: u32) {
    bridge("comp_destroy", (), |e| e.scene().borrow_mut().remove_component(comp))
}

unsafe extern "C" fn comp_get_enabled(comp: u32) -> i32 {
    bridge("comp_get_enabled", 0, |e| {
        let s = e.scene().borrow();
        match s.component(comp) {
            Some(c) => c.enabled as i32,
            None => s.component_owner(comp).is_some() as i32, // the Transform is always enabled
        }
    })
}

/// A script's OnEnable / OnDisable runs before this returns while playing.
unsafe extern "C" fn comp_set_enabled(comp: u32, enabled: i32) {
    bridge("comp_set_enabled", (), |e| {
        let script = {
            let mut s = e.scene().borrow_mut();
            let Some(c) = s.component_mut(comp) else { return };
            c.enabled = enabled != 0;
            s.get_as::<ScriptComponent>(comp).is_some()
        };
        if script {
            e.scripts().sync_components(e.scene(), &[comp]);
        }
    })
}

// ---- transforms (addressed by game object) ---------------------------------------------------------------------

/// Runs `f` on the scene (immutable borrow) when `go` is alive.
#[inline]
fn with_go_ref<R>(e: &Engine, go: ObjectId, f: impl FnOnce(&Scene) -> R) -> Option<R> {
    let s = e.scene().borrow();
    if !s.is_alive(go) {
        return None;
    }
    Some(f(&s))
}

/// Runs `f` on the scene when `go` is alive.
fn with_go<R>(e: &Engine, go: ObjectId, f: impl FnOnce(&mut Scene) -> R) -> Option<R> {
    let mut s = e.scene().borrow_mut();
    if !s.is_alive(go) {
        return None;
    }
    Some(f(&mut s))
}

unsafe extern "C" fn tf_get_position(go: u32, out: *mut f32) {
    bridge("tf_get_position", (), |e| {
        if let Some(p) = with_go_ref(e, go, |s| s.position(go)) {
            // SAFETY: three floats.
            unsafe { write3(out, p) };
        }
    })
}
unsafe extern "C" fn tf_set_position(go: u32, v: *const f32) {
    bridge("tf_set_position", (), |e| {
        // SAFETY: three floats.
        let p = unsafe { read3(v) };
        with_go(e, go, |s| s.set_position(go, p));
    })
}
unsafe extern "C" fn tf_get_local_position(go: u32, out: *mut f32) {
    bridge("tf_get_local_position", (), |e| {
        if let Some(p) = with_go_ref(e, go, |s| s.transform(go).local_position) {
            // SAFETY: three floats.
            unsafe { write3(out, p) };
        }
    })
}
unsafe extern "C" fn tf_set_local_position(go: u32, v: *const f32) {
    bridge("tf_set_local_position", (), |e| {
        // SAFETY: three floats.
        let p = unsafe { read3(v) };
        with_go(e, go, |s| s.transform_mut(go).local_position = p);
    })
}
unsafe extern "C" fn tf_get_rotation(go: u32, out: *mut f32) {
    bridge("tf_get_rotation", (), |e| {
        if let Some(q) = with_go_ref(e, go, |s| s.rotation(go)) {
            // SAFETY: four floats.
            unsafe { write(out, &[q.x, q.y, q.z, q.w]) };
        }
    })
}
unsafe extern "C" fn tf_set_rotation(go: u32, v: *const f32) {
    bridge("tf_set_rotation", (), |e| {
        // SAFETY: four floats.
        let q = unsafe { read_quat(v) }.normalized();
        with_go(e, go, |s| s.set_rotation(go, q));
    })
}
unsafe extern "C" fn tf_get_local_rotation(go: u32, out: *mut f32) {
    bridge("tf_get_local_rotation", (), |e| {
        if let Some(q) = with_go_ref(e, go, |s| s.transform(go).local_rotation) {
            // SAFETY: four floats.
            unsafe { write(out, &[q.x, q.y, q.z, q.w]) };
        }
    })
}
unsafe extern "C" fn tf_set_local_rotation(go: u32, v: *const f32) {
    bridge("tf_set_local_rotation", (), |e| {
        // SAFETY: four floats.
        let q = unsafe { read_quat(v) }.normalized();
        with_go(e, go, |s| s.transform_mut(go).local_rotation = q);
    })
}
unsafe extern "C" fn tf_get_local_scale(go: u32, out: *mut f32) {
    bridge("tf_get_local_scale", (), |e| {
        if let Some(v) = with_go_ref(e, go, |s| s.transform(go).local_scale) {
            // SAFETY: three floats.
            unsafe { write3(out, v) };
        }
    })
}
unsafe extern "C" fn tf_set_local_scale(go: u32, v: *const f32) {
    bridge("tf_set_local_scale", (), |e| {
        // SAFETY: three floats.
        let v = unsafe { read3(v) };
        with_go(e, go, |s| s.transform_mut(go).local_scale = v);
    })
}
unsafe extern "C" fn tf_get_lossy_scale(go: u32, out: *mut f32) {
    bridge("tf_get_lossy_scale", (), |e| {
        if let Some(v) = with_go_ref(e, go, |s| s.lossy_scale(go)) {
            // SAFETY: three floats.
            unsafe { write3(out, v) };
        }
    })
}
/// Bulk read for the ECS: `n` objects, 8 floats and one state byte each (see `NativeApi::tf_read_many`).
unsafe extern "C" fn tf_read_many(ids: *const u32, n: i32, out: *mut f32, state: *mut u8) {
    bridge("tf_read_many", (), |e| {
        if n <= 0 {
            return;
        }
        // SAFETY: the caller passes n ids, 8n floats and n state bytes.
        let (ids, out, state) = unsafe {
            (
                std::slice::from_raw_parts(ids, n as usize),
                std::slice::from_raw_parts_mut(out.cast::<[f32; 8]>(), n as usize),
                std::slice::from_raw_parts_mut(state, n as usize),
            )
        };
        let s = e.scene().borrow();
        for ((&go, o), st) in ids.iter().zip(out.iter_mut()).zip(state.iter_mut()) {
            let Some(g) = s.get(go) else {
                *st = 0;
                continue;
            };
            *st = if s.active_in_hierarchy_of(g) { 1 } else { 2 };
            let (p, q, scale) = s.world_pose_at_slot(g.transform_slot());
            *o = [p.x, p.y, p.z, scale, q.x, q.y, q.z, q.w];
        }
    })
}
/// Bulk write for the ECS (see `NativeApi::tf_write_many`); dead objects are skipped.
unsafe extern "C" fn tf_write_many(ids: *const u32, n: i32, data: *const f32) {
    bridge("tf_write_many", (), |e| {
        if n <= 0 {
            return;
        }
        // SAFETY: the caller passes n ids and 8n floats.
        let (ids, data) = unsafe {
            (
                std::slice::from_raw_parts(ids, n as usize),
                std::slice::from_raw_parts(data.cast::<[f32; 8]>(), n as usize),
            )
        };
        let mut s = e.scene().borrow_mut();
        for (&go, d) in ids.iter().zip(data) {
            let Some(slot) = s.get(go).map(|g| g.transform_slot()) else { continue };
            // The world scale before the move (the rotation adds bit noise to it): only a real change rescales (and
            // so rebuilds physics bodies). Compute local pose up front so position, rotation and scale share one
            // `transform_mut` guard (single `record_before` and `mark_dirty`).
            let old = s.world_pose_at_slot(slot).2;
            let wp = Vec3::new(d[0], d[1], d[2]);
            let wq = Quat::new(d[4], d[5], d[6], d[7]).normalized();
            let (lp, lq) = match s.transform(go).parent() {
                Some(parent) => (
                    s.local_to_world(parent).inverse().transform_point(wp),
                    (s.rotation(parent).inverse() * wq).normalized(),
                ),
                None => (wp, wq),
            };
            let rescale = (d[3] - old).abs() > old.abs() * 1e-5;
            let mut t = s.transform_mut(go);
            t.local_position = lp;
            t.local_rotation = lq;
            if rescale {
                t.local_scale = if old != 0.0 { t.local_scale * (d[3] / old) } else { Vec3::new(d[3], d[3], d[3]) };
            }
        }
    })
}
/// ECS rendering: the scene's instance batches (see `NativeApi::render_instances`).
unsafe extern "C" fn render_instances(refs: *const u8, batches: *const i32, count: i32, matrices: *const f32) {
    bridge("render_instances", (), |e| {
        let count = count.max(0) as usize;
        // SAFETY: the caller passes `count` batches of four ints, two NUL-terminated strings per batch and 16 floats per
        // instance.
        let infos =
            if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(batches.cast::<[i32; 4]>(), count) } };
        let total: usize = infos.iter().map(|b| b[0].max(0) as usize).sum();
        let all = if total == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(matrices.cast::<[[f32; 4]; 4]>(), total) }
        };
        let mut text = refs;
        let mut next = || {
            // SAFETY: see above.
            let s = unsafe { std::ffi::CStr::from_ptr(text.cast()) };
            text = unsafe { text.add(s.to_bytes().len() + 1) };
            s.to_string_lossy().into_owned()
        };
        let mut s = e.scene().borrow_mut();
        // The same batches with other matrices: only the moved chunks change (the renderer keeps the rest).
        let mut same = entity_moves() && s.instances().len() == count;
        let mut probe = refs;
        for (b, old) in infos.iter().zip(s.instances()) {
            if !same {
                break;
            }
            // SAFETY: see above.
            let (mesh, material) = unsafe {
                let mesh = std::ffi::CStr::from_ptr(probe.cast());
                probe = probe.add(mesh.to_bytes().len() + 1);
                let material = std::ffi::CStr::from_ptr(probe.cast());
                probe = probe.add(material.to_bytes().len() + 1);
                (mesh, material)
            };
            same = old.matrices.len() == b[0].max(0) as usize
                && old.layer == b[1]
                && old.cast_shadows == (b[2] & 1 != 0)
                && old.receive_shadows == (b[2] & 2 != 0)
                && old.mesh.as_bytes() == mesh.to_bytes()
                && old.material.as_bytes() == material.to_bytes();
        }
        if same {
            let mut at = 0;
            for (k, b) in infos.iter().enumerate() {
                let n = b[0].max(0) as usize;
                // SAFETY: matrices are plain [[f32; 4]; 4].
                let matrices = unsafe { std::slice::from_raw_parts(all[at..].as_ptr().cast::<Mat4>(), n) };
                s.move_instances(k, 0, matrices);
                at += n;
            }
            return;
        }
        // The previous batches' matrix buffers are reused: fresh large allocations each frame cost page faults.
        let mut spare: Vec<Vec<Mat4>> = s.set_instances(Vec::new()).into_iter().map(|b| b.matrices).collect();
        let mut out = Vec::with_capacity(count);
        let mut at = 0;
        for b in infos {
            let n = b[0].max(0) as usize;
            let (mesh, material) = (next(), next());
            let mut matrices = spare.pop().unwrap_or_default();
            matrices.clear();
            matrices.extend(all[at..at + n].iter().map(|&m| Mat4 { m }));
            out.push(InstanceBatch {
                mesh,
                material,
                matrices,
                tints: Vec::new(),
                lods: Vec::new(),
                layer: b[1],
                cast_shadows: b[2] & 1 != 0,
                receive_shadows: b[2] & 2 != 0,
                shadow_distance: 0.0,
                shadow_lod_bias: 0,
                shadow_proxy_mesh: String::new(),
            });
            at += n;
        }
        s.set_instances(out);
    })
}
/// Whether moved ECS instances only update their chunks; ZENGINE_ENTITY_MOVES=0 sets all batches anew instead (for
/// A/B, backlog A-6).
fn entity_moves() -> bool {
    static MOVES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MOVES.get_or_init(|| std::env::var("ZENGINE_ENTITY_MOVES").map_or(true, |v| v != "0"))
}
/// ECS rendering: moved instances of the scene's batches (see `NativeApi::move_instances`).
unsafe extern "C" fn move_instances(ranges: *const i32, count: i32, matrices: *const f32) -> i32 {
    bridge("move_instances", 0, |e| {
        if !entity_moves() {
            return 0;
        }
        let count = count.max(0) as usize;
        // SAFETY: the caller passes `count` ranges of three ints and 16 floats per instance of them.
        let ranges =
            if count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(ranges.cast::<[i32; 3]>(), count) } };
        let total: usize = ranges.iter().map(|r| r[2].max(0) as usize).sum();
        let all =
            if total == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(matrices.cast::<Mat4>(), total) } };
        let mut s = e.scene().borrow_mut();
        let fits = |r: &[i32; 3]| {
            let (b, first, n) = (r[0], r[1], r[2]);
            b >= 0
                && first >= 0
                && n >= 0
                && s.instances().get(b as usize).is_some_and(|b| (first + n) as usize <= b.matrices.len())
        };
        if !ranges.iter().all(fits) {
            return 0;
        }
        let mut at = 0;
        for r in ranges {
            let n = r[2] as usize;
            s.move_instances(r[0] as usize, r[1] as usize, &all[at..at + n]);
            at += n;
        }
        1
    })
}
unsafe extern "C" fn tf_get_parent(go: u32) -> u32 {
    bridge("tf_get_parent", 0, |e| with_go_ref(e, go, |s| s.transform(go).parent()).flatten().unwrap_or(0))
}
unsafe extern "C" fn tf_set_parent(go: u32, parent: u32, keep_world: i32) {
    bridge("tf_set_parent", (), |e| {
        with_go(e, go, |s| {
            let p = alive(s, parent);
            s.set_parent(go, p, keep_world != 0, None);
        });
    })
}
unsafe extern "C" fn tf_child_count(go: u32) -> i32 {
    bridge("tf_child_count", 0, |e| with_go_ref(e, go, |s| s.transform(go).children().len() as i32).unwrap_or(0))
}
unsafe extern "C" fn tf_get_child(go: u32, index: i32) -> u32 {
    bridge("tf_get_child", 0, |e| {
        with_go_ref(e, go, |s| usize::try_from(index).ok().and_then(|i| s.transform(go).children().get(i).copied()))
            .flatten()
            .unwrap_or(0)
    })
}
unsafe extern "C" fn tf_sibling_index(go: u32) -> i32 {
    bridge("tf_sibling_index", 0, |e| with_go_ref(e, go, |s| s.sibling_index(go)).flatten().map_or(0, |i| i as i32))
}

// ---- scene -----------------------------------------------------------------------------------------------------

unsafe extern "C" fn scene_load(path: *const c_char) {
    bridge("scene_load", (), |e| {
        // SAFETY: NUL-terminated path.
        if let Some(p) = unsafe { arg(path) } {
            e.request_scene_load(&p);
        }
    })
}
unsafe extern "C" fn scene_object_count() -> i32 {
    bridge("scene_object_count", 0, |e| e.scene().borrow().objects().len() as i32)
}
unsafe extern "C" fn scene_object_at(index: i32) -> u32 {
    bridge("scene_object_at", 0, |e| {
        let s = e.scene().borrow();
        usize::try_from(index).ok().and_then(|i| s.objects().get(i).copied()).unwrap_or(0)
    })
}

pub(super) fn fill(a: &mut NativeApi) {
    a.go_create = Some(go_create);
    a.go_create_primitive = Some(go_create_primitive);
    a.go_destroy = Some(go_destroy);
    a.go_exists = Some(go_exists);
    a.go_get_name = Some(go_get_name);
    a.go_set_name = Some(go_set_name);
    a.go_get_tag = Some(go_get_tag);
    a.go_set_tag = Some(go_set_tag);
    a.go_get_layer = Some(go_get_layer);
    a.go_set_layer = Some(go_set_layer);
    a.go_get_active_self = Some(go_get_active_self);
    a.go_get_active_in_hierarchy = Some(go_get_active_in_hierarchy);
    a.go_set_active = Some(go_set_active);
    a.go_find = Some(go_find);
    a.go_find_with_tag = Some(go_find_with_tag);
    a.go_instantiate = Some(go_instantiate);
    a.go_component_count = Some(go_component_count);
    a.go_component_at = Some(go_component_at);
    a.go_add_component = Some(go_add_component);
    a.go_add_script = Some(go_add_script);
    a.comp_get_type = Some(comp_get_type);
    a.comp_get_script_type = Some(comp_get_script_type);
    a.comp_get_game_object = Some(comp_get_game_object);
    a.comp_destroy = Some(comp_destroy);
    a.comp_get_enabled = Some(comp_get_enabled);
    a.comp_set_enabled = Some(comp_set_enabled);
    a.prop_get_float = Some(prop_get_float);
    a.prop_set_float = Some(prop_set_float);
    a.prop_get_int = Some(prop_get_int);
    a.prop_set_int = Some(prop_set_int);
    a.prop_get_bool = Some(prop_get_bool);
    a.prop_set_bool = Some(prop_set_bool);
    a.prop_get_vec3 = Some(prop_get_vec3);
    a.prop_set_vec3 = Some(prop_set_vec3);
    a.prop_get_color = Some(prop_get_color);
    a.prop_set_color = Some(prop_set_color);
    a.prop_get_string = Some(prop_get_string);
    a.prop_set_string = Some(prop_set_string);
    a.prop_key = Some(prop_key);
    a.prop_get_k = Some(prop_get_k);
    a.prop_set_k = Some(prop_set_k);
    a.tf_get_position = Some(tf_get_position);
    a.tf_set_position = Some(tf_set_position);
    a.tf_get_local_position = Some(tf_get_local_position);
    a.tf_set_local_position = Some(tf_set_local_position);
    a.tf_get_rotation = Some(tf_get_rotation);
    a.tf_set_rotation = Some(tf_set_rotation);
    a.tf_get_local_rotation = Some(tf_get_local_rotation);
    a.tf_set_local_rotation = Some(tf_set_local_rotation);
    a.tf_get_local_scale = Some(tf_get_local_scale);
    a.tf_set_local_scale = Some(tf_set_local_scale);
    a.tf_get_lossy_scale = Some(tf_get_lossy_scale);
    a.tf_read_many = Some(tf_read_many);
    a.tf_write_many = Some(tf_write_many);
    a.render_instances = Some(render_instances);
    a.move_instances = Some(move_instances);
    a.tf_get_parent = Some(tf_get_parent);
    a.tf_set_parent = Some(tf_set_parent);
    a.tf_child_count = Some(tf_child_count);
    a.tf_get_child = Some(tf_get_child);
    a.tf_sibling_index = Some(tf_sibling_index);
    a.scene_load = Some(scene_load);
    a.scene_object_count = Some(scene_object_count);
    a.scene_object_at = Some(scene_object_at);
}
