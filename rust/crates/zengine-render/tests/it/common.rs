//! What the tests of the engine's own backends share: running a test in a process of its own, the built-in programs
//! and what their stages take and return.

pub use crate::isolated::alone;
#[cfg(windows)]
pub use crate::isolated::{ALONE, alone_with};

/// Prints `SKIP: {reason}` or panics when `ZENGINE_STRICT_TESTS=1` (prevents silent skips in strict checks).
pub fn skip_or_fail(reason: &str) {
    assert!(
        !std::env::var_os("ZENGINE_STRICT_TESTS").is_some_and(|v| v == "1"),
        "SKIP forbidden (ZENGINE_STRICT_TESTS=1): {reason}"
    );
    eprintln!("SKIP: {reason}");
}

/// The built-in programs of `Renderer::new`: vertex and pixel entry points.
pub const BUILTIN_PROGRAMS: [(&str, Option<&str>); 45] = [
    ("VSMesh", Some("PSMesh")),
    ("VSMeshInst", Some("PSMesh")),
    ("VSSkinned", Some("PSMesh")),
    ("VSMesh", Some("PSMeshG")),
    ("VSMeshInst", Some("PSMeshG")),
    ("VSSkinned", Some("PSMeshG")),
    ("VSMeshLM", Some("PSMesh")),
    ("VSMeshLM", Some("PSMeshG")),
    ("VSMesh", Some("PSMeshGI")),
    ("VSMeshInst", Some("PSMeshGI")),
    ("VSSkinned", Some("PSMeshGI")),
    ("VSMeshLM", Some("PSMeshGI")),
    ("VSSkinned", None),
    ("VSMeshInst", None),
    ("VSMeshInst", Some("PSShadowCutout")),
    ("VSSkinned", Some("PSShadowCutout")),
    ("VSSky", Some("PSSky")),
    ("VSLine", Some("PSLine")),
    ("VSParticle", Some("PSParticle")),
    ("VSParticleBillboard", Some("PSParticle")),
    ("VSSprite", Some("PSSprite")),
    ("VSUI", Some("PSUI")),
    ("VSFull", Some("PSBright")),
    ("VSFull", Some("PSBlur")),
    ("VSFull", Some("PSSsao")),
    ("VSFull", Some("PSExposure")),
    ("VSFull", Some("PSComposite")),
    ("VSFull", Some("PSCopy")),
    ("VSFull", Some("PSEncode")),
    ("VSFull", Some("PSDecode")),
    ("VSFull", Some("PSSsr")),
    ("VSFull", Some("PSGiDepth")),
    ("VSFull", Some("PSGiTrace")),
    ("VSFull", Some("PSGiTemporal")),
    ("VSFull", Some("PSGiSpatial")),
    ("VSFull", Some("PSGiResolve")),
    ("VSFull", Some("PSEasu")),
    ("VSFull", Some("PSRcas")),
    ("VSFull", Some("PSFxaa")),
    ("VSFull", Some("PSTaa")),
    ("VSFull", Some("PSSmaaEdges")),
    ("VSFull", Some("PSSmaaWeights")),
    ("VSFull", Some("PSSmaaBlend")),
    ("VSMesh", None),
    ("VSMeshLM", None),
];

/// Located members of an entry point's arguments (inputs) or result (outputs): (location, type).
pub fn located(module: &naga::Module, entry: &str, outputs: bool) -> Vec<(u32, naga::TypeInner)> {
    let ep = module.entry_points.iter().find(|e| e.name == entry).expect("entry point");
    let mut out = Vec::new();
    let mut add = |ty: naga::Handle<naga::Type>, binding: &Option<naga::Binding>| match &module.types[ty].inner {
        naga::TypeInner::Struct { members, .. } => {
            for m in members {
                if let Some(naga::Binding::Location { location, .. }) = m.binding {
                    out.push((location, module.types[m.ty].inner.clone()));
                }
            }
        }
        inner => {
            if let Some(naga::Binding::Location { location, .. }) = binding {
                out.push((*location, inner.clone()));
            }
        }
    };
    if outputs {
        if let Some(r) = &ep.function.result {
            add(r.ty, &r.binding);
        }
    } else {
        for a in &ep.function.arguments {
            add(a.ty, &a.binding);
        }
    }
    out.sort_by_key(|(l, _)| *l);
    out
}

pub fn scalar_of(t: &naga::TypeInner) -> Option<(naga::ScalarKind, u32)> {
    match *t {
        naga::TypeInner::Scalar(s) => Some((s.kind, 1)),
        naga::TypeInner::Vector { size, scalar } => Some((scalar.kind, size as u32)),
        _ => None,
    }
}
