// The depth pyramid of a view: the farthest depth under each texel, level by level. The levels are powers of two in size,
// so level 0 gathers from up to 3 x 3 pixels of the depth buffer, and a texel of any other level covers exactly 2 x 2
// texels of the one below it.

@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var below: texture_2d<f32>;
@group(0) @binding(2) var level: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8)
fn from_depth(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(level);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let source = textureDimensions(depth);
    let from_px = id.xy * source / size;
    let to_px = ((id.xy + 1u) * source + size - 1u) / size;
    var far = 0.0;
    for (var y = from_px.y; y < to_px.y; y++) {
        for (var x = from_px.x; x < to_px.x; x++) {
            far = max(far, textureLoad(depth, vec2<u32>(x, y), 0));
        }
    }
    textureStore(level, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}

@compute @workgroup_size(8, 8)
fn downsample(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(level);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let last = textureDimensions(below) - 1u;
    let a = min(id.xy * 2u, last);
    let b = min(id.xy * 2u + 1u, last);
    let far = max(
        max(textureLoad(below, a, 0).r, textureLoad(below, vec2<u32>(b.x, a.y), 0).r),
        max(textureLoad(below, vec2<u32>(a.x, b.y), 0).r, textureLoad(below, b, 0).r),
    );
    textureStore(level, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}
