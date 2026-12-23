//! Deferred+ (Clustered Deferred) G-buffer targets and compute lighting pass (`CSDeferredLighting`).
//!
//! All GPU textures and the compute pipeline are allocated lazily on first use of `PipelineRendererKind::Deferred`,
//! so `Forward` pipelines incur zero VRAM overhead.

use super::resources::{CustomSamplers, MESH_SRVS, SceneViews};
use super::timers::Timers;
use super::*;
use crate::cb::FrameCb;
use crate::program::DEFERRED_GBUFFER_FORMATS;
use crate::renderer::light_clusters;
use crate::rhi::{Bind, TextureDesc, Usage};

/// Compute-lighting constant block bound to `b3`.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DeferredCb {
    /// `[width, height, write_flags (bit0=gbuf, bit1=gi_targets), reserved]`
    params: [u32; 4],
}

/// Built-in mesh programs compiled for the heterogeneous Deferred+ G-buffer (`PSMeshGBuf`).
pub(super) struct DeferredPrograms {
    pub(super) single: Program,
    pub(super) inst: Program,
    pub(super) inst_bindless: Option<Program>,
    pub(super) lm: Program,
    pub(super) lm_bindless: Option<Program>,
    pub(super) lm_inst: Option<Program>,
    pub(super) skinned: Program,
    /// `[earlydepthstencil]` variants used with `Equal-Z` after `ZPrepass` (desktop backends only).
    pub(super) single_eq: Option<Program>,
    pub(super) inst_eq: Option<Program>,
    pub(super) inst_bindless_eq: Option<Program>,
    pub(super) lm_eq: Option<Program>,
    pub(super) lm_bindless_eq: Option<Program>,
    pub(super) lm_inst_eq: Option<Program>,
    pub(super) skinned_eq: Option<Program>,
}

impl DeferredPrograms {
    pub(super) fn new<B: OwnBackend>(device: &B::Device) -> Result<Self, String> {
        let gbuf = |vs: &str, ps: &str, defs: &[String]| -> Result<Program, String> {
            Ok(Program { outputs: 4, ..builtin_program_defines::<B>(vs, Some(ps), defs)? })
        };
        let (inst_bindless, lm_bindless) = if device.bindless() {
            let defs = vec!["ZENGINE_BINDLESS=1".to_owned()];
            (Some(gbuf("VSMeshInst", "PSMeshGBuf", &defs)?), Some(gbuf("VSMeshLMInst", "PSMeshGBuf", &defs)?))
        } else {
            (None, None)
        };
        let lm_inst = gbuf("VSMeshLMInst", "PSMeshGBuf", &[]).ok();
        #[cfg(not(target_os = "emscripten"))]
        let (single_eq, inst_eq, inst_bindless_eq, lm_eq, lm_bindless_eq, lm_inst_eq, skinned_eq) = {
            let (ib_eq, lb_eq) = if device.bindless() {
                let defs = vec!["ZENGINE_BINDLESS=1".to_owned()];
                (gbuf("VSMeshInst", "PSMeshGBufEq", &defs).ok(), gbuf("VSMeshLMInst", "PSMeshGBufEq", &defs).ok())
            } else {
                (None, None)
            };
            (
                gbuf("VSMesh", "PSMeshGBufEq", &[]).ok(),
                gbuf("VSMeshInst", "PSMeshGBufEq", &[]).ok(),
                ib_eq,
                gbuf("VSMeshLM", "PSMeshGBufEq", &[]).ok(),
                lb_eq,
                gbuf("VSMeshLMInst", "PSMeshGBufEq", &[]).ok(),
                gbuf("VSSkinned", "PSMeshGBufEq", &[]).ok(),
            )
        };
        #[cfg(target_os = "emscripten")]
        let (single_eq, inst_eq, inst_bindless_eq, lm_eq, lm_bindless_eq, lm_inst_eq, skinned_eq) =
            (None, None, None, None, None, None, None);
        Ok(Self {
            single: gbuf("VSMesh", "PSMeshGBuf", &[])?,
            inst: gbuf("VSMeshInst", "PSMeshGBuf", &[])?,
            inst_bindless,
            lm: gbuf("VSMeshLM", "PSMeshGBuf", &[])?,
            lm_bindless,
            lm_inst,
            skinned: gbuf("VSSkinned", "PSMeshGBuf", &[])?,
            single_eq,
            inst_eq,
            inst_bindless_eq,
            lm_eq,
            lm_bindless_eq,
            lm_inst_eq,
            skinned_eq,
        })
    }
}

type GbufSlot<B> = Option<(u32, u32, Arc<<B as OwnBackend>::View>)>;

/// Lazy state for Deferred+ G-buffer rendering and `CSDeferredLighting`.
pub(super) struct DeferredPass<B: OwnBackend> {
    lighting: Option<B::Pipeline>,
    gbuf: [GbufSlot<B>; 4],
    dummy_uav: Option<Arc<B::View>>,
}

impl<B: OwnBackend> Default for DeferredPass<B> {
    fn default() -> Self {
        Self { lighting: None, gbuf: std::array::from_fn(|_| None), dummy_uav: None }
    }
}

impl<B: OwnBackend> DeferredPass<B> {
    pub(super) fn prepare(&mut self, device: &B::Device, width: u32, height: u32) -> Result<[Arc<B::View>; 4], String> {
        self.ensure_pipeline(device)?;
        self.ensure_dummy_uav(device)?;
        self.ensure_targets(device, width, height)
    }

    pub(super) fn ensure_pipeline(&mut self, device: &B::Device) -> Result<(), String> {
        if self.lighting.is_some() {
            return Ok(());
        }
        #[cfg(target_os = "emscripten")]
        let (code, _) = B::compile_stage_hashed(
            crate::program::shader_hashes::DEFERRED_LIGHTING_HASH,
            "CSDeferredLighting",
            Stage::Compute,
            &["ZENGINE_COMPUTE_LIGHTING=1".to_owned()],
        )?;
        #[cfg(not(target_os = "emscripten"))]
        let (code, _) = {
            let source = format!(
                "{}\n{}",
                crate::shader::ZENGINE_LIBRARY,
                include_str!("../../../../shaders/deferred_lighting.hlsl")
            );
            B::compile_stage(&source, "CSDeferredLighting", Stage::Compute, &["ZENGINE_COMPUTE_LIGHTING=1".to_owned()])?
        };
        self.lighting = Some(device.create_compute_pipeline(&code)?);
        Ok(())
    }

    pub(super) fn ensure_targets(
        &mut self,
        device: &B::Device,
        width: u32,
        height: u32,
    ) -> Result<[Arc<B::View>; 4], String> {
        let (w, h) = (width.max(1), height.max(1));
        for (idx, &format) in DEFERRED_GBUFFER_FORMATS.iter().enumerate() {
            if self.gbuf[idx].as_ref().is_none_or(|(tw, th, _)| (*tw, *th) != (w, h)) {
                let desc = TextureDesc::d2(w, h, format, Usage::RENDER_TARGET | Usage::SAMPLED);
                let tex = device.create_texture(&desc)?;
                let view = Arc::new(device.create_view(&tex, &whole(&desc))?);
                self.gbuf[idx] = Some((w, h, view));
            }
        }
        Ok(std::array::from_fn(|i| self.gbuf[i].as_ref().expect("made").2.clone()))
    }

    pub(super) fn ensure_dummy_uav(&mut self, device: &B::Device) -> Result<Arc<B::View>, String> {
        if self.dummy_uav.is_none() {
            let desc = TextureDesc::d2(1, 1, Format::Rgba16Float, Usage::SAMPLED | Usage::STORAGE);
            let tex = device.create_texture(&desc)?;
            self.dummy_uav = Some(Arc::new(device.create_view(&tex, &whole(&desc))?));
        }
        Ok(self.dummy_uav.as_ref().expect("made").clone())
    }

    /// Dispatches `CSDeferredLighting` over the filled `gbuf` + `depth_sampled` into `hdr` (and optionally
    /// `gbuffer` / `gi_targets` for SSR, SSAO, SSRTGI and contact shadows).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn light(
        &mut self,
        device: &B::Device,
        list: &mut B::CommandList,
        f: &FrameCb,
        light_rows: &mut Vec<[f32; 4]>,
        scene_views: &SceneViews<'_, B>,
        samplers: CustomSamplers<B>,
        gbuf: &[Arc<B::View>; 4],
        depth_sampled: &B::View,
        hdr: &B::View,
        gbuffer: Option<&B::View>,
        gi_targets: Option<&[Arc<B::View>; 2]>,
        width: u32,
        height: u32,
        timers: &mut Timers<B>,
    ) -> Result<(), String> {
        self.ensure_pipeline(device)?;
        let dummy = self.ensure_dummy_uav(device)?;
        let write_flags = u32::from(gbuffer.is_some()) | (u32::from(gi_targets.is_some()) << 1);
        let cb = DeferredCb { params: [width.max(1), height.max(1), write_flags, 0] };

        let span = timers.begin(list, "GPU.DeferredLight");
        list.set_pipeline(self.lighting.as_ref().expect("made"));
        if light_rows.len() < light_clusters::LIGHT_ROWS_MAX {
            light_rows.resize(light_clusters::LIGHT_ROWS_MAX, [0.0; 4]);
        }
        list.set_constants(0, bytemuck::bytes_of(f))?;
        list.set_constants(3, bytemuck::bytes_of(&cb))?;
        list.set_constants(7, bytemuck::cast_slice(light_rows))?;

        let mut binds: [OwnBind<'_, B>; MESH_SRVS] = [Bind::None; MESH_SRVS];
        scene_views.bind(&mut binds);
        binds[27] = Bind::Texture(&gbuf[0]);
        binds[28] = Bind::Texture(&gbuf[1]);
        binds[29] = Bind::Texture(&gbuf[2]);
        binds[30] = Bind::Texture(&gbuf[3]);
        binds[31] = Bind::Texture(depth_sampled);
        list.set_resources(&binds)?;
        list.set_samplers(&[samplers.linear, samplers.compare, samplers.point, samplers.clamped])?;

        let u1 = gbuffer.unwrap_or(dummy.as_ref());
        let (u2, u3) = match gi_targets {
            Some([ind, diff]) => (ind.as_ref(), diff.as_ref()),
            None => (dummy.as_ref(), dummy.as_ref()),
        };
        list.set_storage(&[Bind::Texture(hdr), Bind::Texture(u1), Bind::Texture(u2), Bind::Texture(u3)])?;
        list.dispatch(width.max(1).div_ceil(8), height.max(1).div_ceil(8), 1);
        timers.end(list, span);
        Ok(())
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use crate::renderer::own_backend::{D3d12, Vulkan};

    #[test]
    fn deferred_shaders_compile_d3d12_and_vulkan() {
        let dev = <D3d12 as OwnBackend>::Device::new(false).expect("d3d12 device");
        let progs = DeferredPrograms::new::<D3d12>(&dev).expect("DeferredPrograms D3D12");
        assert_eq!(progs.single.outputs, 4);
        assert_eq!(progs.inst.outputs, 4);
        let mut dp = DeferredPass::<D3d12>::default();
        dp.ensure_pipeline(&dev).expect("CSDeferredLighting D3D12");

        let cs_src = format!(
            "{}\n{}",
            crate::shader::ZENGINE_LIBRARY,
            include_str!("../../../../shaders/deferred_lighting.hlsl")
        );
        let (spv, _) = <Vulkan as OwnBackend>::compile_stage(
            &cs_src,
            "CSDeferredLighting",
            Stage::Compute,
            &["ZENGINE_COMPUTE_LIGHTING=1".to_owned()],
        )
        .expect("CSDeferredLighting Vulkan");
        assert!(!spv.is_empty());

        let foliage_path =
            std::path::Path::new(r"C:\Users\arvin\source\ConiferousForest\Assets\Shaders\FoliageSSS.shader");
        if foliage_path.is_file() {
            let text = std::fs::read_to_string(foliage_path).expect("read FoliageSSS");
            let asset = crate::shader::ShaderAsset::parse(&text, "Assets/Shaders/FoliageSSS.shader");
            assert!(asset.errors.is_empty(), "FoliageSSS errors: {:?}", asset.errors);
            let (pass_idx, pass_desc) = asset.gbuffer_pass().expect("FoliageSSS must have GBuffer pass");
            assert_eq!(pass_desc.name, "GBuffer");
            let db = zengine_assets::AssetDatabase::new();
            let active = vec![crate::custom::INSTANCING.to_owned()];
            let (vs_src, vs_defs) = crate::custom::variant_input(&db, &asset, pass_idx, &active).expect("vs input");
            let (vs, _) =
                <D3d12 as OwnBackend>::compile_stage(&vs_src, &pass_desc.vertex_entry, Stage::Vertex, &vs_defs)
                    .expect("FoliageSSS GBuffer VS");
            assert!(!vs.is_empty());
            let (fs_src, fs_entry, fs_defs) =
                crate::custom::fragment_input(&db, &asset, pass_idx, &active).expect("fs res").expect("fs input");
            let (ps, listing) = <D3d12 as OwnBackend>::compile_stage(&fs_src, &fs_entry, Stage::Fragment, &fs_defs)
                .expect("FoliageSSS GBuffer PS");
            assert!(!ps.is_empty());
            assert_eq!(crate::dxil_reflect::output_targets(&listing).expect("reflect"), 4);
        }

        let mut lib = crate::shaders::ShaderLibrary::default();
        let db = zengine_assets::AssetDatabase::new();
        let terrain = lib.load(&db, crate::shaders::BUILTIN_TERRAIN_SPLAT_REF).expect("TerrainSplat shader");
        assert!(terrain.errors.is_empty(), "TerrainSplat errors: {:?}", terrain.errors);
        let (t_pass, t_desc) = terrain.gbuffer_pass().expect("TerrainSplat must have GBuffer pass");
        let (tvs_src, tvs_defs) = crate::custom::variant_input(&db, &terrain, t_pass, &[]).expect("terrain vs input");
        let (tvs, _) = <D3d12 as OwnBackend>::compile_stage(&tvs_src, &t_desc.vertex_entry, Stage::Vertex, &tvs_defs)
            .expect("TerrainSplat GBuffer VS");
        assert!(!tvs.is_empty());
        let (tfs_src, tfs_entry, tfs_defs) =
            crate::custom::fragment_input(&db, &terrain, t_pass, &[]).expect("terrain fs res").expect("terrain fs");
        let (tps, tlist) = <D3d12 as OwnBackend>::compile_stage(&tfs_src, &tfs_entry, Stage::Fragment, &tfs_defs)
            .expect("TerrainSplat GBuffer PS");
        assert!(!tps.is_empty());
        assert_eq!(crate::dxil_reflect::output_targets(&tlist).expect("reflect"), 4);
    }
}
