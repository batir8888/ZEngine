//! What pipeline keys ask of the fixed-function stages (`program::RenderStates`): blending, depth, stencil, bias,
//! culling, g-buffer targets and vertex layouts.

use zengine_render::program::{Blend, DepthMode, PipelineKey, RenderStates, StencilKey, VertexKind};
use zengine_render::rhi::{
    BlendComponent, BlendFactor as F, BlendOp, Compare, Cull, Format, StencilOp, Topology, VertexAttribute,
    VertexFormat,
};

fn key(color: Option<Format>, depth: Option<Format>) -> PipelineKey {
    PipelineKey {
        program: 0,
        vertex: VertexKind::Mesh,
        color,
        depth,
        blend: Blend::Opaque,
        depth_mode: if depth.is_some() { DepthMode::TestWrite } else { DepthMode::Off },
        cull: Cull::Back,
        wireframe: false,
        topology: Topology::TriangleList,
        depth_bias: 0,
        slope_bias_milli: 0,
        gbuffer: None,
        gbuffer_gi: false,
        deferred_gbuffer: false,
        color_mask: 15,
        depth_only_fragment: false,
        stencil: None,
        msaa4: false,
        alpha_to_coverage: false,
        reversed_z: false,
    }
}

fn main_key() -> PipelineKey {
    key(Some(Format::Rgba16Float), Some(Format::Depth24Stencil8))
}

fn rhi(key: &PipelineKey, outputs: Option<u32>) -> RenderStates {
    RenderStates::new(key, outputs, false)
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
    assert_eq!(depth(DepthMode::Compare(Compare::Greater, true)), (true, Compare::Greater));
    assert_eq!(depth(DepthMode::Compare(Compare::Equal, false)), (false, Compare::Equal));
    assert_eq!(rhi(&key(Some(Format::Rgba8Unorm), None), Some(1)).depth, None);

    // Bias: a shadow caster's is clamped where the device can, an overlay's negative one is not.
    let biased = |bias, no_clamp| {
        let k = PipelineKey { depth_bias: bias, slope_bias_milli: 1500, ..main_key() };
        let d = RenderStates::new(&k, Some(1), no_clamp).depth.unwrap();
        (d.bias, d.slope_bias, d.bias_clamp)
    };
    assert_eq!(biased(2, false), (2, 1.5, 0.01));
    assert_eq!(biased(-2, false), (-2, 1.5, 0.0));
    assert_eq!(biased(2, true), (2, 1.5, 0.0));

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
    assert_eq!(r(PipelineKey { cull: Cull::None, ..main_key() }), (Topology::TriangleList, Cull::None, false));
    assert_eq!(r(PipelineKey { cull: Cull::Front, ..main_key() }), (Topology::TriangleList, Cull::Front, false));
    assert_eq!(r(PipelineKey { wireframe: true, ..main_key() }), (Topology::TriangleList, Cull::Back, true));
    let lines = PipelineKey { topology: Topology::LineList, ..main_key() };
    assert_eq!(r(lines).0, Topology::LineList);
}

#[test]
fn alpha_to_coverage_state() {
    let a2c = PipelineKey { alpha_to_coverage: true, ..main_key() };
    assert!(rhi(&a2c, Some(1)).alpha_to_coverage);
    assert!(!rhi(&main_key(), Some(1)).alpha_to_coverage);
    // Disabled without a color target or fragment stage (e.g. shadow depth pass).
    let shadow = PipelineKey { alpha_to_coverage: true, ..key(None, Some(Format::Depth32Float)) };
    assert!(!rhi(&shadow, None).alpha_to_coverage);
    assert!(!rhi(&shadow, Some(1)).alpha_to_coverage);
}

/// G-buffer targets are written only by opaque, filled, depth-writing draws of programs that output them.
#[test]
fn gbuffer_targets_by_outputs() {
    let masks = |k: PipelineKey, outputs| {
        let s = rhi(&k, outputs);
        assert!(s.targets.iter().skip(1).all(|t| t.format == Format::Rgba16Float && t.blend.is_none()));
        s.targets.iter().map(|t| t.write_mask).collect::<Vec<_>>()
    };
    let g = PipelineKey { gbuffer: Some(Format::Rgba16Float), ..main_key() };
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
    let shadow = key(None, Some(Format::Depth32Float));
    let s = rhi(&shadow, Some(1));
    assert!(s.targets.is_empty() && !s.fragment);
    assert_eq!(s.depth.unwrap().format, Format::Depth32Float);
    let gbuffer = PipelineKey { gbuffer: Some(Format::Rgba16Float), gbuffer_gi: true, ..shadow };
    assert!(rhi(&gbuffer, Some(4)).targets.is_empty());
    let cutout = PipelineKey { depth_only_fragment: true, ..shadow };
    assert!(rhi(&cutout, Some(1)).fragment);
    assert!(!rhi(&cutout, None).fragment, "no fragment stage to run");
    assert!(rhi(&main_key(), Some(1)).fragment);
    assert!(!rhi(&main_key(), None).fragment);
}

#[test]
fn vertex_layouts_of_each_kind() {
    let a = |location, format, offset| VertexAttribute { location, format, offset };
    let mesh = VertexKind::MeshInstanced.buffers();
    assert_eq!((mesh.len(), mesh[0].stride, mesh[0].instance), (2, 48, false));
    assert_eq!(
        mesh[0].attributes,
        [
            a(0, VertexFormat::Float32x3, 0),
            a(1, VertexFormat::Float32x3, 12),
            a(2, VertexFormat::Float32x2, 24),
            a(10, VertexFormat::Float32x4, 32),
        ]
    );
    assert_eq!((mesh[1].stride, mesh[1].instance, mesh[1].attributes.len()), (112, true, 7));
    assert_eq!(mesh[1].attributes[6], a(9, VertexFormat::Float32x4, 96));
    let skinned = VertexKind::Skinned.buffers();
    assert_eq!(skinned[1].stride, 28);
    assert_eq!(
        skinned[1].attributes,
        [a(3, VertexFormat::Uint8x4, 0), a(4, VertexFormat::Float32x4, 4), a(5, VertexFormat::Float32x2, 20)]
    );
    let ui = VertexKind::Ui.buffers();
    assert_eq!((ui[0].stride, ui[0].attributes[4]), (52, a(4, VertexFormat::Uint32, 48)));
    let particles = VertexKind::ParticleInstance.buffers();
    assert!(particles[0].instance);
    assert!(VertexKind::None.buffers().is_empty());
    for (kind, stride, attributes) in [
        (VertexKind::Mesh, 48, 4),
        (VertexKind::MeshLightmapped, 48, 4),
        (VertexKind::Line, 28, 2),
        (VertexKind::Particle, 36, 3),
        (VertexKind::Sprite, 52, 4),
    ] {
        let first = &kind.buffers()[0];
        assert_eq!((first.stride, first.attributes.len()), (stride, attributes), "{kind:?}");
    }
}
