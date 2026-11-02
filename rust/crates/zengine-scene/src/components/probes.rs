//! Lighting probes (FR-GFX-09): reflection probes and light probe volumes.

use zengine_math::{Color, Vec3};

use crate::{Archive, Component, p, p_range};

/// When a reflection probe draws its cubemap (Unity's `ReflectionProbeMode` and `ReflectionProbeRefreshMode`
/// in one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ProbeRefresh {
    /// Baked: once with the static objects (Reflection Probe Static), again on Lighting > Bake Reflection Probes.
    Baked = 0,
    /// Realtime, drawn once when first needed.
    OnAwake = 1,
    EveryFrame = 2,
    /// Realtime, drawn when a script calls RenderProbe.
    ViaScripting = 3,
}

pub const PROBE_REFRESH_NAMES: [&str; 4] = ["Baked", "On Awake", "Every Frame", "Via Scripting"];

/// A cubemap of the scene around a point, reflected by surfaces inside its box (in world axes, `center` relative
/// to the object). Box projection makes reflections line up with the box's walls (rooms); `blend_distance` fades
/// the probe in from the box's faces; higher `importance` wins where boxes overlap (then the smaller box).
#[derive(Clone, Debug)]
pub struct ReflectionProbe {
    /// [`ProbeRefresh`] as an int.
    pub refresh: i32,
    pub size: Vec3,
    pub center: Vec3,
    pub box_projection: bool,
    pub blend_distance: f32,
    pub importance: i32,
    pub intensity: f32,
    /// Cubemap face size in pixels (all probes of a view share the largest).
    pub resolution: i32,
    pub near_clip: f32,
    pub far_clip: f32,
    pub culling_mask: i32,
    /// false: the sky; true: `background`.
    pub solid_background: bool,
    pub background: Color,
    /// Counts RenderProbe calls (runtime, not serialized): the renderer draws the probe again when it changes.
    pub render_requests: i32,
}

impl Default for ReflectionProbe {
    fn default() -> Self {
        Self {
            refresh: ProbeRefresh::Baked as i32,
            size: Vec3::new(10.0, 10.0, 10.0),
            center: Vec3::ZERO,
            box_projection: false,
            blend_distance: 1.0,
            importance: 1,
            intensity: 1.0,
            resolution: 128,
            near_clip: 0.3,
            far_clip: 1000.0,
            culling_mask: -1,
            solid_background: false,
            background: Color::rgba(0.19, 0.30, 0.47, 1.0),
            render_requests: 0,
        }
    }
}

impl Component for ReflectionProbe {
    fn type_name(&self) -> &'static str {
        "ReflectionProbe"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.choice(&p("refreshMode"), &mut self.refresh, &PROBE_REFRESH_NAMES);
        ar.float(&p_range("intensity", 0.0, 8.0), &mut self.intensity);
        ar.int(&p("importance"), &mut self.importance);
        ar.bool(&p("boxProjection"), &mut self.box_projection);
        ar.float(&p("blendDistance"), &mut self.blend_distance);
        ar.vector(&p("size"), &mut self.size);
        ar.vector(&p("center"), &mut self.center);
        ar.int(&p_range("resolution", 16.0, 1024.0), &mut self.resolution);
        ar.float(&p("nearClip"), &mut self.near_clip);
        ar.float(&p("farClip"), &mut self.far_clip);
        ar.int(&p("cullingMask").layer_mask(), &mut self.culling_mask);
        ar.bool(&p("solidBackground"), &mut self.solid_background);
        ar.colour(&p("background"), &mut self.background);
    }
}

/// A box of light probes for baked lighting (Lighting > Generate Lighting): a grid with `spacing` between probes
/// over the box (world axes, `center` relative to the object). Surfaces and dynamic objects inside take their
/// ambient light from the probes: bounced light, emissive surfaces, occluded ambient light, baked lights. Where
/// volumes overlap, the one with the denser probes wins.
#[derive(Clone, Debug)]
pub struct ProbeVolume {
    pub size: Vec3,
    pub center: Vec3,
    pub spacing: f32,
    /// How far off a surface its light is sampled, in probe spacings: more keeps light from leaking through walls.
    pub normal_bias: f32,
}

impl Default for ProbeVolume {
    fn default() -> Self {
        Self { size: Vec3::new(10.0, 5.0, 10.0), center: Vec3::ZERO, spacing: 1.0, normal_bias: 0.5 }
    }
}

impl Component for ProbeVolume {
    fn type_name(&self) -> &'static str {
        "ProbeVolume"
    }
    fn describe(&mut self, ar: &mut dyn Archive) {
        ar.vector(&p("size"), &mut self.size);
        ar.vector(&p("center"), &mut self.center);
        ar.float(&p_range("spacing", 0.1, 20.0), &mut self.spacing);
        ar.float(&p_range("normalBias", 0.0, 1.0), &mut self.normal_bias);
    }
}
