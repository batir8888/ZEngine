//! Native 4x forward attachments. Keep only the most recent size, as for the HDR scratch views.
use super::*;

pub(super) struct Targets<B: OwnBackend> {
    size: (u32, u32, Format),
    pub(super) color: B::View,
    pub(super) depth: B::View,
    program: Program,
}

impl<B: OwnBackend> Targets<B> {
    pub(super) fn prepare<'a>(
        slot: &'a mut Option<Self>,
        device: &B::Device,
        w: u32,
        h: u32,
        format: Format,
    ) -> Result<&'a Self, String> {
        if slot.as_ref().is_none_or(|m| m.size != (w, h, format)) {
            let view = |fmt, usage| {
                let desc = TextureDesc::d2(w, h, fmt, usage | Usage::MSAA4 | Usage::SAMPLED);
                let texture = device.create_texture(&desc)?;
                device.create_view(&texture, &whole(&desc))
            };
            let color = view(format, Usage::RENDER_TARGET)?;
            let depth = view(DEPTH_FORMAT, Usage::DEPTH)?;
            if let Some(targets) = slot {
                // Preserve the pipeline identity across resizes.
                targets.size = (w, h, format);
                targets.color = color;
                targets.depth = depth;
                return Ok(targets);
            }
            let source = include_str!("../../../../shaders/msaa.hlsl");
            let (vs, _) = B::compile_stage(source, "VSResolve4", Stage::Vertex, &[])?;
            let (ps, _) = B::compile_stage(source, "PSResolve4", Stage::Fragment, &[])?;
            *slot = Some(Self {
                size: (w, h, format),
                color,
                depth,
                program: Program {
                    id: crate::resources::next_id(),
                    vs,
                    ps: Some(ps),
                    semantics: Default::default(),
                    outputs: 1,
                },
            });
        }
        Ok(slot.as_ref().expect("prepared"))
    }

    pub(super) fn resolve(
        &self,
        device: &B::Device,
        list: &mut B::CommandList,
        pipelines: &mut B::PipelineCache,
        color: &B::View,
        depth: &B::View,
    ) -> Result<(), String> {
        let mut key = PipelineKey::with_id(self.program.id, VertexKind::None, Some(self.size.2), Some(DEPTH_FORMAT));
        key.depth_mode = DepthMode::AlwaysWrite;
        key.cull = rhi::Cull::None;
        list.set_targets(&[color], Some(depth));
        list.set_pipeline(pipelines.get(device, &self.program, &key)?);
        list.set_resources(&[Bind::Texture(&self.color), Bind::Texture(&self.depth)])?;
        list.draw(3, 1);
        Ok(())
    }
}
