//! 2D lights (FR-GFX-16): `Light2D` lights the sprites and tilemaps of the sorting layers it targets (with their
//! normal maps), `ShadowCaster2D` makes an object's shape cast shadows from point lights.

use zengine_core::Json;
use zengine_math::Color;

use crate::{Archive, Component, p, p_asset, p_range};

/// Unity's `Light2D.LightType` (Parametric = 0 is not used).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Light2DType {
    /// A polygon (`shape_path`) lit evenly, fading out over `shape_light_falloff_size` around it.
    Freeform = 1,
    /// The light's shape is a sprite (a cookie) at the object.
    Sprite = 2,
    /// A point light with inner and outer radius and angle (a spot when the outer angle is under 360).
    Point = 3,
    /// Lights the whole of its sorting layers evenly.
    Global = 4,
}

/// Choice names by `lightType` value (0 is kept for Unity's numbering).
pub const LIGHT2D_TYPE_NAMES: [&str; 5] = ["Parametric", "Freeform", "Sprite", "Point", "Global"];
pub const NORMAL_MAP_QUALITY_NAMES: [&str; 3] = ["Fast", "Accurate", "Disabled"];

/// A light for sprites and tilemaps. Without any enabled Light2D in view, 2D renderers are drawn unlit; with
/// some, a sorting layer that a light targets is lit by the sum of its lights (dark where none reaches) and the
/// other layers stay unlit.
#[derive(Clone, Debug)]
pub struct Light2D {
    /// [`Light2DType`] as an int.
    pub light_type: i32,
    pub color: Color,
    pub intensity: f32,
    /// Point lights: full intensity inside the inner radius, fading to nothing at the outer one; inside the inner
    /// angle (degrees, the whole cone), fading out to the outer angle.
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    /// Shape of the fade (0 linear .. 1 sharp).
    pub falloff_intensity: f32,
    /// Sprite lights: the cookie texture (its size at 100 pixels per unit, scaled by the object).
    pub light_cookie_sprite: String,
    /// Sorting layer names, comma separated; "All" (or empty) for every layer.
    pub target_sorting_layers: String,
    pub shadows_enabled: bool,
    pub shadow_intensity: f32,
    /// 0 Fast, 1 Accurate, 2 Disabled (normal maps ignored).
    pub normal_map_quality: i32,
    /// Height of the light above the sprites for normal mapping.
    pub normal_map_distance: f32,
    /// Freeform lights: the polygon (object space, `[[x, y], ...]`) and how far the light fades out around it.
    pub shape_path: Json,
    pub shape_light_falloff_size: f32,
    /// Volumetric 2D light beam rendered additively (with 2D shadow casting).
    pub volumetric_enabled: bool,
    /// Intensity of the additive volumetric light beam.
    pub volume_intensity: f32,
    /// Strength of 2D shadows inside the volumetric light beam (0..1).
    pub shadow_volume_intensity: f32,
}

impl Default for Light2D {
    fn default() -> Self {
        Self {
            light_type: Light2DType::Point as i32,
            color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            intensity: 1.0,
            inner_radius: 0.0,
            outer_radius: 1.0,
            inner_angle: 360.0,
            outer_angle: 360.0,
            falloff_intensity: 0.5,
            light_cookie_sprite: String::new(),
            target_sorting_layers: "All".into(),
            shadows_enabled: false,
            shadow_intensity: 0.75,
            normal_map_quality: 2,
            normal_map_distance: 3.0,
            shape_path: Self::default_shape(),
            shape_light_falloff_size: 0.5,
            volumetric_enabled: false,
            volume_intensity: 1.0,
            shadow_volume_intensity: 0.75,
        }
    }
}

impl Light2D {
    /// Unity's default freeform shape: a square of one unit.
    pub fn default_shape() -> Json {
        serde_json::json!([[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]])
    }

    /// The freeform shape's points (object space).
    pub fn points(&self) -> Vec<[f32; 2]> {
        path_points(&self.shape_path)
    }

    /// Whether the light targets the sorting layer `name`.
    pub fn targets(&self, name: &str) -> bool {
        let t = self.target_sorting_layers.trim();
        t.is_empty() || t.eq_ignore_ascii_case("All") || t.split(',').any(|l| l.trim() == name)
    }
}

impl Component for Light2D {
    fn type_name(&self) -> &'static str {
        "Light2D"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.choice(&p("lightType"), &mut self.light_type, &LIGHT2D_TYPE_NAMES);
        ar.colour(&p("color"), &mut self.color);
        ar.float(&p_range("intensity", 0.0, 10.0), &mut self.intensity);
        ar.float(&p("pointLightInnerRadius"), &mut self.inner_radius);
        ar.float(&p("pointLightOuterRadius"), &mut self.outer_radius);
        ar.float(&p_range("pointLightInnerAngle", 0.0, 360.0), &mut self.inner_angle);
        ar.float(&p_range("pointLightOuterAngle", 0.0, 360.0), &mut self.outer_angle);
        ar.float(&p_range("falloffIntensity", 0.0, 1.0), &mut self.falloff_intensity);
        ar.asset_ref(&p_asset("lightCookieSprite", "Texture"), &mut self.light_cookie_sprite);
        ar.text(&p("targetSortingLayers"), &mut self.target_sorting_layers);
        ar.bool(&p("shadowsEnabled"), &mut self.shadows_enabled);
        ar.float(&p_range("shadowIntensity", 0.0, 1.0), &mut self.shadow_intensity);
        ar.choice(&p("normalMapQuality"), &mut self.normal_map_quality, &NORMAL_MAP_QUALITY_NAMES);
        ar.float(&p("normalMapDistance"), &mut self.normal_map_distance);
        ar.float(&p("shapeLightFalloffSize"), &mut self.shape_light_falloff_size);
        ar.bool(&p("volumetricEnabled"), &mut self.volumetric_enabled);
        ar.float(&p_range("volumeIntensity", 0.0, 10.0), &mut self.volume_intensity);
        ar.float(&p_range("shadowVolumeIntensity", 0.0, 1.0), &mut self.shadow_volume_intensity);
        ar.raw(&p("shapePath").hidden(), &mut self.shape_path);
        if ar.reading() && !self.shape_path.is_array() {
            self.shape_path = Self::default_shape();
        }
    }
}

/// Makes its object cast 2D shadows from point lights: the polygon `shape_path` (object space, x y pairs), or the
/// rectangle of its SpriteRenderer when the path is empty. Without `self_shadows` the object is not shadowed by its
/// own shape (other casters still shadow it).
#[derive(Clone, Debug)]
pub struct ShadowCaster2D {
    pub casts_shadows: bool,
    pub self_shadows: bool,
    /// `[[x, y], ...]`.
    pub shape_path: Json,
}

impl Default for ShadowCaster2D {
    fn default() -> Self {
        Self { casts_shadows: true, self_shadows: false, shape_path: Json::Array(Vec::new()) }
    }
}

/// The points of a shape path `[[x, y], ...]`.
fn path_points(path: &Json) -> Vec<[f32; 2]> {
    path.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let a = v.as_array()?;
            Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32])
        })
        .collect()
}

impl ShadowCaster2D {
    /// The shape's points (object space).
    pub fn points(&self) -> Vec<[f32; 2]> {
        path_points(&self.shape_path)
    }
}

impl Component for ShadowCaster2D {
    fn type_name(&self) -> &'static str {
        "ShadowCaster2D"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.bool(&p("castsShadows"), &mut self.casts_shadows);
        ar.bool(&p("selfShadows"), &mut self.self_shadows);
        ar.raw(&p("shapePath").hidden(), &mut self.shape_path);
        if ar.reading() && !self.shape_path.is_array() {
            self.shape_path = Json::Array(Vec::new());
        }
    }
}
