//! The scene as the baker sees it: static geometry (Contribute GI objects) in world space with a diffuse colour
//! and emission per triangle, the lights and the ambient light, with the conventions of the realtime shaders (light
//! colours times intensity as they are, material colours made linear with a 2.2 gamma).

use std::collections::HashMap;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, Material, Texture};
use zengine_core::{Json, files, log_warn};
use zengine_math::{Aabb, Color, DEG2RAD, Vec3};
use zengine_scene::components::{Light, MeshRenderer};
use zengine_scene::{Scene, static_flags};

use crate::bvh::{Bvh, Triangle};

/// An RGB value (linear).
pub type Rgb = [f32; 3];

pub fn to_linear(c: f32) -> f32 {
    c.max(0.0).powf(2.2)
}

pub fn linear(c: Color) -> Rgb {
    [to_linear(c.r), to_linear(c.g), to_linear(c.b)]
}

/// What a triangle reflects and emits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Surface {
    /// Diffuse reflectance (metals reflect none diffusely).
    pub albedo: Rgb,
    pub emission: Rgb,
    pub double_sided: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct ShaderDefaults {
    color: Option<Color>,
    emission: Option<Color>,
    metallic: Option<f32>,
}

fn json_color(v: &Json) -> Option<Color> {
    let a = v.as_array()?;
    if a.len() < 3 {
        return None;
    }
    let r = a[0].as_f64()? as f32;
    let g = a[1].as_f64()? as f32;
    let b = a[2].as_f64()? as f32;
    let alpha = a.get(3).and_then(Json::as_f64).map_or(1.0, |x| x as f32);
    Some(Color::rgba(r, g, b, alpha))
}

fn custom_color(props: &Json, keys: &[&str]) -> Option<Color> {
    keys.iter().find_map(|k| props.get(*k).and_then(json_color))
}

fn custom_float(props: &Json, key: &str) -> Option<f32> {
    props.get(key).and_then(Json::as_f64).map(|v| v as f32)
}

fn custom_str<'a>(props: &'a Json, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| props.get(*k).and_then(Json::as_str).filter(|s| !s.is_empty()))
}

/// Texture references `(albedo, emission)` for `mat`, reading `_BaseMap`/`_MainTex` and `_EmissionMap` from
/// `shader_properties` when `mat` uses a custom shader.
pub fn material_maps(mat: &Material) -> (&str, &str) {
    if Material::is_custom_shader(&mat.shader) {
        let albedo = custom_str(&mat.shader_properties, &["_BaseMap", "_MainTex"]).unwrap_or(&mat.albedo_map);
        let emission = custom_str(&mat.shader_properties, &["_EmissionMap"]).unwrap_or(&mat.emission_map);
        (albedo, emission)
    } else {
        (&mat.albedo_map, &mat.emission_map)
    }
}

fn shader_defaults_from_graph(text: &str) -> ShaderDefaults {
    let Ok(j) = serde_json::from_str::<Json>(text) else {
        return ShaderDefaults::default();
    };
    let Some(props) = j.get("properties").and_then(Json::as_array) else {
        return ShaderDefaults::default();
    };
    let mut out = ShaderDefaults::default();
    let mut has_base_color = false;
    for p in props {
        let Some(name) = p.get("name").and_then(Json::as_str) else { continue };
        let Some(val) = p.get("value") else { continue };
        match name {
            "_BaseColor" => {
                if let Some(c) = json_color(val) {
                    out.color = Some(c);
                    has_base_color = true;
                }
            }
            "_Color" if !has_base_color => {
                if let Some(c) = json_color(val) {
                    out.color = Some(c);
                }
            }
            "_EmissionColor" => {
                if let Some(c) = json_color(val) {
                    out.emission = Some(c);
                }
            }
            "_Metallic" => {
                if let Some(v) = val.as_f64() {
                    out.metallic = Some(v as f32);
                } else if let Some(v) = val.as_array().and_then(|a| a.first()).and_then(Json::as_f64) {
                    out.metallic = Some(v as f32);
                }
            }
            _ => {}
        }
    }
    out
}

fn shader_defaults_from_hlsl(text: &str) -> ShaderDefaults {
    let Some(start) = text.find("Properties") else {
        return ShaderDefaults::default();
    };
    let rest = &text[start + "Properties".len()..];
    let Some(open) = rest.find('{') else {
        return ShaderDefaults::default();
    };
    let body = &rest[open + 1..];
    let mut depth = 1i32;
    let mut end = body.len();
    for (i, c) in body.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let block = &body[..end];
    let mut out = ShaderDefaults::default();
    let mut has_base_color = false;
    for line in block.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some(name) = line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').find(|w| !w.is_empty()) else {
            continue;
        };
        let Some((_, rhs)) = line.split_once('=') else { continue };
        let rhs = rhs.trim();
        match name {
            "_BaseColor" => {
                if let Some(c) = parse_hlsl_color(rhs) {
                    out.color = Some(c);
                    has_base_color = true;
                }
            }
            "_Color" if !has_base_color => {
                if let Some(c) = parse_hlsl_color(rhs) {
                    out.color = Some(c);
                }
            }
            "_EmissionColor" => {
                if let Some(c) = parse_hlsl_color(rhs) {
                    out.emission = Some(c);
                }
            }
            "_Metallic" => {
                if let Some(v) = rhs.split_whitespace().next().and_then(|s| s.parse::<f32>().ok()) {
                    out.metallic = Some(v);
                }
            }
            _ => {}
        }
    }
    out
}

fn parse_hlsl_color(rhs: &str) -> Option<Color> {
    let open = rhs.find('(')?;
    let close = rhs[open + 1..].find(')')? + open + 1;
    let nums: Vec<f32> = rhs[open + 1..close].split(',').filter_map(|p| p.trim().parse::<f32>().ok()).collect();
    if nums.len() < 3 {
        return None;
    }
    Some(Color::rgba(nums[0], nums[1], nums[2], nums.get(3).copied().unwrap_or(1.0)))
}

fn load_shader_defaults(
    db: &AssetDatabase,
    shader_ref: &str,
    cache: &mut HashMap<String, ShaderDefaults>,
) -> ShaderDefaults {
    if !Material::is_custom_shader(shader_ref) {
        return ShaderDefaults::default();
    }
    if let Some(&cached) = cache.get(shader_ref) {
        return cached;
    }
    let path = db.path_from_ref(shader_ref);
    let defaults = if path.is_empty() {
        ShaderDefaults::default()
    } else if let Ok(text) = files::read_text_file(db.absolute_path(&path)) {
        if path.to_ascii_lowercase().ends_with(".shadergraph") {
            shader_defaults_from_graph(&text)
        } else {
            shader_defaults_from_hlsl(&text)
        }
    } else {
        log_warn!("GI bake: could not read shader '{path}' for property defaults");
        ShaderDefaults::default()
    };
    cache.insert(shader_ref.to_owned(), defaults);
    defaults
}

impl Surface {
    /// What a material tinted with `tint` reflects and emits; `albedo` and `emission` are the averages of its maps.
    pub fn of(mat: &Material, tint: Color, albedo: Rgb, emission: Rgb) -> Surface {
        Self::of_with_defaults(mat, &ShaderDefaults::default(), tint, albedo, emission)
    }

    fn of_with_defaults(mat: &Material, defaults: &ShaderDefaults, tint: Color, albedo: Rgb, emission: Rgb) -> Surface {
        let custom = Material::is_custom_shader(&mat.shader);
        let base_color = if custom {
            custom_color(&mat.shader_properties, &["_BaseColor", "_Color"]).or(defaults.color).unwrap_or(mat.color)
        } else {
            mat.color
        };
        let base_emission = if custom {
            custom_color(&mat.shader_properties, &["_EmissionColor"]).or(defaults.emission).unwrap_or(mat.emission)
        } else {
            mat.emission
        };
        let metallic = if custom {
            custom_float(&mat.shader_properties, "_Metallic").or(defaults.metallic).unwrap_or(mat.metallic)
        } else {
            mat.metallic
        };
        let colour = Color::rgba(base_color.r * tint.r, base_color.g * tint.g, base_color.b * tint.b, 1.0);
        let (c, e) = (linear(colour), linear(base_emission));
        let unlit = mat.shader == "Unlit";
        let diffuse = if unlit { 0.0 } else { 1.0 - metallic.clamp(0.0, 1.0) };
        // Unlit surfaces glow with their colour (they are not lit, so they cannot reflect).
        let glow = if unlit { [c[0] * albedo[0], c[1] * albedo[1], c[2] * albedo[2]] } else { [0.0; 3] };
        Surface {
            albedo: [0, 1, 2].map(|k| (c[k] * albedo[k] * diffuse).min(0.98)),
            emission: [0, 1, 2].map(|k| e[k] * emission[k] + glow[k]),
            double_sided: mat.double_sided,
        }
    }
}

/// How a light takes part in baking (Unity's `LightmapBakeType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightMode {
    /// Lights in real time only: no baked light at all.
    Realtime,
    /// Real-time direct light, baked bounced light.
    Mixed,
    /// Direct and bounced light baked (no real-time light on static objects).
    Baked,
}

#[derive(Clone, Copy, Debug)]
pub struct BakeLight {
    /// 0 directional, 1 point, 2 spot, 3 rectangle, 4 disc.
    pub kind: i32,
    pub position: Vec3,
    /// The way the light travels (directional and spot; the side area lights light).
    pub direction: Vec3,
    /// Area lights: the object's right and up axes, and width and height (disc: radius in x).
    pub right: Vec3,
    pub up: Vec3,
    pub area: [f32; 2],
    /// Soft shadows: the radius of a point or spot light, tan of half the angular diameter of a directional one.
    pub size: f32,
    /// Colour times intensity.
    pub color: Rgb,
    pub range: f32,
    pub cos_half: f32,
    pub cos_inner: f32,
    /// By the inverse square of the distance (`SceneSettings::light_falloff`).
    pub inverse_square: bool,
    pub shadows: bool,
    pub mode: LightMode,
    /// Lights the static geometry for bounces (Mixed and Baked lights unless they reach less than the probe grids
    /// resolve: [`BakeScene::keep_small_lights_direct`]).
    pub bounces: bool,
}

pub struct BakeScene {
    pub bvh: Bvh,
    /// Per triangle: vertex normals and surface index.
    pub normals: Vec<[Vec3; 3]>,
    pub surface_of: Vec<u32>,
    pub surfaces: Vec<Surface>,
    pub lights: Vec<BakeLight>,
    /// The scene's ambient colour as the shaders see it (times intensity, linear).
    pub ambient: Rgb,
}

/// 256-entry sRGB-u8 to linear LUT (eliminates `3x powf(2.2)` per pixel in `average`, backlog G-18.2).
static SRGB_U8_TO_LINEAR: std::sync::LazyLock<[f32; 256]> =
    std::sync::LazyLock::new(|| std::array::from_fn(|i| to_linear(i as f32 / 255.0)));

/// The average colour of a texture (linear when it is colour data).
pub(crate) fn average(t: &Texture) -> Rgb {
    if t.rgba.is_empty() {
        return [1.0; 3];
    }
    let mut s = [0f64; 3];
    let n = t.rgba.len() / 4;
    if t.srgb {
        let lut = &*SRGB_U8_TO_LINEAR;
        for p in t.rgba.as_chunks::<4>().0 {
            s[0] += lut[p[0] as usize] as f64;
            s[1] += lut[p[1] as usize] as f64;
            s[2] += lut[p[2] as usize] as f64;
        }
    } else {
        let mut sum_u = [0u64; 3];
        for p in t.rgba.as_chunks::<4>().0 {
            sum_u[0] += p[0] as u64;
            sum_u[1] += p[1] as u64;
            sum_u[2] += p[2] as u64;
        }
        let inv = 1.0 / (255.0 * n.max(1) as f64);
        return [(sum_u[0] as f64 * inv) as f32, (sum_u[1] as f64 * inv) as f32, (sum_u[2] as f64 * inv) as f32];
    }
    s.map(|v| (v / n.max(1) as f64) as f32)
}

impl BakeScene {
    /// The static geometry of `scene` (MeshRenderers on objects marked Contribute GI, skinned meshes left out), its
    /// lights and ambient light.
    pub fn from_scene(db: &mut AssetDatabase, scene: &Scene) -> BakeScene {
        let mut tris = Vec::new();
        let mut normals = Vec::new();
        let mut surface_of = Vec::new();
        let mut surfaces: Vec<Surface> = Vec::new();
        let mut surface_index: HashMap<(usize, [u32; 4]), u32> = HashMap::new();
        let mut texture_avg: HashMap<String, Rgb> = HashMap::new();
        let mut shader_defaults: HashMap<String, ShaderDefaults> = HashMap::new();
        let default_mat = db.load_material("builtin:Default");
        for (id, mr) in scene.iter::<MeshRenderer>() {
            let Some(go) = scene.component_owner(id) else { continue };
            let static_gi = scene.get(go).is_some_and(|g| g.static_flags & static_flags::CONTRIBUTE_GI != 0);
            if !static_gi || !scene.component(id).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            let Some(mesh) = db.load_mesh(&mr.mesh) else { continue };
            if mesh.is_skinned() {
                continue;
            }
            let mat: Option<Arc<Material>> =
                if mr.material.is_empty() { default_mat.clone() } else { db.load_material(&mr.material) };
            let Some(mat) = mat else { continue };
            let key = (Arc::as_ptr(&mat) as usize, [mr.tint.r, mr.tint.g, mr.tint.b, 0.0].map(f32::to_bits));
            let surface = match surface_index.get(&key) {
                Some(&s) => s,
                None => {
                    let mut tex = |r: &str| -> Rgb {
                        if r.is_empty() {
                            return [1.0; 3];
                        }
                        *texture_avg
                            .entry(r.to_owned())
                            .or_insert_with(|| db.load_texture(r).map_or([1.0; 3], |t| average(&t)))
                    };
                    let (albedo_ref, emission_ref) = material_maps(&mat);
                    let (a, em) = (tex(albedo_ref), tex(emission_ref));
                    let defaults = load_shader_defaults(db, &mat.shader, &mut shader_defaults);
                    surfaces.push(Surface::of_with_defaults(&mat, &defaults, mr.tint, a, em));
                    let i = (surfaces.len() - 1) as u32;
                    surface_index.insert(key, i);
                    i
                }
            };
            let world = scene.local_to_world(go);
            let normal_m = world.inverse().transposed();
            for t in mesh.indices.as_chunks::<3>().0 {
                let v = t.map(|i| &mesh.vertices[i as usize]);
                let p = v.map(|v| world.transform_point(v.position));
                let mut n = v.map(|v| normal_m.transform_dir(v.normal).normalize());
                if n.iter().any(|n| !n.x.is_finite() || n.length() < 0.5) {
                    let g = (p[1] - p[0]).cross(p[2] - p[0]).normalize();
                    n = [g; 3];
                }
                tris.push(Triangle { p });
                normals.push(n);
                surface_of.push(surface);
            }
        }
        let mut lights = Vec::new();
        for (id, l) in scene.iter::<Light>() {
            let Some(go) = scene.component_owner(id) else { continue };
            if !scene.component(id).is_some_and(|e| e.enabled) || !scene.active_in_hierarchy(go) {
                continue;
            }
            let rot = scene.rotation(go);
            lights.push(BakeLight {
                kind: l.light_type,
                position: scene.position(go),
                direction: scene.forward(go).normalize(),
                right: rot.rotate(Vec3::RIGHT),
                up: rot.rotate(Vec3::UP),
                area: [l.area_size.x.abs(), l.area_size.y.abs()],
                size: if l.light_type == 0 {
                    (l.shadow_angle.clamp(0.0, 90.0) * 0.5 * DEG2RAD).tan()
                } else {
                    l.shadow_radius.max(0.0)
                },
                color: [l.color.r * l.intensity, l.color.g * l.intensity, l.color.b * l.intensity],
                range: l.range,
                cos_half: l.spot_cosines().0,
                cos_inner: l.spot_cosines().1,
                inverse_square: scene.settings.light_falloff == 1,
                shadows: l.shadows,
                mode: light_mode(l),
                bounces: light_mode(l) != LightMode::Realtime,
            });
        }
        let st = &scene.settings;
        let i = st.ambient_intensity;
        let ambient = [to_linear(st.ambient.r * i), to_linear(st.ambient.g * i), to_linear(st.ambient.b * i)];
        BakeScene { bvh: Bvh::new(tris), normals, surface_of, surfaces, lights, ambient }
    }

    /// Point and spot lights whose range is shorter than `spacing` light no surfaces for bounces (their direct light
    /// stays as it is): a lamp that lights only the sign it stands at, made very bright for that, would otherwise
    /// flood the rooms around with the light the sign reflects, in specks a probe spacing wide, as the few rays that
    /// hit the sign bring it to their probes. Light that reaches that little cannot be told apart by the grids anyway.
    /// The lights left out, by index.
    pub fn keep_small_lights_direct(&mut self, spacing: f32) -> Vec<usize> {
        let mut out = Vec::new();
        for (i, l) in self.lights.iter_mut().enumerate() {
            if l.bounces && (l.kind == 1 || l.kind == 2) && l.range < spacing {
                l.bounces = false;
                out.push(i);
            }
        }
        out
    }

    /// Everything the baker can hit.
    pub fn bounds(&self) -> Aabb {
        self.bvh.bounds()
    }

    /// The ambient light coming from `dir` where nothing is in the way: chosen so that an open probe gets exactly
    /// the realtime ambient term, ambient * (0.8 + 0.2 n.y) (a light 0.8 + k y averages to 0.8 + (2k / 3) n.y over a
    /// cosine lobe in the first two bands).
    pub fn sky(&self, dir: Vec3) -> Rgb {
        let k = 0.8 + 0.3 * dir.y;
        self.ambient.map(|c| c * k)
    }
}

fn light_mode(l: &Light) -> LightMode {
    if l.light_type >= 3 {
        return LightMode::Baked; // area lights are baked only
    }
    match l.lightmapping {
        1 => LightMode::Mixed,
        2 => LightMode::Baked,
        _ => LightMode::Realtime,
    }
}
