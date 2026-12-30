//! Rendering components: cameras, lights, mesh / skinned / sprite renderers, sorting groups and LOD groups.

use serde_json::Map;
use zengine_core::{Json, ObjectId};
use zengine_math::{Color, DEG2RAD, Mat4, Vec2, Vec3};

use super::{VertexDeformer, ref_id};
use crate::{Component, Scene, describe_fields, p, p_asset, p_range};

/// A camera rendering the scene.
#[derive(Clone, Debug)]
pub struct Camera {
    /// Vertical, degrees.
    pub field_of_view: f32,
    pub near_clip: f32,
    pub far_clip: f32,
    pub orthographic: bool,
    /// Half-height.
    pub ortho_size: f32,
    pub background: Color,
    /// [`CameraClear`] as an int.
    pub clear_flags: i32,
    /// Cameras draw in increasing depth (a higher one on top); also the main-camera tie-break.
    pub depth: i32,
    /// Layers this camera renders (bit i = layer i).
    pub culling_mask: i32,
    /// Normalized viewport rect: origin from the bottom left and size, (0, 0) and (1, 1) = the whole target.
    pub viewport_position: Vec2,
    pub viewport_size: Vec2,
    /// Render texture asset the camera draws into instead of the screen (empty: the screen).
    pub target_texture: String,
    /// Display the camera draws on (0 = Display 1) when it has no target texture.
    pub target_display: i32,
    /// Objects hidden behind what the camera draws are not drawn (found on the GPU each frame).
    pub use_occlusion_culling: bool,
    /// How edges are smoothed: an index of [`CAMERA_ANTIALIASING_NAMES`] (0: the project's setting).
    pub antialiasing: i32,
    /// Physical camera: the field of view comes from the focal length and the sensor (`gate_fit` says how the
    /// sensor fits the screen), shifted by `lens_shift` (fractions of the sensor). Aperture (f-stops) and focus
    /// distance drive depth of field, aperture, shutter speed (seconds) and ISO the exposure.
    pub physical: bool,
    pub focal_length: f32,
    pub sensor_size: Vec2,
    pub lens_shift: Vec2,
    /// [`GateFit`] as an int.
    pub gate_fit: i32,
    pub aperture: f32,
    pub focus_distance: f32,
    pub iso: i32,
    pub shutter_speed: f32,
}

/// What a camera clears before drawing (Unity's `CameraClearFlags`, values minus one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CameraClear {
    Skybox = 0,
    SolidColor = 1,
    /// Keeps the colour of the cameras before it (overlays, camera stacks).
    Depth = 2,
    Nothing = 3,
}

pub const CAMERA_CLEAR_NAMES: [&str; 4] = ["Skybox", "Solid Color", "Depth Only", "Don't Clear"];

/// Anti-aliasing choices of a camera by value; the project's setting counts the same from 1 on.
pub const CAMERA_ANTIALIASING_NAMES: [&str; 7] =
    ["Project Settings", "Off", "FXAA", "SMAA", "TAA", "FastTAA", "MSAA4x"];

/// How a physical camera's sensor fits the screen (Unity's `Camera.GateFitMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum GateFit {
    /// The sensor is stretched to the screen.
    None = 0,
    Vertical = 1,
    Horizontal = 2,
    /// The screen inside the sensor (crops it).
    Fill = 3,
    /// The sensor inside the screen.
    Overscan = 4,
}

pub const GATE_FIT_NAMES: [&str; 5] = ["None", "Vertical", "Horizontal", "Fill", "Overscan"];

impl Default for Camera {
    fn default() -> Self {
        Self {
            field_of_view: 60.0,
            near_clip: 0.1,
            far_clip: 1000.0,
            orthographic: false,
            ortho_size: 5.0,
            background: Color::rgba(0.19, 0.30, 0.47, 1.0),
            clear_flags: CameraClear::Skybox as i32,
            depth: 0,
            culling_mask: -1,
            viewport_position: Vec2::new(0.0, 0.0),
            viewport_size: Vec2::new(1.0, 1.0),
            target_texture: String::new(),
            target_display: 0,
            use_occlusion_culling: true,
            antialiasing: 0,
            physical: false,
            focal_length: 50.0,
            sensor_size: Vec2::new(36.0, 24.0),
            lens_shift: Vec2::new(0.0, 0.0),
            gate_fit: GateFit::Horizontal as i32,
            aperture: 16.0,
            focus_distance: 10.0,
            iso: 200,
            shutter_speed: 0.005,
        }
    }
}

/// Vertical field of view (degrees) of a lens of `focal_length` over a sensor `sensor_height` tall (mm).
pub fn focal_length_to_fov(focal_length: f32, sensor_height: f32) -> f32 {
    2.0 * (sensor_height / (2.0 * focal_length.max(1e-4))).atan() / DEG2RAD
}

/// The focal length (mm) that gives a vertical field of view of `fov` degrees on a sensor `sensor_height` tall.
pub fn fov_to_focal_length(fov: f32, sensor_height: f32) -> f32 {
    sensor_height / (2.0 * (fov.clamp(1e-3, 179.9) * DEG2RAD * 0.5).tan())
}

impl Camera {
    pub fn clear(&self) -> CameraClear {
        match self.clear_flags {
            1 => CameraClear::SolidColor,
            2 => CameraClear::Depth,
            3 => CameraClear::Nothing,
            _ => CameraClear::Skybox,
        }
    }

    /// The vertical field of view (degrees) the camera renders with at `aspect`: `field_of_view`, or for a physical
    /// camera the one its lens, sensor and gate fit give.
    pub fn effective_fov(&self, aspect: f32) -> f32 {
        if !self.physical {
            return self.field_of_view;
        }
        let (sw, sh) = (self.sensor_size.x.max(1e-3), self.sensor_size.y.max(1e-3));
        let fit_height = match self.gate_fit {
            1 => true,
            2 => false,
            3 => sw / sh > aspect,  // fill: the sensor's height when it is wider than the screen
            4 => sw / sh <= aspect, // overscan: the other way round
            _ => true,
        };
        if fit_height {
            focal_length_to_fov(self.focal_length, sh)
        } else {
            focal_length_to_fov(self.focal_length, sw / aspect)
        }
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        if self.orthographic {
            return Mat4::ortho_lh(
                self.ortho_size * 2.0 * aspect,
                self.ortho_size * 2.0,
                self.near_clip,
                self.far_clip,
            );
        }
        let mut m =
            Mat4::perspective_fov_lh(self.effective_fov(aspect) * DEG2RAD, aspect, self.near_clip, self.far_clip);
        if self.physical {
            if self.gate_fit == GateFit::None as i32 {
                // The sensor stretched to the screen: each axis keeps its own field of view.
                let f = self.focal_length.max(1e-4);
                m.m[0][0] = 2.0 * f / self.sensor_size.x.max(1e-3);
                m.m[1][1] = 2.0 * f / self.sensor_size.y.max(1e-3);
            }
            // Lens shift moves the image centre by fractions of the frame (2 = one frame in clip space).
            m.m[2][0] = 2.0 * self.lens_shift.x;
            m.m[2][1] = 2.0 * self.lens_shift.y;
        }
        m
    }

    /// The viewport of a `width` x `height` target in pixels from the top left (x, y, width, height).
    pub fn pixel_rect(&self, width: u32, height: u32) -> [u32; 4] {
        let (w, h) = (width as f32, height as f32);
        let x0 = self.viewport_position.x.clamp(0.0, 1.0);
        let y0 = self.viewport_position.y.clamp(0.0, 1.0);
        let x1 = (self.viewport_position.x + self.viewport_size.x).clamp(x0, 1.0);
        let y1 = (self.viewport_position.y + self.viewport_size.y).clamp(y0, 1.0);
        let (px0, px1) = ((x0 * w).round() as u32, (x1 * w).round() as u32);
        let (top, bottom) = (((1.0 - y1) * h).round() as u32, ((1.0 - y0) * h).round() as u32);
        [px0, top, px1 - px0, bottom - top]
    }
}

/// View matrix of the camera on `go` (its world position looking along its forward axis).
pub fn camera_view(scene: &Scene, go: ObjectId) -> Mat4 {
    let p = scene.position(go);
    let r = scene.rotation(go);
    Mat4::look_at_lh(p, p + r.rotate(Vec3::new(0.0, 0.0, 1.0)), r.rotate(Vec3::new(0.0, 1.0, 0.0)))
}

impl Component for Camera {
    fn type_name(&self) -> &'static str {
        "Camera"
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(self.clone()))
    }
    describe_fields!(self, ar => {
        float(p_range("fieldOfView", 1.0, 179.0), self.field_of_view);
        float(p("nearClip"), self.near_clip);
        float(p("farClip"), self.far_clip);
        bool(p("orthographic"), self.orthographic);
        float(p("orthoSize"), self.ortho_size);
        colour(p("background"), self.background);
        // The C++ layout's "useSkybox" stays (Skybox or not) for older readers; "clearFlags", read after it, has the
        // last word.
        custom {
            read => {
                ar.bool(&p("useSkybox").hidden(), self.clear_flags == CameraClear::Skybox as i32);
            },
            write => {
                let was_sky = self.clear_flags == CameraClear::Skybox as i32;
                let mut sky = was_sky;
                ar.bool(&p("useSkybox").hidden(), &mut sky);
                if ar.reading() && sky != was_sky {
                    self.clear_flags = if sky { CameraClear::Skybox } else { CameraClear::SolidColor } as i32;
                }
            }
        };
        int(p("depth"), self.depth);
        int(p("cullingMask").layer_mask(), self.culling_mask);
        choice(p("clearFlags"), self.clear_flags, &CAMERA_CLEAR_NAMES);
        vector2(p("viewportPosition").speed(0.01), self.viewport_position);
        vector2(p("viewportSize").speed(0.01), self.viewport_size);
        asset_ref(p_asset("targetTexture", "RenderTexture"), self.target_texture);
        int(p_range("targetDisplay", 0.0, 7.0), self.target_display);
        bool(p("useOcclusionCulling"), self.use_occlusion_culling);
        choice(p("antialiasing"), self.antialiasing, &CAMERA_ANTIALIASING_NAMES);
        bool(p("physicalCamera"), self.physical);
        float(p_range("focalLength", 0.1, 5000.0), self.focal_length);
        vector2(p("sensorSize"), self.sensor_size);
        vector2(p("lensShift").speed(0.01), self.lens_shift);
        choice(p("gateFit"), self.gate_fit, &GATE_FIT_NAMES);
        float(p_range("aperture", 0.7, 32.0), self.aperture);
        float(p("focusDistance"), self.focus_distance);
        int(p("iso"), self.iso);
        float(p("shutterSpeed").speed(0.0001), self.shutter_speed);
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum LightType {
    Directional = 0,
    Point = 1,
    Spot = 2,
    /// Area lights (baked only, as in Unity's built-in pipeline): a rectangle of `area_size` or a disc of radius
    /// `area_size.x`, lighting along the object's forward axis.
    Rectangle = 3,
    Disc = 4,
}

#[derive(Clone, Debug)]
pub struct Light {
    /// [`LightType`] as an int.
    pub light_type: i32,
    pub color: Color,
    pub intensity: f32,
    pub range: f32,
    pub spot_angle: f32,
    /// Spot lights: full angle of the part at full strength, from there the light fades to `spot_angle`. Negative: 70 %
    /// of `spot_angle`.
    pub inner_spot_angle: f32,
    pub shadows: bool,
    /// 0 = no darkening .. 1 = fully dark.
    pub shadow_strength: f32,
    /// Normal-offset scale of point and spot shadows (texels of the shadow map).
    pub shadow_bias: f32,
    /// How the light takes part in baked lighting (Unity's `LightmapBakeType`): 0 Realtime (not baked), 1 Mixed
    /// (realtime direct light, baked bounces), 2 Baked (direct and bounced light baked, no realtime light).
    pub lightmapping: i32,
    /// Area lights: width and height (rectangle) or radius in x (disc).
    pub area_size: Vec2,
    /// Size of the light for soft shadows (0: hard): the radius of a point or spot light, the angular diameter (degrees)
    /// of a directional light. Realtime shadows soften with distance from their casters (PCSS); baked ones too.
    pub shadow_radius: f32,
    pub shadow_angle: f32,
}

pub const LIGHTMAPPING_NAMES: [&str; 3] = ["Realtime", "Mixed", "Baked"];

impl Light {
    /// Cosines of half the outer and half the inner angle of a spot light (inner above outer).
    pub fn spot_cosines(&self) -> (f32, f32) {
        const RAD: f32 = std::f32::consts::PI / 360.0;
        let outer = self.spot_angle.clamp(1.0, 179.0);
        let inner = if self.inner_spot_angle < 0.0 { outer * 0.7 } else { self.inner_spot_angle.min(outer) };
        let (cos_outer, cos_inner) = ((outer * RAD).cos(), (inner * RAD).cos());
        (cos_outer, cos_inner.max(cos_outer + 1e-3))
    }
}

impl Default for Light {
    fn default() -> Self {
        Self {
            light_type: LightType::Directional as i32,
            color: Color::rgba(1.0, 0.96, 0.9, 1.0),
            intensity: 1.0,
            range: 10.0,
            spot_angle: 40.0,
            inner_spot_angle: -1.0,
            shadows: true,
            shadow_strength: 1.0,
            shadow_bias: 1.0,
            lightmapping: 1,
            area_size: Vec2::new(1.0, 1.0),
            shadow_radius: 0.0,
            shadow_angle: 0.0,
        }
    }
}

impl Component for Light {
    fn type_name(&self) -> &'static str {
        "Light"
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(self.clone()))
    }
    describe_fields!(self, ar => {
        const TYPES: &[&str] = &["Directional", "Point", "Spot", "Rectangle", "Disc"];
        choice(p("type"), self.light_type, TYPES);
        colour(p("color"), self.color);
        float(p_range("intensity", 0.0, 200.0), self.intensity);
        float(p("range"), self.range);
        float(p_range("spotAngle", 1.0, 179.0), self.spot_angle);
        float(p_range("innerSpotAngle", -1.0, 179.0), self.inner_spot_angle);
        bool(p("shadows"), self.shadows);
        float(p_range("shadowStrength", 0.0, 1.0), self.shadow_strength);
        float(p_range("shadowBias", 0.0, 4.0), self.shadow_bias);
        choice(p("lightmapping"), self.lightmapping, &LIGHTMAPPING_NAMES);
        vector2(p("areaSize"), self.area_size);
        float(p_range("shadowRadius", 0.0, 10.0), self.shadow_radius);
        float(p_range("shadowAngle", 0.0, 90.0), self.shadow_angle);
    });
}

#[derive(Clone, Debug)]
pub struct MeshRenderer {
    pub mesh: String,
    pub material: String,
    pub tint: Color,
    pub cast_shadows: bool,
    pub receive_shadows: bool,
    /// Lightmap texels relative to the bake's texels per unit (Unity's Scale In Lightmap); 0: no lightmap, the
    /// object takes baked light from the probes.
    pub lightmap_scale: f32,
    /// Runtime overrides of custom-shader properties (MaterialPropertyBlock); not saved.
    pub property_block: Json,
    /// Runtime extra shader keywords; not saved.
    pub keywords: Vec<String>,
    /// Weights of the mesh's blend shapes by index (any sign or size; missing ones count as 0).
    pub blend_shape_weights: Vec<f32>,
    /// The deformer a script bound; not stored in scenes.
    pub deformer: Option<Box<VertexDeformer>>,
    /// What a running mesh `Cloth` adds on top of the script's deformer; not stored in scenes.
    pub cloth_deformer: Option<Box<VertexDeformer>>,
    // The renderer keeps the resolved mesh/material cache (C++ `MeshRenderer::Resolved`).
}

impl Default for MeshRenderer {
    fn default() -> Self {
        Self {
            mesh: "builtin:Cube".into(),
            material: "builtin:Default".into(),
            tint: Color::rgba(1.0, 1.0, 1.0, 1.0),
            cast_shadows: true,
            receive_shadows: true,
            lightmap_scale: 1.0,
            property_block: Json::Object(Map::new()),
            keywords: Vec::new(),
            blend_shape_weights: Vec::new(),
            deformer: None,
            cloth_deformer: None,
        }
    }
}

impl MeshRenderer {
    /// The script's deformer if it applies to the renderer's mesh, one of `vertex_count` vertices.
    pub fn deformer_of(&self, vertex_count: usize) -> Option<&VertexDeformer> {
        self.deformer.as_deref().filter(|d| d.applies_to(&self.mesh, vertex_count))
    }

    /// Everything that deforms a mesh of `vertex_count` vertices this renderer draws, the script's deformer and then
    /// the cloth's: their offsets add up.
    pub fn deformers_of(&self, vertex_count: usize) -> impl Iterator<Item = &VertexDeformer> {
        let both = [self.deformer.as_deref(), self.cloth_deformer.as_deref()];
        both.into_iter().flatten().filter(move |d| d.applies_to(&self.mesh, vertex_count))
    }
}

impl Component for MeshRenderer {
    fn type_name(&self) -> &'static str {
        "MeshRenderer"
    }
    fn clone_serialized(&self) -> Option<Box<dyn Component>> {
        Some(Box::new(MeshRenderer {
            mesh: self.mesh.clone(),
            material: self.material.clone(),
            tint: self.tint,
            cast_shadows: self.cast_shadows,
            receive_shadows: self.receive_shadows,
            lightmap_scale: self.lightmap_scale,
            blend_shape_weights: self.blend_shape_weights.clone(),
            ..Default::default()
        }))
    }
    describe_fields!(self, ar => {
        asset_ref(p_asset("mesh", "Mesh"), self.mesh);
        asset_ref(p_asset("material", "Material"), self.material);
        colour(p("tint"), self.tint);
        bool(p("castShadows"), self.cast_shadows);
        bool(p("receiveShadows"), self.receive_shadows);
        float(p_range("scaleInLightmap", 0.0, 10.0), self.lightmap_scale);
        // Written only when there are any, so meshes without blend shapes keep their scene text.
        custom {
            read => {
                if ar.wants_raw() && !self.blend_shape_weights.is_empty() {
                    let weights = Json::from(self.blend_shape_weights.clone());
                    ar.raw(&p("blendShapeWeights").hidden(), &weights);
                }
            },
            write => {
                if ar.wants_raw() && (ar.reading() || !self.blend_shape_weights.is_empty()) {
                    let mut weights =
                        if ar.reading() { Json::Null } else { Json::from(self.blend_shape_weights.clone()) };
                    ar.raw(&p("blendShapeWeights").hidden(), &mut weights);
                    if ar.reading() {
                        self.blend_shape_weights = weights
                            .as_array()
                            .map(|a| a.iter().map(|w| w.as_f64().unwrap_or(0.0) as f32).collect())
                            .unwrap_or_default();
                    }
                }
            }
        };
    });
}

/// Per-primitive overrides. The first material lives on the renderer for compatibility with single meshes.
#[derive(Clone, Debug, PartialEq)]
pub struct SubMeshSlot {
    pub material: String,
    pub tint: Color,
    pub visible: bool,
}

impl Default for SubMeshSlot {
    fn default() -> Self {
        Self { material: String::new(), tint: Color::WHITE, visible: true }
    }
}

impl SubMeshSlot {
    describe_fields!(self, ar => {
        asset_ref(p_asset("material", "Material"), self.material);
        colour(p("tint"), self.tint);
        bool(p("visible"), self.visible);
    });
}

/// Renders a mesh deformed by a set of bone objects (skeletal animation).
#[derive(Clone, Debug)]
pub struct SkinnedMeshRenderer {
    /// In primitive order. Absent slots are visible, with white tint and the renderer's material.
    pub sub_meshes: Vec<SubMeshSlot>,
    pub mesh: String,
    pub material: String,
    pub tint: Color,
    pub cast_shadows: bool,
    pub receive_shadows: bool,
    /// `[{"$ref": object id}, ...]`, one entry per joint of the mesh's skin.
    pub bones: Json,
    /// Weights of the mesh's blend shapes by index (any sign or size; missing ones count as 0), applied to the rest
    /// pose before skinning. Instantiating a model fills them with the file's weights.
    pub blend_shape_weights: Vec<f32>,
    /// The deformer a script bound, applied after the blend shapes and before the bones; not stored in scenes.
    pub deformer: Option<Box<VertexDeformer>>,
    /// What a running mesh `Cloth` adds on top of the script's deformer; not stored in scenes.
    pub cloth_deformer: Option<Box<VertexDeformer>>,
    // The renderer keeps the resolved bone-transform cache (C++ `boneTransforms_` / `boneVersion_`).
}

impl Default for SkinnedMeshRenderer {
    fn default() -> Self {
        Self {
            sub_meshes: Vec::new(),
            mesh: String::new(),
            material: "builtin:Default".into(),
            tint: Color::rgba(1.0, 1.0, 1.0, 1.0),
            cast_shadows: true,
            receive_shadows: true,
            bones: Json::Array(Vec::new()),
            blend_shape_weights: Vec::new(),
            deformer: None,
            cloth_deformer: None,
        }
    }
}

impl SkinnedMeshRenderer {
    pub fn sub_mesh_mut(&mut self, index: usize) -> &mut SubMeshSlot {
        if index >= self.sub_meshes.len() {
            self.sub_meshes.resize_with(index + 1, SubMeshSlot::default);
        }
        &mut self.sub_meshes[index]
    }

    pub fn sub_mesh_visible(&self, index: usize) -> bool {
        self.sub_meshes.get(index).is_none_or(|s| s.visible)
    }

    pub fn sub_mesh_material(&self, index: usize) -> &str {
        match self.sub_meshes.get(index) {
            Some(s) if index != 0 => &s.material,
            _ => &self.material,
        }
    }

    pub fn sub_mesh_tint(&self, index: usize) -> Color {
        self.sub_meshes.get(index).map_or(Color::WHITE, |s| s.tint)
    }

    pub fn draw_tint(&self, index: usize) -> Color {
        let (a, b) = (self.tint, self.sub_mesh_tint(index));
        Color::rgba(a.r * b.r, a.g * b.g, a.b * b.b, a.a * b.a)
    }

    /// The script's deformer if it applies to the renderer's mesh, one of `vertex_count` vertices.
    pub fn deformer_of(&self, vertex_count: usize) -> Option<&VertexDeformer> {
        self.deformer.as_deref().filter(|d| d.applies_to(&self.mesh, vertex_count))
    }

    /// Everything that deforms a mesh of `vertex_count` vertices this renderer draws, the script's deformer and then
    /// the cloth's: their offsets add up.
    pub fn deformers_of(&self, vertex_count: usize) -> impl Iterator<Item = &VertexDeformer> {
        let both = [self.deformer.as_deref(), self.cloth_deformer.as_deref()];
        both.into_iter().flatten().filter(move |d| d.applies_to(&self.mesh, vertex_count))
    }

    /// The GameObjects of `bones` (`None` where the reference is missing or the object does not exist), one per
    /// entry. Port of C++ `BoneTransforms()` (the Transform lives inside the returned object).
    pub fn bone_objects(&self, scene: &Scene) -> Vec<Option<ObjectId>> {
        let Some(bones) = self.bones.as_array() else { return Vec::new() };
        bones.iter().map(|b| ref_id(b).filter(|&id| id != 0 && scene.is_alive(id))).collect()
    }

    /// Compares `bones` against an already-resolved bone list without allocating or deep `Json` equality.
    pub fn bones_match(&self, scene: &Scene, expected: &[Option<ObjectId>]) -> bool {
        let Some(bones) = self.bones.as_array() else {
            return expected.is_empty();
        };
        if bones.len() != expected.len() {
            return false;
        }
        bones.iter().zip(expected).all(|(b, &exp)| ref_id(b).filter(|&id| id != 0 && scene.is_alive(id)) == exp)
    }

    /// Streams the resolved bone object ids directly into `h` without allocating a `Vec`.
    pub fn hash_bone_objects<H: std::hash::Hasher>(&self, scene: &Scene, h: &mut H) {
        use std::hash::Hash;
        let Some(bones) = self.bones.as_array() else {
            0usize.hash(h);
            return;
        };
        bones.len().hash(h);
        for b in bones {
            ref_id(b).filter(|&id| id != 0 && scene.is_alive(id)).hash(h);
        }
    }
}

impl Component for SkinnedMeshRenderer {
    fn type_name(&self) -> &'static str {
        "SkinnedMeshRenderer"
    }
    describe_fields!(self, ar => {
        asset_ref(p_asset("mesh", "Mesh"), self.mesh);
        asset_ref(p_asset("material", "Material"), self.material);
        colour(p("tint"), self.tint);
        bool(p("castShadows"), self.cast_shadows);
        bool(p("receiveShadows"), self.receive_shadows);
        custom {
            read => {
                let slots = p("subMeshes").hidden();
                if !self.sub_meshes.is_empty() {
                    let items: Json = self
                        .sub_meshes
                        .iter()
                        .map(|slot| {
                            let mut item = Map::new();
                            slot.describe_read(&mut crate::JsonWriter::new(&mut item));
                            Json::Object(item)
                        })
                        .collect();
                    ar.raw(&slots, &items);
                }
            },
            write => {
                let slots = p("subMeshes").hidden();
                if ar.reading() {
                    let mut json = Json::Null;
                    ar.raw(&slots, &mut json);
                    if let Some(items) = json.as_array() {
                        self.sub_meshes = items
                            .iter()
                            .map(|item| {
                                let mut slot = SubMeshSlot::default();
                                slot.describe(&mut crate::JsonReader::new(item));
                                slot
                            })
                            .collect();
                    }
                } else if !self.sub_meshes.is_empty() {
                    let mut items = self
                        .sub_meshes
                        .iter()
                        .map(|slot| {
                            let mut item = Map::new();
                            slot.describe_read(&mut crate::JsonWriter::new(&mut item));
                            Json::Object(item)
                        })
                        .collect();
                    ar.raw(&slots, &mut items);
                }
            }
        };
        raw(p("bones").hidden(), self.bones);
        on_read {
            if !self.bones.is_array() {
                self.bones = Json::Array(Vec::new());
            }
        };
        // Written only when there are any, so meshes without blend shapes keep their scene text.
        custom {
            read => {
                if ar.wants_raw() && !self.blend_shape_weights.is_empty() {
                    let weights = Json::from(self.blend_shape_weights.clone());
                    ar.raw(&p("blendShapeWeights").hidden(), &weights);
                }
            },
            write => {
                if ar.wants_raw() && (ar.reading() || !self.blend_shape_weights.is_empty()) {
                    let mut weights =
                        if ar.reading() { Json::Null } else { Json::from(self.blend_shape_weights.clone()) };
                    ar.raw(&p("blendShapeWeights").hidden(), &mut weights);
                    if ar.reading() {
                        self.blend_shape_weights = weights
                            .as_array()
                            .map(|a| a.iter().map(|w| w.as_f64().unwrap_or(0.0) as f32).collect())
                            .unwrap_or_default();
                    }
                }
            }
        };
    });
    fn remap_object_refs(&mut self, map: &dyn Fn(ObjectId) -> ObjectId) {
        let Some(bones) = self.bones.as_array_mut() else { return };
        for b in bones {
            if let Some(id) = ref_id(b) {
                b["$ref"] = Json::from(map(id));
            }
        }
    }
}

/// Sorts every sprite below it as one unit (its layer and order), so a character made of parts stays together.
#[derive(Clone, Debug)]
pub struct SortingGroup {
    pub sorting_layer: String,
    pub sorting_order: i32,
}

impl Default for SortingGroup {
    fn default() -> Self {
        Self { sorting_layer: "Default".into(), sorting_order: 0 }
    }
}

impl Component for SortingGroup {
    fn type_name(&self) -> &'static str {
        "SortingGroup"
    }
    describe_fields!(self, ar => {
        text(p("sortingLayer").sorting_layer(), self.sorting_layer);
        int(p("sortingOrder"), self.sorting_order);
    });
}

/// How a [`SpriteRenderer`] maps its texture onto the quad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum SpriteDrawMode {
    /// Natural sprite size (pixels / pixels_per_unit), stretched only by Transform scale.
    #[default]
    Simple = 0,
    /// 9-slice using the sprite's border, sized to [`SpriteRenderer::size`].
    Sliced = 1,
    /// Repeats the sprite (or its 9-slice edges/center) across [`SpriteRenderer::size`].
    Tiled = 2,
}

/// Flat textured quad in the scene (2D games); supports sprite-sheet subregions (`guid#name`),
/// uniform grid frames, Sliced/Tiled draw modes, and per-sprite unlit/material overrides.
#[derive(Clone, Debug)]
pub struct SpriteRenderer {
    /// Texture or sprite subregion asset reference (`guid` or `guid#subsprite`), empty = white square.
    pub sprite: String,
    pub color: Color,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Project Settings → Sorting Layers; later layers draw on top.
    pub sorting_layer: String,
    /// Higher draws on top within the layer.
    pub sorting_order: i32,
    pub pixels_per_unit: f32,
    /// Sprite sheet layout (used when `sprite` does not reference a named subregion).
    pub columns: i32,
    pub rows: i32,
    /// Selected cell (row-major, left to right, top to bottom).
    pub frame: i32,
    /// Nearest-neighbour sampling (pixel art).
    pub point_filter: bool,
    /// 0 Simple, 1 Sliced (9-slice), 2 Tiled.
    pub draw_mode: i32,
    /// Quad size in world units (before Transform scale) when `draw_mode` is Sliced or Tiled.
    pub size: Vec2,
    /// When true, ignores 2D lights regardless of sorting layer.
    pub unlit: bool,
    /// Optional Material asset reference (e.g. Unlit material or color/normal override).
    pub material: String,
}

impl Default for SpriteRenderer {
    fn default() -> Self {
        Self {
            sprite: String::new(),
            color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            flip_x: false,
            flip_y: false,
            sorting_layer: "Default".into(),
            sorting_order: 0,
            pixels_per_unit: 100.0,
            columns: 1,
            rows: 1,
            frame: 0,
            point_filter: false,
            draw_mode: SpriteDrawMode::Simple as i32,
            size: Vec2::new(1.0, 1.0),
            unlit: false,
            material: String::new(),
        }
    }
}

impl Component for SpriteRenderer {
    fn type_name(&self) -> &'static str {
        "SpriteRenderer"
    }
    describe_fields!(self, ar => {
        asset_ref(p_asset("sprite", "Texture"), self.sprite);
        colour(p("color"), self.color);
        bool(p("flipX"), self.flip_x);
        bool(p("flipY"), self.flip_y);
        text(p("sortingLayer").sorting_layer(), self.sorting_layer);
        int(p("sortingOrder"), self.sorting_order);
        float(p("pixelsPerUnit"), self.pixels_per_unit);
        int(p("columns"), self.columns);
        int(p("rows"), self.rows);
        int(p("frame"), self.frame);
        bool(p("pointFilter"), self.point_filter);
        choice(p("drawMode"), self.draw_mode, &["Simple", "Sliced", "Tiled"]);
        vector2(p("size"), self.size);
        bool(p("unlit"), self.unlit);
        asset_ref(p_asset("material", "Material"), self.material);
    });
}

/// Level of detail (FR-GFX-10): levels with the renderers (objects and their children) shown while the group's
/// size on screen (relative to the view height) is at least `height`; below the last level the group is culled.
/// Near a switch the two levels cross-fade with a dither pattern over `fade_width` of the level's range.
#[derive(Clone, Debug)]
pub struct LodGroup {
    /// `[{"height": 0.6, "renderers": [{"$ref": id}, ...]}, ...]`, heights decreasing.
    pub lods: Json,
    pub cross_fade: bool,
    pub fade_width: f32,
    /// World size; 0 = from the bounds of the first level.
    pub size: f32,
    // Runtime (last rendered view).
    pub last_relative_height: f32,
    /// -1 culled.
    pub last_level: i32,
}

fn lod_level(height: f32) -> Json {
    let mut o = Map::new();
    o.insert("height".into(), Json::from(height));
    o.insert("renderers".into(), Json::Array(Vec::new()));
    Json::Object(o)
}

impl Default for LodGroup {
    fn default() -> Self {
        Self {
            lods: Json::Array(vec![lod_level(0.6), lod_level(0.3), lod_level(0.1)]),
            cross_fade: true,
            fade_width: 0.15,
            size: 0.0,
            last_relative_height: 0.0,
            last_level: -1,
        }
    }
}

impl Component for LodGroup {
    fn type_name(&self) -> &'static str {
        "LODGroup"
    }
    describe_fields!(self, ar => {
        // Edited by the LOD Group inspector.
        raw(p("lods").hidden(), self.lods);
        bool(p("crossFade"), self.cross_fade);
        float(p_range("fadeWidth", 0.0, 1.0), self.fade_width);
        float(p("size"), self.size);
    });
}
