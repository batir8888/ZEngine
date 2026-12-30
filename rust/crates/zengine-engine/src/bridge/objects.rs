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
use zengine_scene::{Archive, Component, InstanceBatch, PropInfo, ReadArchive, Scene, SceneSerializer, Transform};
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

impl ReadArchive for PropAccess<'_> {
    fn bool(&mut self, p: &PropInfo, x: bool) {
        if self.matches(p, PropKind::Bool) {
            self.i = x as i32;
        }
    }
    fn int(&mut self, p: &PropInfo, x: i32) {
        if self.matches(p, PropKind::Int) {
            self.i = x;
        }
    }
    fn float(&mut self, p: &PropInfo, x: f32) {
        if self.matches(p, PropKind::Float) {
            self.f = x;
        }
    }
    fn text(&mut self, p: &PropInfo, x: &str) {
        if self.matches(p, PropKind::Str) {
            self.s.clear();
            self.s.push_str(x);
        }
    }
    fn vector(&mut self, p: &PropInfo, x: Vec3) {
        if self.matches(p, PropKind::Vec3) {
            self.v = x;
        }
    }
    fn rotation(&mut self, _p: &PropInfo, _x: Quat) {}
    fn colour(&mut self, p: &PropInfo, x: Color) {
        if self.matches(p, PropKind::Color) {
            self.c = x;
        }
    }
    fn choice(&mut self, p: &PropInfo, x: i32, _names: &[&str]) {
        ReadArchive::int(self, p, x);
    }
    fn asset_ref(&mut self, p: &PropInfo, x: &str) {
        ReadArchive::text(self, p, x);
    }
    fn raw(&mut self, _p: &PropInfo, _x: &zengine_core::Json) {}
    fn wants_raw(&self) -> bool {
        false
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
        Archive::int(self, p, x);
    }
    fn asset_ref(&mut self, p: &PropInfo, x: &mut String) {
        Archive::text(self, p, x);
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

macro_rules! fast_prop_str_check {
    ($name:ident, $prop:literal, str, $place:expr) => {
        if $name == $prop {
            return Some($place.as_str());
        }
    };
    ($name:ident, $prop:literal, $kind:ident, $place:expr) => {};
}

macro_rules! fast_prop_read {
    ($a:ident, float, $place:expr) => {
        fast_get_float($a, $place)
    };
    ($a:ident, int, $place:expr) => {
        fast_get_int($a, $place)
    };
    ($a:ident, bool, $place:expr) => {
        fast_get_bool($a, $place)
    };
    ($a:ident, vec2, $place:expr) => {
        fast_get_vec2($a, $place)
    };
    ($a:ident, vec3, $place:expr) => {
        fast_get_vec3($a, $place)
    };
    ($a:ident, color, $place:expr) => {
        fast_get_color($a, $place)
    };
    ($a:ident, str, $place:expr) => {
        fast_get_str($a, &$place)
    };
    ($a:ident, id, $place:expr) => {
        fast_get_int($a, $place as i32)
    };
}

macro_rules! fast_prop_write {
    ($a:ident, float, $place:expr) => {
        fast_set_float($a, &mut $place)
    };
    ($a:ident, int, $place:expr) => {
        fast_set_int($a, &mut $place)
    };
    ($a:ident, bool, $place:expr) => {
        fast_set_bool($a, &mut $place)
    };
    ($a:ident, vec2, $place:expr) => {
        fast_set_vec2($a, &mut $place)
    };
    ($a:ident, vec3, $place:expr) => {
        fast_set_vec3($a, &mut $place)
    };
    ($a:ident, color, $place:expr) => {
        fast_set_color($a, &mut $place)
    };
    ($a:ident, str, $place:expr) => {
        fast_set_str($a, &mut $place)
    };
    ($a:ident, id, $place:expr) => {{
        let mut v = $place as i32;
        let ok = fast_set_int($a, &mut v);
        if ok {
            $place = v as ObjectId;
        }
        ok
    }};
}

/// Generates `fast_prop_get_str`, `fast_prop_get`, and `fast_prop_set` from a single declarative table so built-in
/// component properties are never duplicated across read/write/string paths.
macro_rules! define_fast_props {
    (
        $(
            $ty:ty => |$x:ident| {
                $( $prop:literal : $kind:ident => $place:expr ),* $(,)?
                $(
                    ; custom {
                        $( $cprop:literal => get($ga:ident) $get:block, set($sa:ident) $set:block ),* $(,)?
                    }
                )?
            }
        ),* $(,)?
    ) => {
        /// Zero-allocation borrowed string property read for hot built-in components.
        fn fast_prop_get_str<'a>(c: &'a dyn Component, name: &str) -> Option<&'a str> {
            $(
                if let Some($x) = c.downcast_ref::<$ty>() {
                    let _ = $x;
                    $( fast_prop_str_check!(name, $prop, $kind, $place); )*
                    return None;
                }
            )*
            None
        }

        /// Direct O(1) read for hot built-in components (immutable borrow, zero `describe()` traversal).
        fn fast_prop_get(c: &dyn Component, a: &mut PropAccess<'_>) -> bool {
            let name = a.target;
            $(
                if let Some($x) = c.downcast_ref::<$ty>() {
                    return match name {
                        $( $prop => fast_prop_read!(a, $kind, $place), )*
                        $( $( $cprop => { let $ga = a; $get } )* )?
                        _ => false,
                    };
                }
            )*
            false
        }

        /// Direct O(1) write for hot built-in components (avoids full `describe()` traversal).
        fn fast_prop_set(c: &mut dyn Component, a: &mut PropAccess<'_>) -> bool {
            let name = a.target;
            $(
                if let Some($x) = c.downcast_mut::<$ty>() {
                    return match name {
                        $( $prop => fast_prop_write!(a, $kind, $place), )*
                        $( $( $cprop => { let $sa = a; $set } )* )?
                        _ => false,
                    };
                }
            )*
            false
        }
    };
}

define_fast_props! {
    Camera => |x| {
        "fieldOfView": float => x.field_of_view,
        "nearClip": float => x.near_clip,
        "farClip": float => x.far_clip,
        "orthographic": bool => x.orthographic,
        "orthoSize": float => x.ortho_size,
        "background": color => x.background,
        "depth": int => x.depth,
        "cullingMask": int => x.culling_mask,
        "clearFlags": int => x.clear_flags,
        "viewportPosition": vec2 => x.viewport_position,
        "viewportSize": vec2 => x.viewport_size,
        "targetTexture": str => x.target_texture,
        "targetDisplay": int => x.target_display,
        "useOcclusionCulling": bool => x.use_occlusion_culling,
        "antialiasing": int => x.antialiasing,
        "physicalCamera": bool => x.physical,
        "focalLength": float => x.focal_length,
        "sensorSize": vec2 => x.sensor_size,
        "lensShift": vec2 => x.lens_shift,
        "gateFit": int => x.gate_fit,
        "aperture": float => x.aperture,
        "focusDistance": float => x.focus_distance,
        "iso": int => x.iso,
        "shutterSpeed": float => x.shutter_speed;
        custom {
            "useSkybox" => get(a) { fast_get_bool(a, x.clear_flags == CameraClear::Skybox as i32) },
            set(a) {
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
        }
    },
    Light => |x| {
        "type": int => x.light_type,
        "color": color => x.color,
        "intensity": float => x.intensity,
        "range": float => x.range,
        "spotAngle": float => x.spot_angle,
        "innerSpotAngle": float => x.inner_spot_angle,
        "shadows": bool => x.shadows,
        "shadowStrength": float => x.shadow_strength,
        "shadowBias": float => x.shadow_bias,
        "lightmapping": int => x.lightmapping,
        "areaSize": vec2 => x.area_size,
        "shadowRadius": float => x.shadow_radius,
        "shadowAngle": float => x.shadow_angle,
    },
    MeshRenderer => |x| {
        "mesh": str => x.mesh,
        "material": str => x.material,
        "tint": color => x.tint,
        "castShadows": bool => x.cast_shadows,
        "receiveShadows": bool => x.receive_shadows,
        "scaleInLightmap": float => x.lightmap_scale,
    },
    SkinnedMeshRenderer => |x| {
        "mesh": str => x.mesh,
        "material": str => x.material,
        "tint": color => x.tint,
        "castShadows": bool => x.cast_shadows,
        "receiveShadows": bool => x.receive_shadows,
    },
    SpriteRenderer => |x| {
        "sprite": str => x.sprite,
        "color": color => x.color,
        "flipX": bool => x.flip_x,
        "flipY": bool => x.flip_y,
        "sortingLayer": str => x.sorting_layer,
        "sortingOrder": int => x.sorting_order,
        "pixelsPerUnit": float => x.pixels_per_unit,
        "columns": int => x.columns,
        "rows": int => x.rows,
        "frame": int => x.frame,
        "pointFilter": bool => x.point_filter,
        "drawMode": int => x.draw_mode,
        "size": vec2 => x.size,
        "unlit": bool => x.unlit,
        "material": str => x.material,
    },
    Rigidbody => |x| {
        "mass": float => x.mass,
        "drag": float => x.drag,
        "angularDrag": float => x.angular_drag,
        "useGravity": bool => x.use_gravity,
        "isKinematic": bool => x.is_kinematic,
        "freezeRotation": bool => x.freeze_rotation,
        "continuous": bool => x.continuous,
        "freezePosX": bool => x.freeze_position[0],
        "freezePosY": bool => x.freeze_position[1],
        "freezePosZ": bool => x.freeze_position[2],
        "freezeRotX": bool => x.freeze_rotation_axis[0],
        "freezeRotY": bool => x.freeze_rotation_axis[1],
        "freezeRotZ": bool => x.freeze_rotation_axis[2],
    },
    BoxCollider => |x| {
        "isTrigger": bool => x.base.is_trigger,
        "center": vec3 => x.base.center,
        "friction": float => x.base.friction,
        "bounciness": float => x.base.bounciness,
        "size": vec3 => x.size,
    },
    SphereCollider => |x| {
        "isTrigger": bool => x.base.is_trigger,
        "center": vec3 => x.base.center,
        "friction": float => x.base.friction,
        "bounciness": float => x.base.bounciness,
        "radius": float => x.radius,
    },
    CapsuleCollider => |x| {
        "isTrigger": bool => x.base.is_trigger,
        "center": vec3 => x.base.center,
        "friction": float => x.base.friction,
        "bounciness": float => x.base.bounciness,
        "radius": float => x.radius,
        "height": float => x.height,
    },
    MeshCollider => |x| {
        "isTrigger": bool => x.base.is_trigger,
        "center": vec3 => x.base.center,
        "friction": float => x.base.friction,
        "bounciness": float => x.base.bounciness,
        "mesh": str => x.mesh,
        "convex": bool => x.convex,
    },
    CharacterController => |x| {
        "height": float => x.height,
        "radius": float => x.radius,
        "center": vec3 => x.center,
        "slopeLimit": float => x.slope_limit,
        "stepOffset": float => x.step_offset,
        "skinWidth": float => x.skin_width,
    },
    AudioSource => |x| {
        "clip": str => x.clip,
        "volume": float => x.volume,
        "pitch": float => x.pitch,
        "loop": bool => x.looping,
        "playOnAwake": bool => x.play_on_awake,
        "group": str => x.group,
        "spatialBlend": float => x.spatial_blend,
        "minDistance": float => x.min_distance,
        "maxDistance": float => x.max_distance,
        "mute": bool => x.mute,
        "priority": int => x.priority,
        "dopplerLevel": float => x.doppler_level,
        "rolloffMode": int => x.rolloff_mode,
        "ignoreListenerPause": bool => x.ignore_listener_pause,
    },
    ParticleSystem => |x| {
        "duration": float => x.duration,
        "looping": bool => x.looping,
        "playOnAwake": bool => x.play_on_awake,
        "rate": float => x.rate,
        "burst": int => x.burst,
        "maxParticles": int => x.max_particles,
        "shape": int => x.shape,
        "angle": float => x.angle,
        "radius": float => x.radius,
        "boxSize": vec3 => x.box_size,
        "lifetimeMin": float => x.lifetime_min,
        "lifetimeMax": float => x.lifetime_max,
        "speedMin": float => x.speed_min,
        "speedMax": float => x.speed_max,
        "sizeMin": float => x.size_min,
        "sizeMax": float => x.size_max,
        "rotationSpeed": float => x.rotation_speed,
        "randomRotation": bool => x.random_rotation,
        "startColor": color => x.start_color,
        "endColor": color => x.end_color,
        "sizeEnd": float => x.size_end,
        "gravity": float => x.gravity,
        "externalForces": float => x.external_forces,
        "worldSpace": bool => x.world_space,
        "texture": str => x.texture,
        "blend": int => x.blend,
    },
    Animator => |x| {
        "controller": str => x.controller,
        "clip": str => x.clip,
        "character": str => x.character,
        "speed": float => x.speed,
    },
    RectTransform => |x| {
        "anchorMin": vec2 => x.anchor_min,
        "anchorMax": vec2 => x.anchor_max,
        "pivot": vec2 => x.pivot,
        "anchoredPosition": vec2 => x.anchored_position,
        "sizeDelta": vec2 => x.size_delta,
        "rotation": float => x.rotation,
        "scale": vec2 => x.scale,
    },
    UIImage => |x| {
        "sprite": str => x.sprite,
        "color": color => x.color,
        "raycastTarget": bool => x.raycast_target,
        "type": int => x.image_type,
        "fillCenter": bool => x.fill_center,
        "pixelsPerUnitMultiplier": float => x.pixels_per_unit_multiplier,
        "fillAmount": float => x.fill_amount,
    },
    UIText => |x| {
        "text": str => x.text,
        "font": str => x.font,
        "fontSize": float => x.font_size,
        "color": color => x.color,
        "alignment": int => x.alignment,
        "wrap": bool => x.wrap,
        "raycastTarget": bool => x.raycast_target,
        "richText": bool => x.rich_text,
        "outlineEnabled": bool => x.outline_enabled,
        "outlineColor": color => x.outline_color,
        "outlineDistance": vec2 => x.outline_distance,
        "shadowEnabled": bool => x.shadow_enabled,
        "shadowColor": color => x.shadow_color,
        "shadowDistance": vec2 => x.shadow_distance,
    },
    NavMeshAgent => |x| {
        "speed": float => x.speed,
        "angularSpeed": float => x.angular_speed,
        "acceleration": float => x.acceleration,
        "stoppingDistance": float => x.stopping_distance,
        "autoBraking": bool => x.auto_braking,
        "radius": float => x.radius,
        "height": float => x.height,
        "baseOffset": float => x.base_offset,
        "avoidancePriority": int => x.avoidance_priority,
        "areaMask": int => x.area_mask,
        "updatePosition": bool => x.update_position,
        "updateRotation": bool => x.update_rotation,
        "updateUpAxis": bool => x.update_up_axis,
        "autoTraverseOffMeshLink": bool => x.auto_traverse_off_mesh_link,
        "autoRepath": bool => x.auto_repath,
    },
    Canvas => |x| {
        "renderMode": int => x.render_mode,
        "worldCamera": id => x.world_camera,
        "planeDistance": float => x.plane_distance,
        "sortingLayer": str => x.sorting_layer,
        "sortOrder": int => x.sort_order,
        "scaleMode": int => x.scale_mode,
        "scaleFactor": float => x.scale_factor,
        "referenceResolution": vec2 => x.reference_resolution,
        "screenMatchMode": int => x.screen_match_mode,
        "match": float => x.match_,
    },
}

/// Runs the access on component (or Transform) `id`; false when there is no such component.
fn access(e: &Engine, id: ObjectId, a: &mut PropAccess<'_>) -> bool {
    if !a.set {
        let scene = e.scene().borrow();
        if let Some(entry) = scene.component(id) {
            if !fast_prop_get(&entry.data, a) {
                entry.data.describe_read(a);
            }
            return true;
        }
        let Some(owner) = scene.component_owner(id) else { return false };
        scene.transform(owner).describe_read(a);
        return true;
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
        let all =
            if total == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(matrices.cast::<Mat4>(), total) } };
        let mut text = refs;
        let mut next = || {
            // SAFETY: see above.
            let s = unsafe { std::ffi::CStr::from_ptr(text.cast()) };
            text = unsafe { text.add(s.to_bytes().len() + 1) };
            s.to_string_lossy()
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
                && old.tints.is_empty()
                && old.lods.is_empty()
                && old.shadow_proxy_mesh.is_empty()
                && old.shadow_distance == 0.
                && old.shadow_lod_bias == 0
                && old.mesh.as_bytes() == mesh.to_bytes()
                && old.material.as_bytes() == material.to_bytes();
        }
        if same {
            let mut at = 0;
            for (k, b) in infos.iter().enumerate() {
                let n = b[0].max(0) as usize;
                s.move_instances(k, 0, &all[at..at + n]);
                at += n;
            }
            return;
        }
        // Keep batches in place. Their strings, matrices and the scene's per-chunk stamps retain capacity.
        s.rebuild_instances(|out| {
            out.resize_with(count, InstanceBatch::default);
            let mut at = 0;
            for (dst, b) in out.iter_mut().zip(infos) {
                let n = b[0].max(0) as usize;
                next().as_ref().clone_into(&mut dst.mesh);
                next().as_ref().clone_into(&mut dst.material);
                dst.matrices.clear();
                dst.matrices.extend_from_slice(&all[at..at + n]);
                dst.tints.clear();
                dst.lods.clear();
                dst.layer = b[1];
                dst.cast_shadows = b[2] & 1 != 0;
                dst.receive_shadows = b[2] & 2 != 0;
                dst.shadow_distance = 0.;
                dst.shadow_lod_bias = 0;
                dst.shadow_proxy_mesh.clear();
                at += n;
            }
        });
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
                && s.instances().get(b as usize).is_some_and(|b| first as usize + n as usize <= b.matrices.len())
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
