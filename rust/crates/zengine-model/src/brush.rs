//! Portable texture brushes. Resolve project assets once at the JSON boundary.
//! Stored strokes keep their effective settings and embedded mask, so opening
//! a model or replaying its history never follows an external path.
use crate::{
    ModelError, Result,
    detail::Alpha,
    paint::{Channel, Placement},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

mod library;
pub(crate) mod pool;
mod preview;
mod tip;
mod update;
pub use preview::command;

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum BrushRef {
    Named(String),
    Link(Link),
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Link {
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dependencies: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overrides: Option<Box<update::Overrides>>,
    /// Set only in the compact document representation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mask_id: Option<usize>,
}

impl BrushRef {
    pub(crate) fn check(&self) -> Result<()> {
        if let Self::Link(link) = self
            && link.version == Some(1)
            && link.mask_id.is_none()
            && link.seed.is_some()
            && link.dependencies.contains_key(&link.source)
        {
            Ok(())
        } else {
            Err(ModelError::invalid("resolve the brush asset before executing a stroke"))
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brush {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub tip: tip::Tip,
    pub stroke: Placement,
    #[serde(default = "one")]
    pub hardness: f32,
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub channels: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variants: BTreeMap<String, Value>,
}
fn one() -> f32 {
    1.
}

fn parse<T: serde::de::DeserializeOwned>(data: Value, context: &str) -> Result<T> {
    serde_json::from_value(data).map_err(|e| ModelError::invalid(format!("{context}: {e}")))
}

fn checksum(bytes: &[u8]) -> String {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    format!("crc32:{:08x}", crc.sum())
}

fn path(root: &Path, key: &str) -> PathBuf {
    let p = Path::new(key);
    if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
}

fn read(root: &Path, key: &str) -> Result<Vec<u8>> {
    let p = path(root, key);
    std::fs::read(&p).map_err(|e| ModelError::not_found(format!("brush input '{}': {e}", p.display())))
}

fn overlay(base: &mut Value, changes: &Value) {
    if let (Some(a), Some(b)) = (base.as_object_mut(), changes.as_object()) {
        // Distances are exclusive even when a variant changes the units.
        let steps = ["step_diameter", "step_m", "step_px", "step_mm", "step_s"];
        if steps.iter().any(|k| b.contains_key(*k))
            || matches!(b.get("mode").and_then(Value::as_str), Some("continuous" | "single"))
        {
            for k in steps {
                a.remove(k);
            }
        }
        for (k, v) in b {
            if k == "tip" {
                a.insert(k.clone(), v.clone());
            } else if let Some(old) = a.get_mut(k) {
                overlay(old, v);
            } else {
                a.insert(k.clone(), v.clone());
            }
        }
    } else {
        *base = changes.clone();
    }
}

impl Brush {
    fn validate(&self) -> Result<()> {
        if self.version != 1 || self.name.trim().is_empty() {
            return Err(ModelError::invalid("brush needs version 1 and a nonempty name"));
        }
        if !(0.0..=1.).contains(&self.opacity) || !(0.0..=1.).contains(&self.hardness) {
            return Err(ModelError::invalid("brush opacity and hardness must be 0..1"));
        }
        self.stroke.validate(self.stroke.step_px.is_some())?;
        for (k, value) in &self.channels {
            let channel: Channel = parse(json!(k), "brush channel")?;
            match channel {
                Channel::Albedo | Channel::Emissive => {
                    parse::<[u8; 3]>(value.clone(), k)?;
                }
                Channel::Normal => {
                    let n = crate::surface_tools::v(parse::<[f32; 3]>(value.clone(), k)?);
                    if !n.length().is_finite() || n.length() < 1e-6 || n.z < 0. {
                        return Err(ModelError::invalid("use a nonzero tangent normal with z >= 0"));
                    }
                }
                _ if !value.as_f64().is_some_and(|x| (0.0..=1.).contains(&x)) => {
                    return Err(ModelError::invalid(format!("brush {k} must be 0..1")));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

struct Resolved {
    brush: Brush,
    mask: Alpha,
    link: Link,
}

impl Resolved {
    fn load(root: &Path, key: &str, variant: Option<&str>) -> Result<Self> {
        let bytes = if let Some(name) = key.strip_prefix("builtin:") {
            serde_json::to_vec(&library::preset(name)?).map_err(|e| ModelError::invalid(e.to_string()))?
        } else {
            if !key.to_lowercase().ends_with(".zbrush.json") {
                return Err(ModelError::invalid("brush source must be builtin:<id> or .zbrush.json"));
            }
            read(root, key)?
        };
        Self::from_bytes(root, key, variant, &bytes)
    }

    fn from_bytes(root: &Path, key: &str, variant: Option<&str>, bytes: &[u8]) -> Result<Self> {
        let mut data: Value =
            serde_json::from_slice(bytes).map_err(|e| ModelError::invalid(format!("brush '{key}': {e}")))?;
        if let Some(name) = variant {
            let changes = data["variants"]
                .get(name)
                .filter(|v| v.is_object())
                .cloned()
                .ok_or_else(|| ModelError::not_found(format!("brush '{key}': missing variant '{name}'")))?;
            if changes.get("version").is_some() || changes.get("variants").is_some() {
                return Err(ModelError::invalid("a variant cannot change version or define variants"));
            }
            overlay(&mut data, &changes);
        }
        let brush: Brush = parse(data, &format!("brush '{key}'"))?;
        brush.validate().map_err(|e| ModelError::invalid(format!("brush '{key}': {}", e.message)))?;
        let mut dependencies = BTreeMap::from([(key.to_owned(), checksum(bytes))]);
        let mask = brush
            .tip
            .load(root, &mut dependencies)
            .map_err(|e| ModelError::new(e.code, format!("brush '{key}' tip: {}", e.message)))?;
        mask.validate()?;
        if matches!(&mask, Alpha::Texture(rows) if !rows.iter().flatten().any(|&v| v != 0)) {
            return Err(ModelError::invalid(format!("brush '{key}': empty tip")));
        }
        let link = Link {
            source: key.into(),
            variant: variant.map(str::to_owned),
            version: Some(brush.version),
            name: Some(brush.name.clone()),
            dependencies,
            seed: Some(brush.stroke.seed),
            overrides: None,
            mask_id: None,
        };
        Ok(Self { brush, mask, link })
    }

    fn apply(&self, stroke: &mut Value, channel: Option<&str>) -> Result<()> {
        let mut settings = json!(self.brush.stroke);
        if let Some(overrides) = stroke.get("stroke").filter(|v| !v.is_null()) {
            overlay(&mut settings, overrides);
        }
        let placement: Placement = parse(settings, "brush stroke")?;
        let mut link = self.link.clone();
        link.seed = Some(placement.seed);
        link.overrides = Some(Box::new(update::Overrides::capture(stroke)));
        let obj = stroke.as_object_mut().ok_or_else(|| ModelError::invalid("brush requires a stroke object"))?;
        obj.insert("brush".into(), json!(link));
        obj.insert("stroke".into(), json!(placement));
        obj.entry("alpha").or_insert_with(|| json!(self.mask));
        obj.entry("opacity").or_insert_with(|| json!(self.brush.opacity));
        obj.entry("hardness").or_insert_with(|| json!(self.brush.hardness));
        match channel {
            Some(channel) => {
                if !["value", "normal", "color"].iter().any(|key| obj.contains_key(*key))
                    && matches!(obj.get("tool").and_then(Value::as_str), None | Some("brush" | "mix" | "gradient"))
                    && let Some(target) = self.brush.channels.get(channel)
                {
                    let key = match channel {
                        "albedo" | "emissive" => "color",
                        "normal" => "normal",
                        _ => "value",
                    };
                    obj.insert(key.to_owned(), target.clone());
                }
            }
            None => {
                for (name, value) in &self.brush.channels {
                    obj.entry(name).or_insert_with(|| value.clone());
                }
            }
        }
        Ok(())
    }
}

/// One cache per import. Changing a brush file later does not affect a model.
pub struct Resolver<'a> {
    root: &'a Path,
    loaded: BTreeMap<(String, Option<String>), Resolved>,
}
impl<'a> Resolver<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self { root, loaded: BTreeMap::new() }
    }
    fn stroke(&mut self, stroke: &mut Value, channel: Option<&str>) -> Result<()> {
        let Some(data) = stroke.get("brush").filter(|v| !v.is_null()) else {
            return Ok(());
        };
        let brush: BrushRef = parse(data.clone(), "brush")?;
        if brush.check().is_ok() && stroke.get("alpha").is_some() && stroke.get("stroke").is_some_and(Value::is_object)
        {
            // Frozen recipe from history, including its original mask and effective settings.
            return Ok(());
        }
        let (source, variant, expected) = match brush {
            BrushRef::Named(key) => (key, None, None),
            BrushRef::Link(link) => (link.source, link.variant, link.version),
        };
        if expected.is_some_and(|v| v != 1) {
            return Err(ModelError::invalid(format!("unsupported brush version for '{source}'")));
        }
        self.load(source, variant)?.apply(stroke, channel)
    }
    fn load(&mut self, source: String, variant: Option<String>) -> Result<&Resolved> {
        let key = (source, variant);
        if !self.loaded.contains_key(&key) {
            let loaded = Resolved::load(self.root, &key.0, key.1.as_deref())?;
            self.loaded.insert(key.clone(), loaded);
        }
        Ok(&self.loaded[&key])
    }
    pub fn step(&mut self, step: &mut Value) -> Result<()> {
        visit(step, |stroke, channel| self.stroke(stroke, channel))
    }
    pub fn steps(&mut self, steps: &mut Value) -> Result<()> {
        if let Some(array) = steps.as_array_mut() {
            for (i, step) in array.iter_mut().enumerate() {
                self.step(step).map_err(|e| ModelError::new(e.code, format!("step {i}: {}", e.message)))?;
            }
        }
        Ok(())
    }
}

fn visit(step: &mut Value, mut handle: impl FnMut(&mut Value, Option<&str>) -> Result<()>) -> Result<()> {
    fn layers(
        items: &mut Value,
        channel: &str,
        depth: usize,
        handle: &mut impl FnMut(&mut Value, Option<&str>) -> Result<()>,
    ) -> Result<()> {
        if depth > 8 {
            return Err(ModelError::invalid("paint groups must be at most eight deep"));
        }
        if let Some(items) = items.as_array_mut() {
            for layer in items {
                if let Some(strokes) = layer.get_mut("strokes").and_then(Value::as_array_mut) {
                    for s in strokes {
                        handle(s, Some(channel))?;
                    }
                }
                if let Some(group) = layer.get_mut("layers") {
                    layers(group, channel, depth + 1, handle)?;
                }
            }
        }
        Ok(())
    }
    let paint = match step["op"].as_str() {
        Some("pbr_paint") => return handle(step, None),
        Some("paint") => Some(step),
        Some("project_paint") => step.get_mut("paint"),
        _ => None,
    };
    if let Some(paint) = paint {
        let channel = paint["channel"].as_str().unwrap_or("albedo").to_owned();
        if let Some(items) = paint.get_mut("layers") {
            layers(items, &channel, 0, &mut handle)?;
        }
    }
    Ok(())
}
