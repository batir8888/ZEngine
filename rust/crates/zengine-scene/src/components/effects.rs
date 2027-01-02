//! Particle systems and wind zones.

use std::f32::consts::TAU;

use zengine_core::{Json, ObjectId};
use zengine_math::{Color, DEG2RAD, Mat4, Quat, Vec3};

use crate::{Component, Scene, describe_fields, p, p_asset, p_range};

#[cfg(target_arch = "x86_64")]
mod avx2;

/// Wind for particles (and anything that asks [`WindZone::wind_at`]): directional (along the object's forward
/// axis, everywhere) or spherical (blowing outwards inside `radius`, fading towards the edge), with turbulence
/// and pulses.
#[derive(Clone, Debug)]
pub struct WindZone {
    /// 0 directional, 1 spherical.
    pub mode: i32,
    pub radius: f32,
    /// Strength (units / s^2).
    pub main: f32,
    pub turbulence: f32,
    pub pulse_magnitude: f32,
    /// Pulses per second.
    pub pulse_frequency: f32,
}

impl Default for WindZone {
    fn default() -> Self {
        Self { mode: 0, radius: 20.0, main: 1.0, turbulence: 1.0, pulse_magnitude: 0.5, pulse_frequency: 0.01 }
    }
}

/// An active wind zone with its world pose, as collected by [`WindZone::collect`].
#[derive(Clone, Debug)]
pub struct WindSource {
    /// The WindZone component id.
    pub component: ObjectId,
    /// World position of the zone's object.
    pub position: Vec3,
    /// World rotation of the zone's object.
    pub rotation: Quat,
    pub zone: WindZone,
}

impl Component for WindZone {
    fn type_name(&self) -> &'static str {
        "WindZone"
    }
    describe_fields!(self, ar => {
        const MODES: &[&str] = &["Directional", "Spherical"];
        choice(p("mode"), self.mode, MODES);
        float(p("radius"), self.radius);
        float(p("main"), self.main);
        float(p("turbulence"), self.turbulence);
        float(p("pulseMagnitude"), self.pulse_magnitude);
        float(p("pulseFrequency"), self.pulse_frequency);
    });
}

impl WindZone {
    /// Every enabled zone on an active object (the first WindZone of each object), in object order.
    pub fn collect(scene: &Scene) -> Vec<WindSource> {
        let mut v = Vec::new();
        // The per-type list, not every object: this runs each frame and most scenes have no wind.
        for (go, id) in scene.first_of_each::<WindZone>() {
            if let Some(e) = scene.component(id)
                && let Some(w) = e.data.downcast_ref::<WindZone>()
                && e.enabled
                && scene.active_in_hierarchy(go)
            {
                v.push(WindSource {
                    component: id,
                    position: scene.position(go),
                    rotation: scene.rotation(go),
                    zone: w.clone(),
                });
            }
        }
        v
    }

    /// Wind acceleration at a world position from every zone.
    pub fn wind_at(zones: &[WindSource], p: Vec3, t: f32) -> Vec3 {
        let mut total = Vec3::ZERO;
        for src in zones {
            let z = &src.zone;
            if z.mode == 0 {
                let pulse = 1.0 + z.pulse_magnitude * (t * z.pulse_frequency * TAU * 60.0).sin() * 0.5;
                let dir = src.rotation.rotate(Vec3::new(0.0, 0.0, 1.0));
                let mut contrib = dir * (z.main * pulse);
                if z.turbulence != 0.0 {
                    let turb = Vec3::new(
                        (p.x * 0.37 + t * 1.7).sin() + (p.z * 0.23 + t * 2.3).sin(),
                        (p.y * 0.31 + t * 1.3).sin() * 0.5,
                        (p.z * 0.41 + t * 1.9).sin() + (p.x * 0.29 + t * 2.9).sin(),
                    );
                    contrib += turb * (z.turbulence * 0.5);
                }
                total += contrib;
            } else {
                if z.radius <= 0.0 {
                    continue;
                }
                let d = p - src.position;
                let dist_sq = d.dot(d);
                if dist_sq >= z.radius * z.radius {
                    continue;
                }
                let dist = dist_sq.sqrt();
                let pulse = 1.0 + z.pulse_magnitude * (t * z.pulse_frequency * TAU * 60.0).sin() * 0.5;
                let fall = 1.0 - dist / z.radius;
                let dir = if dist > 1e-4 { d * (1.0 / dist) } else { Vec3::new(0.0, 1.0, 0.0) };
                let mut contrib = dir * (z.main * pulse);
                if z.turbulence != 0.0 {
                    let turb = Vec3::new(
                        (p.x * 0.37 + t * 1.7).sin() + (p.z * 0.23 + t * 2.3).sin(),
                        (p.y * 0.31 + t * 1.3).sin() * 0.5,
                        (p.z * 0.41 + t * 1.9).sin() + (p.x * 0.29 + t * 2.9).sin(),
                    );
                    contrib += turb * (z.turbulence * 0.5);
                }
                total += contrib * fall;
            }
        }
        total
    }
}

/// World pose of a particle emitter's object (C++ reads it through `gameObject->transform`).
#[derive(Clone, Copy, Debug)]
pub struct EmitterTransform {
    pub position: Vec3,
    pub rotation: Quat,
    pub lossy_scale: Vec3,
    pub local_to_world: Mat4,
}

impl EmitterTransform {
    pub fn of(scene: &Scene, go: ObjectId) -> Self {
        let local_to_world = scene.local_to_world(go);
        let m = &local_to_world.m;
        let r0 = Vec3::new(m[0][0], m[0][1], m[0][2]);
        let r1 = Vec3::new(m[1][0], m[1][1], m[1][2]);
        let r2 = Vec3::new(m[2][0], m[2][1], m[2][2]);
        let mut sx = r0.length();
        let sy = r1.length();
        let sz = r2.length();
        if r0.cross(r1).dot(r2) < 0.0 {
            sx = -sx;
        }
        Self {
            position: local_to_world.translation(),
            rotation: scene.rotation(go),
            lossy_scale: Vec3::new(sx, sy, sz),
            local_to_world,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Particle {
    pub position: Vec3,
    pub rotation: f32,
    pub velocity: Vec3,
    pub angular_velocity: f32,
    pub age: f32,
    pub lifetime: f32,
    pub size: f32,
    pub color0: Color,
    pub color1: Color,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            velocity: Vec3::ZERO,
            age: 0.0,
            lifetime: 1.0,
            size: 0.1,
            rotation: 0.0,
            angular_velocity: 0.0,
            color0: Color::default(),
            color1: Color::default(),
        }
    }
}

/// Per-particle overrides for [`ParticleSystem::emit_with_params`].
#[derive(Clone, Debug, Default)]
pub struct ParticleEmitParams {
    pub position: Option<Vec3>,
    pub velocity: Option<Vec3>,
    pub start_lifetime: Option<f32>,
    pub start_size: Option<f32>,
    pub start_color: Option<Color>,
    pub rotation: Option<f32>,
    pub angular_velocity: Option<f32>,
    pub apply_shape_to_position: bool,
}

/// CPU or GPU particle emitter drawn as camera-facing or stretched billboards.
#[derive(Clone, Debug)]
pub struct ParticleSystem {
    // --- emission
    pub duration: f32,
    pub looping: bool,
    pub play_on_awake: bool,
    /// Particles per second.
    pub rate: f32,
    /// Particles emitted at the start of every cycle.
    pub burst: i32,
    pub max_particles: i32,
    // --- shape
    /// 0 cone, 1 sphere, 2 box.
    pub shape: i32,
    /// Cone half-angle (degrees).
    pub angle: f32,
    pub radius: f32,
    pub box_size: Vec3,
    // --- initial values (random between min and max)
    pub lifetime_min: f32,
    pub lifetime_max: f32,
    pub speed_min: f32,
    pub speed_max: f32,
    pub size_min: f32,
    pub size_max: f32,
    /// Degrees per second (random sign).
    pub rotation_speed: f32,
    pub random_rotation: bool,
    // --- over lifetime
    pub start_color: Color,
    pub end_color: Color,
    /// Size multiplier reached at the end of life.
    pub size_end: f32,
    /// Multiplier of the world gravity.
    pub gravity: f32,
    /// Multiplier of wind zones (0 = not affected).
    pub external_forces: f32,
    pub world_space: bool,
    // --- rendering
    /// Empty = soft white square.
    pub texture: String,
    /// 0 alpha, 1 additive.
    pub blend: i32,
    // --- GPU simulation & advanced effects
    /// Simulate and compact particles on GPU compute shaders with indirect draw (up to 1,000,000 particles).
    pub gpu_simulation: bool,
    /// 3D curl-noise turbulence strength (GPU simulation).
    pub noise_strength: f32,
    /// 3D curl-noise spatial frequency (GPU simulation).
    pub noise_frequency: f32,
    /// Linear aerodynamic drag coefficient (GPU simulation).
    pub drag: f32,
    /// Collide and bounce against the scene depth buffer (GPU simulation).
    pub depth_collision: bool,
    /// Velocity restitution on depth buffer bounce (`0..1`).
    pub collision_bounce: f32,
    /// Soft particle depth fade distance in world units (`0` = disabled).
    pub soft_particles: f32,
    /// Velocity-aligned stretched billboard multiplier (`0` = standard camera billboard).
    pub stretch_billboard: f32,
    /// Optional 3D vector field (`Texture3D` asset ref; RGB = XYZ force in `[-1, 1]`).
    pub vector_field: String,
    /// Multiplier of the 3D vector field force.
    pub vector_field_intensity: f32,
    /// World/local bounding box size of the 3D vector field centered on the emitter.
    pub vector_field_size: Vec3,

    // --- runtime (not serialized)
    pub particles: Vec<Particle>,
    pub playing: bool,
    pub system_time: f32,
    pub emit_accumulator: f32,
    pub rng_state: u32,
    /// Monotonic counter incremented when GPU particle state must be cleared (`stop(true)` / `clear`).
    pub gpu_clear_epoch: u32,
    /// Monotonic count of particles requested to be spawned on GPU (consumed by renderer delta).
    pub gpu_emit_total: u64,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        Self {
            duration: 5.0,
            looping: true,
            play_on_awake: true,
            rate: 20.0,
            burst: 0,
            max_particles: 1000,
            shape: 0,
            angle: 25.0,
            radius: 0.1,
            box_size: Vec3::new(1.0, 1.0, 1.0),
            lifetime_min: 1.0,
            lifetime_max: 2.0,
            speed_min: 1.0,
            speed_max: 3.0,
            size_min: 0.1,
            size_max: 0.2,
            rotation_speed: 0.0,
            random_rotation: true,
            start_color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            end_color: Color::rgba(1.0, 1.0, 1.0, 0.0),
            size_end: 1.0,
            gravity: 0.0,
            external_forces: 1.0,
            world_space: true,
            texture: String::new(),
            blend: 0,
            gpu_simulation: false,
            noise_strength: 0.0,
            noise_frequency: 0.5,
            drag: 0.0,
            depth_collision: false,
            collision_bounce: 0.4,
            soft_particles: 0.0,
            stretch_billboard: 0.0,
            vector_field: String::new(),
            vector_field_intensity: 1.0,
            vector_field_size: Vec3::new(10.0, 10.0, 10.0),
            particles: Vec::new(),
            playing: false,
            system_time: 0.0,
            emit_accumulator: 0.0,
            rng_state: 0x9E37_79B9,
            gpu_clear_epoch: 0,
            gpu_emit_total: 0,
        }
    }
}

impl Component for ParticleSystem {
    fn type_name(&self) -> &'static str {
        "ParticleSystem"
    }
    describe_fields!(self, ar => {
        const SHAPES: &[&str] = &["Cone", "Sphere", "Box"];
        const BLEND: &[&str] = &["Alpha", "Additive"];
        float(p("duration"), self.duration);
        bool(p("looping"), self.looping);
        bool(p("playOnAwake"), self.play_on_awake);
        float(p("rate"), self.rate);
        int(p("burst"), self.burst);
        int(p("maxParticles"), self.max_particles);
        choice(p("shape"), self.shape, SHAPES);
        float(p_range("angle", 0.0, 90.0), self.angle);
        float(p("radius"), self.radius);
        vector(p("boxSize"), self.box_size);
        float(p("lifetimeMin"), self.lifetime_min);
        float(p("lifetimeMax"), self.lifetime_max);
        float(p("speedMin"), self.speed_min);
        float(p("speedMax"), self.speed_max);
        float(p("sizeMin"), self.size_min);
        float(p("sizeMax"), self.size_max);
        float(p("rotationSpeed"), self.rotation_speed);
        bool(p("randomRotation"), self.random_rotation);
        colour(p("startColor"), self.start_color);
        colour(p("endColor"), self.end_color);
        float(p("sizeEnd"), self.size_end);
        float(p("gravity"), self.gravity);
        float(p_range("externalForces", 0.0, 5.0), self.external_forces);
        bool(p("worldSpace"), self.world_space);
        asset_ref(p_asset("texture", "Texture"), self.texture);
        choice(p("blend"), self.blend, BLEND);
        bool(p("gpuSimulation"), self.gpu_simulation);
        float(p_range("noiseStrength", 0.0, 50.0), self.noise_strength);
        float(p_range("noiseFrequency", 0.01, 20.0), self.noise_frequency);
        float(p_range("drag", 0.0, 20.0), self.drag);
        bool(p("depthCollision"), self.depth_collision);
        float(p_range("collisionBounce", 0.0, 1.0), self.collision_bounce);
        float(p_range("softParticles", 0.0, 10.0), self.soft_particles);
        float(p_range("stretchBillboard", 0.0, 5.0), self.stretch_billboard);
        asset_ref(p_asset("vectorField", "Texture"), self.vector_field);
        float(p_range("vectorFieldIntensity", 0.0, 50.0), self.vector_field_intensity);
        vector(p("vectorFieldSize"), self.vector_field_size);
    });
}

impl ParticleSystem {
    /// xorshift32, in [0,1).
    pub fn rand(&mut self) -> f32 {
        self.rng_state ^= self.rng_state << 13;
        self.rng_state ^= self.rng_state >> 17;
        self.rng_state ^= self.rng_state << 5;
        (self.rng_state & 0xFF_FFFF) as f32 / 16_777_216.0
    }

    pub fn rand_range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.rand()
    }

    /// Starts a cycle; `emitter` is the pose of the component's object (`None`: no object, nothing emitted).
    pub fn play(&mut self, emitter: Option<&EmitterTransform>) {
        self.playing = true;
        self.system_time = 0.0;
        self.emit_accumulator = 0.0;
        if self.burst > 0 {
            self.emit(self.burst, emitter);
        }
    }

    pub fn stop(&mut self, clear: bool) {
        self.playing = false;
        if clear {
            self.particles.clear();
            self.gpu_clear_epoch = self.gpu_clear_epoch.wrapping_add(1);
        }
    }

    pub fn clear(&mut self) {
        self.particles.clear();
        self.gpu_clear_epoch = self.gpu_clear_epoch.wrapping_add(1);
    }

    pub fn emit(&mut self, count: i32, emitter: Option<&EmitterTransform>) {
        if self.gpu_simulation {
            if count > 0 {
                self.gpu_emit_total = self.gpu_emit_total.wrapping_add(count as u64);
            }
            return;
        }
        self.emit_with_params(count, emitter, &ParticleEmitParams::default());
    }

    pub fn emit_with_params(&mut self, count: i32, emitter: Option<&EmitterTransform>, params: &ParticleEmitParams) {
        let Some(t) = emitter else { return };
        let rot = t.rotation;
        let origin = t.position;
        let scale = t.lossy_scale;
        for _ in 0..count {
            if self.particles.len() as i64 >= self.max_particles.max(1) as i64 {
                break;
            }
            let mut p = Particle::default();
            // Emission position and direction in the emitter's local space (+Z is the emission axis).
            let local_pos;
            let dir;
            if self.shape == 0 {
                let a = self.rand_range(0.0, TAU);
                let r = self.rand().sqrt() * self.radius;
                local_pos = Vec3::new(a.cos() * r, a.sin() * r, 0.0);
                let cone = self.angle * DEG2RAD * self.rand();
                let phi = self.rand_range(0.0, TAU);
                dir = Vec3::new(cone.sin() * phi.cos(), cone.sin() * phi.sin(), cone.cos());
            } else if self.shape == 1 {
                let mut d =
                    Vec3::new(self.rand_range(-1.0, 1.0), self.rand_range(-1.0, 1.0), self.rand_range(-1.0, 1.0));
                while d.length() > 1.0 || d.length() < 1e-3 {
                    d = Vec3::new(self.rand_range(-1.0, 1.0), self.rand_range(-1.0, 1.0), self.rand_range(-1.0, 1.0));
                }
                dir = d.normalize();
                local_pos = dir * self.radius;
            } else {
                local_pos = Vec3::new(
                    self.rand_range(-0.5, 0.5) * self.box_size.x,
                    self.rand_range(-0.5, 0.5) * self.box_size.y,
                    self.rand_range(-0.5, 0.5) * self.box_size.z,
                );
                dir = Vec3::new(0.0, 0.0, 1.0);
            }
            p.lifetime = 0.01f32
                .max(params.start_lifetime.unwrap_or_else(|| self.rand_range(self.lifetime_min, self.lifetime_max)));
            let speed = self.rand_range(self.speed_min, self.speed_max);
            p.size = params.start_size.unwrap_or_else(|| self.rand_range(self.size_min, self.size_max));
            p.rotation =
                params.rotation.unwrap_or_else(|| if self.random_rotation { self.rand_range(0.0, 360.0) } else { 0.0 });
            // C++ evaluates `rotationSpeed * (Rand() < 0.5f ? -1 : 1) * Rand()` left to right.
            let sign = if self.rand() < 0.5 { -1.0 } else { 1.0 };
            p.angular_velocity = params.angular_velocity.unwrap_or_else(|| self.rotation_speed * sign * self.rand());
            if let Some(col) = params.start_color {
                p.color0 = col;
                p.color1 = Color::rgba(col.r, col.g, col.b, col.a * self.end_color.a);
            } else {
                p.color0 = self.start_color;
                p.color1 = self.end_color;
            }
            if self.world_space {
                let base_pos = origin + rot.rotate(local_pos.mul_elem(scale));
                p.position = match params.position {
                    Some(pos) if params.apply_shape_to_position => pos + rot.rotate(local_pos.mul_elem(scale)),
                    Some(pos) => pos,
                    None => base_pos,
                };
                p.velocity = params.velocity.unwrap_or_else(|| rot.rotate(dir) * speed);
            } else {
                p.position = match params.position {
                    Some(pos) if params.apply_shape_to_position => pos + local_pos,
                    Some(pos) => pos,
                    None => local_pos,
                };
                p.velocity = params.velocity.unwrap_or_else(|| dir * speed);
            }
            self.particles.push(p);
        }
    }

    /// Advances the simulation; `world_gravity` is the scene gravity vector, `wind` the scene's wind zones
    /// ([`WindZone::collect`]), `emitter` the pose of the component's object.
    pub fn simulate(
        &mut self,
        dt: f32,
        world_gravity: Vec3,
        wind: Option<&[WindSource]>,
        emitter: Option<&EmitterTransform>,
    ) {
        if dt <= 0.0 {
            return;
        }
        if self.playing {
            self.system_time += dt;
            self.emit_accumulator += self.rate * dt;
            let n = self.emit_accumulator as i32;
            self.emit_accumulator -= n as f32;
            self.emit(n, emitter);
            if self.system_time >= self.duration {
                if self.looping {
                    self.system_time -= self.duration;
                    if self.burst > 0 {
                        self.emit(self.burst, emitter);
                    }
                } else {
                    self.playing = false;
                }
            }
        }
        if self.gpu_simulation {
            return;
        }
        let g = world_gravity * self.gravity;
        let wind = wind.filter(|w| !w.is_empty() && self.external_forces != 0.0);
        #[cfg(target_arch = "x86_64")]
        if wind.is_none() && self.particles.len() >= 8 && std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: checked above. Wind uses the general path for its position/time-dependent forces.
            unsafe { avx2::integrate(&mut self.particles, dt, g * dt) };
            return;
        }
        let inv_rot = if !self.world_space && wind.is_some() { emitter.map(|tr| tr.rotation.inverse()) } else { None };
        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.age += dt;
            if p.age >= p.lifetime {
                self.particles.swap_remove(i);
                continue;
            }
            p.velocity += g * dt;
            if let Some(zones) = wind {
                let world = match emitter {
                    Some(tr) if !self.world_space => tr.local_to_world.transform_point(p.position),
                    _ => p.position,
                };
                let mut w = WindZone::wind_at(zones, world, self.system_time + p.age) * self.external_forces;
                if let Some(ir) = inv_rot {
                    w = ir.rotate(w);
                }
                p.velocity += w * dt;
            }
            p.position += p.velocity * dt;
            p.rotation += p.angular_velocity * dt;
            i += 1;
        }
    }
}

/// Plays a visual effect graph (`.vfx`, GPU particles; Unity's VisualEffect). `property_overrides` holds the values
/// of exposed properties set on this effect (`{"name": [x, y, z, w]}`). Events (SendEvent, Play, Stop) and Reinit
/// count up at run time; the renderer acts on the new ones.
#[derive(Clone, Debug)]
pub struct VisualEffect {
    pub visual_effect_asset: String,
    /// Sent when the effect starts (its play event starts spawning); empty: the effect waits for Play.
    pub initial_event_name: String,
    pub play_rate: f32,
    pub pause: bool,
    pub property_overrides: Json,
    /// Run time: events sent so far by name, and Reinit calls.
    pub events: std::collections::BTreeMap<String, u32>,
    pub reinits: u32,
}

impl Default for VisualEffect {
    fn default() -> Self {
        Self {
            visual_effect_asset: String::new(),
            initial_event_name: "OnPlay".into(),
            play_rate: 1.0,
            pause: false,
            property_overrides: Json::Object(Default::default()),
            events: Default::default(),
            reinits: 0,
        }
    }
}

impl VisualEffect {
    /// The overridden property values by name.
    pub fn overrides(&self) -> std::collections::BTreeMap<String, [f32; 4]> {
        let mut out = std::collections::BTreeMap::new();
        for (k, v) in self.property_overrides.as_object().into_iter().flatten() {
            let mut f = [0.0f32; 4];
            match v {
                Json::Number(n) => f[0] = n.as_f64().unwrap_or(0.0) as f32,
                Json::Bool(b) => f[0] = if *b { 1.0 } else { 0.0 },
                Json::Array(a) => {
                    for (i, x) in a.iter().take(4).enumerate() {
                        f[i] = x.as_f64().unwrap_or(0.0) as f32;
                    }
                }
                _ => continue,
            }
            out.insert(k.clone(), f);
        }
        out
    }

    pub fn send_event(&mut self, name: &str) {
        *self.events.entry(name.to_owned()).or_default() += 1;
    }
}

impl Component for VisualEffect {
    fn type_name(&self) -> &'static str {
        "VisualEffect"
    }
    describe_fields!(self, ar => {
        asset_ref(p_asset("visualEffectAsset", "VisualEffect"), self.visual_effect_asset);
        text(p("initialEventName"), self.initial_event_name);
        float(p_range("playRate", 0.0, 10.0), self.play_rate);
        bool(p("pause"), self.pause);
        raw(p("propertyOverrides").hidden(), self.property_overrides);
        on_read {
            if !self.property_overrides.is_object() {
                self.property_overrides = Json::Object(Default::default());
            }
        };
    });
}
