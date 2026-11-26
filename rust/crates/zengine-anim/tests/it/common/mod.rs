//! The procedurally generated skinned glTF of tests/smoke_model.cpp, shared by the model tests.

use serde_json::json;
use zengine_core::Json;

pub fn base64(d: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in d.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(v >> 18) as usize & 63] as char);
        out.push(T[(v >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(v >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[v as usize & 63] as char } else { '=' });
    }
    out
}

/// A vertical strip (0..2 in y) skinned to two bones with an elbow at y = 1, and a clip "Bend" that turns the
/// upper bone by 90 degrees about Z over one second.
pub fn build_gltf() -> String {
    let mut buf: Vec<u8> = Vec::new();
    let mut views: Vec<(usize, usize)> = Vec::new();
    fn put_f(buf: &mut Vec<u8>, f: f32) {
        buf.extend(f.to_le_bytes());
    }
    let begin_view = |buf: &mut Vec<u8>| {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        buf.len()
    };

    // 0: positions (vertical strip, 4 vertices)
    let o = begin_view(&mut buf);
    for p in [[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [-0.5, 2.0, 0.0], [0.5, 2.0, 0.0]] {
        p.iter().for_each(|&c| put_f(&mut buf, c));
    }
    views.push((o, buf.len() - o));
    // 1: normals
    let o = begin_view(&mut buf);
    for _ in 0..4 {
        [0.0, 0.0, -1.0].iter().for_each(|&c| put_f(&mut buf, c));
    }
    views.push((o, buf.len() - o));
    // 2: indices (uint16)
    let o = begin_view(&mut buf);
    for i in [0u16, 1, 2, 2, 1, 3] {
        buf.extend(i.to_le_bytes());
    }
    views.push((o, buf.len() - o));
    // 3: joints (ubyte x4)
    let o = begin_view(&mut buf);
    buf.extend([0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    views.push((o, buf.len() - o));
    // 4: weights
    let o = begin_view(&mut buf);
    for _ in 0..4 {
        [1.0, 0.0, 0.0, 0.0].iter().for_each(|&c| put_f(&mut buf, c));
    }
    views.push((o, buf.len() - o));
    // 5: inverse bind matrices (column-major): identity, translate(0,-1,0)
    let o = begin_view(&mut buf);
    let ibm = [
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0],
    ];
    ibm.iter().flatten().for_each(|&f| put_f(&mut buf, f));
    views.push((o, buf.len() - o));
    // 6: animation times, 7: animation rotations
    let o = begin_view(&mut buf);
    put_f(&mut buf, 0.0);
    put_f(&mut buf, 1.0);
    views.push((o, buf.len() - o));
    let o = begin_view(&mut buf);
    let s = std::f32::consts::FRAC_1_SQRT_2;
    [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, s, s].iter().for_each(|&f| put_f(&mut buf, f));
    views.push((o, buf.len() - o));

    let acc = |view: usize, comp: u32, count: usize, ty: &str| json!({"bufferView": view, "componentType": comp, "count": count, "type": ty});
    let bv: Vec<Json> =
        views.iter().map(|&(off, len)| json!({"buffer": 0, "byteOffset": off, "byteLength": len})).collect();
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": buf.len(), "uri": format!("data:application/octet-stream;base64,{}", base64(&buf))}],
        "bufferViews": bv,
        "accessors": [acc(0, 5126, 4, "VEC3"), acc(1, 5126, 4, "VEC3"), acc(2, 5123, 6, "SCALAR"),
                      acc(3, 5121, 4, "VEC4"), acc(4, 5126, 4, "VEC4"), acc(5, 5126, 2, "MAT4"),
                      acc(6, 5126, 2, "SCALAR"), acc(7, 5126, 2, "VEC4")],
        "materials": [{"name": "Red", "pbrMetallicRoughness": {"baseColorFactor": [1, 0.1, 0.1, 1]}, "doubleSided": true}],
        "meshes": [{"name": "Strip", "primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 3, "WEIGHTS_0": 4}, "indices": 2, "material": 0}]}],
        "skins": [{"joints": [1, 2], "inverseBindMatrices": 5}],
        "nodes": [
            {"name": "Armature", "children": [1, 3]},
            {"name": "Bone0", "children": [2]},
            {"name": "Bone1", "translation": [0, 1, 0]},
            {"name": "Body", "mesh": 0, "skin": 0},
        ],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
        "animations": [{
            "name": "Bend",
            "samplers": [{"input": 6, "output": 7, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": 2, "path": "rotation"}}],
        }],
    });
    j.to_string()
}
