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
fn build<B: RenderBackend>(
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
pub(super) type CustomTextures<B> = Vec<(u32, View, <B as RenderBackend>::Sampler)>;

/// What the draws of a material with its own shader share in a view.
pub(super) struct CustomMaterial<B: RenderBackend> {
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
pub(super) struct Grab<B: RenderBackend> {
    pub before: usize,
    pub name: String,
    /// For every object (else the first of the view that names it).
    pub each: bool,
    pub texture: Arc<B::Texture>,
}

/// One run of draws with a material's own shader: what it draws with, and the constants and textures of a renderer
/// block (None: the material's).
pub(super) struct CustomRun<B: RenderBackend> {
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

/// Copyable key for [`MainTargets`] so [`Customs::view`] persists across views with matching targets (G-17.2).
type TargetsKey = (Format, Option<Format>, bool, GrabSize);

/// What a view keeps a material by: material, shader, kind (0 main, 1 shadow, 2 gbuffer), instanced, lightmapped,
/// skinned, and target formats/grab size.
type ViewKey = (usize, usize, u8, bool, bool, bool, Option<TargetsKey>);

/// Persistent cached custom material variant (avoids per-view JSON/property/texture rebuild, backlog G-17.2).
struct CachedCustom<B: RenderBackend> {
    keywords: Vec<String>,
    mat_weak: Weak<Material>,
    shader_weak: Weak<ShaderAsset>,
    shader_stamp: u64,
    streamed_textures: SmallVec<[Arc<Texture>; 4]>,
    material: Option<Arc<CustomMaterial<B>>>,
}

/// The programs, default textures and persistent resolved custom materials.
pub(super) struct Customs<B: RenderBackend> {
    programs: FastMap<String, Option<Arc<CustomProgram>>>,
    view: FastMap<ViewKey, Vec<CachedCustom<B>>>,
    /// `(db.binding_epoch(), textures.views_version, textures.drawing_into, shader_globals.fingerprint())` at which
    /// `view` entries were resolved.
    cache_epoch: (u64, u64, usize, u64),
    global_bindings: u64,
    /// GrabPass textures by name, with the format and size they were made for.
    grabs: FastMap<String, (Arc<B::Texture>, GrabSize)>,
    black: Option<View>,
    gray: Option<View>,
    bump: Option<View>,
    white: Option<View>,
    black3d: Option<View>,
    gray3d: Option<View>,
    white3d: Option<View>,
}

impl<B: RenderBackend> Default for Customs<B> {
    fn default() -> Self {
        Self {
            programs: FastMap::default(),
            view: FastMap::default(),
            cache_epoch: (0, 0, 0, 0),
            global_bindings: 0,
            grabs: FastMap::default(),
            black: None,
            gray: None,
            bump: None,
            white: None,
            black3d: None,
            gray3d: None,
            white3d: None,
        }
    }
}

impl<B: RenderBackend> Customs<B> {
    /// Invalidates cached custom materials only when asset epoch, GPU texture views, active render target, or global
    /// shader keywords/values/textures change (instead of clearing `self.view` every view, backlog G-17.2).
    pub fn sync_epoch(&mut self, resolve_epoch: u64, views_version: u64, drawing_into: usize) {
        self.sync_texture_epoch(resolve_epoch, views_version, drawing_into);
        let globals = crate::shader::shader_globals();
        let fingerprint = globals.fingerprint();
        if self.cache_epoch.3 != fingerprint {
            let bindings = globals.binding_fingerprint();
            if self.global_bindings != bindings {
                self.view.clear();
                self.global_bindings = bindings;
            } else {
                // A changing clock or camera position should not rebuild every pass, shader
                // variant and texture table. Never mutate a material still used by a draw.
                self.view.retain(|_, entries| {
                    entries.retain_mut(|entry| {
                        let Some(shader) = entry.shader_weak.upgrade() else { return false };
                        if let Some(material) = &mut entry.material {
                            let Some(material) = Arc::get_mut(material) else { return false };
                            custom::apply_global_values(&shader, &globals, &mut material.props);
                        }
                        entry.mat_weak.strong_count() > 0
                    });
                    !entries.is_empty()
                });
            }
            self.cache_epoch.3 = fingerprint;
        } else if self.view.len() > 256 {
            self.view.retain(|_, list| {
                list.retain(|e| e.mat_weak.strong_count() > 0 && e.shader_weak.strong_count() > 0);
                !list.is_empty()
            });
        }
    }

    /// Cheap per-draw check for texture/asset epoch changes without locking `shader_globals()` (globals are synced
    /// once per view and invalidated by `CommandBuffer` mutations).
    fn sync_texture_epoch(&mut self, resolve_epoch: u64, views_version: u64, drawing_into: usize) {
        if self.cache_epoch.0 != resolve_epoch
            || self.cache_epoch.1 != views_version
            || self.cache_epoch.2 != drawing_into
        {
            self.view.clear();
            self.cache_epoch.0 = resolve_epoch;
            self.cache_epoch.1 = views_version;
            self.cache_epoch.2 = drawing_into;
        }
    }

    /// Clears cached custom materials after mid-frame global shader mutations (`CommandBuffer`).
    pub fn invalidate_globals(&mut self) {
        self.view.clear();
        self.cache_epoch.3 = u64::MAX;
    }

    /// What a texture register no property fills reads.
    pub fn black(&mut self, device: &B::Device) -> Result<View, String> {
        made::<B>(&mut self.black, device, [0, 0, 0, 255])
    }
}

fn made<B: RenderBackend>(slot: &mut Option<View>, device: &B::Device, rgba: [u8; 4]) -> Result<View, String> {
    if slot.is_none() {
        *slot = Some(solid_texture::<B>(device, rgba)?);
    }
    Ok(slot.clone().expect("made"))
}

fn made_3d<B: RenderBackend>(slot: &mut Option<View>, device: &B::Device, rgba: [u8; 4]) -> Result<View, String> {
    if slot.is_none() {
        *slot = Some(solid_texture_3d::<B>(device, rgba)?);
    }
    Ok(slot.clone().expect("made"))
}

/// What building a view's custom materials works with.
pub(super) struct Context<'a, B: RenderBackend> {
    pub device: &'a B::Device,
    pub db: &'a mut AssetDatabase,
    pub shaders: &'a mut ShaderLibrary,
    pub errors: &'a mut HashMap<String, String>,
    pub textures: &'a mut Textures<B>,
    pub customs: &'a mut Customs<B>,
    pub samplers: &'a mut TextureSamplers<B>,
    pub linear: B::Sampler,
    pub list: &'a mut B::CommandList,
    pub virtual_textures: &'a mut super::virtual_textures::VirtualTextures<B>,
}

impl<B: RenderBackend> Context<'_, B> {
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
        let stamp = self.shaders.stamp(self.db, &mat.shader);
        self.customs.sync_texture_epoch(
            self.db.binding_epoch(),
            self.textures.views_version,
            self.textures.drawing_into,
        );
        let key = (Arc::as_ptr(mat) as usize, Arc::as_ptr(s) as usize, 2u8, instanced, lightmapped, skinned, None);
        let material = if let Some(found) = self.customs.view.get(&key).and_then(|v| {
            v.iter().find(|e| {
                e.keywords == r.keywords
                    && e.shader_stamp == stamp
                    && e.mat_weak.strong_count() > 0
                    && e.shader_weak.strong_count() > 0
            })
        }) {
            if self.textures.streaming.settings.is_some() {
                for t in &found.streamed_textures {
                    self.textures.streaming.request(t);
                }
            }
            if found.material.as_ref().is_some_and(|m| m.feedback.is_some()) {
                self.virtual_textures.policy.mark_used();
            }
            found.material.clone()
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
            let prog_key = custom::variant_key(&mat.shader, stamp, pass_idx, &active);
            let (programs, errors, db) = (&mut self.customs.programs, &mut *self.errors, &*self.db);
            let cp = custom_material::cached_program(programs, errors, prog_key, s, &active, || {
                build::<B>(db, s, pass_idx, &active)
            });
            let mut streamed = SmallVec::new();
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
                    let textures = self.property_textures_tracked(s, &names, &mut props, Some(&mut streamed))?;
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
            self.customs.cache_epoch.0 = self.db.binding_epoch();
            self.customs.cache_epoch.1 = self.textures.views_version;
            self.customs.cache_epoch.2 = self.textures.drawing_into;
            let list = self.customs.view.entry(key).or_default();
            list.retain(|e| e.keywords != r.keywords);
            list.push(CachedCustom {
                keywords: r.keywords.clone(),
                mat_weak: Arc::downgrade(mat),
                shader_weak: Arc::downgrade(s),
                shader_stamp: stamp,
                streamed_textures: streamed,
                material: mat_res.clone(),
            });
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

    /// [`Self::material`], cached across views and frames per material, shader, renderer keywords, pass kind and
    /// target formats (backlog G-17.2).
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
        let stamp = self.shaders.stamp(self.db, &mat.shader);
        self.customs.sync_texture_epoch(
            self.db.binding_epoch(),
            self.textures.views_version,
            self.textures.drawing_into,
        );
        let tkey = targets.map(|t| (t.color, t.gbuffer, t.gi, t.grab));
        let key = (Arc::as_ptr(mat) as usize, Arc::as_ptr(s) as usize, kind, instanced, lightmapped, skinned, tkey);
        if let Some(found) = self.customs.view.get(&key).and_then(|v| {
            v.iter().find(|e| {
                e.keywords == keywords
                    && e.shader_stamp == stamp
                    && e.mat_weak.strong_count() > 0
                    && e.shader_weak.strong_count() > 0
            })
        }) {
            if self.textures.streaming.settings.is_some() {
                for t in &found.streamed_textures {
                    self.textures.streaming.request(t);
                }
            }
            if found.material.as_ref().is_some_and(|m| m.feedback.is_some()) {
                self.virtual_textures.policy.mark_used();
            }
            return Ok(found.material.clone());
        }
        let mut streamed = SmallVec::new();
        let material =
            self.material_tracked(s, mat, keywords, targets, instanced, lightmapped, skinned, Some(&mut streamed))?;
        self.customs.cache_epoch.0 = self.db.binding_epoch();
        self.customs.cache_epoch.1 = self.textures.views_version;
        self.customs.cache_epoch.2 = self.textures.drawing_into;
        let list = self.customs.view.entry(key).or_default();
        list.retain(|e| e.keywords != keywords);
        list.push(CachedCustom {
            keywords: keywords.to_vec(),
            mat_weak: Arc::downgrade(mat),
            shader_weak: Arc::downgrade(s),
            shader_stamp: stamp,
            streamed_textures: streamed,
            material: material.clone(),
        });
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
        self.material_tracked(s, mat, keywords, targets, instanced, lightmapped, skinned, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn material_tracked(
        &mut self,
        s: &ShaderAsset,
        mat: &Material,
        keywords: &[String],
        targets: Option<&MainTargets>,
        instanced: bool,
        lightmapped: bool,
        skinned: bool,
        streamed: Option<&mut SmallVec<[Arc<Texture>; 4]>>,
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
        let textures = self.property_textures_tracked(s, &names, &mut props, streamed)?;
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
        self.property_textures_tracked(s, names, values, None)
    }

    fn property_textures_tracked(
        &mut self,
        s: &ShaderAsset,
        names: &[String],
        values: &mut [f32],
        mut streamed: Option<&mut SmallVec<[Arc<Texture>; 4]>>,
    ) -> Result<CustomTextures<B>, String> {
        let mut out = Vec::with_capacity(names.len() + 2);
        let (virtual_props, vt_base) = vt::virtual_properties(s);
        let prop_is_3d: Vec<bool> = s
            .properties
            .iter()
            .filter(|p| p.prop_type.is_texture())
            .map(|p| p.prop_type == crate::shader::PropertyType::Texture3D)
            .collect();
        let mut vt_index = 0;
        for (i, name) in names.iter().enumerate() {
            let device = self.device;
            let want_3d = prop_is_3d.get(i).copied().unwrap_or(false);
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
                    let view = if want_3d {
                        match d {
                            "black" => made_3d::<B>(&mut c.black3d, device, [0, 0, 0, 255])?,
                            "gray" | "grey" => made_3d::<B>(&mut c.gray3d, device, [128, 128, 128, 255])?,
                            _ => made_3d::<B>(&mut c.white3d, device, [255; 4])?,
                        }
                    } else {
                        match d {
                            "black" => made::<B>(&mut c.black, device, [0, 0, 0, 255])?,
                            "gray" | "grey" => made::<B>(&mut c.gray, device, [128, 128, 128, 255])?,
                            "bump" => made::<B>(&mut c.bump, device, [128, 128, 255, 255])?,
                            _ => made::<B>(&mut c.white, device, [255; 4])?,
                        }
                    };
                    (view, self.linear)
                }
                None => {
                    let texture = self.db.load_texture(name).filter(|t| t.is_volume() == want_3d);
                    let uploaded = match &texture {
                        Some(t) => {
                            if t.streaming_mipmaps
                                && let Some(out_streamed) = streamed.as_deref_mut()
                            {
                                out_streamed.push(t.clone());
                            }
                            upload::<B>(device, self.textures, t)?
                        }
                        None => None,
                    };
                    match (uploaded, texture) {
                        (Some((srgb, linear)), Some(t)) => {
                            (if t.srgb { srgb } else { linear }, self.samplers.get(device, &t)?)
                        }
                        _ if want_3d => (made_3d::<B>(&mut self.customs.white3d, device, [255; 4])?, self.linear),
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
