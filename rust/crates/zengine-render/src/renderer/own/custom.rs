//! Materials with their own shaders on the engine's own backends: programs by shader file version, pass and
//! keywords, and what a view's draws of a material share. Which variant a pass takes and its states are decided in
//! [`crate::renderer::custom_material`].

use super::scene::{OwnDraws, TextureSamplers};
use super::*;
use crate::renderer::custom_material::{self, VariantOptions};
use crate::renderer::draw_list::Rec;
use crate::{custom, dxil_reflect, rhi};

/// A compiled variant of a shader asset's pass.
pub(super) struct CustomProgram {
    pub program: Program,
    /// Locations of POSITION, NORMAL, TEXCOORD0 in the vertex input (255: unused).
    inputs: [u8; 3],
    /// Locations of the instance rows in an instanced variant.
    instance: Option<[u8; 7]>,
    /// Location of the lightmap UVs in a lightmap variant.
    lightmap: Option<u8>,
    /// Locations of the skin stream in a skinned variant.
    skin: Option<[u8; 3]>,
}

/// Compiles the entries of pass `pass` of `s` with `keywords` defined.
fn build<B: OwnBackend>(
    db: &AssetDatabase,
    s: &ShaderAsset,
    pass: usize,
    keywords: &[String],
) -> Result<CustomProgram, String> {
    let (source, defines) = custom::vertex_input(db, s, pass, keywords)?;
    let p = &s.passes[pass];
    let (vs, listing) = B::compile_stage(&source, &p.vertex_entry, Stage::Vertex, &defines)?;
    let semantics = dxil_reflect::input_semantics(&listing)?;
    let (inputs, instance, lightmap, skin) = custom::reflected_inputs(s, keywords, &semantics)?;
    let (fs_source, fs_entry, fs_defines) =
        custom::fragment_input(db, s, pass, keywords)?.ok_or_else(|| custom::NO_GBUFFER_VARIANT.to_owned())?;
    let (ps, listing) = B::compile_stage(&fs_source, &fs_entry, Stage::Fragment, &fs_defines)?;
    let outputs = dxil_reflect::output_targets(&listing)?;
    let program = Program { id: resources::next_id(), vs, ps: Some(ps), semantics, outputs };
    Ok(CustomProgram { program, inputs, instance, lightmap, skin })
}

/// A pass of a material as a view draws it: the program, its pipeline's key and the stencil reference.
pub(super) struct PassDraw {
    pub program: Arc<CustomProgram>,
    pub key: PipelineKey,
    pub stencil: u32,
}

/// Register, view and sampler of each texture property.
pub(super) type CustomTextures<B> = Vec<(u32, View, <B as OwnBackend>::Sampler)>;

/// What the draws of a material with its own shader share in a view.
pub(super) struct CustomMaterial<B: OwnBackend> {
    pub passes: Vec<PassDraw>,
    /// Property constants without a renderer block.
    pub props: Vec<f32>,
    pub textures: CustomTextures<B>,
    /// A pass reads the lightmap.
    lightmap: bool,
    /// The textures of the GrabPasses, from t12 in the order of [`ShaderAsset::grab_names`].
    pub grab_views: Vec<Arc<B::Texture>>,
    pub grabs: Vec<Grab<B>>,
    /// The buffer that the shader's virtual textures mark the pages they sample in.
    pub feedback: Option<Arc<B::Buffer>>,
}

/// Copies the view so far into `texture` before the pass with index `before`.
pub(super) struct Grab<B: OwnBackend> {
    pub before: usize,
    pub name: String,
    /// For every object (else the first of the view that names it).
    pub each: bool,
    pub texture: Arc<B::Texture>,
}

/// One run of draws with a material's own shader: what it draws with, and the constants and textures of a renderer
/// block (None: the material's).
pub(super) struct CustomRun<B: OwnBackend> {
    pub shader: Arc<ShaderAsset>,
    pub material: Arc<CustomMaterial<B>>,
    pub object: ObjectCb,
    pub props: Option<Vec<f32>>,
    pub textures: Option<CustomTextures<B>>,
    /// Drawn with its lightmap.
    pub lightmap: bool,
}

/// What a GrabPass texture is: format, width, height.
pub(super) type GrabSize = (Format, u32, u32);

/// The main pass's colour format, g-buffer format and whether it has the targets of global illumination.
pub(super) struct MainTargets {
    pub color: rhi::Format,
    pub gbuffer: Option<rhi::Format>,
    pub gi: bool,
    pub grab: GrabSize,
}

/// What a view keeps a material by: material, shader, kind (0 main, 1 shadow, 2 gbuffer), instanced, lightmapped,
/// skinned.
type ViewKey = (usize, usize, u8, bool, bool, bool);

/// A material's state for one renderer keyword list (None: the shader cannot be used).
type Variant<B> = (Vec<String>, Option<Arc<CustomMaterial<B>>>);

/// The programs, default textures and this view's materials.
pub(super) struct Customs<B: OwnBackend> {
    programs: FastMap<String, Option<Arc<CustomProgram>>>,
    view: FastMap<ViewKey, Vec<Variant<B>>>,
    /// GrabPass textures by name, with the format and size they were made for.
    grabs: FastMap<String, (Arc<B::Texture>, GrabSize)>,
    black: Option<View>,
    gray: Option<View>,
    bump: Option<View>,
    white: Option<View>,
}

impl<B: OwnBackend> Default for Customs<B> {
    fn default() -> Self {
        Self {
            programs: FastMap::default(),
            view: FastMap::default(),
            grabs: FastMap::default(),
            black: None,
            gray: None,
            bump: None,
            white: None,
        }
    }
}

impl<B: OwnBackend> Customs<B> {
    pub fn begin_view(&mut self) {
        self.view.clear();
    }

    /// What a texture register no property fills reads.
    pub fn black(&mut self, device: &B::Device) -> Result<View, String> {
        made::<B>(&mut self.black, device, [0, 0, 0, 255])
    }
}

fn made<B: OwnBackend>(slot: &mut Option<View>, device: &B::Device, rgba: [u8; 4]) -> Result<View, String> {
    if slot.is_none() {
        *slot = Some(solid_texture::<B>(device, rgba)?);
    }
    Ok(slot.clone().expect("made"))
}

/// What building a view's custom materials works with.
pub(super) struct Context<'a, B: OwnBackend> {
    pub device: &'a B::Device,
    pub db: &'a mut AssetDatabase,
    pub shaders: &'a mut ShaderLibrary,
    pub errors: &'a mut HashMap<String, String>,
    pub textures: &'a mut Textures,
    pub customs: &'a mut Customs<B>,
    pub samplers: &'a mut TextureSamplers<B>,
    pub linear: B::Sampler,
    pub list: &'a mut B::CommandList,
    pub virtual_textures: &'a mut super::virtual_textures::VirtualTextures<B>,
}

impl<B: OwnBackend> Context<'_, B> {
    /// What draw `r` (with others when `instanced`) of material `mat` with shader `s` needs in the main pass, a
    /// lightmapped one with the rectangle `lightmap` of its lightmap. None when the shader cannot be used: the
    /// built-in path draws it.
    pub fn run(
        &mut self,
        targets: &MainTargets,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        r: &Rec<OwnDraws<B>>,
        instanced: bool,
        lightmap: Option<[f32; 4]>,
    ) -> Result<Option<CustomRun<B>>, String> {
        let skinned = r.skin.is_some();
        if skinned && !custom::takes_skinning(s) {
            return Ok(None);
        }
        let material =
            self.frame_material(s, mat, &r.keywords, Some(targets), 0, instanced, lightmap.is_some(), skinned)?;
        let Some(material) = material else { return Ok(None) };
        // Drawn with the lightmap only when a pass takes it (the lightmap mesh splits vertices at the UV seams).
        let lightmap = lightmap.filter(|_| material.lightmap);
        self.drawn_with(s, mat, r, instanced, material, lightmap).map(Some)
    }

    /// What draw `r` needs from the optional `Tags { "LightMode" = "GBuffer" }` pass of `s` (Deferred+).
    /// Returns `None` if the shader has no `GBuffer` pass or cannot compile it; the caller falls back to Forward+.
    pub fn gbuffer_run(
        &mut self,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        r: &Rec<OwnDraws<B>>,
        instanced: bool,
        lightmap: Option<[f32; 4]>,
    ) -> Result<Option<CustomRun<B>>, String> {
        let Some((pass_idx, pass_desc)) = s.gbuffer_pass() else { return Ok(None) };
        let skinned = r.skin.is_some();
        if skinned && !custom::pass_takes_skinning(s, pass_desc) {
            return Ok(None);
        }
        let instanced = instanced && !skinned;
        let lightmapped = lightmap.is_some() && custom::own_code_has_lightmap(s, pass_desc);
        let key = (Arc::as_ptr(mat) as usize, Arc::as_ptr(s) as usize, 2u8, instanced, lightmapped, skinned);
        let material =
            if let Some(found) = self.customs.view.get(&key).and_then(|v| v.iter().find(|(k, _)| k == &r.keywords)) {
                found.1.clone()
            } else {
                let mut active = custom::active_keywords(s, pass_idx, mat, &r.keywords);
                if instanced {
                    active.push(custom::INSTANCING.to_owned());
                }
                if skinned {
                    active.push(custom::SKINNED.to_owned());
                }
                if lightmapped {
                    active.push(custom::LIGHTMAP.to_owned());
                }
                let stamp = self.shaders.stamp(self.db, &mat.shader);
                let prog_key = custom::variant_key(&mat.shader, stamp, pass_idx, &active);
                let (programs, errors, db) = (&mut self.customs.programs, &mut *self.errors, &*self.db);
                let cp = custom_material::cached_program(programs, errors, prog_key, s, &active, || {
                    build::<B>(db, s, pass_idx, &active)
                });
                let mat_res = match cp {
                    Some(cp) => {
                        let (instance, skin) = (cp.instance.filter(|_| instanced), cp.skin.filter(|_| skinned));
                        let vertex = custom_material::vertex_kind(cp.inputs, instance, cp.lightmap, skin);
                        let mut pkey = PipelineKey::with_id(cp.program.id, vertex, None, Some(DEPTH_FORMAT));
                        pkey.deferred_gbuffer = true;
                        pkey.reversed_z = true;
                        let stencil = custom_material::set_pass_states(&mut pkey, s, mat, pass_idx, true);
                        pkey.blend = Blend::Opaque;
                        let (mut props, names) = custom::property_values(s, mat, None);
                        let textures = self.property_textures(s, &names, &mut props)?;
                        let has_lm = cp.lightmap.is_some();
                        Some(Arc::new(CustomMaterial {
                            passes: vec![PassDraw { program: cp, key: pkey, stencil }],
                            props,
                            textures,
                            lightmap: has_lm,
                            grab_views: Vec::new(),
                            grabs: Vec::new(),
                            feedback: None,
                        }))
                    }
                    None => None,
                };
                self.customs.view.entry(key).or_default().push((r.keywords.clone(), mat_res.clone()));
                mat_res
            };
        let Some(material) = material else { return Ok(None) };
        let lightmap = lightmap.filter(|_| material.lightmap);
        self.drawn_with(s, mat, r, instanced, material, lightmap).map(Some)
    }

    /// What draw `r` needs from the ShadowCaster pass of `s`. None when it cannot be used: the built-in caster draws it.
    pub fn caster(
        &mut self,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        r: &Rec<OwnDraws<B>>,
        instanced: bool,
    ) -> Result<Option<CustomRun<B>>, String> {
        let skinned = r.skin.is_some();
        if skinned && !s.shadow_caster().is_some_and(|(_, p)| custom::pass_takes_skinning(s, p)) {
            return Ok(None);
        }
        let instanced = instanced && !skinned;
        let Some(material) = self.frame_material(s, mat, &r.keywords, None, 1, instanced, false, skinned)? else {
            return Ok(None);
        };
        self.drawn_with(s, mat, r, instanced, material, None).map(Some)
    }

    /// The constants and textures of draw `r` with `material`.
    fn drawn_with(
        &mut self,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        r: &Rec<OwnDraws<B>>,
        instanced: bool,
        material: Arc<CustomMaterial<B>>,
        lightmap: Option<[f32; 4]>,
    ) -> Result<CustomRun<B>, String> {
        let object = match instanced {
            true => custom_material::run_object_constants(r),
            false => custom_material::object_constants(r, lightmap),
        };
        let (mut props, mut textures) = (None, None);
        if let Some(block) = r.block.as_ref().filter(|_| !instanced) {
            let (mut values, names) = custom::property_values(s, mat, Some(block));
            textures = Some(self.property_textures(s, &names, &mut values)?);
            props = Some(values);
        }
        Ok(CustomRun { shader: s.clone(), material, object, props, textures, lightmap: lightmap.is_some() })
    }

    /// [`Self::material`], once per material, shader, renderer keywords and kind of pass per view.
    #[allow(clippy::too_many_arguments)]
    fn frame_material(
        &mut self,
        s: &Arc<ShaderAsset>,
        mat: &Arc<Material>,
        keywords: &[String],
        targets: Option<&MainTargets>,
        kind: u8,
        instanced: bool,
        lightmapped: bool,
        skinned: bool,
    ) -> Result<Option<Arc<CustomMaterial<B>>>, String> {
        let key = (Arc::as_ptr(mat) as usize, Arc::as_ptr(s) as usize, kind, instanced, lightmapped, skinned);
        if let Some(found) = self.customs.view.get(&key).and_then(|v| v.iter().find(|(k, _)| k == keywords)) {
            return Ok(found.1.clone());
        }
        let material = self.material(s, mat, keywords, targets, instanced, lightmapped, skinned)?;
        self.customs.view.entry(key).or_default().push((keywords.to_vec(), material.clone()));
        Ok(material)
    }

    /// GrabPass texture `name`, made anew when the view's format or size is another.
    fn grab_texture(&mut self, name: &str, what: GrabSize) -> Result<Arc<B::Texture>, String> {
        if let Some((texture, made)) = self.customs.grabs.get(name)
            && *made == what
        {
            return Ok(texture.clone());
        }
        let (format, w, h) = what;
        let desc = TextureDesc::d2(w, h, format, Usage::SAMPLED);
        let texture = Arc::new(self.device.create_texture(&desc)?);
        self.customs.grabs.insert(name.to_owned(), (texture.clone(), what));
        Ok(texture)
    }

    /// Compiles and caches the optional `Tags { "LightMode" = "MotionVectors" }` pass of `s`, defining
    /// `ZENGINE_MOTION_PASS` so `ZEngineMotionCB` (`b3`) and `ZEngineMotionVector()` are available.
    pub(super) fn motion_pass(
        &mut self,
        s: &ShaderAsset,
        mat: &Material,
        keywords: &[String],
        skinned: bool,
    ) -> Option<(Arc<CustomProgram>, PipelineKey)> {
        let (pass_idx, _) = s.motion_vectors()?;
        let mut active = custom::active_keywords(s, pass_idx, mat, keywords);
        active.push("ZENGINE_MOTION_PASS".to_owned());
        if skinned {
            active.push(custom::SKINNED.to_owned());
        }
        let stamp = self.shaders.stamp(self.db, &mat.shader);
        let key = custom::variant_key(&mat.shader, stamp, pass_idx, &active);
        let (programs, errors, db) = (&mut self.customs.programs, &mut *self.errors, &*self.db);
        let cp = custom_material::cached_program(programs, errors, key, s, &active, || {
            build::<B>(db, s, pass_idx, &active)
        })?;
        let skin = cp.skin.filter(|_| skinned);
        let vertex = custom_material::vertex_kind(cp.inputs, None, None, skin);
        let mut pkey = PipelineKey::with_id(cp.program.id, vertex, Some(Format::Rg16Float), Some(DEPTH_FORMAT));
        pkey.depth_mode = DepthMode::Compare(rhi::Compare::LessEqual, false);
        if mat.double_sided {
            pkey.cull = rhi::Cull::None;
        }
        Some((cp, pkey))
    }

    /// `targets`: of the main pass (None: a shadow map).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn material(
        &mut self,
        s: &ShaderAsset,
        mat: &Material,
        keywords: &[String],
        targets: Option<&MainTargets>,
        instanced: bool,
        lightmapped: bool,
        skinned: bool,
    ) -> Result<Option<Arc<CustomMaterial<B>>>, String> {
        let main = targets.is_some();
        let indices = custom_material::pass_indices(s, main);
        let grab_points = custom_material::grabs_of(s, &indices, main);
        if indices.is_empty() {
            return Ok(None);
        }
        let options = VariantOptions {
            main,
            instanced,
            lightmapped,
            skinned,
            gbuffer: targets.is_some_and(|t| t.gbuffer.is_some()),
            gi: targets.is_some_and(|t| t.gi),
            virtual_textures: true,
        };
        let mut passes = Vec::with_capacity(indices.len());
        for i in indices {
            let picked = custom_material::pick_variant(s, mat, keywords, i, &options, |active| {
                let stamp = self.shaders.stamp(self.db, &mat.shader);
                let key = custom::variant_key(&mat.shader, stamp, i, active);
                let (programs, errors, db) = (&mut self.customs.programs, &mut *self.errors, &*self.db);
                custom_material::cached_program(programs, errors, key, s, active, || build::<B>(db, s, i, active))
            });
            let Some(cp) = picked else { return Ok(None) };
            let (instance, skin) = (cp.instance.filter(|_| instanced), cp.skin.filter(|_| skinned));
            let vertex = custom_material::vertex_kind(cp.inputs, instance, cp.lightmap, skin);
            let depth = if main { DEPTH_FORMAT } else { SHADOW_FORMAT };
            let mut key = PipelineKey::with_id(cp.program.id, vertex, targets.map(|t| t.color), Some(depth));
            if let Some(t) = targets {
                (key.gbuffer, key.gbuffer_gi) = (t.gbuffer, t.gi);
            }
            let stencil = custom_material::set_pass_states(&mut key, s, mat, i, main);
            passes.push(PassDraw { program: cp, key, stencil });
        }
        let (mut props, names) = custom::property_values(s, mat, None);
        let textures = self.property_textures(s, &names, &mut props)?;
        let lightmap = passes.iter().any(|p| p.program.lightmap.is_some());
        let (mut grab_views, mut grabs) = (Vec::new(), Vec::new());
        if let Some(t) = targets {
            for name in s.grab_names() {
                grab_views.push(self.grab_texture(&name, t.grab)?);
            }
            for (before, name, each) in grab_points {
                let texture = self.grab_texture(&name, t.grab)?;
                grabs.push(Grab { before, name, each, texture });
            }
        }
        let feedback =
            s.properties.iter().any(|p| p.virtual_texture).then(|| self.virtual_textures.feedback()).flatten();
        Ok(Some(Arc::new(CustomMaterial { passes, props, textures, lightmap, grab_views, grabs, feedback })))
    }

    /// Views and samplers of a shader's texture properties (t4.. / s4..), from `custom::property_values`. Virtual
    /// texture properties bind their page tables (and the tile cache once) and write their constants into `values`.
    pub(super) fn property_textures(
        &mut self,
        s: &ShaderAsset,
        names: &[String],
        values: &mut [f32],
    ) -> Result<CustomTextures<B>, String> {
        let mut out = Vec::with_capacity(names.len() + 2);
        let (virtual_props, vt_base) = vt::virtual_properties(s);
        let mut vt_index = 0;
        for (i, name) in names.iter().enumerate() {
            let device = self.device;
            if virtual_props.get(i) == Some(&true) {
                vt_index += 1;
                let tex = match name.strip_prefix("default:") {
                    Some(d) => Some(self.virtual_textures.policy.default_texture(d)),
                    None => self.db.load_texture(name),
                };
                if let Some((view, params)) = self.virtual_textures.property(device, self.list, tex)? {
                    let at = vt_base + (vt_index - 1) * 4;
                    if let Some(v) = values.get_mut(at..at + 4) {
                        v.copy_from_slice(&params);
                    }
                    out.push((4 + i as u32, view, self.linear));
                }
                continue;
            }
            let (view, sampler) = match name.strip_prefix("default:") {
                Some(d) => {
                    let c = &mut *self.customs;
                    let view = match d {
                        "black" => made::<B>(&mut c.black, device, [0, 0, 0, 255])?,
                        "gray" | "grey" => made::<B>(&mut c.gray, device, [128, 128, 128, 255])?,
                        "bump" => made::<B>(&mut c.bump, device, [128, 128, 255, 255])?,
                        _ => made::<B>(&mut c.white, device, [255; 4])?,
                    };
                    (view, self.linear)
                }
                None => {
                    let texture = self.db.load_texture(name);
                    let uploaded = match &texture {
                        Some(t) => upload::<B>(device, self.textures, t)?,
                        None => None,
                    };
                    match (uploaded, texture) {
                        (Some((srgb, linear)), Some(t)) => {
                            (if t.srgb { srgb } else { linear }, self.samplers.get(device, &t)?)
                        }
                        _ => (made::<B>(&mut self.customs.white, device, [255; 4])?, self.linear),
                    }
                }
            };
            out.push((4 + i as u32, view, sampler));
        }
        if vt_index > 0
            && let Some((srgb, linear, sampler)) = self.virtual_textures.cache(self.device)?
        {
            out.push((crate::shader::VT_CACHE_REGISTER, srgb, sampler));
            out.push((crate::shader::VT_CACHE_REGISTER + 1, linear, sampler));
        }
        Ok(out)
    }
}
