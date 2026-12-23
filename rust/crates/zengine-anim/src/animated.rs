//! Animated property access (shared with the editor): numeric properties of components read and written through
//! their `describe`, animation paths below an animator root.

use zengine_core::{Json, ObjectId};
use zengine_math::{Color, Quat, Vec3};
use zengine_scene::components::{
    AudioSource, Camera, CanvasGroup, Light, MeshRenderer, RectTransform, SkinnedMeshRenderer, SpriteRenderer, UIImage,
    UIText,
};
use zengine_scene::{Archive, PropInfo, Scene, Transform};

fn blend_shape_index(property: &str) -> Option<usize> {
    property.strip_prefix("blendShape.").and_then(|s| s.parse::<usize>().ok())
}

/// One numeric property of an object that can be animated, with its current value.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimatableProperty {
    /// "Transform", "Light", ...
    pub component: String,
    /// "localPosition.x".
    pub property: String,
    pub value: f32,
}

fn sub_index(s: &str) -> Option<usize> {
    match s {
        "x" | "r" => Some(0),
        "y" | "g" => Some(1),
        "z" | "b" => Some(2),
        "w" | "a" => Some(3),
        _ => None,
    }
}

/// "localPosition.x" -> ("localPosition", Some(0)); "intensity" -> ("intensity", None).
pub(crate) fn split_property(full: &str) -> (&str, Option<usize>) {
    if let Some((base, last)) = full.rsplit_once('.')
        && let Some(s) = sub_index(last)
    {
        return (base, Some(s));
    }
    (full, None)
}

fn quat_get(q: &Quat, i: usize) -> f32 {
    [q.x, q.y, q.z, q.w][i]
}
fn quat_set(q: &mut Quat, i: usize, v: f32) {
    match i {
        0 => q.x = v,
        1 => q.y = v,
        2 => q.z = v,
        _ => q.w = v,
    }
}
fn color_slot(c: &mut Color, i: usize) -> &mut f32 {
    match i {
        0 => &mut c.r,
        1 => &mut c.g,
        2 => &mut c.b,
        _ => &mut c.a,
    }
}

/// Reads or writes one numeric property through `describe`.
struct NumericAccess<'a> {
    target: &'a str,
    sub: Option<usize>,
    write: bool,
    found: bool,
    value: f32,
}

impl NumericAccess<'_> {
    fn hit(&mut self, p: &PropInfo) -> bool {
        if self.found || self.target != p.name {
            return false;
        }
        self.found = true;
        true
    }
    fn number(&mut self, p: &PropInfo, v: &mut i32) {
        if self.hit(p) {
            if self.write {
                *v = self.value.round() as i32;
            } else {
                self.value = *v as f32;
            }
        }
    }
}

impl Archive for NumericAccess<'_> {
    fn reading(&self) -> bool {
        self.write
    }
    fn bool(&mut self, p: &PropInfo, v: &mut bool) {
        if self.hit(p) {
            if self.write {
                *v = self.value != 0.0;
            } else {
                self.value = if *v { 1.0 } else { 0.0 };
            }
        }
    }
    fn int(&mut self, p: &PropInfo, v: &mut i32) {
        self.number(p, v);
    }
    fn float(&mut self, p: &PropInfo, v: &mut f32) {
        if self.hit(p) {
            if self.write {
                *v = self.value;
            } else {
                self.value = *v;
            }
        }
    }
    fn text(&mut self, _: &PropInfo, _: &mut String) {}
    fn vector(&mut self, p: &PropInfo, v: &mut Vec3) {
        let Some(s) = self.sub.filter(|&s| s < 3) else { return };
        if self.hit(p) {
            if self.write {
                v[s] = self.value;
            } else {
                self.value = v[s];
            }
        }
    }
    fn rotation(&mut self, p: &PropInfo, q: &mut Quat) {
        let Some(s) = self.sub else { return };
        if self.hit(p) {
            if self.write {
                quat_set(q, s, self.value);
            } else {
                self.value = quat_get(q, s);
            }
        }
    }
    fn colour(&mut self, p: &PropInfo, c: &mut Color) {
        let Some(s) = self.sub else { return };
        if self.hit(p) {
            if self.write {
                *color_slot(c, s) = self.value;
            } else {
                self.value = *color_slot(c, s);
            }
        }
    }
    fn choice(&mut self, p: &PropInfo, v: &mut i32, _: &[&str]) {
        self.number(p, v);
    }
    fn asset_ref(&mut self, _: &PropInfo, _: &mut String) {}
    fn raw(&mut self, _: &PropInfo, _: &mut Json) {}
}

/// One asset-reference property of an object that can be animated, with its current reference string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimatableAssetProperty {
    pub component: String,
    pub property: String,
    pub value: String,
}

/// Reads or writes one `asset_ref` property through `describe`.
struct AssetRefAccess<'a> {
    target: &'a str,
    write: bool,
    found: bool,
    value: String,
}

impl Archive for AssetRefAccess<'_> {
    fn reading(&self) -> bool {
        self.write
    }
    fn bool(&mut self, _: &PropInfo, _: &mut bool) {}
    fn int(&mut self, _: &PropInfo, _: &mut i32) {}
    fn float(&mut self, _: &PropInfo, _: &mut f32) {}
    fn text(&mut self, _: &PropInfo, _: &mut String) {}
    fn vector(&mut self, _: &PropInfo, _: &mut Vec3) {}
    fn rotation(&mut self, _: &PropInfo, _: &mut Quat) {}
    fn colour(&mut self, _: &PropInfo, _: &mut Color) {}
    fn choice(&mut self, _: &PropInfo, _: &mut i32, _: &[&str]) {}
    fn asset_ref(&mut self, p: &PropInfo, v: &mut String) {
        if self.found || self.target != p.name {
            return;
        }
        self.found = true;
        if self.write {
            v.clone_from(&self.value);
        } else {
            self.value.clone_from(v);
        }
    }
    fn raw(&mut self, _: &PropInfo, _: &mut Json) {}
}

struct AssetPropertyLister<'a> {
    out: &'a mut Vec<AnimatableAssetProperty>,
    component: String,
}

impl Archive for AssetPropertyLister<'_> {
    fn reading(&self) -> bool {
        false
    }
    fn bool(&mut self, _: &PropInfo, _: &mut bool) {}
    fn int(&mut self, _: &PropInfo, _: &mut i32) {}
    fn float(&mut self, _: &PropInfo, _: &mut f32) {}
    fn text(&mut self, _: &PropInfo, _: &mut String) {}
    fn vector(&mut self, _: &PropInfo, _: &mut Vec3) {}
    fn rotation(&mut self, _: &PropInfo, _: &mut Quat) {}
    fn colour(&mut self, _: &PropInfo, _: &mut Color) {}
    fn choice(&mut self, _: &PropInfo, _: &mut i32, _: &[&str]) {}
    fn asset_ref(&mut self, p: &PropInfo, v: &mut String) {
        if !skip(p) {
            self.out.push(AnimatableAssetProperty {
                component: self.component.clone(),
                property: p.name.into(),
                value: v.clone(),
            });
        }
    }
    fn raw(&mut self, _: &PropInfo, _: &mut Json) {}
}

/// Lists numeric properties (`reading() == false`, so nothing is modified).
struct PropertyLister<'a> {
    out: &'a mut Vec<AnimatableProperty>,
    component: String,
}

impl PropertyLister<'_> {
    fn add(&mut self, name: String, value: f32) {
        self.out.push(AnimatableProperty { component: self.component.clone(), property: name, value });
    }
}

fn skip(p: &PropInfo) -> bool {
    p.hidden || p.read_only
}

impl Archive for PropertyLister<'_> {
    fn reading(&self) -> bool {
        false
    }
    fn bool(&mut self, p: &PropInfo, v: &mut bool) {
        if !skip(p) {
            self.add(p.name.into(), if *v { 1.0 } else { 0.0 });
        }
    }
    fn int(&mut self, p: &PropInfo, v: &mut i32) {
        if !skip(p) {
            self.add(p.name.into(), *v as f32);
        }
    }
    fn float(&mut self, p: &PropInfo, v: &mut f32) {
        if !skip(p) {
            self.add(p.name.into(), *v);
        }
    }
    fn text(&mut self, _: &PropInfo, _: &mut String) {}
    fn vector(&mut self, p: &PropInfo, v: &mut Vec3) {
        if !skip(p) {
            for (i, a) in ["x", "y", "z"].iter().enumerate() {
                self.add(format!("{}.{a}", p.name), v[i]);
            }
        }
    }
    fn rotation(&mut self, _: &PropInfo, _: &mut Quat) {}
    fn colour(&mut self, p: &PropInfo, c: &mut Color) {
        if !skip(p) {
            for (n, v) in [("r", c.r), ("g", c.g), ("b", c.b), ("a", c.a)] {
                self.add(format!("{}.{n}", p.name), v);
            }
        }
    }
    fn choice(&mut self, p: &PropInfo, v: &mut i32, _: &[&str]) {
        if !skip(p) {
            self.add(p.name.into(), *v as f32);
        }
    }
    fn asset_ref(&mut self, _: &PropInfo, _: &mut String) {}
    fn raw(&mut self, _: &PropInfo, _: &mut Json) {}
}

/// Every numeric property of `go` that can be animated (current values).
pub fn collect_animatable(scene: &mut Scene, go: ObjectId) -> Vec<AnimatableProperty> {
    let mut out = Vec::new();
    let Some(obj) = scene.get(go) else { return out };
    let comps = obj.components().to_vec();
    let active = obj.active_self();
    let t = scene.transform(go);
    let e = t.euler_angles();
    let (pos, scale) = (t.local_position, t.local_scale);
    out.extend([("localPosition", pos), ("localEulerAngles", e), ("localScale", scale)].into_iter().flat_map(
        |(name, v)| {
            ["x", "y", "z"].iter().enumerate().map(move |(i, a)| AnimatableProperty {
                component: "Transform".into(),
                property: format!("{name}.{a}"),
                value: v[i],
            })
        },
    ));
    for cid in comps {
        let Some(entry) = scene.component_mut(cid) else { continue };
        let ty = entry.data.type_name();
        if ty == "Script" || ty == "Animator" {
            continue;
        }
        if ty == "SkinnedMeshRenderer"
            && let Some(smr) = entry.data.downcast_ref::<SkinnedMeshRenderer>()
        {
            for (i, &w) in smr.blend_shape_weights.iter().enumerate() {
                out.push(AnimatableProperty {
                    component: ty.to_owned(),
                    property: format!("blendShape.{i}"),
                    value: w,
                });
            }
        } else if ty == "MeshRenderer"
            && let Some(mr) = entry.data.downcast_ref::<MeshRenderer>()
        {
            for (i, &w) in mr.blend_shape_weights.iter().enumerate() {
                out.push(AnimatableProperty {
                    component: ty.to_owned(),
                    property: format!("blendShape.{i}"),
                    value: w,
                });
            }
        }
        let mut lister = PropertyLister { out: &mut out, component: ty.to_owned() };
        entry.data.describe(&mut lister);
    }
    out.push(AnimatableProperty {
        component: "GameObject".into(),
        property: "active".into(),
        value: if active { 1.0 } else { 0.0 },
    });
    out
}

/// Older scenes store one renderer per primitive directly below the animated mesh node.
/// Follow only the generated MeshName_i / #mN.i pairs when the node itself has no renderer.
fn legacy_skin_parts(scene: &Scene, go: ObjectId) -> impl Iterator<Item = ObjectId> + '_ {
    scene.get(go).into_iter().flat_map(|g| g.children().iter().copied()).filter(|&child| {
        let Some(skin) = scene.get_component::<SkinnedMeshRenderer>(child) else { return false };
        let Some((mesh, part)) = skin.mesh.rsplit_once("#m").and_then(|(_, s)| s.split_once('.')) else { return false };
        mesh.parse::<usize>().is_ok()
            && part.parse::<usize>().is_ok()
            && scene.get(child).and_then(|g| g.name.rsplit_once('_')).is_some_and(|(_, i)| i == part)
    })
}

/// Pre-resolved fast accessor for common animated non-Transform properties, bypassing `Component::describe`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectProp {
    GameObjectActive,
    SkinnedBlendShape(usize),
    MeshBlendShape(usize),
    LightIntensity,
    LightRange,
    LightSpotAngle,
    LightColor(u8),
    LightShadowStrength,
    LightShadowBias,
    LightShadows,
    CameraFov,
    CameraOrthoSize,
    CameraNear,
    CameraFar,
    CameraBackground(u8),
    CameraDepth,
    MeshTint(u8),
    SkinnedTint(u8),
    SpriteColor(u8),
    SpriteFrame,
    SpriteFlipX,
    SpriteFlipY,
    SpriteSortingOrder,
    AudioVolume,
    AudioPitch,
    AudioSpatialBlend,
    AudioMute,
    UiImageColor(u8),
    UiImageFillAmount,
    UiTextColor(u8),
    UiTextFontSize,
    CanvasGroupAlpha,
    RectAnchoredPos(u8),
    RectSizeDelta(u8),
    RectRotation,
    RectScale(u8),
    Fallback,
}

pub(crate) fn resolve_direct_prop(component: &str, property: &str) -> DirectProp {
    if component == "GameObject" && property == "active" {
        return DirectProp::GameObjectActive;
    }
    if component == "SkinnedMeshRenderer"
        && let Some(idx) = blend_shape_index(property)
    {
        return DirectProp::SkinnedBlendShape(idx);
    }
    if component == "MeshRenderer"
        && let Some(idx) = blend_shape_index(property)
    {
        return DirectProp::MeshBlendShape(idx);
    }
    let (base, sub) = split_property(property);
    match component {
        "Light" => match (base, sub) {
            ("intensity", None) => DirectProp::LightIntensity,
            ("range", None) => DirectProp::LightRange,
            ("spotAngle", None) => DirectProp::LightSpotAngle,
            ("color", Some(s)) => DirectProp::LightColor(s as u8),
            ("shadowStrength", None) => DirectProp::LightShadowStrength,
            ("shadowBias", None) => DirectProp::LightShadowBias,
            ("shadows", None) => DirectProp::LightShadows,
            _ => DirectProp::Fallback,
        },
        "Camera" => match (base, sub) {
            ("fieldOfView", None) => DirectProp::CameraFov,
            ("orthoSize", None) => DirectProp::CameraOrthoSize,
            ("nearClip", None) => DirectProp::CameraNear,
            ("farClip", None) => DirectProp::CameraFar,
            ("background", Some(s)) => DirectProp::CameraBackground(s as u8),
            ("depth", None) => DirectProp::CameraDepth,
            _ => DirectProp::Fallback,
        },
        "MeshRenderer" => match (base, sub) {
            ("tint", Some(s)) => DirectProp::MeshTint(s as u8),
            _ => DirectProp::Fallback,
        },
        "SkinnedMeshRenderer" => match (base, sub) {
            ("tint", Some(s)) => DirectProp::SkinnedTint(s as u8),
            _ => DirectProp::Fallback,
        },
        "SpriteRenderer" => match (base, sub) {
            ("color", Some(s)) => DirectProp::SpriteColor(s as u8),
            ("frame", None) => DirectProp::SpriteFrame,
            ("flipX", None) => DirectProp::SpriteFlipX,
            ("flipY", None) => DirectProp::SpriteFlipY,
            ("sortingOrder", None) => DirectProp::SpriteSortingOrder,
            _ => DirectProp::Fallback,
        },
        "AudioSource" => match (base, sub) {
            ("volume", None) => DirectProp::AudioVolume,
            ("pitch", None) => DirectProp::AudioPitch,
            ("spatialBlend", None) => DirectProp::AudioSpatialBlend,
            ("mute", None) => DirectProp::AudioMute,
            _ => DirectProp::Fallback,
        },
        "UIImage" => match (base, sub) {
            ("color", Some(s)) => DirectProp::UiImageColor(s as u8),
            ("fillAmount", None) => DirectProp::UiImageFillAmount,
            _ => DirectProp::Fallback,
        },
        "UIText" => match (base, sub) {
            ("color", Some(s)) => DirectProp::UiTextColor(s as u8),
            ("fontSize", None) => DirectProp::UiTextFontSize,
            _ => DirectProp::Fallback,
        },
        "CanvasGroup" => match (base, sub) {
            ("alpha", None) => DirectProp::CanvasGroupAlpha,
            _ => DirectProp::Fallback,
        },
        "RectTransform" => match (base, sub) {
            ("anchoredPosition", Some(s)) if s < 2 => DirectProp::RectAnchoredPos(s as u8),
            ("sizeDelta", Some(s)) if s < 2 => DirectProp::RectSizeDelta(s as u8),
            ("rotation", None) => DirectProp::RectRotation,
            ("scale", Some(s)) if s < 2 => DirectProp::RectScale(s as u8),
            _ => DirectProp::Fallback,
        },
        _ => DirectProp::Fallback,
    }
}

#[inline]
fn color_get(c: &Color, i: u8) -> f32 {
    match i {
        0 => c.r,
        1 => c.g,
        2 => c.b,
        _ => c.a,
    }
}

#[inline]
fn color_set(c: &mut Color, i: u8, v: f32) {
    match i {
        0 => c.r = v,
        1 => c.g = v,
        2 => c.b = v,
        _ => c.a = v,
    }
}

pub(crate) fn read_blend_shape_index(scene: &Scene, go: ObjectId, skinned: bool, idx: usize) -> Option<f32> {
    if skinned {
        scene
            .get_component::<SkinnedMeshRenderer>(go)
            .or_else(|| scene.get_component::<SkinnedMeshRenderer>(legacy_skin_parts(scene, go).next()?))
            .map(|s| s.blend_shape_weights.get(idx).copied().unwrap_or(0.0))
    } else {
        scene.get_component::<MeshRenderer>(go).map(|m| m.blend_shape_weights.get(idx).copied().unwrap_or(0.0))
    }
}

pub(crate) fn write_blend_shape_index(scene: &mut Scene, go: ObjectId, skinned: bool, idx: usize, value: f32) -> bool {
    if skinned {
        let set = |smr: &mut SkinnedMeshRenderer| {
            if idx >= smr.blend_shape_weights.len() {
                smr.blend_shape_weights.resize(idx + 1, 0.0);
            }
            smr.blend_shape_weights[idx] = value;
        };
        if let Some(smr) = scene.get_component_mut::<SkinnedMeshRenderer>(go) {
            set(smr);
            return true;
        }
        let parts: Vec<_> = legacy_skin_parts(scene, go).collect();
        for &child in &parts {
            if let Some(smr) = scene.get_component_mut::<SkinnedMeshRenderer>(child) {
                set(smr);
            }
        }
        return !parts.is_empty();
    }
    if let Some(mr) = scene.get_component_mut::<MeshRenderer>(go) {
        if idx >= mr.blend_shape_weights.len() {
            mr.blend_shape_weights.resize(idx + 1, 0.0);
        }
        mr.blend_shape_weights[idx] = value;
        return true;
    }
    false
}

pub(crate) fn read_direct_prop(
    scene: &mut Scene,
    go: ObjectId,
    direct: DirectProp,
    component: &str,
    property: &str,
) -> Option<f32> {
    match direct {
        DirectProp::GameObjectActive => Some(if scene.get(go)?.active_self() { 1.0 } else { 0.0 }),
        DirectProp::SkinnedBlendShape(idx) => read_blend_shape_index(scene, go, true, idx),
        DirectProp::MeshBlendShape(idx) => read_blend_shape_index(scene, go, false, idx),
        DirectProp::LightIntensity => scene.get_component::<Light>(go).map(|c| c.intensity),
        DirectProp::LightRange => scene.get_component::<Light>(go).map(|c| c.range),
        DirectProp::LightSpotAngle => scene.get_component::<Light>(go).map(|c| c.spot_angle),
        DirectProp::LightColor(s) => scene.get_component::<Light>(go).map(|c| color_get(&c.color, s)),
        DirectProp::LightShadowStrength => scene.get_component::<Light>(go).map(|c| c.shadow_strength),
        DirectProp::LightShadowBias => scene.get_component::<Light>(go).map(|c| c.shadow_bias),
        DirectProp::LightShadows => scene.get_component::<Light>(go).map(|c| if c.shadows { 1.0 } else { 0.0 }),
        DirectProp::CameraFov => scene.get_component::<Camera>(go).map(|c| c.field_of_view),
        DirectProp::CameraOrthoSize => scene.get_component::<Camera>(go).map(|c| c.ortho_size),
        DirectProp::CameraNear => scene.get_component::<Camera>(go).map(|c| c.near_clip),
        DirectProp::CameraFar => scene.get_component::<Camera>(go).map(|c| c.far_clip),
        DirectProp::CameraBackground(s) => scene.get_component::<Camera>(go).map(|c| color_get(&c.background, s)),
        DirectProp::CameraDepth => scene.get_component::<Camera>(go).map(|c| c.depth as f32),
        DirectProp::MeshTint(s) => scene.get_component::<MeshRenderer>(go).map(|c| color_get(&c.tint, s)),
        DirectProp::SkinnedTint(s) => scene.get_component::<SkinnedMeshRenderer>(go).map(|c| color_get(&c.tint, s)),
        DirectProp::SpriteColor(s) => scene.get_component::<SpriteRenderer>(go).map(|c| color_get(&c.color, s)),
        DirectProp::SpriteFrame => scene.get_component::<SpriteRenderer>(go).map(|c| c.frame as f32),
        DirectProp::SpriteFlipX => scene.get_component::<SpriteRenderer>(go).map(|c| if c.flip_x { 1.0 } else { 0.0 }),
        DirectProp::SpriteFlipY => scene.get_component::<SpriteRenderer>(go).map(|c| if c.flip_y { 1.0 } else { 0.0 }),
        DirectProp::SpriteSortingOrder => scene.get_component::<SpriteRenderer>(go).map(|c| c.sorting_order as f32),
        DirectProp::AudioVolume => scene.get_component::<AudioSource>(go).map(|c| c.volume),
        DirectProp::AudioPitch => scene.get_component::<AudioSource>(go).map(|c| c.pitch),
        DirectProp::AudioSpatialBlend => scene.get_component::<AudioSource>(go).map(|c| c.spatial_blend),
        DirectProp::AudioMute => scene.get_component::<AudioSource>(go).map(|c| if c.mute { 1.0 } else { 0.0 }),
        DirectProp::UiImageColor(s) => scene.get_component::<UIImage>(go).map(|c| color_get(&c.color, s)),
        DirectProp::UiImageFillAmount => scene.get_component::<UIImage>(go).map(|c| c.fill_amount),
        DirectProp::UiTextColor(s) => scene.get_component::<UIText>(go).map(|c| color_get(&c.color, s)),
        DirectProp::UiTextFontSize => scene.get_component::<UIText>(go).map(|c| c.font_size),
        DirectProp::CanvasGroupAlpha => scene.get_component::<CanvasGroup>(go).map(|c| c.alpha),
        DirectProp::RectAnchoredPos(s) => scene
            .get_component::<RectTransform>(go)
            .map(|c| if s == 0 { c.anchored_position.x } else { c.anchored_position.y }),
        DirectProp::RectSizeDelta(s) => {
            scene.get_component::<RectTransform>(go).map(|c| if s == 0 { c.size_delta.x } else { c.size_delta.y })
        }
        DirectProp::RectRotation => scene.get_component::<RectTransform>(go).map(|c| c.rotation),
        DirectProp::RectScale(s) => {
            scene.get_component::<RectTransform>(go).map(|c| if s == 0 { c.scale.x } else { c.scale.y })
        }
        DirectProp::Fallback => read_animated_fallback(scene, go, component, property),
    }
}

pub(crate) fn write_direct_prop(
    scene: &mut Scene,
    go: ObjectId,
    direct: DirectProp,
    component: &str,
    property: &str,
    value: f32,
) -> bool {
    match direct {
        DirectProp::GameObjectActive => {
            if scene.get(go).is_none() {
                return false;
            }
            scene.set_active(go, value > 0.5);
            true
        }
        DirectProp::SkinnedBlendShape(idx) => write_blend_shape_index(scene, go, true, idx, value),
        DirectProp::MeshBlendShape(idx) => write_blend_shape_index(scene, go, false, idx, value),
        DirectProp::LightIntensity => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            c.intensity = value;
            true
        }),
        DirectProp::LightRange => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            c.range = value;
            true
        }),
        DirectProp::LightSpotAngle => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            c.spot_angle = value;
            true
        }),
        DirectProp::LightColor(s) => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            color_set(&mut c.color, s, value);
            true
        }),
        DirectProp::LightShadowStrength => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            c.shadow_strength = value;
            true
        }),
        DirectProp::LightShadowBias => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            c.shadow_bias = value;
            true
        }),
        DirectProp::LightShadows => scene.get_component_mut::<Light>(go).is_some_and(|c| {
            c.shadows = value != 0.0;
            true
        }),
        DirectProp::CameraFov => scene.get_component_mut::<Camera>(go).is_some_and(|c| {
            c.field_of_view = value;
            true
        }),
        DirectProp::CameraOrthoSize => scene.get_component_mut::<Camera>(go).is_some_and(|c| {
            c.ortho_size = value;
            true
        }),
        DirectProp::CameraNear => scene.get_component_mut::<Camera>(go).is_some_and(|c| {
            c.near_clip = value;
            true
        }),
        DirectProp::CameraFar => scene.get_component_mut::<Camera>(go).is_some_and(|c| {
            c.far_clip = value;
            true
        }),
        DirectProp::CameraBackground(s) => scene.get_component_mut::<Camera>(go).is_some_and(|c| {
            color_set(&mut c.background, s, value);
            true
        }),
        DirectProp::CameraDepth => scene.get_component_mut::<Camera>(go).is_some_and(|c| {
            c.depth = value.round() as i32;
            true
        }),
        DirectProp::MeshTint(s) => scene.get_component_mut::<MeshRenderer>(go).is_some_and(|c| {
            color_set(&mut c.tint, s, value);
            true
        }),
        DirectProp::SkinnedTint(s) => scene.get_component_mut::<SkinnedMeshRenderer>(go).is_some_and(|c| {
            color_set(&mut c.tint, s, value);
            true
        }),
        DirectProp::SpriteColor(s) => scene.get_component_mut::<SpriteRenderer>(go).is_some_and(|c| {
            color_set(&mut c.color, s, value);
            true
        }),
        DirectProp::SpriteFrame => scene.get_component_mut::<SpriteRenderer>(go).is_some_and(|c| {
            c.frame = value.round() as i32;
            true
        }),
        DirectProp::SpriteFlipX => scene.get_component_mut::<SpriteRenderer>(go).is_some_and(|c| {
            c.flip_x = value != 0.0;
            true
        }),
        DirectProp::SpriteFlipY => scene.get_component_mut::<SpriteRenderer>(go).is_some_and(|c| {
            c.flip_y = value != 0.0;
            true
        }),
        DirectProp::SpriteSortingOrder => scene.get_component_mut::<SpriteRenderer>(go).is_some_and(|c| {
            c.sorting_order = value.round() as i32;
            true
        }),
        DirectProp::AudioVolume => scene.get_component_mut::<AudioSource>(go).is_some_and(|c| {
            c.volume = value;
            true
        }),
        DirectProp::AudioPitch => scene.get_component_mut::<AudioSource>(go).is_some_and(|c| {
            c.pitch = value;
            true
        }),
        DirectProp::AudioSpatialBlend => scene.get_component_mut::<AudioSource>(go).is_some_and(|c| {
            c.spatial_blend = value;
            true
        }),
        DirectProp::AudioMute => scene.get_component_mut::<AudioSource>(go).is_some_and(|c| {
            c.mute = value != 0.0;
            true
        }),
        DirectProp::UiImageColor(s) => scene.get_component_mut::<UIImage>(go).is_some_and(|c| {
            color_set(&mut c.color, s, value);
            true
        }),
        DirectProp::UiImageFillAmount => scene.get_component_mut::<UIImage>(go).is_some_and(|c| {
            c.fill_amount = value;
            true
        }),
        DirectProp::UiTextColor(s) => scene.get_component_mut::<UIText>(go).is_some_and(|c| {
            color_set(&mut c.color, s, value);
            true
        }),
        DirectProp::UiTextFontSize => scene.get_component_mut::<UIText>(go).is_some_and(|c| {
            c.font_size = value;
            true
        }),
        DirectProp::CanvasGroupAlpha => scene.get_component_mut::<CanvasGroup>(go).is_some_and(|c| {
            c.alpha = value;
            true
        }),
        DirectProp::RectAnchoredPos(s) => scene.get_component_mut::<RectTransform>(go).is_some_and(|c| {
            if s == 0 {
                c.anchored_position.x = value;
            } else {
                c.anchored_position.y = value;
            }
            true
        }),
        DirectProp::RectSizeDelta(s) => scene.get_component_mut::<RectTransform>(go).is_some_and(|c| {
            if s == 0 {
                c.size_delta.x = value;
            } else {
                c.size_delta.y = value;
            }
            true
        }),
        DirectProp::RectRotation => scene.get_component_mut::<RectTransform>(go).is_some_and(|c| {
            c.rotation = value;
            true
        }),
        DirectProp::RectScale(s) => scene.get_component_mut::<RectTransform>(go).is_some_and(|c| {
            if s == 0 {
                c.scale.x = value;
            } else {
                c.scale.y = value;
            }
            true
        }),
        DirectProp::Fallback => write_animated_fallback(scene, go, component, property, value),
    }
}

fn read_animated_fallback(scene: &mut Scene, go: ObjectId, component: &str, property: &str) -> Option<f32> {
    if component == "GameObject" {
        let active = scene.get(go)?.active_self();
        return (property == "active").then_some(if active { 1.0 } else { 0.0 });
    }
    let (base, sub) = split_property(property);
    if component == Transform::TYPE_NAME {
        scene.get(go)?;
        let t = scene.transform(go);
        let s = sub?;
        return match base {
            "localPosition" if s < 3 => Some(t.local_position[s]),
            "localScale" if s < 3 => Some(t.local_scale[s]),
            "localEulerAngles" if s < 3 => Some(t.euler_angles()[s]),
            "localRotation" => Some(quat_get(&t.local_rotation, s)),
            _ => None,
        };
    }
    let cid = scene.find_component_by_name(go, component)?;
    let mut a = NumericAccess { target: base, sub, write: false, found: false, value: 0.0 };
    scene.component_mut(cid)?.data.describe(&mut a);
    a.found.then_some(a.value)
}

fn write_animated_fallback(scene: &mut Scene, go: ObjectId, component: &str, property: &str, value: f32) -> bool {
    if component == "GameObject" {
        if property != "active" || scene.get(go).is_none() {
            return false;
        }
        scene.set_active(go, value > 0.5);
        return true;
    }
    let (base, sub) = split_property(property);
    if component == Transform::TYPE_NAME {
        let Some(s) = sub else { return false };
        if scene.get(go).is_none() {
            return false;
        }
        match base {
            "localPosition" if s < 3 => scene.transform_mut(go).local_position[s] = value,
            "localScale" if s < 3 => scene.transform_mut(go).local_scale[s] = value,
            "localEulerAngles" if s < 3 => {
                let mut e = scene.transform(go).euler_angles();
                e[s] = value;
                scene.set_euler_angles(go, e);
            }
            "localRotation" => {
                let mut t = scene.transform_mut(go);
                let mut q = t.local_rotation;
                quat_set(&mut q, s, value);
                t.local_rotation = q.normalized();
            }
            _ => return false,
        }
        return true;
    }
    let Some(cid) = scene.find_component_by_name(go, component) else { return false };
    let mut a = NumericAccess { target: base, sub, write: true, found: false, value };
    if let Some(e) = scene.component_mut(cid) {
        e.data.describe(&mut a);
    }
    a.found
}

/// Reads one animated property of `go`; `None` when it does not exist.
pub fn read_animated(scene: &mut Scene, go: ObjectId, component: &str, property: &str) -> Option<f32> {
    read_direct_prop(scene, go, resolve_direct_prop(component, property), component, property)
}

/// Writes one animated property of `go`; false when it does not exist.
pub fn write_animated(scene: &mut Scene, go: ObjectId, component: &str, property: &str, value: f32) -> bool {
    write_direct_prop(scene, go, resolve_direct_prop(component, property), component, property, value)
}

/// Every asset-reference property of `go` that can be animated (e.g. `SpriteRenderer.sprite`).
pub fn collect_animatable_assets(scene: &mut Scene, go: ObjectId) -> Vec<AnimatableAssetProperty> {
    let mut out = Vec::new();
    let Some(obj) = scene.get(go) else { return out };
    let comps = obj.components().to_vec();
    for cid in comps {
        let Some(entry) = scene.component_mut(cid) else { continue };
        let ty = entry.data.type_name();
        if ty == "Script" || ty == "Animator" {
            continue;
        }
        let mut lister = AssetPropertyLister { out: &mut out, component: ty.to_owned() };
        entry.data.describe(&mut lister);
    }
    out
}

/// Reads one animated asset-reference property of `go`; `None` when it does not exist.
pub fn read_animated_asset(scene: &mut Scene, go: ObjectId, component: &str, property: &str) -> Option<String> {
    let cid = scene.find_component_by_name(go, component)?;
    let mut a = AssetRefAccess { target: property, write: false, found: false, value: String::new() };
    scene.component_mut(cid)?.data.describe(&mut a);
    a.found.then_some(a.value)
}

/// Writes one animated asset-reference property of `go`; false when it does not exist.
pub fn write_animated_asset(scene: &mut Scene, go: ObjectId, component: &str, property: &str, value: &str) -> bool {
    let Some(cid) = scene.find_component_by_name(go, component) else { return false };
    let mut a = AssetRefAccess { target: property, write: true, found: false, value: value.to_owned() };
    if let Some(e) = scene.component_mut(cid) {
        e.data.describe(&mut a);
    }
    a.found
}

/// The object addressed by `path` below `root` ("" = root itself).
pub fn resolve_animation_path(scene: &Scene, root: ObjectId, path: &str) -> Option<ObjectId> {
    let mut cur = root;
    scene.get(root)?;
    for part in path.split('/').filter(|p| !p.is_empty()) {
        cur =
            scene.transform(cur).children().iter().copied().find(|&c| scene.get(c).is_some_and(|g| g.name == part))?;
    }
    Some(cur)
}

/// Path of `target` relative to `root` ("" when equal, `None` when not a descendant).
pub fn animation_path_of(scene: &Scene, root: ObjectId, target: ObjectId) -> Option<String> {
    let mut parts = Vec::new();
    let mut t = Some(target);
    while let Some(id) = t {
        if id == root {
            parts.reverse();
            return Some(parts.join("/"));
        }
        parts.push(scene.get(id)?.name.as_str());
        t = scene.transform(id).parent();
    }
    None
}
