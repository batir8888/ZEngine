//! What pipeline keys ask of the fixed-function stages (`program::RenderStates`), as the engine's own backends get
//! it (`RenderStates::to_rhi`, backlog G-1): blending, depth, stencil, bias, culling, g-buffer targets and vertex
//! layouts. wgpu's pipelines come from the same `RenderStates`, so the render tests cover the other side.

use wgpu::{CompareFunction, DownlevelFlags, Face, PrimitiveTopology, TextureFormat};
use zengine_render::program::{Blend, DepthMode, PipelineKey, RenderStates, RhiStates, StencilKey, VertexKind};
use zengine_render::rhi::{
    BlendComponent, BlendFactor as F, BlendOp, Compare, Cull, Format, StencilOp, Topology, VertexAttribute,
    VertexFormat,
};

fn key(color: Option<TextureFormat>, depth: Option<TextureFormat>) -> PipelineKey {
    PipelineKey {
        program: 0,
        vertex: VertexKind::Mesh,
        color,
        depth,
        blend: Blend::Opaque,
        depth_mode: if depth.is_some() { DepthMode::TestWrite } else { DepthMode::Off },
        cull: Some(Face::Back),
        wireframe: false,
        topology: PrimitiveTopology::TriangleList,
        depth_bias: 0,
        slope_bias_milli: 0,
        gbuffer: None,
        gbuffer_gi: false,
        color_mask: 15,
        depth_only_fragment: false,
        stencil: None,
    }
}

fn main_key() -> PipelineKey {
    key(Some(TextureFormat::Rgba16Float), Some(TextureFormat::Depth24PlusStencil8))
}

fn rhi(key: &PipelineKey, outputs: Option<u32>) -> RhiStates {
    RenderStates::new(key, outputs, DownlevelFlags::empty()).to_rhi().unwrap()
}

#[test]
fn blending_of_each_mode() {
    let c = |src, dst| BlendComponent { src, dst, op: BlendOp::Add };
    let blend = |b| {
        let s = rhi(&PipelineKey { blend: b, ..main_key() }, Some(1));
        s.targets[0].blend.map(|b| (b.color, b.alpha))
    };
    assert_eq!(blend(Blend::Opaque), None);
    assert_eq!(blend(Blend::Alpha), Some((c(F::SrcAlpha, F::OneMinusSrcAlpha), c(F::One, F::OneMinusSrcAlpha))));
    assert_eq!(blend(Blend::Additive), Some((c(F::SrcAlpha, F::One), c(F::One, F::OneMinusSrcAlpha))));
    assert_eq!(blend(Blend::Premultiplied), Some((c(F::One, F::OneMinusSrcAlpha), c(F::One, F::OneMinusSrcAlpha))));
    let s = rhi(&PipelineKey { color_mask: 7, ..main_key() }, Some(1));
    assert_eq!((s.targets.len(), s.targets[0].format, s.targets[0].write_mask), (1, Format::Rgba16Float, 7));
}

#[test]
fn depth_of_each_mode() {
    let depth = |mode| {
        let d = rhi(&PipelineKey { depth_mode: mode, ..main_key() }, Some(1)).depth.unwrap();
        assert_eq!(d.format, Format::Depth24Stencil8);
        (d.write, d.compare)
    };
    assert_eq!(depth(DepthMode::Off), (false, Compare::Always));
    assert_eq!(depth(DepthMode::TestWrite), (true, Compare::LessEqual));
    assert_eq!(depth(DepthMode::Test), (false, Compare::LessEqual));
    assert_eq!(depth(DepthMode::AlwaysWrite), (true, Compare::Always));
    assert_eq!(depth(DepthMode::Compare(CompareFunction::Greater, true)), (true, Compare::Greater));
    assert_eq!(depth(DepthMode::Compare(CompareFunction::Equal, false)), (false, Compare::Equal));
    assert_eq!(rhi(&key(Some(TextureFormat::Rgba8Unorm), None), Some(1)).depth, None);

    // Bias: a shadow caster's is clamped where the device can, an overlay's negative one is not.
    let biased = |bias, missing| {
        let k = PipelineKey { depth_bias: bias, slope_bias_milli: 1500, ..main_key() };
        let d = RenderStates::new(&k, Some(1), missing).to_rhi().unwrap().depth.unwrap();
        (d.bias, d.slope_bias, d.bias_clamp)
    };
    assert_eq!(biased(2, DownlevelFlags::empty()), (2, 1.5, 0.01));
    assert_eq!(biased(-2, DownlevelFlags::empty()), (-2, 1.5, 0.0));
    assert_eq!(biased(2, DownlevelFlags::DEPTH_BIAS_CLAMP), (2, 1.5, 0.0));

    let stencil = StencilKey::from_unity(3, 2, 6, 7, 0xf0, 0x0f);
    let s = rhi(&PipelineKey { stencil: Some(stencil), ..main_key() }, Some(1)).depth.unwrap().stencil.unwrap();
    assert_eq!(
        (s.compare, s.pass, s.fail, s.depth_fail, s.read_mask, s.write_mask),
        (Compare::Equal, StencilOp::Replace, StencilOp::IncrementWrap, StencilOp::DecrementWrap, 0xf0, 0x0f)
    );
    assert_eq!(rhi(&main_key(), Some(1)).depth.unwrap().stencil, None);
}

#[test]
fn rasterizer_of_each_key() {
    let r = |k: PipelineKey| {
        let s = rhi(&k, Some(1));
        (s.topology, s.cull, s.wireframe)
    };
    assert_eq!(r(main_key()), (Topology::TriangleList, Cull::Back, false));
    assert_eq!(r(PipelineKey { cull: None, ..main_key() }), (Topology::TriangleList, Cull::None, false));
    assert_eq!(r(PipelineKey { cull: Some(Face::Front), ..main_key() }), (Topology::TriangleList, Cull::Front, false));
    assert_eq!(r(PipelineKey { wireframe: true, ..main_key() }), (Topology::TriangleList, Cull::Back, true));
    for (t, want) in [
        (PrimitiveTopology::TriangleStrip, Topology::TriangleStrip),
        (PrimitiveTopology::LineList, Topology::LineList),
        (PrimitiveTopology::LineStrip, Topology::LineStrip),
        (PrimitiveTopology::PointList, Topology::PointList),
    ] {
        assert_eq!(r(PipelineKey { topology: t, ..main_key() }).0, want);
    }
}

/// G-buffer targets are written only by opaque, filled, depth-writing draws of programs that output them.
#[test]
fn gbuffer_targets_by_outputs() {
    let masks = |k: PipelineKey, outputs| {
        let s = rhi(&k, outputs);
        assert!(s.targets.iter().skip(1).all(|t| t.format == Format::Rgba16Float && t.blend.is_none()));
        s.targets.iter().map(|t| t.write_mask).collect::<Vec<_>>()
    };
    let g = PipelineKey { gbuffer: Some(TextureFormat::Rgba16Float), ..main_key() };
    let gi = PipelineKey { gbuffer_gi: true, ..g };
    assert_eq!(masks(main_key(), Some(4)), [15]);
    assert_eq!(masks(g, Some(2)), [15, 15]);
    assert_eq!(masks(g, Some(1)), [15, 0]);
    assert_eq!(masks(gi, Some(4)), [15, 15, 15, 15]);
    assert_eq!(masks(gi, Some(2)), [15, 15, 0, 0]);
    assert_eq!(masks(PipelineKey { blend: Blend::Alpha, ..gi }, Some(4)), [15, 0, 0, 0]);
    assert_eq!(masks(PipelineKey { wireframe: true, ..gi }, Some(4)), [15, 0, 0, 0]);
    assert_eq!(masks(PipelineKey { depth_mode: DepthMode::Test, ..gi }, Some(4)), [15, 0, 0, 0]);
}

/// Without a colour target the pass has none, and the fragment stage runs only when asked to (clipping casters).
#[test]
fn depth_only_passes() {
    let shadow = key(None, Some(TextureFormat::Depth32Float));
    let s = rhi(&shadow, Some(1));
    assert!(s.targets.is_empty() && !s.fragment);
    assert_eq!(s.depth.unwrap().format, Format::Depth32Float);
    let gbuffer = PipelineKey { gbuffer: Some(TextureFormat::Rgba16Float), gbuffer_gi: true, ..shadow };
    assert!(rhi(&gbuffer, Some(4)).targets.is_empty());
    let cutout = PipelineKey { depth_only_fragment: true, ..shadow };
    assert!(rhi(&cutout, Some(1)).fragment);
    assert!(!rhi(&cutout, None).fragment, "no fragment stage to run");
    assert!(rhi(&main_key(), Some(1)).fragment);
    assert!(!rhi(&main_key(), None).fragment);
}

#[test]
fn formats_the_backends_lack_are_errors() {
    let k = key(Some(TextureFormat::Rgba32Float), None);
    let e = RenderStates::new(&k, Some(1), DownlevelFlags::empty()).to_rhi().unwrap_err();
    assert!(e.contains("Rgba32Float"), "{e}");
    let k = key(Some(TextureFormat::Bgra8UnormSrgb), Some(TextureFormat::Depth32Float));
    let s = rhi(&k, Some(1));
    assert_eq!((s.targets[0].format, s.depth.unwrap().format), (Format::Bgra8UnormSrgb, Format::Depth32Float));
}

#[test]
fn vertex_layouts_of_each_kind() {
    let a = |location, format, offset| VertexAttribute { location, format, offset };
    let mesh = VertexKind::MeshInstanced.rhi_buffers().unwrap();
    assert_eq!((mesh.len(), mesh[0].stride, mesh[0].instance), (2, 32, false));
    assert_eq!(
        mesh[0].attributes,
        [a(0, VertexFormat::Float32x3, 0), a(1, VertexFormat::Float32x3, 12), a(2, VertexFormat::Float32x2, 24)]
    );
    assert_eq!((mesh[1].stride, mesh[1].instance, mesh[1].attributes.len()), (112, true, 7));
    assert_eq!(mesh[1].attributes[6], a(9, VertexFormat::Float32x4, 96));
    let skinned = VertexKind::Skinned.rhi_buffers().unwrap();
    assert_eq!(skinned[1].attributes, [a(3, VertexFormat::Uint8x4, 0), a(4, VertexFormat::Float32x4, 4)]);
    let ui = VertexKind::Ui.rhi_buffers().unwrap();
    assert_eq!((ui[0].stride, ui[0].attributes[4]), (52, a(4, VertexFormat::Uint32, 48)));
    let particles = VertexKind::ParticleInstance.rhi_buffers().unwrap();
    assert!(particles[0].instance);
    assert!(VertexKind::None.rhi_buffers().unwrap().is_empty());
    for kind in
        [VertexKind::Mesh, VertexKind::MeshLightmapped, VertexKind::Line, VertexKind::Particle, VertexKind::Sprite]
    {
        let wgpu: Vec<_> = kind.buffers().iter().map(|b| (b.array_stride as u32, b.attributes.len())).collect();
        let ours: Vec<_> = kind.rhi_buffers().unwrap().iter().map(|b| (b.stride, b.attributes.len())).collect();
        assert_eq!(wgpu, ours, "{kind:?}");
    }
}
