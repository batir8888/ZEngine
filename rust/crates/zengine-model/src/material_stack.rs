//! Persistent, non-destructive multi-channel material layer stack stored in `.zmodel` (M-62).
//! Supports Fill, Paint, Group, and Filter layers with per-layer masks, blend modes,
//! opacity, visibility, locking, reordering, duplication, and multi-channel before/after diffing.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use image::{Rgb, RgbImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use zengine_math::{Vec2, Vec3};

use crate::bake::{dilate_image, dilate_image_subregion, encode_png};
use crate::bmesh::triangulate_polygon_indices;
use crate::document::TextureSlot;
use crate::multires;
use crate::paint::{Blend, Channel, DirtyRect, Placement, Wear};
use crate::stroke::{BrushPath, Footprint, Texel};
use crate::{BMesh, EmbeddedTexture, FaceId, ModelDocument, ModelError, Result};

fn default_size() -> u32 {
    512
}
fn default_padding() -> u32 {
    3
}
fn default_true() -> bool {
    true
}
fn default_one() -> f32 {
    1.0
}

/// Persistent editable layer stack attached to a `ModelMaterial` in `.zmodel`.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MaterialStack {
    #[serde(default = "default_size")]
    pub size: u32,
    #[serde(default = "default_padding")]
    pub padding: u32,
    #[serde(default)]
    pub layers: Vec<MaterialLayer>,
}

impl Default for MaterialStack {
    fn default() -> Self {
        Self { size: default_size(), padding: default_padding(), layers: Vec::new() }
    }
}

/// One node in a material layer stack (fill, paint, group, or adjustment filter).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MaterialLayer {
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub blend: Blend,
    /// Optional explicit channel subset; empty means all channels populated by this layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<Channel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<LayerMask>,
    #[serde(flatten)]
    pub kind: LayerKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayerKind {
    Fill {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        albedo: Option<[u8; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normal: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        roughness: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metallic: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occlusion: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emissive: Option<[u8; 3]>,
    },
    Paint {
        #[serde(default)]
        strokes: Vec<LayerStroke>,
    },
    Group {
        #[serde(default)]
        children: Vec<MaterialLayer>,
    },
    Filter {
        #[serde(flatten)]
        filter: LayerFilter,
    },
}

/// Multi-channel stroke stored inside a `LayerKind::Paint` layer.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LayerStroke {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush: Option<crate::brush::BrushRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Placement>,
    #[serde(default)]
    pub stabilize: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wear: Option<Wear>,
    #[serde(flatten)]
    pub path: BrushPath,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub albedo: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occlusion: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emissive: Option<[u8; 3]>,
    #[serde(default)]
    pub alpha: crate::detail::Alpha,
    /// When true, erases this paint layer's coverage back toward the underlying layer (M-105).
    #[serde(default)]
    pub erase: bool,
}

/// Brush mode when painting into a `LayerMask` (M-104).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskMode {
    /// Blend toward explicit `value`.
    #[default]
    Replace,
    /// White mask brush: reveal (`1.0`).
    Add,
    /// Black mask brush: hide (`0.0`).
    Subtract,
    /// Partial restore toward `LayerMask::base`.
    Restore,
}

/// How a `MaskSelector` combines with the current mask buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskCombine {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// Selection generator for masks and flood-fill (M-104).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "select", rename_all = "snake_case")]
pub enum MaskSelector {
    /// Select texels whose current composited color is within `tolerance` (0..1) of `color`.
    Color {
        color: [u8; 3],
        #[serde(default = "default_tol")]
        tolerance: f32,
        #[serde(default)]
        contiguous_seed: Option<[f32; 3]>,
        #[serde(default)]
        combine: MaskCombine,
    },
    /// Topological flood-fill of connected mesh faces starting from the face nearest `seed`
    /// (protects adjacent touching shells/sleeves).
    Connected {
        seed: [f32; 3],
        #[serde(default)]
        combine: MaskCombine,
    },
    /// Select all faces matching a `FaceQuery`.
    Faces {
        query: Box<crate::select::FaceQuery>,
        #[serde(default)]
        combine: MaskCombine,
    },
    /// Select all faces assigned to `material`.
    Material {
        material: u16,
        #[serde(default)]
        combine: MaskCombine,
    },
    /// Flood-fill the UV island containing the face nearest `seed` (stops at UV seams/discontinuities).
    UvIsland {
        seed: [f32; 3],
        #[serde(default)]
        combine: MaskCombine,
    },
    /// Sample a 2D alpha stencil in UV space (`center` in `0..1`, `scale` in UV units).
    Stencil {
        alpha: crate::detail::Alpha,
        #[serde(default = "default_uv_center")]
        center: [f32; 2],
        #[serde(default = "default_one")]
        scale: f32,
        #[serde(default)]
        combine: MaskCombine,
    },
}

fn default_tol() -> f32 {
    0.15
}
fn default_uv_center() -> [f32; 2] {
    [0.5, 0.5]
}

/// Grayscale stroke painting into a `LayerMask` (`0.0` = hide/erase, `1.0` = reveal).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MaskStroke {
    #[serde(flatten)]
    pub path: BrushPath,
    #[serde(default)]
    pub mode: MaskMode,
    #[serde(default)]
    pub value: f32,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub stabilize: f32,
    #[serde(default)]
    pub alpha: crate::detail::Alpha,
}

/// Non-destructive layer mask combining a uniform base, optional face tag, selectors, grayscale strokes,
/// and border expand/shrink/feather refinement (M-104).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LayerMask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selectors: Vec<MaskSelector>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strokes: Vec<MaskStroke>,
    #[serde(default = "default_one")]
    pub base: f32,
    #[serde(default)]
    pub expand_px: u32,
    #[serde(default)]
    pub shrink_px: u32,
    #[serde(default)]
    pub feather_px: f32,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "default_one")]
    pub opacity: f32,
}

impl Default for LayerMask {
    fn default() -> Self {
        Self {
            face_tag: None,
            selectors: Vec::new(),
            strokes: Vec::new(),
            base: 1.0,
            expand_px: 0,
            shrink_px: 0,
            feather_px: 0.0,
            invert: false,
            opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "filter", rename_all = "snake_case")]
pub enum LayerFilter {
    Levels {
        #[serde(default)]
        in_min: f32,
        #[serde(default = "default_one")]
        in_max: f32,
        #[serde(default = "default_one")]
        gamma: f32,
        #[serde(default)]
        out_min: f32,
        #[serde(default = "default_one")]
        out_max: f32,
    },
    Hsl {
        #[serde(default)]
        hue_deg: f32,
        #[serde(default = "default_one")]
        saturation: f32,
        #[serde(default)]
        lightness: f32,
    },
    Blur {
        #[serde(default = "default_one")]
        sigma: f32,
    },
    Sharpen {
        #[serde(default = "default_one")]
        sigma: f32,
        #[serde(default = "default_one")]
        amount: f32,
    },
    Invert,
    Desaturate,
}

/// Recipe / API action on a material's layer stack.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LayerAction {
    Add {
        layer: MaterialLayer,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default)]
        group: Option<String>,
    },
    Remove {
        name: String,
    },
    Reorder {
        name: String,
        to_index: usize,
    },
    Set {
        name: String,
        #[serde(default)]
        visible: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
        #[serde(default)]
        opacity: Option<f32>,
        #[serde(default)]
        blend: Option<Blend>,
        #[serde(default)]
        channels: Option<Vec<Channel>>,
        #[serde(default)]
        mask: Option<LayerMask>,
        #[serde(default)]
        clear_mask: bool,
    },
    Duplicate {
        name: String,
        new_name: String,
        #[serde(default)]
        index: Option<usize>,
    },
    Paint {
        name: String,
        stroke: Box<LayerStroke>,
    },
    MaskPaint {
        name: String,
        stroke: MaskStroke,
    },
    Rebake,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MaterialLayerOp {
    #[serde(default)]
    pub part: Option<String>,
    #[serde(default)]
    pub material: u16,
    #[serde(default)]
    pub size: Option<u32>,
    #[serde(default)]
    pub padding: Option<u32>,
    #[serde(flatten)]
    pub action: LayerAction,
}

/// Per-channel before/after difference report.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChannelDiff {
    pub channel: String,
    pub changed_texels: usize,
    pub mean_abs_diff: f32,
    pub max_abs_diff: u8,
    pub dirty_rect: [u32; 4],
}

/// Multi-channel before/after comparison report across all active stack channels.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CompareReport {
    pub channels: Vec<ChannelDiff>,
}

/// Summary returned after applying a `MaterialLayerOp`.
#[derive(Clone, Debug, Default)]
pub struct StackReport {
    pub layers: usize,
    pub channels_baked: usize,
    pub material: usize,
}

impl MaterialLayer {
    fn validate(&self, depth: usize) -> Result<()> {
        if depth > 8 {
            return Err(ModelError::invalid("material layer nesting exceeds max depth 8"));
        }
        if self.name.trim().is_empty() {
            return Err(ModelError::invalid("material layer name must be non-empty"));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(ModelError::invalid("material layer opacity must be in 0..1"));
        }
        if let Some(m) = &self.mask {
            if !(0.0..=1.0).contains(&m.base) || !(0.0..=1.0).contains(&m.opacity) {
                return Err(ModelError::invalid("layer mask base and opacity must be in 0..1"));
            }
            for s in &m.strokes {
                if !(0.0..=1.0).contains(&s.value) || !(0.0..=1.0).contains(&s.opacity) {
                    return Err(ModelError::invalid("mask stroke value and opacity must be in 0..1"));
                }
                s.alpha.validate()?;
            }
        }
        match &self.kind {
            LayerKind::Fill { roughness, metallic, height, occlusion, .. } => {
                for v in [roughness, metallic, height, occlusion].into_iter().flatten() {
                    if !(0.0..=1.0).contains(v) {
                        return Err(ModelError::invalid("fill scalar channel must be in 0..1"));
                    }
                }
            }
            LayerKind::Paint { strokes } => {
                for s in strokes {
                    if !(0.0..=1.0).contains(&s.opacity) {
                        return Err(ModelError::invalid("layer stroke opacity must be in 0..1"));
                    }
                    for v in [s.roughness, s.metallic, s.height, s.occlusion].into_iter().flatten() {
                        if !(0.0..=1.0).contains(&v) {
                            return Err(ModelError::invalid("layer stroke scalar channel must be in 0..1"));
                        }
                    }
                    s.alpha.validate()?;
                }
            }
            LayerKind::Group { children } => {
                let mut seen = BTreeSet::new();
                for child in children {
                    if !seen.insert(child.name.as_str()) {
                        return Err(ModelError::invalid(format!("duplicate layer name '{}'", child.name)));
                    }
                    child.validate(depth + 1)?;
                }
            }
            LayerKind::Filter { filter } => match filter {
                LayerFilter::Levels { gamma, .. } if !gamma.is_finite() || *gamma <= 0.0 => {
                    return Err(ModelError::invalid("levels filter gamma must be > 0"));
                }
                LayerFilter::Blur { sigma } | LayerFilter::Sharpen { sigma, .. }
                    if !sigma.is_finite() || !(0.15..=16.0).contains(sigma) =>
                {
                    return Err(ModelError::invalid("filter sigma must be in 0.15..16"));
                }
                _ => {}
            },
        }
        Ok(())
    }

    fn collect_channels(&self, out: &mut BTreeSet<u8>) {
        if !self.visible {
            return;
        }
        if !self.channels.is_empty() {
            for &ch in &self.channels {
                out.insert(channel_id(ch));
            }
            return;
        }
        match &self.kind {
            LayerKind::Fill { albedo, normal, roughness, metallic, height, occlusion, emissive } => {
                if albedo.is_some() {
                    out.insert(channel_id(Channel::Albedo));
                }
                if normal.is_some() {
                    out.insert(channel_id(Channel::Normal));
                }
                if roughness.is_some() {
                    out.insert(channel_id(Channel::Roughness));
                }
                if metallic.is_some() {
                    out.insert(channel_id(Channel::Metallic));
                }
                if height.is_some() {
                    out.insert(channel_id(Channel::Height));
                }
                if occlusion.is_some() {
                    out.insert(channel_id(Channel::Occlusion));
                }
                if emissive.is_some() {
                    out.insert(channel_id(Channel::Emissive));
                }
            }
            LayerKind::Paint { strokes } => {
                for s in strokes {
                    if s.albedo.is_some() {
                        out.insert(channel_id(Channel::Albedo));
                    }
                    if s.normal.is_some() {
                        out.insert(channel_id(Channel::Normal));
                    }
                    if s.roughness.is_some() {
                        out.insert(channel_id(Channel::Roughness));
                    }
                    if s.metallic.is_some() {
                        out.insert(channel_id(Channel::Metallic));
                    }
                    if s.height.is_some() {
                        out.insert(channel_id(Channel::Height));
                    }
                    if s.occlusion.is_some() {
                        out.insert(channel_id(Channel::Occlusion));
                    }
                    if s.emissive.is_some() {
                        out.insert(channel_id(Channel::Emissive));
                    }
                }
            }
            LayerKind::Group { children } => {
                for c in children {
                    c.collect_channels(out);
                }
            }
            LayerKind::Filter { .. } => {}
        }
    }

    fn affects_channel(&self, ch: Channel) -> bool {
        self.channels.is_empty() || self.channels.contains(&ch)
    }
}

fn channel_id(ch: Channel) -> u8 {
    match ch {
        Channel::Albedo => 0,
        Channel::Normal => 1,
        Channel::Roughness => 2,
        Channel::Metallic => 3,
        Channel::Height => 4,
        Channel::Occlusion => 5,
        Channel::Emissive => 6,
    }
}

fn channel_from_id(id: u8) -> Channel {
    match id {
        0 => Channel::Albedo,
        1 => Channel::Normal,
        2 => Channel::Roughness,
        3 => Channel::Metallic,
        4 => Channel::Height,
        5 => Channel::Occlusion,
        _ => Channel::Emissive,
    }
}

fn channel_name(ch: Channel) -> &'static str {
    match ch {
        Channel::Albedo => "albedo",
        Channel::Normal => "normal",
        Channel::Roughness => "roughness",
        Channel::Metallic => "metallic",
        Channel::Height => "height",
        Channel::Occlusion => "occlusion",
        Channel::Emissive => "emissive",
    }
}

fn find_layer_mut<'a>(layers: &'a mut [MaterialLayer], name: &str) -> Option<&'a mut MaterialLayer> {
    for l in layers {
        if l.name == name {
            return Some(l);
        }
        if let LayerKind::Group { children } = &mut l.kind
            && let Some(found) = find_layer_mut(children, name)
        {
            return Some(found);
        }
    }
    None
}

fn has_layer(layers: &[MaterialLayer], name: &str) -> bool {
    layers.iter().any(|l| {
        l.name == name
            || match &l.kind {
                LayerKind::Group { children } => has_layer(children, name),
                _ => false,
            }
    })
}

fn remove_layer(layers: &mut Vec<MaterialLayer>, name: &str) -> Result<bool> {
    if let Some(pos) = layers.iter().position(|l| l.name == name) {
        if layers[pos].locked {
            return Err(ModelError::invalid(format!("layer '{name}' is locked")));
        }
        layers.remove(pos);
        return Ok(true);
    }
    for l in layers.iter_mut() {
        if let LayerKind::Group { children } = &mut l.kind {
            if l.locked && has_layer(children, name) {
                return Err(ModelError::invalid(format!("group '{}' is locked", l.name)));
            }
            if remove_layer(children, name)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn reorder_layer(layers: &mut Vec<MaterialLayer>, name: &str, to_index: usize) -> Result<bool> {
    if let Some(pos) = layers.iter().position(|l| l.name == name) {
        if layers[pos].locked {
            return Err(ModelError::invalid(format!("layer '{name}' is locked")));
        }
        let item = layers.remove(pos);
        let dst = to_index.min(layers.len());
        layers.insert(dst, item);
        return Ok(true);
    }
    for l in layers.iter_mut() {
        if let LayerKind::Group { children } = &mut l.kind {
            if l.locked && has_layer(children, name) {
                return Err(ModelError::invalid(format!("group '{}' is locked", l.name)));
            }
            if reorder_layer(children, name, to_index)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn duplicate_layer(layers: &mut Vec<MaterialLayer>, name: &str, new_name: &str, index: Option<usize>) -> Result<bool> {
    if let Some(pos) = layers.iter().position(|l| l.name == name) {
        let mut copy = layers[pos].clone();
        copy.name = new_name.to_owned();
        copy.locked = false;
        let dst = index.unwrap_or(pos + 1).min(layers.len());
        layers.insert(dst, copy);
        return Ok(true);
    }
    for l in layers.iter_mut() {
        if let LayerKind::Group { children } = &mut l.kind {
            if l.locked && has_layer(children, name) {
                return Err(ModelError::invalid(format!("group '{}' is locked", l.name)));
            }
            if duplicate_layer(children, name, new_name, index)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn count_layers(layers: &[MaterialLayer]) -> usize {
    layers
        .iter()
        .map(|l| {
            1 + match &l.kind {
                LayerKind::Group { children } => count_layers(children),
                _ => 0,
            }
        })
        .sum()
}

/// Applies a `MaterialLayerOp` atomically to the document and re-composites the material's maps.
pub fn apply(doc: &mut ModelDocument, op: &MaterialLayerOp) -> Result<StackReport> {
    let slot = op.material as usize;
    if slot >= doc.materials.len() {
        return Err(ModelError::invalid("unknown material slot"));
    }

    let mut stack = doc.materials[slot].layers.clone().unwrap_or_default();
    if let Some(sz) = op.size {
        if !(16..=4096).contains(&sz) {
            return Err(ModelError::invalid("material stack size must be 16..4096"));
        }
        stack.size = sz;
    }
    if let Some(pad) = op.padding {
        if pad > 32 {
            return Err(ModelError::invalid("material stack padding must be 0..32"));
        }
        stack.padding = pad;
    }

    match &op.action {
        LayerAction::Add { layer, index, group } => {
            layer.validate(0)?;
            if has_layer(&stack.layers, &layer.name) {
                return Err(ModelError::invalid(format!("layer '{}' already exists", layer.name)));
            }
            if let Some(group_name) = group {
                let g = find_layer_mut(&mut stack.layers, group_name)
                    .ok_or_else(|| ModelError::not_found(format!("group '{group_name}' not found")))?;
                if g.locked {
                    return Err(ModelError::invalid(format!("group '{group_name}' is locked")));
                }
                let LayerKind::Group { children } = &mut g.kind else {
                    return Err(ModelError::invalid(format!("layer '{group_name}' is not a group")));
                };
                let dst = index.unwrap_or(children.len()).min(children.len());
                children.insert(dst, layer.clone());
            } else {
                let dst = index.unwrap_or(stack.layers.len()).min(stack.layers.len());
                stack.layers.insert(dst, layer.clone());
            }
        }
        LayerAction::Remove { name } => {
            if !remove_layer(&mut stack.layers, name)? {
                return Err(ModelError::not_found(format!("layer '{name}' not found")));
            }
        }
        LayerAction::Reorder { name, to_index } => {
            if !reorder_layer(&mut stack.layers, name, *to_index)? {
                return Err(ModelError::not_found(format!("layer '{name}' not found")));
            }
        }
        LayerAction::Set { name, visible, locked, opacity, blend, channels, mask, clear_mask } => {
            let l = find_layer_mut(&mut stack.layers, name)
                .ok_or_else(|| ModelError::not_found(format!("layer '{name}' not found")))?;
            let unlocking_only = *locked == Some(false)
                && visible.is_none()
                && opacity.is_none()
                && blend.is_none()
                && channels.is_none()
                && mask.is_none()
                && !*clear_mask;
            if l.locked && !unlocking_only && *locked != Some(false) {
                return Err(ModelError::invalid(format!("layer '{name}' is locked")));
            }
            if let Some(v) = visible {
                l.visible = *v;
            }
            if let Some(lk) = locked {
                l.locked = *lk;
            }
            if let Some(o) = opacity {
                l.opacity = *o;
            }
            if let Some(b) = blend {
                l.blend = *b;
            }
            if let Some(ch) = channels {
                l.channels = ch.clone();
            }
            if *clear_mask {
                l.mask = None;
            } else if let Some(m) = mask {
                l.mask = Some(m.clone());
            }
            l.validate(0)?;
        }
        LayerAction::Duplicate { name, new_name, index } => {
            if new_name.trim().is_empty() || has_layer(&stack.layers, new_name) {
                return Err(ModelError::invalid(format!("duplicate target name '{new_name}' is invalid or exists")));
            }
            if !duplicate_layer(&mut stack.layers, name, new_name, *index)? {
                return Err(ModelError::not_found(format!("layer '{name}' not found")));
            }
        }
        LayerAction::Paint { name, stroke } => {
            let l = find_layer_mut(&mut stack.layers, name)
                .ok_or_else(|| ModelError::not_found(format!("layer '{name}' not found")))?;
            if l.locked {
                return Err(ModelError::invalid(format!("layer '{name}' is locked")));
            }
            let LayerKind::Paint { strokes } = &mut l.kind else {
                return Err(ModelError::invalid(format!("layer '{name}' is not a paint layer")));
            };
            strokes.push((**stroke).clone());
            l.validate(0)?;
        }
        LayerAction::MaskPaint { name, stroke } => {
            let l = find_layer_mut(&mut stack.layers, name)
                .ok_or_else(|| ModelError::not_found(format!("layer '{name}' not found")))?;
            if l.locked {
                return Err(ModelError::invalid(format!("layer '{name}' is locked")));
            }
            let m = l.mask.get_or_insert_with(LayerMask::default);
            m.strokes.push(stroke.clone());
            l.validate(0)?;
        }
        LayerAction::Rebake => {}
    }

    // Validate, render, and encode maps against `&*doc` first for zero-clone atomic rollback.
    let baked = composite_into_document(doc, op.part.as_deref(), op.material, &stack)?;
    doc.materials[slot].layers = Some(stack.clone());
    Ok(StackReport { layers: count_layers(&stack.layers), channels_baked: baked, material: slot })
}

/// Compares the composited PBR maps of `material` with vs without a named layer (before/after).
pub fn compare_layer(
    doc: &ModelDocument,
    part: Option<&str>,
    material: u16,
    layer_name: &str,
) -> Result<CompareReport> {
    let slot = material as usize;
    let mat = doc.materials.get(slot).ok_or_else(|| ModelError::invalid("unknown material slot"))?;
    let stack = mat.layers.as_ref().ok_or_else(|| ModelError::not_found("material has no editable layer stack"))?;
    if !has_layer(&stack.layers, layer_name) {
        return Err(ModelError::not_found(format!("layer '{layer_name}' not found")));
    }

    let mut without = stack.clone();
    if let Some(l) = find_layer_mut(&mut without.layers, layer_name) {
        l.visible = false;
    }

    let after_maps = render_stack_maps(doc, part, material, stack)?;
    let before_maps = render_stack_maps(doc, part, material, &without)?;
    Ok(diff_map_sets(&before_maps, &after_maps))
}

fn diff_map_sets(before: &BTreeMap<u8, RgbImage>, after: &BTreeMap<u8, RgbImage>) -> CompareReport {
    let mut all_ids = BTreeSet::new();
    all_ids.extend(before.keys().copied());
    all_ids.extend(after.keys().copied());
    let mut channels = Vec::new();
    for id in all_ids {
        let ch = channel_from_id(id);
        let (Some(a), Some(b)) = (before.get(&id), after.get(&id)) else { continue };
        let (w, h) = (a.width().min(b.width()), a.height().min(b.height()));
        let mut changed = 0usize;
        let mut sum_diff = 0u64;
        let mut max_diff = 0u8;
        let mut dirty = DirtyRect::empty();
        for y in 0..h {
            for x in 0..w {
                let pa = a.get_pixel(x, y).0;
                let pb = b.get_pixel(x, y).0;
                let d = pa[0].abs_diff(pb[0]).max(pa[1].abs_diff(pb[1])).max(pa[2].abs_diff(pb[2]));
                if d > 0 {
                    changed += 1;
                    sum_diff += d as u64;
                    max_diff = max_diff.max(d);
                    dirty.include(x, y);
                }
            }
        }
        let total = (w as usize * h as usize).max(1);
        channels.push(ChannelDiff {
            channel: channel_name(ch).into(),
            changed_texels: changed,
            mean_abs_diff: sum_diff as f32 / total as f32,
            max_abs_diff: max_diff,
            dirty_rect: dirty.to_array(),
        });
    }
    CompareReport { channels }
}

struct Sample {
    x: u32,
    y: u32,
    texel: Texel,
}

fn cross2(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn rasterize_material(mesh: &BMesh, faces: &[FaceId], size: u32) -> Result<(Vec<Sample>, Vec<bool>)> {
    let mut samples = Vec::new();
    let mut mask = vec![false; (size * size) as usize];
    let mut normals = vec![Vec3::ZERO; mesh.vert_slots()];
    for id in mesh.vert_ids() {
        normals[id.0 as usize] = mesh.vert_normal(id);
    }
    for &fid in faces {
        let face = mesh.face(fid).unwrap();
        let normal = mesh.face_normal(fid);
        for ids in triangulate_polygon_indices(mesh, &face.verts, normal) {
            let [a, b, c] = ids.map(|i| face.loops[i].uv * size as f32);
            let area = cross2(b - a, c - a);
            if area.abs() < 1e-8
                || [a, b, c].iter().any(|pt| {
                    pt.x < -0.001 || pt.x > size as f32 + 0.001 || pt.y < -0.001 || pt.y > size as f32 + 0.001
                })
            {
                return Err(ModelError::invalid(format!(
                    "material stack requires a UV atlas in [0,1] with nonzero area (face {})",
                    fid.0
                )));
            }
            let p = ids.map(|i| mesh.pos(face.verts[i]));
            let n = ids.map(|i| if face.smooth { normals[face.verts[i].0 as usize] } else { normal });
            let min = |a: f32, b: f32, c: f32| a.min(b).min(c).floor().max(0.0) as u32;
            let max = |a: f32, b: f32, c: f32| (a.max(b).max(c).ceil() as u32).min(size);
            for y in min(a.y, b.y, c.y)..max(a.y, b.y, c.y) {
                for x in min(a.x, b.x, c.x)..max(a.x, b.x, c.x) {
                    let pt = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let u = cross2(b - pt, c - pt) / area;
                    let v = cross2(c - pt, a - pt) / area;
                    let w = 1.0 - u - v;
                    if u.min(v).min(w) < -1e-5 {
                        continue;
                    }
                    let idx = (y * size + x) as usize;
                    if mask[idx] {
                        continue;
                    }
                    mask[idx] = true;
                    let point = p[0] * u + p[1] * v + p[2] * w;
                    let sn = (n[0] * u + n[1] * v + n[2] * w).normalize();
                    samples.push(Sample { x, y, texel: Texel { face: fid, p: point, n: sn } });
                }
            }
        }
    }
    Ok((samples, mask))
}

fn channel_blank(ch: Channel, mat: &crate::ModelMaterial) -> [f32; 3] {
    match ch {
        Channel::Albedo => [mat.base_color[0], mat.base_color[1], mat.base_color[2]],
        Channel::Normal => [0.5, 0.5, 1.0],
        Channel::Height => [0.5; 3],
        Channel::Roughness => [mat.roughness; 3],
        Channel::Metallic => [mat.metallic; 3],
        Channel::Occlusion => [1.0; 3],
        Channel::Emissive => mat.emissive,
    }
}

fn encode_channel(ch: Channel, c: [f32; 3]) -> [u8; 3] {
    let c = match ch {
        Channel::Normal => {
            let n = Vec3::new(c[0] * 2.0 - 1.0, c[1] * 2.0 - 1.0, c[2] * 2.0 - 1.0).normalize();
            if n == Vec3::ZERO {
                return [128, 128, 255];
            }
            [n.x, n.y, n.z].map(|x| (0.5 + 0.5 * x).clamp(0.0, 1.0))
        }
        Channel::Height | Channel::Occlusion | Channel::Roughness | Channel::Metallic => [c[0].clamp(0.0, 1.0); 3],
        _ => c.map(|x| x.clamp(0.0, 1.0)),
    };
    c.map(|x| (255.0 * x).round() as u8)
}

fn mix3(a: [f32; 3], b: [f32; 3], f: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f]
}

fn blend3(mode: Blend, base: [f32; 3], over: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| {
        let (d, s) = (base[i], over[i]);
        match mode {
            Blend::Normal => s,
            Blend::Multiply => d * s,
            Blend::Screen => 1.0 - (1.0 - d) * (1.0 - s),
            Blend::Overlay if d < 0.5 => 2.0 * d * s,
            Blend::Overlay => 1.0 - 2.0 * (1.0 - d) * (1.0 - s),
        }
    })
}

fn closest_face_to_seed(mesh: &BMesh, seed: [f32; 3]) -> Option<FaceId> {
    let p = Vec3::new(seed[0], seed[1], seed[2]);
    mesh.face_ids()
        .map(|f| {
            let d = mesh.face_center(f) - p;
            (f, d.dot(d))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(f, _)| f)
}

fn flood_connected_faces(mesh: &BMesh, seed: [f32; 3], stop_at_uv_seams: bool) -> BTreeSet<FaceId> {
    let mut visited = BTreeSet::new();
    let Some(start) = closest_face_to_seed(mesh, seed) else { return visited };
    let mut queue = std::collections::VecDeque::new();
    visited.insert(start);
    queue.push_back(start);
    while let Some(fid) = queue.pop_front() {
        for eid in mesh.face_edges(fid) {
            if stop_at_uv_seams && mesh.edge(eid).is_some_and(|e| e.seam) {
                continue;
            }
            for &nf in mesh.edge_faces(eid) {
                if nf == fid || visited.contains(&nf) {
                    continue;
                }
                if stop_at_uv_seams && !faces_share_uv_edge(mesh, fid, nf, eid) {
                    continue;
                }
                visited.insert(nf);
                queue.push_back(nf);
            }
        }
    }
    visited
}

fn faces_share_uv_edge(mesh: &BMesh, fa: FaceId, fb: FaceId, eid: crate::EdgeId) -> bool {
    let (Some(a), Some(b), Some(e)) = (mesh.face(fa), mesh.face(fb), mesh.edge(eid)) else { return false };
    let uv_of = |face: &crate::bmesh::Face, v: crate::VertId| -> Option<Vec2> {
        face.verts.iter().position(|&id| id == v).map(|i| face.loops[i].uv)
    };
    let (Some(ua0), Some(ua1), Some(ub0), Some(ub1)) =
        (uv_of(a, e.verts[0]), uv_of(a, e.verts[1]), uv_of(b, e.verts[0]), uv_of(b, e.verts[1]))
    else {
        return false;
    };
    (ua0.x - ub0.x).hypot(ua0.y - ub0.y) < 1e-4 && (ua1.x - ub1.x).hypot(ua1.y - ub1.y) < 1e-4
}

fn combine_mask(cur: f32, sel: f32, mode: MaskCombine) -> f32 {
    match mode {
        MaskCombine::Replace => sel,
        MaskCombine::Add => cur.max(sel),
        MaskCombine::Subtract => (cur - sel).clamp(0.0, 1.0),
        MaskCombine::Intersect => cur.min(sel),
    }
}

/// Double-buffered separable 3x3 morphological dilation/erosion (`radius` passes, zero per-pass clones).
fn morph_mask_grid(grid: &mut [f32], w: u32, h: u32, radius: u32, dilate: bool) {
    let (wi, hi) = (w as usize, h as usize);
    if wi == 0 || hi == 0 || radius == 0 {
        return;
    }
    let mut tmp = vec![0.0f32; wi * hi];
    for _ in 0..radius {
        // Horizontal 1D pass: `grid` -> `tmp`.
        for y in 0..hi {
            let row = y * wi;
            for x in 0..wi {
                let mut best = grid[row + x];
                if x > 0 {
                    let v = grid[row + x - 1];
                    best = if dilate { best.max(v) } else { best.min(v) };
                }
                if x + 1 < wi {
                    let v = grid[row + x + 1];
                    best = if dilate { best.max(v) } else { best.min(v) };
                }
                tmp[row + x] = best;
            }
        }
        // Vertical 1D pass: `tmp` -> `grid`.
        for y in 0..hi {
            let row = y * wi;
            for x in 0..wi {
                let mut best = tmp[row + x];
                if y > 0 {
                    let v = tmp[(y - 1) * wi + x];
                    best = if dilate { best.max(v) } else { best.min(v) };
                }
                if y + 1 < hi {
                    let v = tmp[(y + 1) * wi + x];
                    best = if dilate { best.max(v) } else { best.min(v) };
                }
                grid[row + x] = best;
            }
        }
    }
}

fn eval_mask(
    mesh: &BMesh,
    samples: &[Sample],
    size: u32,
    backdrop: &[[f32; 3]],
    mask: Option<&LayerMask>,
) -> Result<Vec<f32>> {
    let Some(m) = mask else {
        return Ok(vec![1.0; samples.len()]);
    };
    let tag_set = m
        .face_tag
        .as_ref()
        .map(|t| mesh.face_tags.get(t).ok_or_else(|| ModelError::selection(format!("unknown mask face tag '{t}'"))))
        .transpose()?;
    let mut vals = vec![m.base; samples.len()];

    // 1. Apply structured selectors (color, connected shell, faces, material, UV island, stencil).
    for sel in &m.selectors {
        match sel {
            MaskSelector::Color { color, tolerance, contiguous_seed, combine } => {
                let target = color.map(|c| c as f32 / 255.0);
                let tol = tolerance.clamp(0.0, 1.0);
                let matches_color = |i: usize| {
                    let b = backdrop[i];
                    let d = (b[0] - target[0]).abs().max((b[1] - target[1]).abs()).max((b[2] - target[2]).abs());
                    d <= tol
                };
                if let Some(seed) = contiguous_seed {
                    let sp = Vec3::new(seed[0], seed[1], seed[2]);
                    let mut grid_idx = vec![usize::MAX; (size * size) as usize];
                    for (i, s) in samples.iter().enumerate() {
                        grid_idx[(s.y * size + s.x) as usize] = i;
                    }
                    let start = samples
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| {
                            (a.texel.p - sp).dot(a.texel.p - sp).total_cmp(&(b.texel.p - sp).dot(b.texel.p - sp))
                        })
                        .map(|(i, _)| i);
                    let mut flood = vec![false; samples.len()];
                    if let Some(si) = start
                        && matches_color(si)
                    {
                        let mut q = std::collections::VecDeque::new();
                        flood[si] = true;
                        q.push_back(si);
                        while let Some(ci) = q.pop_front() {
                            let (cx, cy) = (samples[ci].x as i32, samples[ci].y as i32);
                            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                                let (nx, ny) = (cx + dx, cy + dy);
                                if nx >= 0 && ny >= 0 && nx < size as i32 && ny < size as i32 {
                                    let ni = grid_idx[(ny as u32 * size + nx as u32) as usize];
                                    if ni != usize::MAX && !flood[ni] && matches_color(ni) {
                                        flood[ni] = true;
                                        q.push_back(ni);
                                    }
                                }
                            }
                        }
                    }
                    for (i, &hit) in flood.iter().enumerate() {
                        vals[i] = combine_mask(vals[i], if hit { 1.0 } else { 0.0 }, *combine);
                    }
                } else {
                    for (i, v) in vals.iter_mut().enumerate() {
                        *v = combine_mask(*v, if matches_color(i) { 1.0 } else { 0.0 }, *combine);
                    }
                }
            }
            MaskSelector::Connected { seed, combine } => {
                let faces = flood_connected_faces(mesh, *seed, false);
                for (i, s) in samples.iter().enumerate() {
                    vals[i] = combine_mask(vals[i], if faces.contains(&s.texel.face) { 1.0 } else { 0.0 }, *combine);
                }
            }
            MaskSelector::Faces { query, combine } => {
                let faces: BTreeSet<_> = crate::select::select_faces(mesh, query)?.into_iter().collect();
                for (i, s) in samples.iter().enumerate() {
                    vals[i] = combine_mask(vals[i], if faces.contains(&s.texel.face) { 1.0 } else { 0.0 }, *combine);
                }
            }
            MaskSelector::Material { material, combine } => {
                for (i, s) in samples.iter().enumerate() {
                    let hit = mesh.face(s.texel.face).is_some_and(|f| f.material == *material);
                    vals[i] = combine_mask(vals[i], if hit { 1.0 } else { 0.0 }, *combine);
                }
            }
            MaskSelector::UvIsland { seed, combine } => {
                let faces = flood_connected_faces(mesh, *seed, true);
                for (i, s) in samples.iter().enumerate() {
                    vals[i] = combine_mask(vals[i], if faces.contains(&s.texel.face) { 1.0 } else { 0.0 }, *combine);
                }
            }
            MaskSelector::Stencil { alpha, center, scale, combine } => {
                alpha.validate()?;
                let inv_scale = 1.0 / scale.max(1e-4);
                let inv_size = 1.0 / size as f32;
                for (i, s) in samples.iter().enumerate() {
                    let u = ((s.x as f32 + 0.5) * inv_size - center[0]) * 2.0 * inv_scale;
                    let v = ((s.y as f32 + 0.5) * inv_size - center[1]) * 2.0 * inv_scale;
                    let w = if u.abs() <= 1.0 && v.abs() <= 1.0 { alpha.sample(u, v) } else { 0.0 };
                    vals[i] = combine_mask(vals[i], w, *combine);
                }
            }
        }
    }

    // 2. Apply grayscale mask strokes (Add / Subtract / Restore / Replace, with optional geodesic fold protection).
    let mut surface = None;
    for s in &m.strokes {
        let path = crate::detail::stabilized(&s.path, s.stabilize)?;
        let fp = Footprint::new(&path, mesh, &mut surface, true)?;
        let first = Vec3::new(path.points[0][0], path.points[0][1], path.points[0][2]);
        let target_val = match s.mode {
            MaskMode::Replace => s.value,
            MaskMode::Add => 1.0,
            MaskMode::Subtract => 0.0,
            MaskMode::Restore => m.base,
        };
        for (i, sample) in samples.iter().enumerate() {
            let mut w = fp.texel(&sample.texel) * s.opacity;
            if w <= 0.0 {
                continue;
            }
            if !matches!(s.alpha, crate::detail::Alpha::Preset(crate::detail::Preset::Solid)) {
                let d = (sample.texel.p - first) / path.radius;
                let axis = sample.texel.n;
                let seed = if axis.x.abs() < 0.99 { Vec3::RIGHT } else { Vec3::UP };
                let u = (seed - axis * axis.dot(seed)).normalize();
                w *= s.alpha.sample(u.dot(d), axis.cross(u).dot(d));
            }
            if w > 0.0 {
                vals[i] = vals[i] + (target_val - vals[i]) * w.clamp(0.0, 1.0);
            }
        }
    }

    // 3. Optional UV-space expand, shrink, and Gaussian feathering restricted to the active sample bbox.
    if (m.expand_px > 0 || m.shrink_px > 0 || m.feather_px > 0.05) && !samples.is_empty() {
        let expand = m.expand_px.min(32);
        let shrink = m.shrink_px.min(32);
        let feather = m.feather_px.min(32.0);
        let pad = expand + shrink + if feather > 0.05 { (feather * 3.0).ceil() as u32 + 2 } else { 0 };
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for s in samples {
            x0 = x0.min(s.x);
            y0 = y0.min(s.y);
            x1 = x1.max(s.x);
            y1 = y1.max(s.y);
        }
        x0 = x0.saturating_sub(pad);
        y0 = y0.saturating_sub(pad);
        x1 = (x1.saturating_add(pad) + 1).min(size);
        y1 = (y1.saturating_add(pad) + 1).min(size);
        let gw = (x1 - x0).max(1);
        let gh = (y1 - y0).max(1);
        let mut grid = vec![0.0f32; (gw * gh) as usize];
        for (i, s) in samples.iter().enumerate() {
            grid[((s.y - y0) * gw + (s.x - x0)) as usize] = vals[i].clamp(0.0, 1.0);
        }
        if expand > 0 {
            morph_mask_grid(&mut grid, gw, gh, expand, true);
        }
        if shrink > 0 {
            morph_mask_grid(&mut grid, gw, gh, shrink, false);
        }
        if feather > 0.05 {
            let gray = image::GrayImage::from_fn(gw, gh, |x, y| {
                image::Luma([(grid[(y * gw + x) as usize] * 255.0).round() as u8])
            });
            let blurred = image::imageops::blur(&gray, feather);
            for (i, s) in samples.iter().enumerate() {
                vals[i] = blurred.get_pixel(s.x - x0, s.y - y0)[0] as f32 / 255.0;
            }
        } else {
            for (i, s) in samples.iter().enumerate() {
                vals[i] = grid[((s.y - y0) * gw + (s.x - x0)) as usize];
            }
        }
    }

    for (i, sample) in samples.iter().enumerate() {
        let mut v = vals[i].clamp(0.0, 1.0);
        if let Some(set) = tag_set
            && !set.contains(&sample.texel.face)
        {
            v = 0.0;
        }
        if m.invert {
            v = 1.0 - v;
        }
        vals[i] = v * m.opacity;
    }
    Ok(vals)
}

fn fill_value(kind: &LayerKind, ch: Channel) -> Option<[f32; 3]> {
    let LayerKind::Fill { albedo, normal, roughness, metallic, height, occlusion, emissive } = kind else {
        return None;
    };
    match ch {
        Channel::Albedo => albedo.map(|c| c.map(|x| x as f32 / 255.0)),
        Channel::Emissive => emissive.map(|c| c.map(|x| x as f32 / 255.0)),
        Channel::Normal => normal.map(|n| {
            let v = Vec3::new(n[0], n[1], n[2]).normalize();
            if v == Vec3::ZERO { [0.5, 0.5, 1.0] } else { [0.5 + 0.5 * v.x, 0.5 + 0.5 * v.y, 0.5 + 0.5 * v.z] }
        }),
        Channel::Roughness => roughness.map(|v| [v; 3]),
        Channel::Metallic => metallic.map(|v| [v; 3]),
        Channel::Height => height.map(|v| [v; 3]),
        Channel::Occlusion => occlusion.map(|v| [v; 3]),
    }
}

fn stroke_value(s: &LayerStroke, ch: Channel) -> Option<[f32; 3]> {
    match ch {
        Channel::Albedo => s.albedo.map(|c| c.map(|x| x as f32 / 255.0)),
        Channel::Emissive => s.emissive.map(|c| c.map(|x| x as f32 / 255.0)),
        Channel::Normal => s.normal.map(|n| {
            let v = Vec3::new(n[0], n[1], n[2]).normalize();
            if v == Vec3::ZERO { [0.5, 0.5, 1.0] } else { [0.5 + 0.5 * v.x, 0.5 + 0.5 * v.y, 0.5 + 0.5 * v.z] }
        }),
        Channel::Roughness => s.roughness.map(|v| [v; 3]),
        Channel::Metallic => s.metallic.map(|v| [v; 3]),
        Channel::Height => s.height.map(|v| [v; 3]),
        Channel::Occlusion => s.occlusion.map(|v| [v; 3]),
    }
}

fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - c[0]).abs() < 1e-6 {
        ((c[1] - c[2]) / d + if c[1] < c[2] { 6.0 } else { 0.0 }) / 6.0
    } else if (max - c[1]).abs() < 1e-6 {
        ((c[2] - c[0]) / d + 2.0) / 6.0
    } else {
        ((c[0] - c[1]) / d + 4.0) / 6.0
    };
    [h, s, l]
}

fn hsl_to_rgb(hsl: [f32; 3]) -> [f32; 3] {
    let (h, s, l) = (hsl[0].rem_euclid(1.0), hsl[1].clamp(0.0, 1.0), hsl[2].clamp(0.0, 1.0));
    if s < 1e-6 {
        return [l; 3];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0)]
}

fn composite_layers(
    mesh: &BMesh,
    samples: &[Sample],
    size: u32,
    ch: Channel,
    layers: &[MaterialLayer],
    buf: &mut [[f32; 3]],
) -> Result<()> {
    for layer in layers {
        if !layer.visible || layer.opacity <= 0.0 || !layer.affects_channel(ch) {
            continue;
        }
        let mask = eval_mask(mesh, samples, size, buf, layer.mask.as_ref())?;
        match &layer.kind {
            LayerKind::Fill { .. } => {
                let Some(val) = fill_value(&layer.kind, ch) else { continue };
                for (i, dst) in buf.iter_mut().enumerate() {
                    let w = (layer.opacity * mask[i]).clamp(0.0, 1.0);
                    if w <= 0.0 {
                        continue;
                    }
                    let blended = blend3(layer.blend, *dst, val);
                    *dst = mix3(*dst, blended, w);
                }
            }
            LayerKind::Paint { strokes } => {
                if !strokes.iter().any(|s| s.erase || stroke_value(s, ch).is_some()) {
                    continue;
                }
                let mut surface = None;
                let mut layer_buf = buf.to_vec();
                let mut alpha = vec![0.0f32; samples.len()];
                for s in strokes {
                    let target = if s.erase { None } else { stroke_value(s, ch) };
                    if !s.erase && target.is_none() {
                        continue;
                    }
                    let path = crate::detail::stabilized(&s.path, s.stabilize)?;
                    let fp = Footprint::new(&path, mesh, &mut surface, true)?;
                    let wear = s.wear.as_ref().map(|w| w.prepare(mesh)).transpose()?;
                    let first = Vec3::new(path.points[0][0], path.points[0][1], path.points[0][2]);
                    for (i, sample) in samples.iter().enumerate() {
                        let mut w = fp.texel(&sample.texel) * s.opacity;
                        if w <= 0.0 {
                            continue;
                        }
                        if !matches!(s.alpha, crate::detail::Alpha::Preset(crate::detail::Preset::Solid)) {
                            let d = (sample.texel.p - first) / path.radius;
                            let axis = sample.texel.n;
                            let seed = if axis.x.abs() < 0.99 { Vec3::RIGHT } else { Vec3::UP };
                            let u = (seed - axis * axis.dot(seed)).normalize();
                            w *= s.alpha.sample(u.dot(d), axis.cross(u).dot(d));
                        }
                        if let Some(wr) = &wear {
                            w *= wr.weight(sample.texel.face, sample.texel.p);
                        }
                        if w <= 0.0 {
                            continue;
                        }
                        let wc = w.clamp(0.0, 1.0);
                        if s.erase {
                            layer_buf[i] = mix3(layer_buf[i], buf[i], wc);
                            alpha[i] *= 1.0 - wc;
                        } else {
                            layer_buf[i] = mix3(layer_buf[i], target.unwrap(), wc);
                            alpha[i] += (1.0 - alpha[i]) * wc;
                        }
                    }
                }
                for (i, dst) in buf.iter_mut().enumerate() {
                    let a = alpha[i];
                    let w = (layer.opacity * mask[i]).clamp(0.0, 1.0);
                    let eff = a * w;
                    if eff <= 0.0 {
                        continue;
                    }
                    let blended = if layer.blend == Blend::Normal {
                        mix3(*dst, layer_buf[i], w)
                    } else {
                        let src = std::array::from_fn(|c| ((layer_buf[i][c] - dst[c] * (1.0 - a)) / a).clamp(0.0, 1.0));
                        mix3(*dst, blend3(layer.blend, *dst, src), eff)
                    };
                    *dst = blended;
                }
            }
            LayerKind::Group { children } => {
                let mut sub = buf.to_vec();
                composite_layers(mesh, samples, size, ch, children, &mut sub)?;
                for (i, dst) in buf.iter_mut().enumerate() {
                    let w = (layer.opacity * mask[i]).clamp(0.0, 1.0);
                    if w <= 0.0 {
                        continue;
                    }
                    let blended = blend3(layer.blend, *dst, sub[i]);
                    *dst = mix3(*dst, blended, w);
                }
            }
            LayerKind::Filter { filter } => {
                let blurred = match filter {
                    LayerFilter::Blur { sigma } | LayerFilter::Sharpen { sigma, .. } if !samples.is_empty() => {
                        let pad = (*sigma * 3.0).ceil() as u32 + 2;
                        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
                        for s in samples {
                            x0 = x0.min(s.x);
                            y0 = y0.min(s.y);
                            x1 = x1.max(s.x);
                            y1 = y1.max(s.y);
                        }
                        x0 = x0.saturating_sub(pad);
                        y0 = y0.saturating_sub(pad);
                        x1 = (x1.saturating_add(pad) + 1).min(size);
                        y1 = (y1.saturating_add(pad) + 1).min(size);
                        let (cw, ch_h) = ((x1 - x0).max(1), (y1 - y0).max(1));
                        let mut img = RgbImage::new(cw, ch_h);
                        for (i, s) in samples.iter().enumerate() {
                            img.put_pixel(s.x - x0, s.y - y0, Rgb(encode_channel(ch, buf[i])));
                        }
                        Some((x0, y0, image::imageops::blur(&img, *sigma)))
                    }
                    _ => None,
                };
                for (i, dst) in buf.iter_mut().enumerate() {
                    let w = (layer.opacity * mask[i]).clamp(0.0, 1.0);
                    if w <= 0.0 {
                        continue;
                    }
                    let filtered = match filter {
                        LayerFilter::Levels { in_min, in_max, gamma, out_min, out_max } => {
                            let span = (*in_max - *in_min).max(1e-5);
                            let inv_g = 1.0 / *gamma;
                            dst.map(|v| {
                                let t = ((v - *in_min) / span).clamp(0.0, 1.0).powf(inv_g);
                                (*out_min + t * (*out_max - *out_min)).clamp(0.0, 1.0)
                            })
                        }
                        LayerFilter::Hsl { hue_deg, saturation, lightness } => {
                            let mut hsl = rgb_to_hsl(*dst);
                            hsl[0] += hue_deg / 360.0;
                            hsl[1] = (hsl[1] * saturation).clamp(0.0, 1.0);
                            hsl[2] = (hsl[2] + lightness).clamp(0.0, 1.0);
                            hsl_to_rgb(hsl)
                        }
                        LayerFilter::Blur { .. } => {
                            let s = &samples[i];
                            let (x0, y0, bimg) = blurred.as_ref().unwrap();
                            bimg.get_pixel(s.x - x0, s.y - y0).0.map(|x| x as f32 / 255.0)
                        }
                        LayerFilter::Sharpen { amount, .. } => {
                            let s = &samples[i];
                            let (x0, y0, bimg) = blurred.as_ref().unwrap();
                            let b = bimg.get_pixel(s.x - x0, s.y - y0).0.map(|x| x as f32 / 255.0);
                            std::array::from_fn(|k| (dst[k] + (dst[k] - b[k]) * amount).clamp(0.0, 1.0))
                        }
                        LayerFilter::Invert => dst.map(|v| 1.0 - v),
                        LayerFilter::Desaturate => [dst[0] * 0.2126 + dst[1] * 0.7152 + dst[2] * 0.0722; 3],
                    };
                    let blended = blend3(layer.blend, *dst, filtered);
                    *dst = mix3(*dst, blended, w);
                }
            }
        }
    }
    Ok(())
}

type CachedRaster = Arc<(Vec<Sample>, Vec<bool>)>;
type PrefixEntry = ((u64, u8, u64), Vec<[f32; 3]>);
type PrevChannelKey = (u64, u8, u32, u32, u64);
type PrevChannelVal = (u64, Vec<[f32; 3]>, RgbImage);

/// Bounded in-memory cache for material-stack rasterization, per-layer prefix buffers, and
/// previous channel images (for dirty-rect incremental re-dilation and fast `compare_layer`).
#[derive(Default)]
struct StackCache {
    raster: Vec<(u64, CachedRaster)>,
    prefixes: Vec<PrefixEntry>,
    /// Previous channel state `(mesh_key, ch_id, size, padding, blank_hash) -> (stack_hash, buf, img)`.
    prev_channel: Vec<(PrevChannelKey, PrevChannelVal)>,
}

fn stack_cache() -> &'static Mutex<StackCache> {
    static CACHE: OnceLock<Mutex<StackCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(StackCache::default()))
}

fn fingerprint_mesh(mesh: &BMesh, faces: &[FaceId], material: u16, size: u32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    material.hash(&mut h);
    size.hash(&mut h);
    faces.len().hash(&mut h);
    mesh.vert_count().hash(&mut h);
    for &fid in faces {
        fid.0.hash(&mut h);
        let f = mesh.face(fid).unwrap();
        f.smooth.hash(&mut h);
        f.verts.len().hash(&mut h);
        for (&vid, l) in f.verts.iter().zip(&f.loops) {
            vid.0.hash(&mut h);
            let p = mesh.pos(vid);
            p.x.to_bits().hash(&mut h);
            p.y.to_bits().hash(&mut h);
            p.z.to_bits().hash(&mut h);
            l.uv.x.to_bits().hash(&mut h);
            l.uv.y.to_bits().hash(&mut h);
        }
        for eid in mesh.face_edges(fid) {
            if mesh.edge(eid).is_some_and(|e| e.seam) {
                eid.0.hash(&mut h);
            }
        }
    }
    for (tag, ids) in &mesh.face_tags {
        tag.hash(&mut h);
        ids.len().hash(&mut h);
        for &fid in ids {
            fid.0.hash(&mut h);
        }
    }
    for (tag, ids) in &mesh.vert_tags {
        tag.hash(&mut h);
        ids.len().hash(&mut h);
    }
    h.finish()
}

fn hash_layer_step(prev: u64, layer: &MaterialLayer) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    prev.hash(&mut h);
    if let Ok(bytes) = serde_json::to_vec(layer) {
        bytes.hash(&mut h);
    }
    h.finish()
}

fn hash_blank(blank: [f32; 3]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for c in blank {
        c.to_bits().hash(&mut h);
    }
    h.finish()
}

fn render_stack_maps(
    doc: &ModelDocument,
    part: Option<&str>,
    material: u16,
    stack: &MaterialStack,
) -> Result<BTreeMap<u8, RgbImage>> {
    let target = doc.part_or_default(part)?;
    let evaluated;
    let mesh = if let Some(s) = multires::stack(target) {
        evaluated = s.evaluate(&target.mesh, s.layers.len())?;
        &evaluated
    } else {
        &target.mesh
    };
    let faces: Vec<_> = mesh.face_ids().filter(|&f| mesh.face(f).unwrap().material == material).collect();
    if faces.is_empty() {
        return Err(ModelError::selection("no faces with requested material for layer stack"));
    }
    let mat = doc.materials.get(material as usize).ok_or_else(|| ModelError::invalid("unknown material slot"))?;

    let mut active_ids = BTreeSet::new();
    for l in &stack.layers {
        l.collect_channels(&mut active_ids);
    }
    if active_ids.is_empty() {
        active_ids.insert(channel_id(Channel::Albedo));
    }

    let mesh_key = fingerprint_mesh(mesh, &faces, material, stack.size);
    let cached_rast = {
        let guard = stack_cache().lock().unwrap();
        guard.raster.iter().find(|(k, _)| *k == mesh_key).map(|(_, v)| Arc::clone(v))
    };
    let rast = if let Some(r) = cached_rast {
        r
    } else {
        let computed = Arc::new(rasterize_material(mesh, &faces, stack.size)?);
        let mut guard = stack_cache().lock().unwrap();
        if guard.raster.len() >= 4 {
            guard.raster.remove(0);
        }
        guard.raster.push((mesh_key, Arc::clone(&computed)));
        computed
    };
    let (samples, uv_mask) = (&rast.0, &rast.1);

    let active_vec: Vec<u8> = active_ids.into_iter().collect();
    let per_channel: Result<Vec<(u8, RgbImage)>> = active_vec
        .par_iter()
        .map(|&id| {
            let ch = channel_from_id(id);
            let blank = channel_blank(ch, mat);
            let blank_hash = hash_blank(blank);
            let mut prefix_hashes = Vec::with_capacity(stack.layers.len() + 1);
            let mut cur_hash = blank_hash;
            prefix_hashes.push(cur_hash);
            for l in &stack.layers {
                cur_hash = hash_layer_step(cur_hash, l);
                prefix_hashes.push(cur_hash);
            }
            let full_hash = cur_hash;
            let pkey = (mesh_key, id, stack.size, stack.padding, blank_hash);

            // Check exact full-channel cache hit or longest cached layer prefix.
            let (exact_hit, start_idx, mut buf, prev_state) = {
                let guard = stack_cache().lock().unwrap();
                let prev = guard.prev_channel.iter().find(|(k, _)| *k == pkey).map(|(_, v)| v.clone());
                if let Some((ph, _, ref img)) = prev
                    && ph == full_hash
                {
                    (Some(img.clone()), stack.layers.len(), Vec::new(), None)
                } else {
                    let mut hit_idx = 0usize;
                    let mut hit_buf = None;
                    for k in (1..=stack.layers.len()).rev() {
                        let key = (mesh_key, id, prefix_hashes[k]);
                        if let Some((_, snap)) = guard.prefixes.iter().find(|(pk, _)| *pk == key) {
                            hit_idx = k;
                            hit_buf = Some(snap.clone());
                            break;
                        }
                    }
                    (None, hit_idx, hit_buf.unwrap_or_else(|| vec![blank; samples.len()]), prev)
                }
            };
            if let Some(img) = exact_hit {
                return Ok((id, img));
            }

            // Evaluate only uncached top layers `start_idx..len`, recording intermediate prefixes.
            let mut new_prefixes = Vec::new();
            for idx in start_idx..stack.layers.len() {
                composite_layers(mesh, samples, stack.size, ch, &stack.layers[idx..=idx], &mut buf)?;
                new_prefixes.push(((mesh_key, id, prefix_hashes[idx + 1]), buf.clone()));
            }

            // Incremental dirty-rect image update + subregion dilation when a previous image for this
            // channel exists, otherwise full raster + BFS dilation.
            let img = if let Some((_, prev_buf, mut prev_img)) = prev_state
                && prev_buf.len() == buf.len()
            {
                let mut dirty = DirtyRect::empty();
                for (i, s) in samples.iter().enumerate() {
                    let new_px = encode_channel(ch, buf[i]);
                    let old_px = encode_channel(ch, prev_buf[i]);
                    if new_px != old_px {
                        prev_img.put_pixel(s.x, s.y, Rgb(new_px));
                        dirty.include(s.x, s.y);
                    }
                }
                let [_, _, dw, dh] = dirty.to_array();
                if stack.padding > 0 && dw > 0 && dh > 0 {
                    let (x0, y0, sw, sh) = dirty.expanded(stack.padding, stack.size);
                    if sw * sh * 2 < stack.size * stack.size {
                        let mut sub_mask = vec![false; (sw * sh) as usize];
                        for sy in 0..sh {
                            let src_row = ((y0 + sy) * stack.size + x0) as usize;
                            let dst_row = (sy * sw) as usize;
                            sub_mask[dst_row..dst_row + sw as usize]
                                .copy_from_slice(&uv_mask[src_row..src_row + sw as usize]);
                        }
                        dilate_image_subregion(&mut prev_img, &sub_mask, stack.padding, x0, y0, sw, sh);
                        if ch == Channel::Normal {
                            for sy in 0..sh {
                                for sx in 0..sw {
                                    if !sub_mask[(sy * sw + sx) as usize] {
                                        let p = prev_img.get_pixel_mut(x0 + sx, y0 + sy);
                                        p.0 = encode_channel(ch, p.0.map(|x| x as f32 / 255.0));
                                    }
                                }
                            }
                        }
                    } else {
                        dilate_image(&mut prev_img, uv_mask, stack.padding);
                        if ch == Channel::Normal {
                            for (pixel, &covered) in prev_img.pixels_mut().zip(uv_mask) {
                                if !covered {
                                    pixel.0 = encode_channel(ch, pixel.0.map(|x| x as f32 / 255.0));
                                }
                            }
                        }
                    }
                }
                prev_img
            } else {
                let mut img = RgbImage::from_pixel(stack.size, stack.size, Rgb(encode_channel(ch, blank)));
                for (i, s) in samples.iter().enumerate() {
                    img.put_pixel(s.x, s.y, Rgb(encode_channel(ch, buf[i])));
                }
                if stack.padding > 0 {
                    dilate_image(&mut img, uv_mask, stack.padding);
                    if ch == Channel::Normal {
                        for (pixel, &covered) in img.pixels_mut().zip(uv_mask) {
                            if !covered {
                                pixel.0 = encode_channel(ch, pixel.0.map(|x| x as f32 / 255.0));
                            }
                        }
                    }
                }
                img
            };

            {
                let mut guard = stack_cache().lock().unwrap();
                for entry in new_prefixes {
                    if let Some(pos) = guard.prefixes.iter().position(|(k, _)| *k == entry.0) {
                        guard.prefixes[pos].1 = entry.1;
                    } else {
                        if guard.prefixes.len() >= 24 {
                            guard.prefixes.remove(0);
                        }
                        guard.prefixes.push(entry);
                    }
                }
                if let Some(pos) = guard.prev_channel.iter().position(|(k, _)| *k == pkey) {
                    guard.prev_channel[pos].1 = (full_hash, buf, img.clone());
                } else {
                    if guard.prev_channel.len() >= 12 {
                        guard.prev_channel.remove(0);
                    }
                    guard.prev_channel.push((pkey, (full_hash, buf, img.clone())));
                }
            }
            Ok((id, img))
        })
        .collect();

    Ok(per_channel?.into_iter().collect())
}

fn composite_into_document(
    doc: &mut ModelDocument,
    part: Option<&str>,
    material: u16,
    stack: &MaterialStack,
) -> Result<usize> {
    let slot = material as usize;
    let maps = render_stack_maps(doc, part, material, stack)?;
    let target_name = doc.part_or_default(part)?.name.clone();
    let count = maps.len();

    // Prepare all PNG encodes in parallel on immutable `&*doc` so any failure leaves `doc` untouched.
    enum EncodedTarget {
        MetallicRoughness { has_r: bool, has_m: bool },
        Channel(Channel),
    }

    let mut encode_jobs: Vec<(EncodedTarget, Option<TextureSlot>, String, RgbImage)> = Vec::new();
    let r_map = maps.get(&channel_id(Channel::Roughness));
    let m_map = maps.get(&channel_id(Channel::Metallic));
    if r_map.is_some() || m_map.is_some() {
        let size = stack.size;
        let def_r = (doc.materials[slot].roughness.clamp(0.0, 1.0) * 255.0).round() as u8;
        let def_m = (doc.materials[slot].metallic.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut mr = RgbImage::from_pixel(size, size, Rgb([255, def_r, def_m]));
        for y in 0..size {
            for x in 0..size {
                let g = r_map.map_or(def_r, |im| im.get_pixel(x, y)[0]);
                let b = m_map.map_or(def_m, |im| im.get_pixel(x, y)[0]);
                mr.put_pixel(x, y, Rgb([255, g, b]));
            }
        }
        encode_jobs.push((
            EncodedTarget::MetallicRoughness { has_r: r_map.is_some(), has_m: m_map.is_some() },
            doc.materials[slot].metallic_roughness_texture.clone(),
            format!("{target_name}_mr_{slot}"),
            mr,
        ));
    }

    for (&id, img) in &maps {
        let ch = channel_from_id(id);
        if matches!(ch, Channel::Roughness | Channel::Metallic) {
            continue;
        }
        let existing = match ch {
            Channel::Albedo => doc.materials[slot].albedo_texture.clone(),
            Channel::Normal => doc.materials[slot].normal_texture.clone(),
            Channel::Height => doc.materials[slot].height_texture.clone(),
            Channel::Occlusion => doc.materials[slot].occlusion_texture.clone(),
            Channel::Emissive => doc.materials[slot].emissive_texture.clone(),
            _ => None,
        };
        encode_jobs.push((
            EncodedTarget::Channel(ch),
            existing,
            format!("{target_name}_{}_{slot}", channel_name(ch)),
            img.clone(),
        ));
    }

    let encoded: Result<Vec<(EncodedTarget, Option<TextureSlot>, EmbeddedTexture)>> = encode_jobs
        .into_par_iter()
        .map(|(target, existing, name, img)| {
            let png_bytes = encode_png(&img)?;
            Ok((target, existing, EmbeddedTexture { name, mime: "image/png".into(), png_bytes }))
        })
        .collect();
    let encoded = encoded?;

    // All fallible work succeeded: commit textures and material slots atomically in-place.
    for (target, existing, tex) in encoded {
        let tex_id = match existing {
            Some(TextureSlot::Embedded(id)) if id < doc.textures.len() => {
                doc.textures[id] = tex;
                id
            }
            _ => {
                let id = doc.textures.len();
                doc.textures.push(tex);
                id
            }
        };
        let m = &mut doc.materials[slot];
        match target {
            EncodedTarget::MetallicRoughness { has_r, has_m } => {
                m.metallic_roughness_texture = Some(TextureSlot::Embedded(tex_id));
                if has_r {
                    m.roughness = 1.0;
                }
                if has_m {
                    m.metallic = 1.0;
                }
            }
            EncodedTarget::Channel(ch) => match ch {
                Channel::Albedo => m.albedo_texture = Some(TextureSlot::Embedded(tex_id)),
                Channel::Normal => {
                    m.normal_texture = Some(TextureSlot::Embedded(tex_id));
                    m.normal_scale = 1.0;
                }
                Channel::Height => m.height_texture = Some(TextureSlot::Embedded(tex_id)),
                Channel::Occlusion => {
                    m.occlusion_texture = Some(TextureSlot::Embedded(tex_id));
                    m.occlusion_strength = 1.0;
                }
                Channel::Emissive => {
                    m.emissive_texture = Some(TextureSlot::Embedded(tex_id));
                    if m.emissive == [0.0; 3] {
                        m.emissive = [1.0; 3];
                    }
                }
                _ => {}
            },
        }
    }

    Ok(count)
}
