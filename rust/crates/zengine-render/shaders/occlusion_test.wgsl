// Whether a world space box can be seen past the view's depth pyramid. The shaders that include this declare `params`
// with `rows` (the view-projection's rows) and bind the pyramid as `hi_z`.

// Depth buffer values rounded to 32-bit floats differ from the box's by about this much.
const DEPTH_MARGIN: f32 = 2e-6;

fn box_seen(center: vec3<f32>, half: vec3<f32>) -> bool {
    let c = center.x * params.rows[0] + center.y * params.rows[1] + center.z * params.rows[2] + params.rows[3];
    let dx = half.x * params.rows[0];
    let dy = half.y * params.rows[1];
    let dz = half.z * params.rows[2];
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    for (var i = 0u; i < 8u; i++) {
        let p = c
            + (f32(i & 1u) * 2.0 - 1.0) * dx
            + (f32((i >> 1u) & 1u) * 2.0 - 1.0) * dy
            + (f32((i >> 2u) & 1u) * 2.0 - 1.0) * dz;
        // A corner at or behind the camera: the box may be all around it.
        if (p.w <= 1e-5) {
            return true;
        }
        let ndc = p.xyz / p.w;
        lo = min(lo, ndc);
        hi = max(hi, ndc);
    }
    if (hi.x < -1.0 || lo.x > 1.0 || hi.y < -1.0 || lo.y > 1.0 || lo.z > 1.0 || hi.z < 0.0) {
        return false;
    }
    let uv_lo = clamp(vec2<f32>(lo.x, -hi.y) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let uv_hi = clamp(vec2<f32>(hi.x, -lo.y) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    // The level where the box's rectangle is under a texel wide, so at most 2 x 2 texels hold it.
    let size = (uv_hi - uv_lo) * vec2<f32>(textureDimensions(hi_z)) * 1.01;
    let top = i32(textureNumLevels(hi_z)) - 1;
    let level = clamp(i32(ceil(log2(max(max(size.x, size.y), 1.0)))), 0, top);
    let texels = vec2<i32>(textureDimensions(hi_z, level));
    let a = min(vec2<i32>(uv_lo * vec2<f32>(texels)), texels - 1);
    let b = min(vec2<i32>(uv_hi * vec2<f32>(texels)), texels - 1);
    let far = max(
        max(textureLoad(hi_z, a, level).r, textureLoad(hi_z, vec2<i32>(b.x, a.y), level).r),
        max(textureLoad(hi_z, vec2<i32>(a.x, b.y), level).r, textureLoad(hi_z, b, level).r),
    );
    return lo.z <= far + DEPTH_MARGIN;
}
