cbuffer MaterialCB : register(b2) {
    float4 matColor;
    float4 emission;
    float4 misc;            // x: specular, y: shininess, z: unlit, w: has texture
    float4 tiling;          // xy, zw: of the detail maps
    float4 misc2;           // x: blend mode (0 opaque, 1 cutout, 2 transparent), y: alpha cutoff, z: maps on uv1 (MapUv), w: has detail mask
    float4 misc3;           // x: has normal map, y: normal scale, z: has detail normal map, w: its scale
    float4 misc4;           // x: metallic, y: roughness, z: occlusion strength
    float4 misc5;           // x: has metallic/roughness map, y: has occlusion map, z: has emission map, w: has detail albedo
    float4 artRamp;         // response, bands, softness, contour width
    float4 artInk;          // linear ink, wrap
    float4 artLobe;         // intensity, anisotropy, angle, flow uses UV1
    float4 artSheen;        // specular colour, shift
};
Texture2D emissionTex : register(t19);   // colour (sRGB), multiplies the emission colour
Texture2D detailAlbedoTex : register(t8);   // raw: twice its value multiplies the albedo (0.5 grey neutral)
Texture2D detailNormalTex : register(t9);   // tangent space, over the normal map
Texture2D detailMaskTex : register(t10);    // mask (r * a) modulating detail albedo and normal
#ifdef ZENGINE_BINDLESS
struct ZEngineBindlessMaterial {
    float4 matColor;
    float4 emission;
    float4 misc;
    float4 tiling;
    float4 misc2;
    float4 misc3;
    float4 misc4;
    float4 misc5;
    float4 artRamp;
    float4 artInk;
    float4 artLobe;
    float4 artSheen;
    uint4 tex0;   // x: albedo, y: normal, z: metalRough, w: occlusion
    uint4 tex1;   // x: emission, y: detailAlbedo, z: detailNormal, w: detailMask
};
StructuredBuffer<ZEngineBindlessMaterial> zengineMaterials : register(t34);
#ifdef __spirv__
[[vk::binding(0, 4)]] Texture2D zengineBindlessTex[];
float4 ZEngineSampleBindless(uint idx, float2 uv, float bias) {
    return zengineBindlessTex[NonUniformResourceIndex(idx)].SampleBias(samLinear, uv, bias);
}
float3 ZEngineSampleBindlessProbe(uint idx, float2 uv) {
    return zengineBindlessTex[NonUniformResourceIndex(idx)].Sample(samProbe, uv).rgb;
}
void ZEngineBindlessDims(uint idx, out uint w, out uint h, out uint levels) {
    zengineBindlessTex[NonUniformResourceIndex(idx)].GetDimensions(0, w, h, levels);
}
#else
float4 ZEngineSampleBindless(uint idx, float2 uv, float bias) {
    Texture2D tex = ResourceDescriptorHeap[NonUniformResourceIndex(idx)];
    return tex.SampleBias(samLinear, uv, bias);
}
float3 ZEngineSampleBindlessProbe(uint idx, float2 uv) {
    Texture2D tex = ResourceDescriptorHeap[NonUniformResourceIndex(idx)];
    return tex.Sample(samProbe, uv).rgb;
}
void ZEngineBindlessDims(uint idx, out uint w, out uint h, out uint levels) {
    Texture2D tex = ResourceDescriptorHeap[NonUniformResourceIndex(idx)];
    tex.GetDimensions(0, w, h, levels);
}
#endif
#endif
struct VSIn { float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; float4 tan : TANGENT0; };
struct VSOut {
    float4 pos : SV_POSITION;
    float3 wpos : TEXCOORD0;
    float3 nrm : TEXCOORD1;
    float2 uv : TEXCOORD2;
    float4 uv2 : TEXCOORD3;   // XY atlas, ZW independent material UV1 (UV0 when missing)
#ifdef ZENGINE_BINDLESS
    nointerpolation uint matId : TEXCOORD4;
    nointerpolation uint lmTex : TEXCOORD5;
#endif
    float4 instTint : TEXCOORD6;
    float4 wtan : TEXCOORD7;
};

float4 TransformTangent(float4 tan, float3x3 m) {
    float flip = determinant(m) < 0.0 ? -1.0 : 1.0;
    return float4(mul(tan.xyz, m), tan.w * flip);
}

VSOut VSMesh(VSIn i) {
    VSOut o;
    float4 wp = mul(float4(i.pos, 1.0), world);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, (float3x3)worldInvT);
    o.uv = i.uv;
    o.uv2 = i.uv.xyxy;
#ifdef ZENGINE_BINDLESS
    o.matId = 0u;
    o.lmTex = 0xffffffffu;
#endif
    o.instTint = float4(1.0, 1.0, 1.0, 1.0);
    o.wtan = TransformTangent(i.tan, (float3x3)world);
    return o;
}

// Lightmapped static objects: the lightmap UVs come as a second stream.
struct VSInLM {
    float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; float4 uv2 : TEXCOORD1; float4 tan : TANGENT0;
};
VSOut VSMeshLM(VSInLM i) {
    VSOut o;
    float4 wp = mul(float4(i.pos, 1.0), world);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, (float3x3)worldInvT);
    o.uv = i.uv;
    o.uv2 = float4(i.uv2.xy * lightmapST.xy + lightmapST.zw, i.uv2.zw);
#ifdef ZENGINE_BINDLESS
    o.matId = 0u;
    o.lmTex = 0xffffffffu;
#endif
    o.instTint = float4(1.0, 1.0, 1.0, 1.0);
    o.wtan = TransformTangent(i.tan, (float3x3)world);
    return o;
}

// GPU instancing: the object matrices come from a per-instance vertex stream (rows of world, rows of worldInvT).
// n1.w and n2.w carry the packed RGBA8 per-instance tint as exact integers (RG and BA in [0, 65535]).
struct VSInInst {
    float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0;
    float4 w0 : INSTWORLD0; float4 w1 : INSTWORLD1; float4 w2 : INSTWORLD2; float4 w3 : INSTWORLD3;
    float4 n0 : INSTNORMAL0; float4 n1 : INSTNORMAL1; float4 n2 : INSTNORMAL2;
    float4 tan : TANGENT0;
};
// Match zengine-model's hemi_octahedral_dir and rasterize_ortho_dir in object space.
// Using the camera in local space keeps rotated and non-uniformly scaled instances independent.
void FaceOctahedralAtlas(inout VSInInst i, float4x4 w, float3x3 n) {
    float3 pivot = lightmapST.xyz;
    uint dims = (uint)lightmapST.w;
    float2 grid = float2(dims & 255u, dims >> 8u);
    float3 toEye = mul(n, cameraPos.xyz - mul(float4(pivot, 1.0), w).xyz);
    float3 dir = dot(toEye, toEye) > 1e-12 ? normalize(toEye) : float3(0, 0, 1);
    float2 p = dir.xz / max(abs(dir.x) + max(dir.y, 0.0) + abs(dir.z), 1e-6);
    float2 oct = saturate(float2(p.x + p.y, p.x - p.y) * 0.5 + 0.5);
    float2 cell = min(floor(oct * grid), grid - 1.0);
    // The static fallback is +Z. Preserve the half-texel inset of the baked UVs.
    i.uv += (cell - float2(grid.x - 1.0, 0.0)) / grid;
    // The baker changes its up reference near the pole, using the *cell centre* direction.
    float2 q = (cell + 0.5) * 2.0 / grid - 1.0;
    float2 xz = float2(q.x + q.y, q.x - q.y) * 0.5;
    float y = 1.0 - abs(xz.x) - abs(xz.y);
    bool top = y > 0.95 * sqrt(dot(xz, xz) + y * y) || abs(dir.y) > 0.99999;
    float3 upRef = top ? float3(0, 0, 1) : float3(0, 1, 0);
    float3 right = normalize(cross(upRef, dir));
    float3 up = cross(dir, right);
    float2 corner = i.pos.xy - pivot.xy;
    i.pos = pivot + right * corner.x + up * corner.y;
    i.nrm = dir;
    i.tan.xyz = right;
}
VSOut VSMeshInst(VSInInst i) {
    VSOut o;
    float4x4 w = float4x4(i.w0, i.w1, i.w2, i.w3);
    float3x3 n = float3x3(i.n0.xyz, i.n1.xyz, i.n2.xyz);
    if (lodFade.w < 0.0) FaceOctahedralAtlas(i, w, n);
    float4 wp = mul(float4(i.pos, 1.0), w);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, n);
    o.uv = i.uv;
    o.uv2 = i.uv.xyxy;
#ifdef ZENGINE_BINDLESS
    o.matId = asuint(i.n0.w);
    o.lmTex = 0xffffffffu;
#endif
    uint rg = (uint)(i.n1.w + 0.5);
    uint ba = (uint)(i.n2.w + 0.5);
    o.instTint = float4(
        (float)((rg >> 8u) & 255u),
        (float)(rg & 255u),
        (float)((ba >> 8u) & 255u),
        (float)(ba & 255u)
    ) * (1.0 / 255.0);
    o.wtan = TransformTangent(i.tan, (float3x3)w);
    return o;
}

// Instanced lightmapped meshes: per-vertex uv2 stream + per-instance transform, lightmap ST (and bindless ids).
struct VSInLMInst {
    float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0;
    float4 uv2 : TEXCOORD1;
    float4 w0 : INSTWORLD0; float4 w1 : INSTWORLD1; float4 w2 : INSTWORLD2; float4 w3 : INSTWORLD3;
    float4 n0 : INSTNORMAL0; float4 n1 : INSTNORMAL1; float4 n2 : INSTNORMAL2;
    float4 lmSt : INSTLMST0;
    float4 tan : TANGENT0;
};
VSOut VSMeshLMInst(VSInLMInst i) {
    VSOut o;
    float4x4 w = float4x4(i.w0, i.w1, i.w2, i.w3);
    float3x3 n = float3x3(i.n0.xyz, i.n1.xyz, i.n2.xyz);
    float4 wp = mul(float4(i.pos, 1.0), w);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, n);
    o.uv = i.uv;
    o.uv2 = float4(i.uv2.xy * i.lmSt.xy + i.lmSt.zw, i.uv2.zw);
#ifdef ZENGINE_BINDLESS
    o.matId = asuint(i.n0.w);
    o.lmTex = asuint(i.n1.w);
#endif
    o.instTint = float4(1.0, 1.0, 1.0, 1.0);
    o.wtan = TransformTangent(i.tan, (float3x3)w);
    return o;
}

struct VSInSkin {
    float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0;
    uint4 joints : BLENDINDICES; float4 weights : BLENDWEIGHT; float2 uv1 : TEXCOORD1;
    float4 tan : TANGENT0;
};
VSOut VSSkinned(VSInSkin i) {
    float4x4 m = bones[i.joints.x] * i.weights.x + bones[i.joints.y] * i.weights.y +
                 bones[i.joints.z] * i.weights.z + bones[i.joints.w] * i.weights.w;
    VSOut o;
    float4 wp = mul(float4(i.pos, 1.0), m);
    o.wpos = wp.xyz;
    o.pos = mul(wp, viewProj);
    o.nrm = mul(i.nrm, (float3x3)m);
    o.uv = i.uv;
    o.uv2 = i.uv1.xyxy;
#ifdef ZENGINE_BINDLESS
    o.matId = 0u;
    o.lmTex = 0xffffffffu;
#endif
    o.instTint = float4(1.0, 1.0, 1.0, 1.0);
    o.wtan = TransformTangent(i.tan, (float3x3)m);
    return o;
}

// The g-buffer's normals (ZEngineEncodeNormal of the library encodes them).
float2 EncodeNormal(float3 n) { return ZEngineEncodeNormal(n); }
float3 DecodeNormal(float2 f) {
    f = f * 2.0 - 1.0;
    float3 n = float3(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    float t = saturate(-n.z);
    n.xy += select(n.xy >= 0.0, -t, t);
    return normalize(n);
}

// The texture coordinates of a map (misc2.z bit: 1 albedo, 2 normal, 4 metallic/roughness, 8 occlusion, 16 emission,
// 32 the detail maps): the second set when the material asks for it, independent of atlas UVs.
float2 MapUvWith(VSOut i, uint bit, float mapUvBits, float4 matTiling) {
    uint maps = (uint)(mapUvBits + 0.5);
    float2 uv = (maps & bit) != 0u ? i.uv2.zw : i.uv;
    return uv * (bit == 32u ? matTiling.zw : matTiling.xy);
}

float2 MapUv(VSOut i, uint bit) {
    return MapUvWith(i, bit, misc2.z, tiling);
}

// Reconstruct the grain along a chart's U (or a user-rotated axis) from
// deformed positions. Separate pattern coordinates survive UV0 repacking.
float3 ZEngineGrain(float3 p, float3 N, float2 uv, float angle) {
    float2 du = ddx(uv), dv = ddy(uv);
    float det = du.x * dv.y - du.y * dv.x;
    float2 along = float2(cos(angle), sin(angle));
    float2 across = float2(-along.y, along.x);
    float3 dx = ddx(p), dy = ddy(p);
    float signUV = det < 0.0 ? -1.0 : 1.0;
    float3 T = (dx * dot(dv, across) - dy * dot(du, across)) * signUV;
    float3 B = (dy * dot(du, along) - dx * dot(dv, along)) * signUV;
    T -= N * dot(N, T);
    if (dot(T, T) < 1e-24)
        return normalize(cross(N, abs(N.y) < 0.95 ? float3(0, 1, 0) : float3(1, 0, 0)));
    // Share the chart's angular shear equally between warp and weft.
    // Otherwise adjacent triangles on a curved chart rotate narrow glints
    // in opposite directions, even across a smooth shading normal.
    float3 U = normalize(T);
    float3 W = cross(B, N);
    W *= rsqrt(max(dot(W, W), 1e-24));
    return normalize(U + (dot(W, U) < 0.0 ? -W : W));
}

void ZEngineArtLight(int index, float3 wpos, float3 N, float3 V, float3 T, float rough, float4 ramp,
                     float4 ink, float4 lobe, float4 sheen, inout float3 diffuse, inout float3 spec) {
    float3 L;
    float3 radiance = ZEngineLightRadiance(index, N, wpos, L);
    float facing = dot(L, N);
    float amount = saturate(facing);
    int kind = (int)ramp.x;
    if (kind == 2) amount = saturate((facing + ink.w) / (1.0 + ink.w));
    float bands = (kind == 1 && ramp.y < 1.5) ? 3.0 : ramp.y;
    if (bands > 1.5) {
        float e = max(ramp.z * 0.5, 0.001);
        float level = amount * (bands - 1.0);
        amount = (floor(level) + smoothstep(0.5 - e, 0.5 + e, frac(level))) / (bands - 1.0);
    }
    float3 tone = amount.xxx;
    if (kind == 2) {
        // Warm terminator and a soft transmitted rim for thin features.
        tone += float3(0.55, 0.135, 0.06) * ink.w *
                (amount * (1.0 - amount) + saturate(-facing) * saturate(-dot(L, V)) * 0.5);
    }
    diffuse += radiance * tone;
    float3 H = L + V;
    H *= rsqrt(max(dot(H, H), 1e-10));
    float nh = saturate(dot(N, H));
    float th = dot(T, H);
    float bh = dot(cross(N, T), H);
    float power = 2.0 / max(0.005, rough * rough);
    float term = pow(max(nh, 1e-6), power);
    if (kind == 4) {
        // Two shifted cylindrical lobes, one narrower and warmer.
        float shift = th + sheen.w * nh;
        float hair = exp2(-power * (shift * shift * 3.5 + 0.24 * bh * bh));
        float secondary = shift - 0.19 * nh;
        hair += 0.34 * exp2(-power * (secondary * secondary * 5.0 + 0.5 * bh * bh));
        term = lerp(term, hair, lobe.y);
    } else if (kind == 5) {
        // Anisotropic ellipse in the local warp/weft frame plus velvet grazing light.
        float stretch = 1.0 + 8.0 * lobe.y;
        term = exp2(-power * (th * th / stretch + bh * bh * stretch));
        float rim = 1.0 - saturate(dot(N, V));
        term += 0.3 * rim * rim * rim;
    } else if (kind == 3) {
        float glint = smoothstep(0.993, 0.999, nh);
        term = glint * 2.0 + pow(max(nh, 1e-6), 48.0) * 0.33;
    } else if (kind == 2) {
        term *= 0.3;
    } else {
        term = smoothstep(0.55, 0.68, term);
    }
    spec += radiance * saturate(facing) * sheen.rgb * (term * lobe.x);
}

float3 ZEngineArt(VSOut i, float3 N, float3 albedo, float rough, float3 ambientLight,
                  float4 ramp, float4 ink, float4 lobe, float4 sheen, out float3 indirect) {
    float3 V = normalize(cameraPos.xyz - i.wpos);
    float3 grain = ZEngineGrain(i.wpos, N, lobe.w > 0.5 ? i.uv2.zw : i.uv, lobe.z);
    float3 diffuse = 0, spec = 0;
    float3 wpos = i.wpos;
    #define ZENGINE_ART_LIGHT(k) ZEngineArtLight(k, wpos, N, V, grain, rough, ramp, ink, lobe, sheen, diffuse, spec)
    ZENGINE_EACH_LIGHT_AT(wpos, ZENGINE_ART_LIGHT)
    #undef ZENGINE_ART_LIGHT
    indirect = albedo * ambientLight;
    float3 color = indirect + albedo * diffuse + spec;
    // The squared view cosine is locally proportional to pixel distance
    // from a curved silhouette. Use geometric normals, ignoring normal maps.
    float nv = dot(normalize(i.nrm), V);
    float dist = nv * nv / max(fwidth(nv * nv), 1e-5);
    float edge = ramp.w > 0.0 ? 1.0 - smoothstep(ramp.w - 0.5, ramp.w + 0.5, dist) : 0.0;
    indirect *= 1.0 - edge;
    return lerp(color, ink.rgb, edge);
}

// The built-in material. `gbuf` (screen-space reflections): xy octahedral normal, z smoothness, w reflectance at
// normal incidence; zero where nothing should reflect (unlit, draw modes). `indirect` (screen-space global
// illumination): rgb the indirect light in the colour, a the share of reflections in it. `diffuse`: rgb what bounced
// light is multiplied by, a this surface's view depth (negative when lightmapped), 0 elsewhere.
float4 ShadeMesh(VSOut i, bool front, out float4 gbuf, out float4 indirect, out float4 diffuse) {
    gbuf = 0;
    indirect = 0;
    diffuse = 0;
    zengineHasScreenPos = true;
    zengineScreenPos = i.pos.xy;
    if (lodFade.x < 0.999) {   // LOD cross-fade: ordered dither, the two levels use complementary patterns
        uint2 q = uint2(i.pos.xy) & 3;
        const float bayer[16] = {0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5};
        float d = (bayer[q.y * 4 + q.x] + 0.5) / 16.0;
        if (lodFade.y > 0.5 ? d < 1.0 - lodFade.x : d >= lodFade.x) discard;
    }
#ifdef ZENGINE_BINDLESS
    ZEngineBindlessMaterial bm = zengineMaterials[i.matId];
    float4 mColor = bm.matColor;
    float4 mEmission = bm.emission;
    float4 mMisc = bm.misc;
    float4 mTiling = bm.tiling;
    float4 mMisc2 = bm.misc2;
    float4 mMisc3 = bm.misc3;
    float4 mMisc4 = bm.misc4;
    float4 mMisc5 = bm.misc5;
    float4 ramp = bm.artRamp, ink = bm.artInk, lobe = bm.artLobe, sheen = bm.artSheen;
    #define ZE_UV(bit) MapUvWith(i, bit, mMisc2.z, mTiling)
    #define ZE_SAMPLE(regTex, idx, uv) ZEngineSampleBindless(idx, uv, debugParams.w)
    #define ZE_DIMS(regTex, idx, w, h, levels) ZEngineBindlessDims(idx, w, h, levels)
#else
    float4 mColor = matColor;
    float4 mEmission = emission;
    float4 mMisc = misc;
    float4 mTiling = tiling;
    float4 mMisc2 = misc2;
    float4 mMisc3 = misc3;
    float4 mMisc4 = misc4;
    float4 mMisc5 = misc5;
    float4 ramp = artRamp, ink = artInk, lobe = artLobe, sheen = artSheen;
    #define ZE_UV(bit) MapUv(i, bit)
    #define ZE_SAMPLE(regTex, idx, uv) regTex.SampleBias(samLinear, uv, debugParams.w)
    #define ZE_DIMS(regTex, idx, w, h, levels) regTex.GetDimensions(0, w, h, levels)
#endif
    float3 N = normalize(i.nrm);
    if (!front) N = -N;
    if (mMisc3.x > 0.5) {
        float2 nuv = ZE_UV(2u);
        float3 tn = ZEngineUnpackNormal(ZE_SAMPLE(normalTex, bm.tex0.y, nuv));
        tn.xy *= mMisc3.y;
        float4 wtan = i.wtan;
        if (!front) wtan.w = -wtan.w;
        N = PerturbNormalWithTangent(N, wtan, tn);
    }
    float detailMask = 1.0;
    if (mMisc2.w > 0.5 && (mMisc3.z > 0.5 || mMisc5.w > 0.5)) {
        detailMask = ZEngineDetailMask(ZE_SAMPLE(detailMaskTex, bm.tex1.w, ZE_UV(1u)));
    }
    if (mMisc3.z > 0.5) {   // the detail normal tilts the surface again, in the frame of its own coordinates
        float2 duv = ZE_UV(32u);
        N = ZEngineApplyDetailNormal(
            N, i.wpos, duv, ZE_SAMPLE(detailNormalTex, bm.tex1.z, duv), mMisc3.w, detailMask
        );
    }
    float4 objTint = tint * i.instTint;
    float3 albedo = mColor.rgb;
    if (any(objTint.rgb != 1.0)) albedo *= ToLinear(objTint.rgb);
    float alpha = mColor.a * objTint.a;
    if (mMisc.w > 0.5) {
        float4 t = ZE_SAMPLE(albedoTex, bm.tex0.x, ZE_UV(1u));
        albedo *= t.rgb;
        alpha *= t.a;
    }
    if (mMisc5.w > 0.5) {
        albedo = ZEngineApplyDetailAlbedo(
            albedo, ZE_SAMPLE(detailAlbedoTex, bm.tex1.y, ZE_UV(32u)).rgb, detailMask
        );
    }
    bool cutout = mMisc2.x > 0.5 && mMisc2.x < 1.5;
    float outAlpha = mMisc2.x > 1.5 ? saturate(alpha) : 1.0;
    if (cutout) {
        // Preserve the artist's threshold at half coverage. The hardware turns the
        // locally linearized edge into a four-sample coverage mask.
        if (debugParams.y > 0.5)
            outAlpha = saturate((alpha - mMisc2.y) / max(fwidth(alpha), 1.0 / 255.0) + 0.5);
        else
            clip(alpha - mMisc2.y);
    }
    float3 em = mEmission.rgb;
    if (mMisc5.z > 0.5) em *= ZE_SAMPLE(emissionTex, bm.tex1.x, ZE_UV(16u)).rgb;
    // Scene view draw modes.
    int dm = (int)(debugParams.x + 0.5);
    if (dm == 3) return float4(albedo + em, outAlpha);                       // unlit: textures and colors only
    if (dm == 5) return float4(ToLinear(N * 0.5 + 0.5), 1.0);                // world normals
    if (dm == 6) {                                                           // UV checker
        float2 c = floor(i.uv * mTiling.xy * 8.0);
        float ch = fmod(abs(c.x + c.y), 2.0);
        float3 base = lerp(float3(0.22, 0.22, 0.25), float3(0.9, 0.9, 0.92), ch);
        return float4(ToLinear(base * float3(0.55 + 0.45 * frac(i.uv.x), 0.55 + 0.45 * frac(i.uv.y), 1.0)), 1.0);
    }
    if (dm == 7) return float4(0.07, 0.035, 0.015, 1.0);                     // overdraw (additive)
    if (dm == 8) {                                                           // mip level of the albedo texture
        float3 tintMip = float3(0.5, 0.5, 0.5);
        if (mMisc.w > 0.5) {
            // CalculateLevelOfDetail has no SPIR-V -> WGSL path (naga): the same estimate from derivatives.
            uint mw, mh, mlevels;
            ZE_DIMS(albedoTex, bm.tex0.x, mw, mh, mlevels);
            float2 texel = i.uv * mTiling.xy * float2(mw, mh);
            float lod = 0.5 * log2(max(max(dot(ddx(texel), ddx(texel)), dot(ddy(texel), ddy(texel))), 1e-8));
            float3 ramp[5] = {float3(1, 0.2, 0.15), float3(1, 0.75, 0.1), float3(0.2, 0.9, 0.25), float3(0.15, 0.8, 0.95), float3(0.2, 0.3, 1)};
            int l0 = (int)clamp(floor(lod), 0, 4), l1 = min(l0 + 1, 4);
            tintMip = lerp(ramp[l0], ramp[l1], saturate(lod - l0));
        }
        return float4(ToLinear(tintMip) * (0.35 + 0.65 * saturate(dot(N, normalize(float3(0.3, 0.8, 0.5))))), 1.0);
    }
    if (dm == 9) return float4(0.02, 0.02, 0.025, 1.0);                      // wireframe overlay lines
    if (dm == 4) { albedo = float3(0.75, 0.75, 0.75); em = 0; }              // lighting only
    if (mMisc.z > 0.5) {
        float3 col = albedo + em;
        if (fogParams.x > 0.5) {
            col = lerp(col, ZEngineFogColorAt(i.wpos), FogFactorAt(i.wpos));
        }
        return float4(col, outAlpha);
    }
    float fog = fogParams.x > 0.5 ? FogFactorAt(i.wpos) : 0.0;
    float3 fogCol = fog > 0.0 ? ZEngineFogColorAt(i.wpos) : 0.0;

    float metallic = mMisc4.x, roughness = mMisc4.y, ao = 1.0;
    if (mMisc5.x > 0.5) {
        float3 mr = ZE_SAMPLE(metalRoughTex, bm.tex0.z, ZE_UV(4u)).rgb;   // glTF layout: G roughness, B metallic
        roughness *= mr.g;
        metallic *= mr.b;
    }
    if (mMisc5.y > 0.5) ao = lerp(1.0, ZE_SAMPLE(occlusionTex, bm.tex0.w, ZE_UV(8u)).r, mMisc4.z);
    if (dm == 4) metallic = 0.0;
    // Lightmapped objects take their ambient light from the lightmap, the others from the probes / the scene.
#ifdef ZENGINE_BINDLESS
    float3 ambientLight = i.lmTex != 0xffffffffu
        ? ZEngineSampleBindlessProbe(i.lmTex, i.uv2.xy)
        : (lodFade.w > 0.5 ? lightmapTex.Sample(samProbe, i.uv2.xy).rgb : ZEngineAmbientAt(N, i.wpos));
#else
    float3 ambientLight = lodFade.w > 0.5 ? lightmapTex.Sample(samProbe, i.uv2.xy).rgb : ZEngineAmbientAt(N, i.wpos);
#endif
    float3 indirectLight;
    float specShare;
    float3 lit;
    if (ramp.x > 0.5) {
        lit = ZEngineArt(i, N, albedo, roughness, ambientLight * ao, ramp, ink, lobe, sheen, indirectLight) + em;
        specShare = 0.0;
    } else {
        lit = ZEnginePBRParts(albedo, saturate(metallic), roughness, ao, mMisc.x, N, i.wpos, ambientLight,
                              indirectLight, specShare) + em;
    }
    float3 F0 = lerp((0.16 * mMisc.x).xxx, albedo, saturate(metallic));
    gbuf = float4(EncodeNormal(N), (1.0 - saturate(roughness)) * (1.0 - fog), dot(F0, 1.0 / 3.0));
    indirect = float4(indirectLight * (1.0 - fog), specShare);
    float viewZ = dot(i.wpos - cameraPos.xyz, cameraFwd.xyz);
    diffuse = float4(albedo * (1.0 - saturate(metallic)) * (1.0 - fog), lodFade.w > 0.5 ? -viewZ : viewZ);
    #undef ZE_UV
    #undef ZE_SAMPLE
    #undef ZE_DIMS
    return float4(lerp(lit, fogCol, fog), outAlpha);
}

// The shadow of a cutout material: light comes through its holes (and LOD cross-fade dither in ZPrepass).
void PSShadowCutout(VSOut i) {
    if (lodFade.x > 0.0 && lodFade.x < 0.999) {
        uint2 q = uint2(i.pos.xy) & 3;
        const float bayer[16] = {0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5};
        float d = (bayer[q.y * 4 + q.x] + 0.5) / 16.0;
        if (lodFade.y > 0.5 ? d < 1.0 - lodFade.x : d >= lodFade.x) discard;
    }
#ifdef ZENGINE_BINDLESS
    ZEngineBindlessMaterial bm = zengineMaterials[i.matId];
    float alpha = bm.matColor.a * tint.a * i.instTint.a;
    if (bm.misc.w > 0.5) alpha *= ZEngineSampleBindless(bm.tex0.x, MapUvWith(i, 1u, bm.misc2.z, bm.tiling), debugParams.w).a;
    clip(alpha - bm.misc2.y);
#else
    float alpha = matColor.a * tint.a * i.instTint.a;
    if (misc.w > 0.5) alpha *= albedoTex.SampleBias(samLinear, MapUv(i, 1u), debugParams.w).a;
    clip(alpha - misc2.y);
#endif
}

float4 PSMesh(VSOut i, bool front : SV_IsFrontFace) : SV_Target {
    float4 gbuf, indirect, diffuse;
    return ShadeMesh(i, front, gbuf, indirect, diffuse);
}

// The same with the g-buffer as a second target (while screen-space reflections / SSAO / contact shadows are on).
struct MeshTargets { float4 color : SV_Target0; float4 gbuf : SV_Target1; };
MeshTargets PSMeshG(VSOut i, bool front : SV_IsFrontFace) {
    MeshTargets o;
    float4 indirect, diffuse;
    o.color = ShadeMesh(i, front, o.gbuf, indirect, diffuse);
    return o;
}

// With the targets of screen-space global illumination as well.
struct MeshGiTargets {
    float4 color : SV_Target0; float4 gbuf : SV_Target1; float4 indirect : SV_Target2; float4 diffuse : SV_Target3;
};
MeshGiTargets PSMeshGI(VSOut i, bool front : SV_IsFrontFace) {
    MeshGiTargets o;
    o.color = ShadeMesh(i, front, o.gbuf, o.indirect, o.diffuse);
    return o;
}

// Early-Z variants for Equal-Z passes after ZPrepass (DepthWrite = Off, so [earlydepthstencil] is safe even with clip).
[earlydepthstencil]
float4 PSMeshEq(VSOut i, bool front : SV_IsFrontFace) : SV_Target {
    float4 gbuf, indirect, diffuse;
    return ShadeMesh(i, front, gbuf, indirect, diffuse);
}

[earlydepthstencil]
MeshTargets PSMeshGEq(VSOut i, bool front : SV_IsFrontFace) {
    MeshTargets o;
    float4 indirect, diffuse;
    o.color = ShadeMesh(i, front, o.gbuf, indirect, diffuse);
    return o;
}

[earlydepthstencil]
MeshGiTargets PSMeshGIEq(VSOut i, bool front : SV_IsFrontFace) {
    MeshGiTargets o;
    o.color = ShadeMesh(i, front, o.gbuf, o.indirect, o.diffuse);
    return o;
}

// Deferred+ G-buffer pass for the built-in Standard material (reusing bindless & non-bindless vertex paths).
ZEngineGBuffer ShadeMeshGBuf(VSOut i, bool front) {
    if (lodFade.x < 0.999) {
        uint2 q = uint2(i.pos.xy) & 3;
        const float bayer[16] = {0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5};
        float d = (bayer[q.y * 4 + q.x] + 0.5) / 16.0;
        if (lodFade.y > 0.5 ? d < 1.0 - lodFade.x : d >= lodFade.x) discard;
    }
#ifdef ZENGINE_BINDLESS
    ZEngineBindlessMaterial bm = zengineMaterials[i.matId];
    float4 mColor = bm.matColor;
    float4 mEmission = bm.emission;
    float4 mMisc = bm.misc;
    float4 mTiling = bm.tiling;
    float4 mMisc2 = bm.misc2;
    float4 mMisc3 = bm.misc3;
    float4 mMisc4 = bm.misc4;
    float4 mMisc5 = bm.misc5;
    #define ZE_UV(bit) MapUvWith(i, bit, mMisc2.z, mTiling)
    #define ZE_SAMPLE(regTex, idx, uv) ZEngineSampleBindless(idx, uv, debugParams.w)
#else
    float4 mColor = matColor;
    float4 mEmission = emission;
    float4 mMisc = misc;
    float4 mTiling = tiling;
    float4 mMisc2 = misc2;
    float4 mMisc3 = misc3;
    float4 mMisc4 = misc4;
    float4 mMisc5 = misc5;
    #define ZE_UV(bit) MapUv(i, bit)
    #define ZE_SAMPLE(regTex, idx, uv) regTex.SampleBias(samLinear, uv, debugParams.w)
#endif
    float3 N = normalize(i.nrm);
    if (!front) N = -N;
    if (mMisc3.x > 0.5) {
        float2 nuv = ZE_UV(2u);
        float3 tn = ZEngineUnpackNormal(ZE_SAMPLE(normalTex, bm.tex0.y, nuv));
        tn.xy *= mMisc3.y;
        float4 wtan = i.wtan;
        if (!front) wtan.w = -wtan.w;
        N = PerturbNormalWithTangent(N, wtan, tn);
    }
    float detailMask = 1.0;
    if (mMisc2.w > 0.5 && (mMisc3.z > 0.5 || mMisc5.w > 0.5)) {
        detailMask = ZEngineDetailMask(ZE_SAMPLE(detailMaskTex, bm.tex1.w, ZE_UV(1u)));
    }
    if (mMisc3.z > 0.5) {
        float2 duv = ZE_UV(32u);
        N = ZEngineApplyDetailNormal(
            N, i.wpos, duv, ZE_SAMPLE(detailNormalTex, bm.tex1.z, duv), mMisc3.w, detailMask
        );
    }
    float4 objTint = tint * i.instTint;
    float3 albedo = mColor.rgb;
    if (any(objTint.rgb != 1.0)) albedo *= ToLinear(objTint.rgb);
    float alpha = mColor.a * objTint.a;
    if (mMisc.w > 0.5) {
        float4 t = ZE_SAMPLE(albedoTex, bm.tex0.x, ZE_UV(1u));
        albedo *= t.rgb;
        alpha *= t.a;
    }
    if (mMisc5.w > 0.5) {
        albedo = ZEngineApplyDetailAlbedo(
            albedo, ZE_SAMPLE(detailAlbedoTex, bm.tex1.y, ZE_UV(32u)).rgb, detailMask
        );
    }
    if (mMisc2.x > 0.5 && mMisc2.x < 1.5) clip(alpha - mMisc2.y);
    float3 em = mEmission.rgb;
    if (mMisc5.z > 0.5) em *= ZE_SAMPLE(emissionTex, bm.tex1.x, ZE_UV(16u)).rgb;
    if (mMisc.z > 0.5) {
        return ZEnginePackGBufferUnlit(albedo + em);
    }
    float metallic = mMisc4.x, roughness = mMisc4.y, ao = 1.0;
    if (mMisc5.x > 0.5) {
        float3 mr = ZE_SAMPLE(metalRoughTex, bm.tex0.z, ZE_UV(4u)).rgb;
        roughness *= mr.g;
        metallic *= mr.b;
    }
    if (mMisc5.y > 0.5) ao = lerp(1.0, ZE_SAMPLE(occlusionTex, bm.tex0.w, ZE_UV(8u)).r, mMisc4.z);
    bool receive = lodFade.z < 0.5;
#ifdef ZENGINE_BINDLESS
    bool isLm = i.lmTex != 0xffffffffu || lodFade.w > 0.5;
    if (isLm) {
        float3 lmAmb = i.lmTex != 0xffffffffu
            ? ZEngineSampleBindlessProbe(i.lmTex, i.uv2.xy)
            : lightmapTex.Sample(samProbe, i.uv2.xy).rgb;
        return ZEnginePackGBufferLightmapped(albedo, ao, N, roughness, saturate(metallic), mMisc.x, lmAmb, receive);
    }
#else
    if (lodFade.w > 0.5) {
        float3 lmAmb = lightmapTex.Sample(samProbe, i.uv2.xy).rgb;
        return ZEnginePackGBufferLightmapped(albedo, ao, N, roughness, saturate(metallic), mMisc.x, lmAmb, receive);
    }
#endif
    #undef ZE_UV
    #undef ZE_SAMPLE
    return ZEnginePackGBufferDefault(albedo, ao, N, roughness, saturate(metallic), mMisc.x, em, receive);
}

ZEngineGBuffer PSMeshGBuf(VSOut i, bool front : SV_IsFrontFace) {
    return ShadeMeshGBuf(i, front);
}

[earlydepthstencil]
ZEngineGBuffer PSMeshGBufEq(VSOut i, bool front : SV_IsFrontFace) {
    return ShadeMeshGBuf(i, front);
}

struct SkyOut { float4 pos : SV_POSITION; float2 ndc : TEXCOORD0; };
SkyOut VSSky(uint id : SV_VertexID) {
    SkyOut o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.ndc = p * 2.0 - 1.0;
    // Reversed-Z: far plane sits at z = 0.0.
    o.pos = float4(o.ndc, 0.0, 1.0);
    return o;
}
float4 PSSky(SkyOut i) : SV_Target {
    float4 w = mul(float4(i.ndc, 0.0, 1.0), invViewProj);
    float3 dir = normalize(w.xyz / w.w - cameraPos.xyz);
    float t = dir.y;
    float3 sky;
    if (skyParams.x > 0.5) {
        float u = atan2(dir.x, dir.z) / 6.2831853 + 0.5;
        float v = acos(clamp(dir.y, -1.0, 1.0)) / 3.1415927;
        // Level 0: derivatives jump where u wraps around.
        sky = skyTex.SampleLevel(samLinear, float2(u, v), 0.0).rgb * skyParams.y;
        if (skyParams.w > 1.5) sky += lightColor[0].rgb * 40.0 * smoothstep(0.99985, 0.99995, dot(dir, lightPos[0].xyz));
    } else {
        float3 c = t > 0 ? lerp(skyHorizon.rgb, skyTop.rgb, pow(saturate(t), 0.55))
                         : lerp(skyHorizon.rgb, skyGround.rgb, pow(saturate(-t), 0.45));
        sky = c * c;
    }
    if (fogParams.x > 2.5) {
        float3 hazeCol = ZEngineFogColorAt(cameraPos.xyz + dir * 1000.0);
        float haze = pow(1.0 - saturate(abs(t)), 5.0) * saturate(fogParams.y * 85.0);
        sky = lerp(sky, hazeCol, haze);
    }
    return float4(sky, 1.0);
}

struct LineIn { float3 pos : POSITION; float4 col : COLOR0; };
struct LineOut { float4 pos : SV_POSITION; float4 col : COLOR0; };
LineOut VSLine(LineIn i) {
    LineOut o;
    o.pos = mul(float4(i.pos, 1.0), viewProj);
    o.col = i.col;
    return o;
}
float4 PSLine(LineOut i) : SV_Target { return float4(ToLinear(i.col.rgb), i.col.a); }

// ---- post processing ----
Texture2D hdrTex : register(t0);
Texture2D bloomTex : register(t1);
cbuffer PostCB : register(b3) {
    float4 p0;   // x exposure, y bloom intensity, z vignette, w tonemap
    float4 p1;   // x saturation, y contrast, z bloom threshold, w bloom enabled
    float4 p2;   // xy texel size of the source, zw blur direction
    float4 p3;   // x depth of field on, y focus distance, z focus range, w max blur
    float4 p4;   // x motion blur intensity (0 = off), y ambient occlusion on, z AO intensity, w AO radius
    float4 p5;   // x chromatic aberration, y grain, z time, w hue shift (degrees)
    float4 p6;   // rgb color filter, w temperature (-1..1)
    float4 p7;   // x tint (-1..1), yzw camera position
    float4 p8;   // xyz camera forward, w screen-space reflections on
    float4 p9;   // xy depth size in pixels, z automatic exposure on
    row_major float4x4 pInvViewProj;
    row_major float4x4 pViewProj;
    row_major float4x4 pPrevViewProj;
    float4 p10;  // screen-space reflections: x intensity, y max distance, z thickness, w steps
    // Screen-space global illumination:
    float4 p11;  // x y depth to view depth (projection's z scale and offset), z orthographic, w frame number
    float4 p12;  // x radius, y thickness, z rays, w steps per ray
    float4 p13;  // x occlusion intensity, y bounce intensity, z bent normals on, w history usable
    float4 p14;  // xy size of its textures, z spatial filter step
    float4 p15;  // lens distortion: x intensity (-1..1), y scale, zw center (0.5, 0.5)
    float4 p16;  // contact shadows: x enabled, y length, z thickness, w strength
    float4 p17;  // primary directional light direction toward light, w = 1 if present
};
Texture2D depthTex : register(t2);
Texture2D aoTex : register(t3);
Texture2D dofTex : register(t4);
float SceneDepth(float2 uv) { return depthTex.Load(int3(clamp(uv, 0.0, 0.9999) * p9.xy, 0)).r; }
float3 WorldFromDepth(float2 uv, float d) {
    float4 w = mul(float4(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, d, 1.0), pInvViewProj);
    return w.xyz / w.w;
}
struct FsOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
FsOut VSFull(uint id : SV_VertexID) {
    FsOut o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.uv = p;
    o.pos = float4(p * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}
// Motion goes from the current pixel to its previous unjittered UV, including deformation.
float2 MotionUV(float4 p) { return p.xy / max(p.w, 0.00001) * float2(0.5,-0.5); }
float4 PSCameraMotion(FsOut i) : SV_Target {
    float4 clip = float4(i.uv * float2(2,-2) + float2(-1,1), SceneDepth(i.uv), 1);
    float4 wp = mul(clip, pInvViewProj);
    return float4(MotionUV(mul(wp,pPrevViewProj)) - MotionUV(mul(wp,pViewProj)),0,1);
}
float PSDisplayDepth(FsOut i) : SV_Depth { return SceneDepth(i.uv + p0.xy); }

struct MotionVertex {float4 pos : SV_POSITION; float4 current : TEXCOORD0; float4 previous : TEXCOORD1;};
MotionVertex ProjectMotion(float4 now,float4 last) {
    MotionVertex o;
    o.pos = mul(now,viewProj);
    o.current = mul(now,pViewProj);
    o.previous = mul(last,pPrevViewProj);
    return o;
}
struct MotionInstance {
    float3 pos : POSITION;
    float4 w0 : INSTWORLD0; float4 w1 : INSTWORLD1; float4 w2 : INSTWORLD2;
    float4 p0 : PREVWORLD0; float4 p1 : PREVWORLD1; float4 p2 : PREVWORLD2;
};
MotionVertex VSMotion(MotionInstance i) {
    float4 p = float4(i.pos,1);
    return ProjectMotion(float4(dot(p,i.w0),dot(p,i.w1),dot(p,i.w2),1),
                         float4(dot(p,i.p0),dot(p,i.p1),dot(p,i.p2),1));
}
struct MotionDeformed {
    float3 pos : POSITION;
    float4 w0 : INSTWORLD0; float4 w1 : INSTWORLD1; float4 w2 : INSTWORLD2;
    float4 p0 : PREVWORLD0; float4 p1 : PREVWORLD1; float4 p2 : PREVWORLD2;
    float3 prevPos : POSITION1;
};
MotionVertex VSDeformedMotion(MotionDeformed i) {
    float4 np = float4(i.pos, 1);
    float4 pp = float4(i.prevPos, 1);
    return ProjectMotion(float4(dot(np,i.w0),dot(np,i.w1),dot(np,i.w2),1),
                         float4(dot(pp,i.p0),dot(pp,i.p1),dot(pp,i.p2),1));
}
cbuffer PreviousSkin : register(b6) { row_major float4x4 oldBones[256]; };
struct MotionSkin { float3 pos : POSITION; uint4 joints : BLENDINDICES; float4 weights : BLENDWEIGHT; float3 prevPos : POSITION1; };
MotionVertex VSSkinMotion(MotionSkin i) {
    float4x4 now = bones[i.joints.x]*i.weights.x + bones[i.joints.y]*i.weights.y +
                   bones[i.joints.z]*i.weights.z + bones[i.joints.w]*i.weights.w;
    float4x4 last = oldBones[i.joints.x]*i.weights.x + oldBones[i.joints.y]*i.weights.y +
                    oldBones[i.joints.z]*i.weights.z + oldBones[i.joints.w]*i.weights.w;
    return ProjectMotion(mul(float4(i.pos,1),now),mul(float4(i.prevPos,1),last));
}
float4 PSMotion(MotionVertex i) : SV_Target {
    return float4(MotionUV(i.previous) - MotionUV(i.current),0,1);
}
struct SpriteMotionIn { float3 pos : POSITION; float3 prevPos : POSITION1; float2 uv : TEXCOORD0; };
struct SpriteMotionOut { float4 pos : SV_POSITION; float4 current : TEXCOORD0; float4 previous : TEXCOORD1; float2 uv : TEXCOORD2; };
SpriteMotionOut VSSpriteMotion(SpriteMotionIn i) {
    SpriteMotionOut o;
    float4 now = float4(i.pos, 1.0);
    float4 last = float4(i.prevPos, 1.0);
    o.pos = mul(now, viewProj);
    o.current = mul(now, pViewProj);
    o.previous = mul(last, pPrevViewProj);
    o.uv = i.uv;
    return o;
}
float4 PSSpriteMotion(SpriteMotionOut i) : SV_Target {
    if (albedoTex.Sample(samLinear, i.uv).a < 0.1) discard;
    return float4(MotionUV(i.previous) - MotionUV(i.current), 0, 1);
}
SamplerState samPostLin : register(s2);
Texture2D exposureTex : register(t6);   // PSComposite & PSBright: the state of PSExposure
float3 EncodeSrgb(float3 c);
float3 DecodeSrgb(float3 c);
float GradientNoise(float2 p);
float3 ApplyOutputDither(float3 linearCol, float2 px, float seed) {
    float3 enc = EncodeSrgb(linearCol);
    if (max(enc.r, max(enc.g, enc.b)) <= 1e-6 || min(enc.r, min(enc.g, enc.b)) >= 0.9999) return linearCol;
    float n1 = GradientNoise(px + seed);
    float n2 = GradientNoise(px + float2(47.0, 17.0) + seed * 1.7);
    float tri = (n1 + n2 - 1.0) * (1.0 / 255.0);
    return DecodeSrgb(saturate(enc + tri));
}
float PostAutoExposure() {
    return p9.z > 0.5 ? clamp(0.22 * exp2(-exposureTex.Load(int3(0, 0, 0)).r), 0.4, 5.0) : 1.0;
}
#ifndef ZENGINE_GLES
TextureCube srcCube : register(t0);
float3 CubeFaceDir(int face, float2 uv) {
    float2 st = float2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    if (face == 0) return normalize(float3( 1.0,  st.y, -st.x));
    if (face == 1) return normalize(float3(-1.0,  st.y,  st.x));
    if (face == 2) return normalize(float3( st.x,  1.0, -st.y));
    if (face == 3) return normalize(float3( st.x, -1.0,  st.y));
    if (face == 4) return normalize(float3( st.x,  st.y,  1.0));
    return normalize(float3(-st.x,  st.y, -1.0));
}
float RadicalInverseVdC(uint bits) {
    bits = (bits << 16u) | (bits >> 16u);
    bits = ((bits & 0x55555555u) << 1u) | ((bits & 0xAAAAAAAAu) >> 1u);
    bits = ((bits & 0x33333333u) << 2u) | ((bits & 0xCCCCCCCCu) >> 2u);
    bits = ((bits & 0x0F0F0F0Fu) << 4u) | ((bits & 0xF0F0F0F0u) >> 4u);
    bits = ((bits & 0x00FF00FFu) << 8u) | ((bits & 0xFF00FF00u) >> 8u);
    return (float)bits * 2.3283064365386963e-10;
}
// Seamless 4-tap cube-face downsample: p0.x face, p0.y src mip, p0.z dst size.
float4 PSCubeDown(FsOut i) : SV_Target {
    int face = (int)(p0.x + 0.5);
    float mip = p0.y;
    float invDst = 0.5 / max(p0.z, 1.0);
    float3 sum = 0.0;
    sum += srcCube.SampleLevel(samPostLin, CubeFaceDir(face, i.uv + float2(-invDst, -invDst)), mip).rgb;
    sum += srcCube.SampleLevel(samPostLin, CubeFaceDir(face, i.uv + float2( invDst, -invDst)), mip).rgb;
    sum += srcCube.SampleLevel(samPostLin, CubeFaceDir(face, i.uv + float2(-invDst,  invDst)), mip).rgb;
    sum += srcCube.SampleLevel(samPostLin, CubeFaceDir(face, i.uv + float2( invDst,  invDst)), mip).rgb;
    return float4(max(sum * 0.25, 0.0), 1.0);
}
// GGX filtered-importance-sampled cubemap prefilter: p0.x face, p0.y roughness, p0.z base size, p0.w max mip.
float4 PSPrefilterCube(FsOut i) : SV_Target {
    int face = (int)(p0.x + 0.5);
    float roughness = saturate(p0.y);
    float3 N = CubeFaceDir(face, i.uv);
    if (roughness < 0.01) {
        return float4(max(srcCube.SampleLevel(samPostLin, N, 0.0).rgb, 0.0), 1.0);
    }
    float3 up = abs(N.y) < 0.999 ? float3(0.0, 1.0, 0.0) : float3(1.0, 0.0, 0.0);
    float3 tangent = normalize(cross(up, N));
    float3 bitangent = cross(N, tangent);
    float a = roughness * roughness;
    float a2 = max(a * a, 1e-6);
    float baseRes = max(p0.z, 1.0);
    float saTexel = 4.0 * ZENGINE_PI / (6.0 * baseRes * baseRes);
    const uint kSamples = 64u;
    float3 acc = 0.0;
    float totalW = 0.0;
    for (uint s = 0u; s < kSamples; ++s) {
        float2 xi = float2((float)s / (float)kSamples, RadicalInverseVdC(s));
        float phi = 2.0 * ZENGINE_PI * xi.x;
        float cosTheta = sqrt((1.0 - xi.y) / (1.0 + (a2 - 1.0) * xi.y));
        float sinTheta = sqrt(saturate(1.0 - cosTheta * cosTheta));
        float3 H = normalize(tangent * (cos(phi) * sinTheta) + bitangent * (sin(phi) * sinTheta) + N * cosTheta);
        float3 L = normalize(2.0 * dot(N, H) * H - N);
        float ndl = dot(N, L);
        if (ndl > 0.0) {
            float ndh = saturate(dot(N, H));
            float denom = ndh * ndh * (a2 - 1.0) + 1.0;
            float pdf = (a2 / max(ZENGINE_PI * denom * denom, 1e-7)) * 0.25 + 1e-4;
            float saSample = 1.0 / ((float)kSamples * pdf);
            float mip = clamp(0.5 * log2(saSample / max(saTexel, 1e-7)), 0.0, p0.w);
            float3 col = max(srcCube.SampleLevel(samPostLin, L, mip).rgb, 0.0);
            acc += col * ndl;
            totalW += ndl;
        }
    }
    return float4(acc / max(totalW, 1e-4), 1.0);
}
#endif
float3 BloomKarisTap(float2 uv, float totalExp, out float w) {
    // Apply exposure before bloom thresholding, and smoothly compress extreme spikes instead of hard-clamping at 8.0.
    float3 c = max(hdrTex.SampleLevel(samPostLin, saturate(uv), 0).rgb, 0.0) * totalExp;
    float luma = dot(c, float3(0.2126, 0.7152, 0.0722));
    if (luma > 24.0) {
        float ex = luma - 24.0;
        c *= (24.0 + ex / (1.0 + ex / 16.0)) / luma;
        luma = dot(c, float3(0.2126, 0.7152, 0.0722));
    }
    w = 1.0 / (1.0 + luma);
    return c;
}
float4 PSBright(FsOut i) : SV_Target {
    // 5-tap Karis-averaged downsample + soft quadratic knee in post-exposure space.
    float totalExp = p0.x * PostAutoExposure();
    float2 o = p2.xy;
    float w0, w1, w2, w3, w4;
    float3 c0 = BloomKarisTap(i.uv, totalExp, w0);
    float3 c1 = BloomKarisTap(i.uv + float2(-o.x, -o.y), totalExp, w1);
    float3 c2 = BloomKarisTap(i.uv + float2( o.x, -o.y), totalExp, w2);
    float3 c3 = BloomKarisTap(i.uv + float2(-o.x,  o.y), totalExp, w3);
    float3 c4 = BloomKarisTap(i.uv + float2( o.x,  o.y), totalExp, w4);
    float3 c = (c0 * (w0 * 0.5) + (c1 * w1 + c2 * w2 + c3 * w3 + c4 * w4) * 0.125)
             / max(w0 * 0.5 + (w1 + w2 + w3 + w4) * 0.125, 1e-4);
    float l = max(c.r, max(c.g, c.b));
    float threshold = max(p1.z, 0.0);
    float knee = max(threshold * 0.5, 0.1);
    float excess = max(l - threshold, 0.0);
    float contrib = (excess * excess) / max((excess + knee) * l, 1e-4);
    return float4(c * saturate(contrib), 1.0);
}
// Call of Duty 13-tap bloom downsample: p2.xy = 1 / src size.
float4 PSBloomDown(FsOut i) : SV_Target {
    float2 o = p2.xy;
    float3 a = hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-2.0, -2.0), 0).rgb;
    float3 b = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 0.0, -2.0), 0).rgb;
    float3 c = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 2.0, -2.0), 0).rgb;
    float3 d = hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-2.0,  0.0), 0).rgb;
    float3 e = hdrTex.SampleLevel(samPostLin, i.uv, 0).rgb;
    float3 f = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 2.0,  0.0), 0).rgb;
    float3 g = hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-2.0,  2.0), 0).rgb;
    float3 h = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 0.0,  2.0), 0).rgb;
    float3 ii = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 2.0,  2.0), 0).rgb;
    float3 j = hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-1.0, -1.0), 0).rgb;
    float3 k = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 1.0, -1.0), 0).rgb;
    float3 l = hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-1.0,  1.0), 0).rgb;
    float3 m = hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 1.0,  1.0), 0).rgb;
    float3 res = e * 0.125 + (a + c + g + ii) * 0.03125 + (b + d + f + h) * 0.0625 + (j + k + l + m) * 0.125;
    return float4(max(res, 0.0), 1.0);
}
// 9-tap tent bloom upsample blended over current mip (t1), energy-preserving across any mip depth.
float4 PSBloomUp(FsOut i) : SV_Target {
    float2 o = p2.xy * max(p2.z, 0.5);
    float3 t =
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-1.0, -1.0), 0).rgb * 1.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 0.0, -1.0), 0).rgb * 2.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 1.0, -1.0), 0).rgb * 1.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-1.0,  0.0), 0).rgb * 2.0 +
        hdrTex.SampleLevel(samPostLin, i.uv, 0).rgb * 4.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 1.0,  0.0), 0).rgb * 2.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2(-1.0,  1.0), 0).rgb * 1.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 0.0,  1.0), 0).rgb * 2.0 +
        hdrTex.SampleLevel(samPostLin, i.uv + o * float2( 1.0,  1.0), 0).rgb * 1.0;
    float3 base = max(bloomTex.SampleLevel(samPostLin, i.uv, 0).rgb, 0.0);
    return float4(lerp(base, max(t * (1.0 / 16.0), 0.0), 0.65), 1.0);
}
float ViewDepth(float d);
float4 PSBlur(FsOut i) : SV_Target {
    float2 d = p2.zw * p2.xy;
    if (p14.z > 0.5) {
        // Depth-aware (bilateral) blur using view-space depth (half-res linear depth when p14.w > 0.5,
        // else raw depth via ViewDepth), avoiding WorldFromDepth 4x4 multiplies and length() (G-10.2).
        bool linearHalf = p14.w > 0.5;
        float cZ = linearHalf
            ? depthTex.Load(int3(clamp(i.uv, 0.0, 0.9999) * p14.xy, 0)).r
            : ViewDepth(SceneDepth(i.uv));
        float thresh = 0.04 * cZ + 0.05;
        static const float offsets[5] = { 0.0, 1.384615, -1.384615, 3.230769, -3.230769 };
        static const float weights[5] = { 0.227027, 0.316216, 0.316216, 0.070270, 0.070270 };
        float3 sum = hdrTex.SampleLevel(samPostLin, i.uv, 0).rgb * weights[0];
        float total = weights[0];
        [unroll] for (int k = 1; k < 5; ++k) {
            float2 suv = i.uv + d * offsets[k];
            float sZ = linearHalf
                ? depthTex.Load(int3(clamp(suv, 0.0, 0.9999) * p14.xy, 0)).r
                : ViewDepth(SceneDepth(suv));
            float w = weights[k] * saturate(1.0 - abs(sZ - cZ) / thresh);
            sum += hdrTex.SampleLevel(samPostLin, suv, 0).rgb * w;
            total += w;
        }
        return float4(sum / max(total, 1e-5), 1.0);
    }
    float3 c = hdrTex.SampleLevel(samPostLin, i.uv, 0).rgb * 0.227027;
    c += hdrTex.SampleLevel(samPostLin, i.uv + d * 1.384615, 0).rgb * 0.316216;
    c += hdrTex.SampleLevel(samPostLin, i.uv - d * 1.384615, 0).rgb * 0.316216;
    c += hdrTex.SampleLevel(samPostLin, i.uv + d * 3.230769, 0).rgb * 0.070270;
    c += hdrTex.SampleLevel(samPostLin, i.uv - d * 3.230769, 0).rgb * 0.070270;
    return float4(c, 1.0);
}
// Downsamples full-res hardware depth to half-res linear view depth (R32Float) for SSAO & bilateral blur (G-10.2).
float4 PSHalfDepth(FsOut i) : SV_Target {
    float d = SceneDepth(i.uv);
    return float4(d > 1e-5 ? ViewDepth(d) : 0.0, 0.0, 0.0, 1.0);
}
// The target's image so far into the HDR buffer (a camera that keeps the colour of the cameras before it).
float4 PSCopy(FsOut i) : SV_Target { return float4(hdrTex.Sample(samPostLin, i.uv).rgb, 1.0); }
// Alpha-preserving bilinear mip downsample (GPU mipmap generation, backlog G-17.1).
float4 PSMipDown(FsOut i) : SV_Target { return hdrTex.SampleLevel(samPostLin, i.uv, 0); }
float Hash(float2 p) { return frac(sin(dot(p, float2(12.9898, 78.233))) * 43758.5453); }
// A decoded image to a target that does not encode (the sRGB back buffer of OpenGL to the window): the sRGB curve the
// hardware decoded it with, so the pixels come out as they are stored.
float3 EncodeSrgb(float3 c) {
    c = saturate(c);
    return c <= 0.0031308 ? c * 12.92 : 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}
float3 DecodeSrgb(float3 c) {
    c = saturate(c);
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}
float4 PSEncode(FsOut i) : SV_Target { return float4(EncodeSrgb(hdrTex.Sample(samPostLin, i.uv).rgb), 1.0); }
// The reverse: an encoded image to a target that encodes (gamma-space UI back into the sRGB back buffer of OpenGL).
float4 PSDecode(FsOut i) : SV_Target {
    return float4(DecodeSrgb(hdrTex.Sample(samPostLin, i.uv).rgb), 1.0);
}
// SMAA 1x High (Jimenez, Echevarria, Sousa, Gutierrez, "Enhanced Subpixel Morphological Antialiasing", 2012):
// edges of the image, orthogonal + diagonal pattern coverage (computed analytically without LUT textures, plus
// 1-pixel high-contrast texture preservation), and linear-light neighbour blend. Every read is a Load: no derivatives.
// p0.x: the image reads decoded; p2: its size and a texel.
static const int SMAA_STEPS = 32;
static const int SMAA_DIAG_STEPS = 16;
bool SmaaInside(int2 p) { return p.x >= 0 && p.y >= 0 && p.x < int(p2.x) && p.y < int(p2.y); }
float SmaaLuma(int2 p) {
    float3 c = hdrTex.Load(int3(clamp(p, int2(0, 0), int2(p2.xy) - 1), 0)).rgb;
    if (p0.x > 0.5) c = EncodeSrgb(c);
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}
// r: an edge on the pixel's left side, g: on its top side.
float4 PSSmaaEdges(FsOut i) : SV_Target {
    int2 p = int2(i.pos.xy);
    float l = SmaaLuma(p);
    float2 side = float2(SmaaLuma(p + int2(-1, 0)), SmaaLuma(p + int2(0, -1)));
    float2 delta = abs(l - side);
    float2 edges = step(0.1, delta);
    if (edges.x + edges.y == 0.0) return float4(0.0, 0.0, 0.0, 0.0);
    // A much stronger step next to an edge hides it.
    float2 opposite = abs(l - float2(SmaaLuma(p + int2(1, 0)), SmaaLuma(p + int2(0, 1))));
    float2 beyond = abs(side - float2(SmaaLuma(p + int2(-2, 0)), SmaaLuma(p + int2(0, -2))));
    float2 strongest = max(delta, max(opposite, beyond));
    edges *= step(max(strongest.x, strongest.y), 2.0 * delta);
    return float4(edges, 0.0, 0.0);
}
// The edges of pixel p (none outside the image).
float2 SmaaEdge(int2 p) {
    if (!SmaaInside(p)) return float2(0.0, 0.0);
    return hdrTex.Load(int3(p, 0)).rg;
}
// The edges crossing a line where pixel q begins along it: x on the pixel's side of the line, y across it.
float2 SmaaCrossing(int2 q, int2 across, float2 crossMask) {
    return float2(dot(SmaaEdge(q), crossMask), dot(SmaaEdge(q + across), crossMask));
}
// Diagonal staircase search starting from `p` along `dir` = (+-1, +-1): counts steps where consecutive top/left edges
// form a 45-degree diagonal, returning step count and endpoint edge.
int SmaaSearchDiag(int2 p, int2 dir, out float2 endEdge) {
    endEdge = float2(0.0, 0.0);
    int steps = 0;
    int2 q = p;
    [loop] for (int k = 0; k < SMAA_DIAG_STEPS; k++) {
        q += dir;
        float2 e = SmaaEdge(q);
        // A diagonal step continues when both horizontal and vertical edges meet at this corner.
        if (e.x < 0.5 || e.y < 0.5) {
            endEdge = e;
            break;
        }
        steps++;
    }
    return steps;
}
// Diagonal blending weights via precomputed diagonal area LUT (bloomTex rows 132..183, 3x3 blocks of 17x17, G-10.3).
float2 SmaaDiagWeights(int2 p, float2 e) {
    float2 weights = float2(0.0, 0.0);
    bool hasRight = SmaaEdge(p + int2(1, 0)).r > 0.5;
    if (e.r > 0.5 || SmaaEdge(p + int2(0, -1)).r > 0.5) {
        float2 endA, endB;
        int d1 = SmaaSearchDiag(p, int2(-1, -1), endA);
        int d2 = SmaaSearchDiag(p, int2(1, 1), endB);
        if (d1 + d2 >= 1) {
            int h1 = (endA.y > 0.5 && endA.x < 0.5) ? 2 : ((endA.x > 0.5 && endA.y < 0.5) ? 0 : 1);
            int h2 = (endB.x > 0.5 && endB.y < 0.5) ? 2 : ((endB.y > 0.5 && endB.x < 0.5) ? 0 : 1);
            if (h1 == 1 && h2 == 1) { h1 = 2; h2 = 0; }
            return bloomTex.Load(int3(h1 * 17 + d1, 132 + h2 * 17 + d2, 0)).rg * 0.5;
        }
    }
    if (hasRight || SmaaEdge(p + int2(1, -1)).r > 0.5) {
        float2 endA, endB;
        int d1 = SmaaSearchDiag(p, int2(-1, 1), endA);
        int d2 = SmaaSearchDiag(p, int2(1, -1), endB);
        if (d1 + d2 >= 1) {
            int h1 = (endA.x > 0.5 && endA.y < 0.5) ? 2 : ((endA.y > 0.5 && endA.x < 0.5) ? 0 : 1);
            int h2 = (endB.y > 0.5 && endB.x < 0.5) ? 2 : ((endB.x > 0.5 && endB.y < 0.5) ? 0 : 1);
            if (h1 == 1 && h2 == 1) { h1 = 0; h2 = 2; }
            return bloomTex.Load(int3(h1 * 17 + d1, 132 + h2 * 17 + d2, 0)).rg * 0.5;
        }
    }
    return weights;
}
// 2-texel bilinear search with precomputed searchTex (aoTex, 33x99) and areaTex (bloomTex, 132x192) LUTs (G-10.3).
// Samples at (q + 0.5 + 0.25*step + 0.125*across) so the 4 texels have exact superincreasing weights (21, 7, 3, 1)/32.
bool SmaaQuadInside(int2 q, int2 stepDir, int2 across) {
    int2 a = min(min(q, q + stepDir), min(q + across, q + stepDir + across));
    int2 b = max(max(q, q + stepDir), max(q + across, q + stepDir + across));
    return a.x >= 0 && a.y >= 0 && b.x < int(p2.x) && b.y < int(p2.y);
}
void SmaaSearchBack(int2 p, int2 along, int2 across, float2 lineMask, float2 crossMask, out int before, out float2 c1) {
    before = 0;
    c1 = float2(0.0, 0.0);
    int2 stepDir = -along;
    float2 stepUv = float2(stepDir) * (2.0 * p2.zw);
    float2 uv = (float2(p) + 0.5 + float2(stepDir) * 0.25 + float2(across) * 0.125) * p2.zw;
    int2 q = p;
    [loop] for (int k = 0; k < SMAA_STEPS / 2; ++k) {
        if (!SmaaQuadInside(q, stepDir, across)) {
            if (k == 0) {
                c1 = SmaaCrossing(p, across, crossMask);
                if (c1.x + c1.y > 0.0 || dot(SmaaEdge(p - along), lineMask) < 0.5) return;
                before = 1;
                c1 = SmaaCrossing(p - along, across, crossMask);
                if (c1.x + c1.y > 0.0) return;
            }
            [loop] for (int r = before; r < SMAA_STEPS; ++r) {
                if (dot(SmaaEdge(p - along * (before + 1)), lineMask) < 0.5) return;
                before++;
                c1 = SmaaCrossing(p - along * before, across, crossMask);
                if (c1.x + c1.y > 0.0) return;
            }
            return;
        }
        float2 s = hdrTex.SampleLevel(samPostLin, uv, 0).rg;
        float sLine = dot(s, lineMask);
        float sCross = dot(s, crossMask);
        if (sLine > 0.85 && sCross < 0.015) {
            before += (k == 0) ? 1 : 2;
            q += stepDir * 2;
            uv += stepUv;
            continue;
        }
        int idxL = clamp((int)(sLine * 32.0 + 0.5), 0, 32);
        int idxC = clamp((int)(sCross * 32.0 + 0.5), 0, 32);
        int row = (k == 0 ? 33 : 66) + idxC;
        float4 lut = aoTex.Load(int3(idxL, row, 0));
        before += (int)(lut.r * 3.0 + 0.5);
        c1 = lut.gb;
        if (lut.a < 0.5) return;
        q += stepDir * 2;
        uv += stepUv;
    }
    // 16 paired steps covered up to before = 31; check the final 32nd pixel if the line is still open.
    if (before < SMAA_STEPS && dot(SmaaEdge(p - along * (before + 1)), lineMask) >= 0.5) {
        before++;
        c1 = SmaaCrossing(p - along * before, across, crossMask);
    }
}
void SmaaSearchFwd(int2 p, int2 along, int2 across, float2 lineMask, float2 crossMask, out int after, out float2 c2) {
    after = 0;
    c2 = float2(0.0, 0.0);
    int2 q = p + along;
    float2 stepUv = float2(along) * (2.0 * p2.zw);
    float2 uv = (float2(q) + 0.5 + float2(along) * 0.25 + float2(across) * 0.125) * p2.zw;
    [loop] for (int k = 0; k < SMAA_STEPS / 2; ++k) {
        if (!SmaaQuadInside(q, along, across)) {
            [loop] for (int r = after; r < SMAA_STEPS; ++r) {
                c2 = SmaaCrossing(p + along * (after + 1), across, crossMask);
                if (c2.x + c2.y > 0.0 || dot(SmaaEdge(p + along * (after + 1)), lineMask) < 0.5) return;
                after++;
            }
            c2 = SmaaCrossing(p + along * (after + 1), across, crossMask);
            return;
        }
        float2 s = hdrTex.SampleLevel(samPostLin, uv, 0).rg;
        float sLine = dot(s, lineMask);
        float sCross = dot(s, crossMask);
        if (sLine > 0.85 && sCross < 0.015) {
            after += 2;
            q += along * 2;
            uv += stepUv;
            continue;
        }
        int idxL = clamp((int)(sLine * 32.0 + 0.5), 0, 32);
        int idxC = clamp((int)(sCross * 32.0 + 0.5), 0, 32);
        float4 lut = aoTex.Load(int3(idxL, idxC, 0));
        after += (int)(lut.r * 3.0 + 0.5);
        c2 = lut.gb;
        if (lut.a < 0.5) return;
        q += along * 2;
        uv += stepUv;
    }
    c2 = SmaaCrossing(p + along * (after + 1), across, crossMask);
}
// The line through the edge on pixel p's side towards `across`, running `along`; lineMask picks the edge's channel.
// Returns x: how much of p blends with the pixel across, y: how much that pixel blends with p.
float2 SmaaArea(int2 p, int2 along, int2 across, float2 lineMask) {
    float2 crossMask = lineMask.yx;
    int before, after;
    float2 c1, c2;
    SmaaSearchBack(p, along, across, lineMask, crossMask, before, c1);
    SmaaSearchFwd(p, along, across, lineMask, crossMask, after, c2);
    int p1 = (c1.x > 0.5 ? 1 : 0) + (c1.y > 0.5 ? 2 : 0);
    int p2 = (c2.x > 0.5 ? 1 : 0) + (c2.y > 0.5 ? 2 : 0);
    float2 area = bloomTex.Load(int3(p1 * 33 + before, p2 * 33 + after, 0)).rg * 0.5;
    if (area.x + area.y <= 0.0) return area;
    // Corners stay sharp: less blending where a crossing edge goes on past the staircase.
    float2 nearer = step(float2(before, after), float2(after, before));
    float2 rounding = 0.75 * nearer / (nearer.x + nearer.y);
    int2 first = p - along * before;
    int2 last = p + along * (after + 1);
    float2 keep = float2(1.0, 1.0);
    keep.x -= rounding.x * dot(SmaaEdge(first - across), crossMask) +
              rounding.y * dot(SmaaEdge(last - across), crossMask);
    keep.y -= rounding.x * dot(SmaaEdge(first + across * 2), crossMask) +
              rounding.y * dot(SmaaEdge(last + across * 2), crossMask);
    return area * saturate(keep);
}
// True when pixel `p` is part of a 2D high-contrast 1x1 checkerboard/texture grid (both edges active here and on at
// least two orthogonal neighbours), which never occurs on 1D geometric edges or even 1-pixel diagonal lines.
bool SmaaIsChecker(int2 p, float2 e) {
    if (e.r < 0.5 || e.g < 0.5) return false;
    int full = 0;
    float2 n0 = SmaaEdge(p + int2(1, 0));  if (n0.r > 0.5 && n0.g > 0.5) full++;
    float2 n1 = SmaaEdge(p + int2(-1, 0)); if (n1.r > 0.5 && n1.g > 0.5) full++;
    float2 n2 = SmaaEdge(p + int2(0, 1));  if (n2.r > 0.5 && n2.g > 0.5) full++;
    float2 n3 = SmaaEdge(p + int2(0, -1)); if (n3.r > 0.5 && n3.g > 0.5) full++;
    return full >= 2;
}
// rg: across the pixel's top edge (it takes the pixel above, the pixel above takes it); ba: across its left edge.
float4 PSSmaaWeights(FsOut i) : SV_Target {
    int2 p = int2(i.pos.xy);
    float2 e = SmaaEdge(p);
    float4 w = float4(0.0, 0.0, 0.0, 0.0);
    if (SmaaIsChecker(p, e)) return w;
    if (e.g > 0.5) {
        w.rg = SmaaDiagWeights(p, e);
        if (w.r + w.g < 1e-5) {
            w.rg = SmaaArea(p, int2(1, 0), int2(0, -1), float2(0.0, 1.0));
        }
    }
    if (e.r > 0.5) w.ba = SmaaArea(p, int2(0, 1), int2(-1, 0), float2(1.0, 0.0));
    return w;
}
float4 SmaaWeight(int2 p) {
    if (!SmaaInside(p)) return float4(0.0, 0.0, 0.0, 0.0);
    return bloomTex.Load(int3(p, 0));
}
// The image (t0, linear light) blended with the neighbours the weights (t1) give, along the stronger direction.
float4 PSSmaaBlend(FsOut i) : SV_Target {
    int2 p = int2(i.pos.xy);
    float4 own = SmaaWeight(p);
    float left = own.b;
    float top = own.r;
    float right = SmaaWeight(p + int2(1, 0)).a;
    float bottom = SmaaWeight(p + int2(0, 1)).g;
    bool horizontal = max(left, right) > max(top, bottom);
    float2 w = float2(bottom, top);
    float2 dir = float2(0.0, p2.w);
    if (horizontal) {
        w = float2(right, left);
        dir = float2(p2.z, 0.0);
    }
    float sum = w.x + w.y;
    float3 res;
    if (sum < 1e-5) {
        res = hdrTex.SampleLevel(samPostLin, i.uv, 0).rgb;
    } else {
        // A linear sample off the centre by w is the pixel mixed with its neighbour by w.
        float3 a = hdrTex.SampleLevel(samPostLin, i.uv + dir * w.x, 0).rgb;
        float3 b = hdrTex.SampleLevel(samPostLin, i.uv - dir * w.y, 0).rgb;
        res = (a * w.x + b * w.y) / sum;
    }
    if (p5.y > 0.0) res = max(res + (Hash(i.uv * p2.xy + p5.z) - 0.5) * p5.y * 0.15, 0.0);
    res = ApplyOutputDither(res, i.pos.xy, p5.z);
    return float4(res, 1.0);
}
// FXAA (after FXAA 3.11 "quality", Timothy Lottes): edge-directed anti-aliasing of the finished image in gamma
// space (t0, the target's UNORM view). p2.zw: one texel.
float FxaaLuma(float2 uv) { return dot(hdrTex.SampleLevel(samPostLin, uv, 0).rgb, float3(0.299, 0.587, 0.114)); }
float4 PSFxaa(FsOut i) : SV_Target {
    float2 t = p2.zw;
    float2 uv = i.uv;
    float3 rgbM = hdrTex.SampleLevel(samPostLin, uv, 0).rgb;
    float lM = dot(rgbM, float3(0.299, 0.587, 0.114));
    float lN = FxaaLuma(uv + float2(0.0, -t.y));
    float lS = FxaaLuma(uv + float2(0.0, t.y));
    float lW = FxaaLuma(uv + float2(-t.x, 0.0));
    float lE = FxaaLuma(uv + float2(t.x, 0.0));
    float lMin = min(lM, min(min(lN, lS), min(lW, lE)));
    float lMax = max(lM, max(max(lN, lS), max(lW, lE)));
    float range = lMax - lMin;
    if (range < max(0.0312, lMax * 0.125)) {
        float3 res = rgbM;
        if (p5.y > 0.0) {
            res = EncodeSrgb(max(DecodeSrgb(res) + (Hash(uv * p2.xy + p5.z) - 0.5) * p5.y * 0.15, 0.0));
        }
        if (max(res.r, max(res.g, res.b)) > 1e-5 && min(res.r, min(res.g, res.b)) < 0.9999) {
            float n1 = GradientNoise(i.pos.xy + p5.z);
            float n2 = GradientNoise(i.pos.xy + float2(47.0, 17.0) + p5.z * 1.7);
            res = saturate(res + (n1 + n2 - 1.0) * (1.0 / 255.0));
        }
        return float4(res, 1.0);
    }
    float lNW = FxaaLuma(uv + float2(-t.x, -t.y));
    float lNE = FxaaLuma(uv + float2(t.x, -t.y));
    float lSW = FxaaLuma(uv + float2(-t.x, t.y));
    float lSE = FxaaLuma(uv + float2(t.x, t.y));
    // Edge direction, and the side of the pixel the edge lies on.
    float edgeH = abs(lNW + lNE - 2.0 * lN) + 2.0 * abs(lW + lE - 2.0 * lM) + abs(lSW + lSE - 2.0 * lS);
    float edgeV = abs(lNW + lSW - 2.0 * lW) + 2.0 * abs(lN + lS - 2.0 * lM) + abs(lNE + lSE - 2.0 * lE);
    bool horz = edgeH >= edgeV;
    float l1 = horz ? lN : lW;
    float l2 = horz ? lS : lE;
    float g1 = abs(l1 - lM);
    float g2 = abs(l2 - lM);
    float stepLen = horz ? t.y : t.x;
    float lLocal = 0.5 * (l2 + lM);
    float grad = g2;
    if (g1 >= g2) {
        stepLen = -stepLen;
        lLocal = 0.5 * (l1 + lM);
        grad = g1;
    }
    // Walk along the edge both ways until its ends.
    float2 cuv = uv + (horz ? float2(0.0, stepLen * 0.5) : float2(stepLen * 0.5, 0.0));
    float2 off = horz ? float2(t.x, 0.0) : float2(0.0, t.y);
    float2 uv1 = cuv - off;
    float2 uv2 = cuv + off;
    float gs = grad * 0.25;
    float e1 = FxaaLuma(uv1) - lLocal;
    float e2 = FxaaLuma(uv2) - lLocal;
    bool d1 = abs(e1) >= gs;
    bool d2 = abs(e2) >= gs;
    [unroll] for (int k = 0; k < 10; k++) {
        float q = k < 4 ? 1.0 : (k < 8 ? 2.0 : 4.0);
        if (!d1) { uv1 -= off * q; e1 = FxaaLuma(uv1) - lLocal; d1 = abs(e1) >= gs; }
        if (!d2) { uv2 += off * q; e2 = FxaaLuma(uv2) - lLocal; d2 = abs(e2) >= gs; }
    }
    float dist1 = horz ? uv.x - uv1.x : uv.y - uv1.y;
    float dist2 = horz ? uv2.x - uv.x : uv2.y - uv.y;
    bool nearer1 = dist1 < dist2;
    float pixOff = 0.5 - min(dist1, dist2) / max(dist1 + dist2, 1e-6);
    bool good = ((nearer1 ? e1 : e2) < 0.0) != (lM < lLocal);
    float fin = good ? pixOff : 0.0;
    // Sub-pixel aliasing (single-pixel features, thin lines).
    float lAvg = (2.0 * (lN + lS + lW + lE) + lNW + lNE + lSW + lSE) / 12.0;
    float s1 = saturate(abs(lAvg - lM) / range);
    float s2 = (-2.0 * s1 + 3.0) * s1 * s1;
    fin = max(fin, s2 * s2 * 0.75);
    float2 fuv = uv + (horz ? float2(0.0, fin * stepLen) : float2(fin * stepLen, 0.0));
    float3 res = hdrTex.SampleLevel(samPostLin, fuv, 0).rgb;
    if (p5.y > 0.0) {
        res = EncodeSrgb(max(DecodeSrgb(res) + (Hash(uv * p2.xy + p5.z) - 0.5) * p5.y * 0.15, 0.0));
    }
    if (max(res.r, max(res.g, res.b)) > 1e-5 && min(res.r, min(res.g, res.b)) < 0.9999) {
        float fn1 = GradientNoise(i.pos.xy + p5.z);
        float fn2 = GradientNoise(i.pos.xy + float2(47.0, 17.0) + p5.z * 1.7);
        res = saturate(res + (fn1 + fn2 - 1.0) * (1.0 / 255.0));
    }
    return float4(res, 1.0);
}

// Lightweight single-pass Temporal Anti-Aliasing (YCoCg variance-clipped history + subtle sharpening).
// t0 (hdrTex): current jittered frame (linear), t1 (bloomTex): previous resolved frame (linear), t2 (depthTex): depth.
// p0.x: 1 when previous history is valid, p0.y: sharpness (0..1), p2.xy: size, p2.zw: 1/size, p5.y: film grain, p5.z: time.
float3 TaaRgbToYCoCg(float3 c) {
    float co = c.r - c.b;
    float t  = c.b + co * 0.5;
    float cg = c.g - t;
    float y  = t + cg * 0.5;
    return float3(y, co, cg);
}
float3 TaaYCoCgToRgb(float3 ycc) {
    float t = ycc.x - ycc.z * 0.5;
    float g = ycc.z + t;
    float b = t - ycc.y * 0.5;
    float r = b + ycc.y;
    return max(float3(r, g, b), 0.0);
}
struct TaaOut {
    float4 col  : SV_Target0;
    float4 hist : SV_Target1;
};
TaaOut PSTaa(FsOut i) {
    TaaOut o;
    float2 uv = i.uv;
    float2 tx = p2.zw;
    float3 cur = max(hdrTex.SampleLevel(samPostLin, uv, 0).rgb, 0.0);
    if (p0.x < 0.5) {
        o.hist = float4(cur, 1.0);
        float3 d = cur;
        if (p5.y > 0.0) d = max(d + (Hash(uv * p2.xy + p5.z) - 0.5) * p5.y * 0.15, 0.0);
        o.col = float4(ApplyOutputDither(d, i.pos.xy, p5.z), 1.0);
        return o;
    }
    // 3x3 neighborhood YCoCg mean & variance + closest depth (reversed-Z: largest d) for accurate silhouette reprojection.
    float3 m1 = 0.0, m2 = 0.0;
    float bestD = 0.0;
    float2 bestUv = uv;
    float3 nSum = 0.0;
    [unroll] for (int oy = -1; oy <= 1; ++oy) {
        [unroll] for (int ox = -1; ox <= 1; ++ox) {
            float2 suv = saturate(uv + float2(ox, oy) * tx);
            float3 s = max(hdrTex.SampleLevel(samPostLin, suv, 0).rgb, 0.0);
            float3 ycc = TaaRgbToYCoCg(s);
            m1 += ycc;
            m2 += ycc * ycc;
            if ((ox == 0) != (oy == 0)) nSum += s;
            float sd = SceneDepth(suv);
            if (sd > bestD) { bestD = sd; bestUv = suv; }
        }
    }
    float3 mu = m1 / 9.0;
    float3 sigma = sqrt(max(m2 / 9.0 - mu * mu, 0.0));
    float3 boxMin = mu - sigma * 1.25;
    float3 boxMax = mu + sigma * 1.25;

    float2 prevUv = uv;
    bool valid = true;
    if (bestD > 1e-5) {
        float3 wp = WorldFromDepth(bestUv, bestD);
        float4 prev = mul(float4(wp, 1.0), pPrevViewProj);
        if (prev.w > 1e-4) {
            float2 reproj = prev.xy / prev.w * float2(0.5, -0.5) + 0.5;
            prevUv = uv + (reproj - bestUv);
            valid = all(prevUv >= 0.0) && all(prevUv <= 1.0);
        } else {
            valid = false;
        }
    }
    float3 res = cur;
    if (valid) {
        float3 hist = max(bloomTex.SampleLevel(samPostLin, prevUv, 0).rgb, 0.0);
        float3 histYcc = TaaRgbToYCoCg(hist);
        float3 clampedYcc = clamp(histYcc, boxMin, boxMax);
        float clipAmt = length(histYcc - clampedYcc);
        float3 clipped = TaaYCoCgToRgb(clampedYcc);
        float alpha = saturate(0.12 + clipAmt * 0.45);
        res = lerp(clipped, cur, alpha);
    }
    // Optional gentle contrast-adaptive unsharp mask to preserve crisp textures.
    if (p0.y > 0.01) {
        float3 blur4 = nSum * 0.25;
        float3 sharp = res + (res - blur4) * (p0.y * 0.35);
        float3 loRgb = TaaYCoCgToRgb(boxMin);
        float3 hiRgb = TaaYCoCgToRgb(boxMax);
        res = clamp(sharp, loRgb, hiRgb);
    }
    float3 clean = max(res, 0.0);
    o.hist = float4(clean, 1.0);
    float3 disp = clean;
    if (p5.y > 0.0) {
        disp = max(disp + (Hash(uv * p2.xy + p5.z) - 0.5) * p5.y * 0.15, 0.0);
    }
    o.col = float4(ApplyOutputDither(disp, i.pos.xy, p5.z), 1.0);
    return o;
}
// Stephen Hill ACES Fitted (sRGB -> AP1 RRT+ODT -> sRGB).
float3 RRTAndODTFit(float3 v) {
    float3 a = v * (v + 0.0245786) - 0.000090537;
    float3 b = v * (0.983729 * v + 0.4329510) + 0.238081;
    return a / b;
}
float3 ACES(float3 x) {
    x = max(x, 0.0);
    float3 c = float3(
        dot(x, float3(0.59719, 0.35458, 0.04823)),
        dot(x, float3(0.07600, 0.90834, 0.01566)),
        dot(x, float3(0.02840, 0.13383, 0.83777))
    );
    c = RRTAndODTFit(c);
    float3 o = float3(
        dot(c, float3( 1.60475, -0.53108, -0.07367)),
        dot(c, float3(-0.10208,  1.10813, -0.00605)),
        dot(c, float3(-0.00327, -0.07276,  1.07602))
    );
    return saturate(o);
}
// Troy Sobotka AgX with a mild punch look (linear sRGB -> linear sRGB for the sRGB render target).
float3 AgxDefaultContrastApprox(float3 x) {
    float3 x2 = x * x;
    float3 x4 = x2 * x2;
    return 15.5 * x4 * x2
         - 40.14 * x4 * x
         + 31.96 * x4
         - 6.868 * x2 * x
         + 0.4298 * x2
         + 0.1191 * x
         - 0.00232;
}
float3 AgX(float3 val) {
    val = max(val, 0.0);
    float3 c = float3(
        dot(val, float3(0.842479062253094,  0.0784335999999992, 0.0792237451477643)),
        dot(val, float3(0.0423282422610123, 0.878468636469772,  0.0791661274605434)),
        dot(val, float3(0.0423756549057051, 0.0784336,          0.879142973793104))
    );
    const float minEv = -12.47393;
    const float maxEv = 4.026069;
    c = clamp(log2(max(c, 1e-10)), minEv, maxEv);
    c = (c - minEv) / (maxEv - minEv);
    c = max(AgxDefaultContrastApprox(c), 0.0);
    float3 o = float3(
        dot(c, float3( 1.19687900512017,  -0.0980208811401368, -0.0990297440797205)),
        dot(c, float3(-0.0528968517574562, 1.15190312990417,   -0.0989611768448433)),
        dot(c, float3(-0.0529716355144438, -0.0980434501171241, 1.15107367264116))
    );
    o = pow(max(o, 0.0), 1.05);
    float luma = dot(o, float3(0.2126, 0.7152, 0.0722));
    o = max(luma + (o - luma) * 1.15, 0.0);
    return saturate(pow(o, 2.2));
}

Texture2D extraTex : register(t5);   // PSSsao/PSSsr/PSSsrBlur: g-buffer; PSScreenLighting: SSR; PSGiSpatial: giMarch
float3 DecodeNormal(float2 f);
float GradientNoise(float2 p);
// Screen-space ambient occlusion in view space using half-res linear view depth (t2, size p14.xy) and precomputed
// Vogel disk kVogel16 with a single (cos, sin) rotation: zero 4x4 matrix multiplies in the sample loop (G-10.2).
// p11.z: ortho; p12 = (1/p00, 1/p11, p20, p21); p13 = (p00, p11, p30, p31); pPrevViewProj = view matrix.
float4 PSSsao(FsOut i) : SV_Target {
    bool isOrtho = p11.z > 0.5;
    float vz = depthTex.Load(int3(clamp(i.uv, 0.0, 0.9999) * p14.xy, 0)).r;
    if (vz <= 1e-5) return float4(1, 1, 1, 1);
    float2 ndc = float2(i.uv.x * 2.0 - 1.0, 1.0 - i.uv.y * 2.0);
    float3 vp = isOrtho
        ? float3((ndc.x - p13.z) * p12.x, (ndc.y - p13.w) * p12.y, vz)
        : float3((ndc.x - p12.z) * vz * p12.x, (ndc.y - p12.w) * vz * p12.y, vz);
    uint2 gSize;
    extraTex.GetDimensions(gSize.x, gSize.y);
    float4 g = extraTex.Load(int3(clamp(i.uv, 0.0, 0.9999) * gSize, 0));
    float3 n;
    if (dot(g.xy, g.xy) > 1e-6 || g.z > 0.0 || g.w > 0.0) {
        n = normalize(mul(DecodeNormal(g.xy), (float3x3)pPrevViewProj));
    } else {
        n = normalize(cross(ddy(vp), ddx(vp)));
        if (dot(n, -vp) < 0) n = -n;
    }
    float3 t = normalize(abs(n.y) < 0.99 ? cross(n, float3(0, 1, 0)) : cross(n, float3(1, 0, 0)));
    float3 b = cross(n, t);
    float rot = GradientNoise(i.pos.xy) * 6.2831853;
    float rs, rc;
    sincos(rot, rs, rc);
    float2 cs = float2(rc, rs);
    float occ = 0;
    float valid = 0;
    const int kSamples = 16;
    float bias = max(0.018 * p4.w, vz * 0.0022);
    float radius = p4.w;
    [unroll] for (int k = 0; k < kSamples; ++k) {
        float2 disk = ZEngineRot(kVogel16[k], cs);
        float fk = ((float)k + 0.5) * (1.0 / 16.0);
        float nz = sqrt(saturate(1.0 - dot(disk, disk) * 0.92));
        float3 dir = normalize(t * disk.x + b * disk.y + n * nz);
        float3 s = vp + dir * (radius * (0.2 + 0.8 * fk * fk));
        float2 suv;
        if (isOrtho) {
            suv = float2((s.x * p13.x + p13.z) * 0.5 + 0.5, 0.5 - (s.y * p13.y + p13.w) * 0.5);
        } else {
            if (s.z <= 1e-4) continue;
            float invZ = 1.0 / s.z;
            suv = float2((s.x * p13.x * invZ + p12.z) * 0.5 + 0.5, 0.5 - (s.y * p13.y * invZ + p12.w) * 0.5);
        }
        if (any(suv < 0.0) || any(suv > 1.0)) continue;
        float sceneZ = depthTex.Load(int3(clamp(suv, 0.0, 0.9999) * p14.xy, 0)).r;
        valid += 1.0;
        if (sceneZ <= 1e-5) continue;
        float range = smoothstep(radius * 2.0, radius * 0.25, abs(vz - sceneZ));
        occ += (sceneZ < s.z - bias) ? range : 0.0;
    }
    float distFade = 1.0 - smoothstep(100.0, 220.0, vz);
    float ao = 1.0 - (occ / max(valid, 1.0)) * distFade;
    return float4(saturate(ao), saturate(ao), saturate(ao), 1);
}

float3 HueShift(float3 c, float deg) {
    float a = deg * 0.0174533;
    float3 k = float3(0.57735, 0.57735, 0.57735);
    float ca = cos(a);
    return c * ca + cross(k, c) * sin(a) + k * dot(k, c) * (1.0 - ca);
}

// Screen-space reflections: from each pixel with a smooth surface in the g-buffer, a ray along the mirror direction
// is marched over the depth buffer; where it passes just behind the depth of what is on screen, that is reflected.
// Output: the reflected colour and its weight (smoothness, Fresnel, fades at the screen edges and far along the ray).
// p9.w: half resolution, where nothing is traced for a weight that could not show and the dither stays, since nothing
// accumulates what an animated one would average out.
float ViewDepth(float d) { return p11.z > 0.5 ? (d - p11.y) / p11.x : p11.y / (d - p11.x); }
float ClipViewDepth(float4 clip) { return p11.z > 0.5 ? (clip.z - p11.y) / p11.x : clip.w; }
float GradientNoise(float2 p) { return frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715)))); }
float4 PSSsr(FsOut i) : SV_Target {
    float d = SceneDepth(i.uv);
    if (d <= 1e-5) return 0;
    uint2 materialSize;
    extraTex.GetDimensions(materialSize.x, materialSize.y);
    float4 g = extraTex.Load(int3(clamp(i.uv, 0.0, 0.9999) * materialSize, 0));
    if (g.z < 0.35) return 0;
    float3 p = WorldFromDepth(i.uv, d);
    float3 n = DecodeNormal(g.xy);
    float3 v = normalize(p - p7.yzw);
    float3 r = reflect(v, n);
    float glossMask = smoothstep(0.35, 0.65, g.z);
    if (glossMask * p10.x < 0.01) return 0;
    float rv = dot(r, v);
    if (rv >= 0.997) return 0;
    int steps = max((int)p10.w, 1);
    float jitter = p14.z > 0.5
        ? frac(GradientNoise(i.pos.xy) + frac(p5.z * 60.0) * 0.61803399)
        : GradientNoise(i.pos.xy);
    float camDist = length(p - p7.yzw);
    float3 start = p + n * max(0.02, camDist * 0.003);
    float4 cStart = mul(float4(start, 1.0), pViewProj);
    float4 cDir = mul(float4(r, 0.0), pViewProj);
    float zStart = dot(start - p7.yzw, p8.xyz);
    float zDir = dot(r, p8.xyz);
    float2 hitUv = 0;
    float hitT = -1;
    float prevT = 0.0, prevDiff = -1.0;
    for (int k = 1; k <= steps; ++k) {
        float s = (k - 1 + jitter) / steps;
        float t = p10.y * s * s + 0.02;
        float4 c = cStart + cDir * t;
        if (c.w <= 1e-4) break;
        float2 uv = c.xy / c.w * float2(0.5, -0.5) + 0.5;
        if (any(uv < 0.0) || any(uv > 1.0)) break;
        float sd = SceneDepth(uv);
        float diff = (zStart + zDir * t) - ViewDepth(sd);
        if (diff > 0.0 && prevDiff <= 0.0 && sd > 1e-5) {
            float lo = prevT, hi = t;
            float2 huv = uv;
            float hd = diff;
            [unroll] for (int b = 0; b < 6; ++b) {
                float mid = (lo + hi) * 0.5;
                float4 mc = cStart + cDir * mid;
                if (mc.w <= 1e-4) break;
                float2 muv = saturate(mc.xy / mc.w * float2(0.5, -0.5) + 0.5);
                float md = (zStart + zDir * mid) - ViewDepth(SceneDepth(muv));
                if (md > 0.0) { hi = mid; huv = muv; hd = md; } else lo = mid;
            }
            float thick = max(p10.z, hi * 0.035);
            if (hd < thick) {
                hitUv = huv;
                hitT = hi;
                break;
            }
        }
        prevT = t;
        prevDiff = diff;
    }
    if (hitT < 0.0) return 0;
    float2 edge = saturate(min(hitUv, 1.0 - hitUv) * 10.0);
    float grazing = p9.w > 0.5 ? 20.0 : 8.0;
    float fade = edge.x * edge.y * saturate(1.0 - hitT / p10.y) * saturate((1.0 - rv) * grazing);
    float w = saturate(glossMask * fade * p10.x);
    float3 refCol = min(max(hdrTex.SampleLevel(samPostLin, hitUv, 0).rgb, 0.0), 64.0);
    return float4(refCol, w);
}
// Roughness-aware bilateral separable blur for SSR (hdrTex: SSR, depthTex: depth, extraTex: gbuf).
float4 PSSsrBlur(FsOut i) : SV_Target {
    float4 center = hdrTex.SampleLevel(samPostLin, i.uv, 0);
    float d = SceneDepth(i.uv);
    if (d <= 1e-5) return 0;
    uint2 gSize;
    extraTex.GetDimensions(gSize.x, gSize.y);
    float4 cg = extraTex.Load(int3(clamp(i.uv, 0.0, 0.9999) * gSize, 0));
    float roughness = saturate(1.0 - cg.z);
    if (roughness < 0.06) return center;
    float3 cn = DecodeNormal(cg.xy);
    float cz = ViewDepth(d);
    float spread = lerp(0.35, 1.85, saturate(roughness * 1.6));
    float2 stepUv = p2.zw * p2.xy * spread;
    static const float offs[7] = { 0.0, -1.0, 1.0, -2.0, 2.0, -3.0, 3.0 };
    static const float wts[7] = { 0.24, 0.18, 0.18, 0.12, 0.12, 0.08, 0.08 };
    float3 sumRgb = center.rgb * center.a * wts[0];
    float sumA = center.a * wts[0];
    float totalW = wts[0];
    [unroll] for (int k = 1; k < 7; ++k) {
        float2 suv = saturate(i.uv + stepUv * offs[k]);
        float sd = SceneDepth(suv);
        if (sd <= 1e-5) continue;
        float4 sg = extraTex.Load(int3(clamp(suv, 0.0, 0.9999) * gSize, 0));
        float3 sn = DecodeNormal(sg.xy);
        float sz = ViewDepth(sd);
        float nw = pow(max(dot(cn, sn), 0.0), 8.0);
        float zw = saturate(1.0 - abs(sz - cz) / (0.04 * cz + 0.05));
        float w = wts[k] * nw * zw;
        float4 s = hdrTex.SampleLevel(samPostLin, suv, 0);
        sumRgb += s.rgb * s.a * w;
        sumA += s.a * w;
        totalW += w;
    }
    return float4(sumRgb / max(sumA, 1e-5), sumA / max(totalW, 1e-5));
}

// ---- screen-space ray-traced global illumination ----
// Cosine-distributed rays from each pixel of the built-in material are marched over the depth buffer. From them come
// its ambient occlusion, its bent normal (the mean direction that stays open) and the light its surroundings bounce
// to it. The denoiser accumulates that over frames, then filters it along surfaces; the resolve corrects the indirect
// light of the image, which the main pass wrote to a target of its own. Textures: gi rgb bounced light, a occlusion
// (1 open); surface xy bent normal as seen from the camera, z view depth (0 no data), w frames accumulated. Filtering
// takes averages of that xy: there is no fold in it as in an octahedral encoding, whose folds show as seams on spheres.
Texture2D giDiffuseTex : register(t6);   // the main pass's `diffuse` target
Texture2D giATex : register(t0);         // temporal, spatial: gi being filtered
Texture2D giBTex : register(t1);         // temporal, spatial: surface being filtered
Texture2D giHistATex : register(t3);     // temporal: gi of the last frame
Texture2D giHistBTex : register(t4);     // temporal: surface of the last frame
Texture2D giResultTex : register(t1);    // resolve: the filtered gi
Texture2D giSurfaceTex : register(t3);   // resolve: the filtered surface
Texture2D giIndirectTex : register(t4);  // resolve: the main pass's `indirect` target
Texture2D giMarchTex : register(t1);     // trace: PSGiDepth
struct GiTargets { float4 gi : SV_Target0; float4 surface : SV_Target1; };

// The full-resolution pixel under a pixel of a texture of size p14.xy.
int3 GiFullPixel(float2 p) { return int3(clamp(p, 0.0, p14.xy - 1.0) * p9.xy / p14.xy, 0); }
// Whether the main pass's targets describe what is in a pixel at this view depth. A custom shader writes none of
// them, so over a surface of the built-in material they still hold that surface, whose depth does not fit.
bool GiHasSurface(float tag, float viewZ) { return tag != 0.0 && abs(abs(tag) - viewZ) < 0.01 * viewZ + 0.01; }
// The camera's right and up (p8.xyz is where it looks).
void GiViewAxes(out float3 right, out float3 up) {
    float3 side = cross(float3(0, 1, 0), p8.xyz);
    right = dot(side, side) > 1e-6 ? normalize(side) : float3(1, 0, 0);
    up = cross(p8.xyz, right);
}
float2 GiEncodeBent(float3 n) {
    float3 right, up;
    GiViewAxes(right, up);
    return float2(dot(n, right), dot(n, up));
}
// Bent normals face the camera, give or take the odd grazing surface.
float3 GiDecodeBent(float2 e) {
    float3 right, up;
    GiViewAxes(right, up);
    return normalize(right * e.x + up * e.y - p8.xyz * sqrt(max(1.0 - dot(e, e), 0.0)));
}

// What the steps of the trace test, at its size, in one load where they took three at full size: the view depth as a
// whole and a fraction (exact in half floats), negative where the main pass left no surface for the trace, 0 for the
// sky; the encoded normal.
float4 PSGiDepth(FsOut i) : SV_Target {
    int3 pixel = int3(min(i.uv * p9.xy, p9.xy - 1.0), 0);
    float d = depthTex.Load(pixel).r;
    if (d <= 1e-5) return 0;
    float z = ViewDepth(d);
    float whole = floor(z), sign = GiHasSurface(giDiffuseTex.Load(pixel).a, z) ? 1.0 : -1.0;
    return float4(whole * sign, (z - whole) * sign, extraTex.Load(pixel).xy);
}

GiTargets PSGiTrace(FsOut i) {
    GiTargets o;
    o.gi = float4(0.0, 0.0, 0.0, 1.0);
    o.surface = float4(0.0, 0.0, 0.0, 1.0);
    int3 pixel = int3(min(i.uv * p9.xy, p9.xy - 1.0), 0);
    float d = depthTex.Load(pixel).r;
    if (d > 1e-5 && GiHasSurface(giDiffuseTex.Load(pixel).a, ViewDepth(d))) {
        float3 p = WorldFromDepth((pixel.xy + 0.5) / p9.xy, d);   // that pixel's centre: on the surface
        float3 n = DecodeNormal(extraTex.Load(pixel).xy);
        float3 t = normalize(abs(n.y) < 0.99 ? cross(n, float3(0, 1, 0)) : cross(n, float3(1, 0, 0)));
        float3 b = cross(n, t);
        float viewZ = dot(p - p7.yzw, p8.xyz);
        float3 start = p + n * max(0.01, viewZ * 0.002);
        float radius = p12.x;
        int rays = max((int)p12.z, 1), steps = max((int)p12.w, 1);
        // Points along a ray are linear in clip space and in view depth: no matrix per step.
        float4 clipStart = mul(float4(start, 1.0), pViewProj);
        float zStart = dot(start - p7.yzw, p8.xyz);
        float2 cell = i.pos.xy + 5.588238 * fmod(p11.w, 64.0);
        float noiseA = GradientNoise(cell), noiseB = GradientNoise(cell.yx + 17.0), noiseC = GradientNoise(cell + 41.0);
        // With light probes around, what a pixel gets from afar is there already, and one ray that happens to meet a
        // patch of sun only makes a blot. This pass then brings what is close and about as bright as the pixel's light.
        float brightest = 16.0;
        if (p14.w > 0.0) {
            float3 own = giIndirectTex.Load(pixel).rgb;
            brightest = p14.w * max(own.r, max(own.g, own.b));
        }
        float3 bounced = 0;
        float occlusion = 0;
        float3 closed = 0;
        for (int r = 0; r < rays; ++r) {
            float u = frac(noiseA + r * 0.618034), a = frac(noiseB + r * 0.754878) * 6.2831853;
            float s = sqrt(u);
            float3 dir = t * cos(a) * s + b * sin(a) * s + n * sqrt(1.0 - u);
            float4 clipDir = mul(float4(dir, 0.0), pViewProj);
            float zDir = dot(dir, p8.xyz);
            float prevT = 0.0, hitT = -1.0;
            float2 hitUv = 0;
            for (int k = 0; k < steps; ++k) {
                // Steps grow along the ray: fine near the surface, long further away.
                float f = (k + frac(noiseC + r * 0.569840)) / steps;
                float rt = radius * f * f + 0.005;
                float4 c = clipStart + clipDir * rt;
                float2 uv = c.xy / max(c.w, 1e-4) * float2(0.5, -0.5) + 0.5;
                if (c.w <= 1e-4 || any(uv < 0.0) || any(uv > 1.0)) break;
                float4 m = giMarchTex.Load(int3(clamp(uv, 0.0, 0.9999) * p14.xy, 0));
                float sz = m.x + m.y;
                float behind = zStart + zDir * rt - abs(sz);
                if (sz != 0.0 && behind > 0.0 && behind < max(p12.y, (rt - prevT) * 1.5)) {
                    // Only what faces the ray stops it. The rest is the ray's own surface seen at a grazing angle,
                    // or the ray having passed behind something.
                    if (sz < 0.0 || dot(DecodeNormal(m.zw), dir) < 0.0) {
                        hitT = rt;
                        hitUv = uv;
                        break;
                    }
                }
                prevT = rt;
            }
            if (hitT >= 0.0) {
                int3 hitPixel = int3(clamp(hitUv, 0.0, 0.9999) * p9.xy, 0);
                float fall = 1.0 - saturate(hitT / radius);
                fall = 1.0 - (1.0 - fall) * (1.0 - fall);
                occlusion += fall;
                closed += dir * fall;
                bounced += min(min(hdrTex.Load(hitPixel).rgb, 16.0), brightest) * fall;
            }
        }
        // The mean open direction is 2/3 n minus what closed rays take away: exactly n where nothing occludes.
        float3 bent = n * (2.0 / 3.0) - closed / rays;
        bent = dot(bent, n) > 1e-3 ? normalize(bent) : n;
        o.gi = float4(bounced / rays, 1.0 - occlusion / rays);
        o.surface = float4(GiEncodeBent(bent), viewZ, 1.0);
    }
    return o;
}

// Temporal accumulation: last frame's result where this surface was visible then. Depth that does not fit means the
// surface was hidden or moved (objects have no motion vectors); then only this frame counts.
GiTargets PSGiTemporal(FsOut i) {
    int3 pixel = int3(i.pos.xy, 0);
    GiTargets o;
    o.gi = giATex.Load(pixel);
    o.surface = giBTex.Load(pixel);
    if (o.surface.z > 0.0 && p13.w > 0.5) {
        // Point-load the exact full-res depth sample that PSGiTrace used so silhouettes match oldSurface.z,
        // then remove the half-res sub-texel offset so a static camera maps directly onto the same history texel.
        int3 fullPx = int3(min(i.uv * p9.xy, p9.xy - 1.0), 0);
        float d = depthTex.Load(fullPx).r;
        float2 fullUv = (float2(fullPx.xy) + 0.5) / p9.xy;
        float4 prev = mul(float4(WorldFromDepth(fullUv, d), 1.0), pPrevViewProj);
        float2 puv = prev.xy / max(prev.w, 1e-4) * float2(0.5, -0.5) + 0.5;
        float2 histUv = puv - (fullUv - i.uv);
        if (prev.w > 1e-4 && all(histUv >= 0.0) && all(histUv <= 1.0)) {
            float4 oldSurface = giHistBTex.Load(int3(min(histUv * p14.xy, p14.xy - 1.0), 0));
            float expected = ClipViewDepth(prev);
            if (oldSurface.z > 0.0 && abs(oldSurface.z - expected) < 0.02 * expected + 0.02) {
                // Clamped to what the neighbourhood holds now, with a minimum margin so sparse 2-ray misses do not
                // collapse zero-variance neighbourhoods and wipe accumulated history.
                float4 mean = 0, sq = 0;
                for (int y = -1; y <= 1; ++y) {
                    for (int x = -1; x <= 1; ++x) {
                        int2 at = clamp(pixel.xy + int2(x, y), int2(0, 0), int2(p14.xy) - 1);
                        float4 c = giATex.Load(int3(at, 0));
                        mean += c;
                        sq += c * c;
                    }
                }
                mean /= 9.0;
                float4 dev = sqrt(max(sq / 9.0 - mean * mean, 0.0));
                float4 margin = max(dev * 3.0, float4(0.12 + 0.25 * mean.rgb, 0.25));
                float4 oldGi = clamp(giHistATex.SampleLevel(samPostLin, histUv, 0), mean - margin, mean + margin);
                float frames = min(oldSurface.w + 1.0, 64.0);
                float w = max(1.0 / frames, 0.05);
                o.gi = lerp(oldGi, o.gi, w);
                o.surface.xy = lerp(oldSurface.xy, o.surface.xy, w);
                o.surface.w = frames;
            }
        }
    }
    return o;
}

// One round of the spatial filter (a-trous, p14.z apart): weighted by how well depth and normal fit the centre.
GiTargets PSGiSpatial(FsOut i) {
    int3 pixel = int3(i.pos.xy, 0);
    GiTargets o;
    o.gi = giATex.Load(pixel);
    o.surface = giBTex.Load(pixel);
    if (o.surface.z > 0.0) {
        // Read trace-resolution normals from giMarch (.zw) instead of full-resolution g-buffer (4x smaller cache footprint).
        float3 n = DecodeNormal(extraTex.Load(pixel).zw);
        float z = o.surface.z;
        float4 gi = 0;
        float2 bent = 0;
        float total = 0;
        int spread = max((int)p14.z, 1);
        for (int y = -1; y <= 1; ++y) {
            for (int x = -1; x <= 1; ++x) {
                int2 at = clamp(pixel.xy + int2(x, y) * spread, int2(0, 0), int2(p14.xy) - 1);
                float4 s = giBTex.Load(int3(at, 0));
                float3 sn = DecodeNormal(extraTex.Load(int3(at, 0)).zw);
                float nw = max(dot(n, sn), 0.0);
                nw *= nw; nw *= nw; nw *= nw;
                float h = (x == 0 ? 1.0f : 0.5f) * (y == 0 ? 1.0f : 0.5f);
                float w = h * nw * saturate(1.0 - abs(s.z - z) / (0.02 * z + 0.02)) * (s.z > 0.0 ? 1.0 : 0.0);
                gi += giATex.Load(int3(at, 0)) * w;
                bent += s.xy * w;
                total += w;
            }
        }
        if (total > 1e-4) {
            o.gi = gi / total;
            o.surface.xy = bent / total;
        }
    }
    return o;
}

// The image with its indirect light corrected: occlusion over ambient light and reflections only, the ambient light
// taken towards the bent normal, plus the bounced light. Everything else (direct light, emission) stays as it was.
float4 PSGiResolve(FsOut i) : SV_Target {
    int3 pixel = int3(i.pos.xy, 0);
    float4 hdr = hdrTex.Load(pixel);
    float4 diffuse = giDiffuseTex.Load(pixel);
    float3 result = hdr.rgb;
    float d = depthTex.Load(pixel).r;
    float z = ViewDepth(d);
    if (d > 1e-5 && GiHasSurface(diffuse.a, z)) {
        float2 q = i.uv * p14.xy - 0.5;
        float2 base = floor(q), fr = q - base;
        float4 gi = 0;
        float2 bentXy = 0;
        float total = 0;
        float4 g = extraTex.Load(pixel);
        float3 n = DecodeNormal(g.xy);
        // Bilinear over the filtered result, of this surface only: a texel of another one (whose light may be anything)
        // shows as a notch along the edge. Where none is near, wider; where none is at all, no correction.
        float2 own = GiEncodeBent(n);
        for (int reach = 0; reach < 2 && total < 1e-3; ++reach) {
            for (int y = -reach; y < 2 + reach; ++y) {
                for (int x = -reach; x < 2 + reach; ++x) {
                    int2 at = clamp(int2(base) + int2(x, y), int2(0, 0), int2(p14.xy) - 1);
                    float4 s = giSurfaceTex.Load(int3(at, 0));
                    float bilinear = reach > 0 ? 1.0 : (x == 0 ? 1.0 - fr.x : fr.x) * (y == 0 ? 1.0 - fr.y : fr.y);
                    float fits = saturate(1.0 - abs(s.z - z) / (0.03 * z + 0.03)) * (s.z > 0.0 ? 1.0 : 0.0);
                    // A bent normal is close enough to the normal to tell surfaces apart, and at hand.
                    float2 apart = s.xy - own;
                    float w = bilinear * fits * saturate(1.5 - dot(apart, apart) * 4.0);
                    gi += giResultTex.Load(int3(at, 0)) * w;
                    bentXy += s.xy * w;
                    total += w;
                }
            }
        }
        if (total > 0.0) {
            gi /= total;
            bentXy /= total;
        } else {
            gi = float4(0.0, 0.0, 0.0, 1.0);
            bentXy = own;
        }
        float4 indirect = giIndirectTex.Load(pixel);
        float3 wpos = WorldFromDepth(i.uv, d);
        float ao = pow(saturate(gi.a), p13.x);
        float3 correctedDiffuse = indirect.rgb * (1.0 - indirect.a) * ao;
        if (p13.z > 0.5 && diffuse.a > 0.0) {   // a lightmap has no direction to take it towards
            correctedDiffuse *= ZEngineAmbientRatio(GiDecodeBent(bentXy), n, wpos);
        }
        float ndv = saturate(dot(n, normalize(p7.yzw - wpos)));
        float roughness = 1.0 - g.z;
        float specOcc = saturate(pow(ndv + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao);
        float3 correctedSpec = indirect.rgb * indirect.a * specOcc;
        result = max(hdr.rgb - indirect.rgb, 0.0) + correctedDiffuse + correctedSpec + diffuse.rgb * gi.rgb * p13.y;
    }
    return float4(result, hdr.a);
}

// Automatic exposure: the mean log2 luminance of the view (a sparse grid, the middle counting more), followed over
// time. p2.x is how far it moves this frame; the previous state is in t1.
float4 PSExposure(FsOut i) : SV_Target {
    float sum = 0.0, total = 0.0;
    const float2 cellStep = float2(1.0 / 16.0, 1.0 / 9.0);
    const float2 q = cellStep * 0.25;
    for (int y = 0; y < 9; ++y) {
        for (int x = 0; x < 16; ++x) {
            float2 uv = (float2(x, y) + 0.5) * cellStep;
            float2 d = uv - 0.5;
            float w = 1.0 - 1.5 * dot(d, d);
            float3 c = 0.25 * (
                hdrTex.SampleLevel(samPostLin, uv + float2(-q.x, -q.y), 0.0).rgb +
                hdrTex.SampleLevel(samPostLin, uv + float2( q.x, -q.y), 0.0).rgb +
                hdrTex.SampleLevel(samPostLin, uv + float2(-q.x,  q.y), 0.0).rgb +
                hdrTex.SampleLevel(samPostLin, uv + float2( q.x,  q.y), 0.0).rgb
            );
            float lum = clamp(dot(c, float3(0.2126, 0.7152, 0.0722)), 1e-3, 16.0);
            sum += log2(lum) * w;
            total += w;
        }
    }
    return float4(lerp(bloomTex.Load(int3(0, 0, 0)).r, sum / total, p2.x), 0.0, 0.0, 1.0);
}

float4 SsrUpsampled(float2 uv) {
    if (extraTex.SampleLevel(samPostLin, uv, 0).a <= 0.0) return 0;
    float cd = SceneDepth(uv);
    if (cd <= 1e-5) return 0;
    float centre = length(WorldFromDepth(uv, cd) - p7.yzw);
    float2 size = floor(p9.xy * 0.5);
    float2 at = uv * size - 0.5;
    int2 first = int2(floor(at));
    float2 share = at - floor(at);
    float3 colour = 0;
    float alpha = 0, total = 0;
    [unroll] for (int y = 0; y <= 1; ++y) {
        [unroll] for (int x = 0; x <= 1; ++x) {
            int2 texel = clamp(first + int2(x, y), int2(0, 0), int2(size) - 1);
            float2 tuv = (float2(texel) + 0.5) / size;
            float td = SceneDepth(tuv);
            float same = 0.0;
            if (td > 1e-5) {
                float apart = abs(length(WorldFromDepth(tuv, td) - p7.yzw) - centre);
                same = saturate(1.0 - apart / (0.02 * centre + 0.01));
            }
            float w = (x == 0 ? 1.0 - share.x : share.x) * (y == 0 ? 1.0 - share.y : share.y) * max(same, 1e-3);
            float4 s = extraTex.Load(int3(texel, 0));
            colour += s.rgb * s.a * w;
            alpha += s.a * w;
            total += w;
        }
    }
    return float4(colour / max(alpha, 1e-5), alpha / max(total, 1e-5));
}

// Screen-space contact shadow ray march along primary directional light L (returns 1 = lit, 0 = occluded).
float TraceContactShadow(float3 wpos, float3 N, float3 L, float camDist, float2 px) {
    float ndl = dot(N, L);
    if (ndl <= 0.01) return 1.0;
    float distFade = 1.0 - smoothstep(28.0, 65.0, camDist);
    if (distFade <= 0.001) return 1.0;
    float rayLen = max(p16.y, 0.05);
    float thick = max(p16.z, 0.015);
    float3 start = wpos + N * max(0.01, camDist * 0.0018);
    float4 cStart = mul(float4(start, 1.0), pViewProj);
    float4 cDir = mul(float4(L, 0.0), pViewProj);
    float zStart = dot(start - p7.yzw, p8.xyz);
    float zDir = dot(L, p8.xyz);
    float jitter = GradientNoise(px + p5.z * 13.7);
    const int kSteps = 12;
    [unroll] for (int k = 0; k < kSteps; ++k) {
        float t = ((float)k + jitter + 0.25) / (float)kSteps * rayLen;
        float4 c = cStart + cDir * t;
        if (c.w <= 1e-4) break;
        float2 uv = c.xy / c.w * float2(0.5, -0.5) + 0.5;
        if (any(uv < 0.0) || any(uv > 1.0)) break;
        float sd = SceneDepth(uv);
        if (sd <= 1e-5) continue;
        float diff = (zStart + zDir * t) - ViewDepth(sd);
        if (diff > max(0.006, t * 0.04) && diff < thick + t * 0.08) {
            float edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
            float edgeFade = saturate(edge * 16.0);
            float rayFade = 1.0 - saturate(t / rayLen);
            return 1.0 - edgeFade * rayFade * distFade;
        }
    }
    return 1.0;
}

// Applies SSAO, SSR and contact shadows. When `p11.w > 0.5` (`gi_indirect` bound, i.e. SSRTGI active),
// separates direct light, indirect diffuse and indirect specular via t1; otherwise runs on the 2-target HDR +
// G-buffer path without allocating `gi_indirect` / `gi_diffuse`. t0: hdr, t1: indirect (opt), t2: depth, t3: ao,
// t4: gbuf, t5: ssr.
float4 PSScreenLighting(FsOut i) : SV_Target {
    float3 base = hdrTex.SampleLevel(samPostLin, i.uv, 0).rgb;
    float d = SceneDepth(i.uv);
    if (d <= 1e-5) return float4(base, 1.0);
    uint2 gSize;
    dofTex.GetDimensions(gSize.x, gSize.y);
    float4 g = dofTex.Load(int3(clamp(i.uv, 0.0, 0.9999) * gSize, 0));
    bool hasSurface = dot(g.xy, g.xy) > 1e-6 || g.z > 0.0 || g.w > 0.0;
    if (!hasSurface) return float4(base, 1.0);

    float3 wpos = WorldFromDepth(i.uv, d);
    float3 toCam = p7.yzw - wpos;
    float camDist = length(toCam);
    float3 V = toCam / max(camDist, 1e-5);
    float3 n = DecodeNormal(g.xy);
    float ndv = saturate(dot(n, V));
    float roughness = saturate(1.0 - g.z);
    float ao = p4.y > 0.5 ? pow(saturate(aoTex.SampleLevel(samPostLin, i.uv, 0).r), max(p4.z, 0.0)) : 1.0;
    float specOcc = p4.y > 0.5 ? saturate(pow(ndv + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao) : 1.0;

    if (p11.w > 0.5) {
        float4 indirect = bloomTex.SampleLevel(samPostLin, i.uv, 0);
        float3 indirectRgb = max(indirect.rgb, 0.0);
        float specShare = saturate(indirect.a);
        float3 indirectDiff = indirectRgb * (1.0 - specShare);
        float3 indirectSpec = indirectRgb * specShare;
        float3 directPlusEm = max(base - indirectRgb, 0.0);
        if (p4.y > 0.5) {
            indirectDiff *= ao;
            indirectSpec *= specOcc;
        }
        if (p8.w > 0.5) {
            float4 refl = p9.w > 0.5 ? SsrUpsampled(i.uv) : extraTex.SampleLevel(samPostLin, i.uv, 0);
            if (refl.a > 0.001) {
                float3 envF = ZEngineEnvBRDF(g.w.xxx, roughness, ndv);
                indirectSpec = lerp(indirectSpec, refl.rgb * envF * specOcc, saturate(refl.a));
            }
        }
        if (p16.x > 0.5 && p17.w > 0.5) {
            float cs = TraceContactShadow(wpos, n, normalize(p17.xyz), camDist, i.pos.xy);
            directPlusEm *= lerp(1.0, cs, saturate(p16.w));
        }
        return float4(directPlusEm + indirectDiff + indirectSpec, 1.0);
    }

    float3 outCol = base;
    if (p4.y > 0.5) {
        outCol *= ao;
    }
    if (p16.x > 0.5 && p17.w > 0.5) {
        float cs = TraceContactShadow(wpos, n, normalize(p17.xyz), camDist, i.pos.xy);
        outCol *= lerp(1.0, cs, saturate(p16.w));
    }
    if (p8.w > 0.5) {
        float4 refl = p9.w > 0.5 ? SsrUpsampled(i.uv) : extraTex.SampleLevel(samPostLin, i.uv, 0);
        if (refl.a > 0.001) {
            float3 envF = ZEngineEnvBRDF(g.w.xxx, roughness, ndv);
            float alpha = saturate(refl.a);
            outCol = lerp(outCol, outCol * (1.0 - envF) + refl.rgb * envF * specOcc, alpha);
        }
    }
    return float4(outCol, 1.0);
}

float4 PSComposite(FsOut i) : SV_Target {
    float2 uv = i.uv;
    if (abs(p15.x) > 1e-4 || (p15.y > 0.0 && abs(p15.y - 1.0) > 1e-4)) {
        float2 center = p15.zw;
        float scale = p15.y > 0.0 ? max(p15.y, 0.01) : 1.0;
        float2 ld = (uv - center) / scale;
        float r2 = dot(ld, ld);
        float2 duv = center + ld * (1.0 + p15.x * 0.5 * r2);
        if (any(duv < 0.0) || any(duv > 1.0)) return float4(0.0, 0.0, 0.0, 1.0);
        uv = duv;
    }
    float3 base;
    if (p5.x > 0) {   // chromatic aberration: edge-weighted radial R/B shift keeps screen center sharp
        float2 off = uv - 0.5;
        float2 dir = off * (0.35 + 1.65 * dot(off, off)) * p5.x * 0.025;
        base = float3(
            hdrTex.SampleLevel(samPostLin, saturate(uv + dir), 0).r,
            hdrTex.SampleLevel(samPostLin, uv, 0).g,
            hdrTex.SampleLevel(samPostLin, saturate(uv - dir), 0).b
        );
    } else {
        base = hdrTex.SampleLevel(samPostLin, uv, 0).rgb;
    }
    int3 depthPx = int3(min(uv * p9.xy, p9.xy - 1.0), 0);
    float rawD = depthTex.Load(depthPx).r;
    if (p4.x > 0) {   // camera motion blur: guard prev.w > 0 and center the blur kernel symmetrically around uv
        float3 w = WorldFromDepth(uv, rawD);
        float4 prev = mul(float4(w, 1.0), pPrevViewProj);
        if (prev.w > 1e-4) {
            float2 puv = prev.xy / prev.w * float2(0.5, -0.5) + 0.5;
            float2 vel = clamp((uv - puv) * p4.x, -0.06, 0.06);
            float3 acc = 0;
            [unroll] for (int k = 0; k < 8; ++k) {
                float t = (k / 7.0) - 0.5;
                acc += hdrTex.SampleLevel(samPostLin, saturate(uv + vel * t), 0).rgb;
            }
            base = acc / 8.0;
        }
    }
    if (p3.x > 0.5) {   // depth of field: point-loaded depth prevents silhouette ringing; sky gets full far-field CoC
        float coc = p3.w;
        if (rawD > 1e-5) {
            float3 w = WorldFromDepth(uv, rawD);
            float ld = dot(w - p7.yzw, p8.xyz);
            coc = saturate((abs(ld - p3.y) - p3.z) / max(p3.z, 1e-3)) * p3.w;
        }
        base = lerp(base, dofTex.SampleLevel(samPostLin, uv, 0).rgb, coc);
    }

    float totalExp = p0.x * PostAutoExposure();
    float3 c = max(base, 0.0) * totalExp;
    // Bloom is already in exposed space (PSBright applies exposure before thresholding).
    if (p1.w > 0.5) c += max(bloomTex.SampleLevel(samPostLin, uv, 0).rgb, 0.0) * p0.y;
    c = max(c, 0.0);
    if (p0.w > 2.5) c = AgX(c);
    else if (p0.w > 1.5) c = c / (1.0 + c);
    else if (p0.w > 0.5) c = ACES(c);
    // Color grading: filter, white balance, hue, saturation, contrast.
    c *= p6.rgb;
    c *= float3(1.0 + 0.25 * p6.w + 0.05 * p7.x, 1.0 - 0.15 * p7.x, 1.0 - 0.25 * p6.w + 0.05 * p7.x);
    if (abs(p5.w) > 0.01) c = HueShift(c, p5.w);
    float l = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = lerp(l.xxx, c, p1.x);
    // Contrast as a power around middle grey: ratios stay, darks are not pushed below black.
    if (abs(p1.y - 1.0) > 1e-3) c = 0.18 * pow(max(c, 0.0) / 0.18, max(p1.y, 0.0));
    float2 d = uv - 0.5;
    c *= pow(saturate(1.0 - p0.z * dot(d, d) * 2.2), 1.35);
    if (p5.y > 0) c += (Hash(uv * p9.xy + p5.z) - 0.5) * p5.y * 0.15;   // film grain
    c = max(c, 0.0);
    if (p14.w > 0.5) c = ApplyOutputDither(c, i.pos.xy, p5.z);
    return float4(c, 1.0);
}

// ---- particles (world-space billboards, colours already linear) ----
SamplerState samUI : register(s2);
struct PartIn { float3 pos : POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
struct PartOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
PartOut VSParticle(PartIn i) {
    PartOut o;
    o.pos = mul(mul(float4(i.pos, 1.0), world), viewProj);
    o.uv = i.uv;
    o.col = i.col;
    return o;
}
float4 PSParticle(PartOut i) : SV_Target { return albedoTex.Sample(samUI, i.uv) * i.col; }

// Particle systems: one instance per particle, its quad turned to the camera here (BillboardCB: the camera's axes).
cbuffer BillboardCB : register(b6) { float4 billboardRight; float4 billboardUp; };
struct BillboardIn { float4 centre : POSITION; float4 col : COLOR0; float angle : TEXCOORD0; uint id : SV_VertexID; };
PartOut VSParticleBillboard(BillboardIn i) {
    // Triangles 0 1 2 and 0 2 3 of the corners (-x +y), (+x +y), (+x -y), (-x -y); centre.w is half the size.
    uint k = i.id < 3 ? i.id : (i.id == 3 ? 0 : i.id - 2);
    float2 s = float2(k == 1 || k == 2 ? 1.0 : -1.0, k < 2 ? 1.0 : -1.0);
    float sn, cs;
    sincos(i.angle, sn, cs);
    float3 ax = (billboardRight.xyz * cs + billboardUp.xyz * sn) * i.centre.w;
    float3 ay = (billboardUp.xyz * cs - billboardRight.xyz * sn) * i.centre.w;
    PartOut o;
    o.pos = mul(float4(i.centre.xyz + ax * s.x + ay * s.y, 1.0), viewProj);
    o.uv = float2(0.5 + 0.5 * s.x, 0.5 - 0.5 * s.y);
    o.col = i.col;
    return o;
}

// ---- AMD FidelityFX Super Resolution 1 (FR-GFX-15): EASU upscaling and RCAS sharpening, after AMD's ffx_fsr1.h
// (MIT licence). hdrTex (t0) is the source in perceptual (sRGB-encoded) values; p2.xy = source size / output size,
// p2.zw = 1 / source size, p3.x = RCAS sharpness as exp2(-stops), p9.xy = source size in pixels.
float FsrLuma(float3 c) { return c.b * 0.5 + (c.r * 0.5 + c.g); }
float3 FsrTap(int2 p) { return hdrTex.Load(int3(clamp(p, int2(0, 0), int2(p9.xy) - 1), 0)).rgb; }
// Direction and length of the edge through one of the four nearest source pixels (bilinear weight w):
// a above, b left, c the pixel, d right, e below.
void FsrEasuSet(inout float2 dir, inout float len, float w, float a, float b, float c, float d, float e) {
    float lenX = max(abs(d - c), abs(c - b));
    float dirX = d - b;
    lenX = saturate(abs(dirX) / max(lenX, 1e-5));
    dir.x += dirX * w;
    len += lenX * lenX * w;
    float lenY = max(abs(e - c), abs(c - a));
    float dirY = e - a;
    lenY = saturate(abs(dirY) / max(lenY, 1e-5));
    dir.y += dirY * w;
    len += lenY * lenY * w;
}
// One tap of the anisotropic Lanczos-2 approximation along the edge.
void FsrEasuTap(inout float3 aC, inout float aW, float2 off, float2 dir, float2 len, float lob, float clp, float3 c) {
    float2 v = float2(off.x * dir.x + off.y * dir.y, off.x * -dir.y + off.y * dir.x) * len;
    float d2 = min(v.x * v.x + v.y * v.y, clp);
    float wB = 0.4 * d2 - 1.0;
    float wA = lob * d2 - 1.0;
    wB *= wB;
    wA *= wA;
    wB = 1.5625 * wB - 0.5625;
    float w = wB * wA;
    aC += c * w;
    aW += w;
}
float4 PSEasu(FsOut i) : SV_Target {
    // The output pixel in source pixels (centres at +0.5), split into the top-left tap and the fraction.
    float2 pp = i.pos.xy * p2.xy - 0.5;
    float2 fp = floor(pp);
    pp -= fp;
    int2 f0 = int2(fp);
    //    b c
    //  e f g h
    //  i j k l
    //    n o
    float3 b = FsrTap(f0 + int2(0, -1)), c = FsrTap(f0 + int2(1, -1));
    float3 e = FsrTap(f0 + int2(-1, 0)), f = FsrTap(f0), g = FsrTap(f0 + int2(1, 0)), h = FsrTap(f0 + int2(2, 0));
    float3 ii = FsrTap(f0 + int2(-1, 1)), j = FsrTap(f0 + int2(0, 1)), k = FsrTap(f0 + int2(1, 1)), l = FsrTap(f0 + int2(2, 1));
    float3 n = FsrTap(f0 + int2(0, 2)), o = FsrTap(f0 + int2(1, 2));
    float bL = FsrLuma(b), cL = FsrLuma(c), eL = FsrLuma(e), fL = FsrLuma(f), gL = FsrLuma(g), hL = FsrLuma(h);
    float iL = FsrLuma(ii), jL = FsrLuma(j), kL = FsrLuma(k), lL = FsrLuma(l), nL = FsrLuma(n), oL = FsrLuma(o);
    float2 dir = 0.0;
    float len = 0.0;
    FsrEasuSet(dir, len, (1.0 - pp.x) * (1.0 - pp.y), bL, eL, fL, gL, jL);
    FsrEasuSet(dir, len, pp.x * (1.0 - pp.y), cL, fL, gL, hL, kL);
    FsrEasuSet(dir, len, (1.0 - pp.x) * pp.y, fL, iL, jL, kL, nL);
    FsrEasuSet(dir, len, pp.x * pp.y, gL, jL, kL, lL, oL);
    // Normalized direction (x axis when there is none); the length shapes the kernel's stretch and lobe.
    float dirR = dir.x * dir.x + dir.y * dir.y;
    bool zero = dirR < 1.0 / 32768.0;
    dir = zero ? float2(1.0, 0.0) : dir * rsqrt(dirR);
    len = len * 0.5;
    len *= len;
    float stretch = (dir.x * dir.x + dir.y * dir.y) / max(abs(dir.x), abs(dir.y));
    float2 len2 = float2(1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len);
    float lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
    float clp = 1.0 / lob;
    float3 aC = 0.0;
    float aW = 0.0;
    FsrEasuTap(aC, aW, float2(0.0, -1.0) - pp, dir, len2, lob, clp, b);
    FsrEasuTap(aC, aW, float2(1.0, -1.0) - pp, dir, len2, lob, clp, c);
    FsrEasuTap(aC, aW, float2(-1.0, 1.0) - pp, dir, len2, lob, clp, ii);
    FsrEasuTap(aC, aW, float2(0.0, 1.0) - pp, dir, len2, lob, clp, j);
    FsrEasuTap(aC, aW, float2(0.0, 0.0) - pp, dir, len2, lob, clp, f);
    FsrEasuTap(aC, aW, float2(-1.0, 0.0) - pp, dir, len2, lob, clp, e);
    FsrEasuTap(aC, aW, float2(1.0, 1.0) - pp, dir, len2, lob, clp, k);
    FsrEasuTap(aC, aW, float2(2.0, 1.0) - pp, dir, len2, lob, clp, l);
    FsrEasuTap(aC, aW, float2(2.0, 0.0) - pp, dir, len2, lob, clp, h);
    FsrEasuTap(aC, aW, float2(1.0, 0.0) - pp, dir, len2, lob, clp, g);
    FsrEasuTap(aC, aW, float2(1.0, 2.0) - pp, dir, len2, lob, clp, o);
    FsrEasuTap(aC, aW, float2(0.0, 2.0) - pp, dir, len2, lob, clp, n);
    // No ringing: within the range of the four nearest source pixels.
    float3 mn = min(min(f, g), min(j, k));
    float3 mx = max(max(f, g), max(j, k));
    return float4(clamp(aC / aW, mn, mx), 1.0);
}
float4 PSRcas(FsOut i) : SV_Target {
    //    b
    //  d e f
    //    h
    int2 sp = int2(i.pos.xy);
    float3 b = FsrTap(sp + int2(0, -1)), d = FsrTap(sp + int2(-1, 0)), e = FsrTap(sp), f = FsrTap(sp + int2(1, 0));
    float3 h = FsrTap(sp + int2(0, 1));
    float bL = FsrLuma(b), dL = FsrLuma(d), eL = FsrLuma(e), fL = FsrLuma(f), hL = FsrLuma(h);
    // Less sharpening on noise.
    float nz = 0.25 * (bL + dL + fL + hL) - eL;
    float range = max(max(max(bL, dL), max(eL, fL)), hL) - min(min(min(bL, dL), min(eL, fL)), hL);
    nz = saturate(abs(nz) / max(range, 1e-5));
    nz = -0.5 * nz + 1.0;
    // The largest negative lobe that does not clip, per channel.
    float3 mn4 = min(min(b, d), min(f, h));
    float3 mx4 = max(max(b, d), max(f, h));
    float3 hitMin = mn4 / max(4.0 * mx4, 1e-5);
    float3 hitMax = (1.0 - mx4) / min(4.0 * mn4 - 4.0, -1e-5);
    float3 lobeRGB = max(-hitMin, hitMax);
    float lobe = max(-(0.25 - 1.0 / 16.0), min(max(lobeRGB.r, max(lobeRGB.g, lobeRGB.b)), 0.0)) * p3.x * nz;
    return float4((lobe * (b + d + f + h) + e) / (4.0 * lobe + 1.0), 1.0);
}

// ---- sprites and tiles lit by 2D lights (FR-GFX-16, backlog 2D-4) ----
// Light2DCB holds counts and the combined lit sorting-layer mask; per-light records live in l2dData (t25, 6 float4
// texels per light row: pos, color, shape, dir, layers, vol/bounds) and freeform polygon vertices live in l2dPolyTex
// (t26, 256 points per row), removing the old 16-light / 256-point constant-buffer caps on all backends incl. WebGL 2.
// The batch's ObjectCB tint carries x: sorting layer index, y: shadow caster id (0: none), z: 1 with normal map,
// w: 1 for unlit sprites.
cbuffer Light2DCB : register(b5) {
    float4 l2dCount;        // x lights, y shadow map bins, z shadow rows, w cookie slots
    float4 l2dLit;          // sorting layers some light targets, 8 bits per component (layers 0..31)
    float4 l2dRc;           // x: 1 when screen-space 2D Radiance Cascades GI (t36) is bound
};
Texture2D<float4> l2dData : register(t25);
Texture2D<float2> l2dPolyTex : register(t26);
// Per light row, per angle bin: nearest occluder distance / outer radius, its caster id (read with Load).
Texture2D<float2> l2dShadow : register(t27);
Texture2D l2dCookie0 : register(t28);
Texture2D l2dCookie1 : register(t29);
Texture2D l2dCookie2 : register(t30);
Texture2D l2dCookie3 : register(t31);
Texture2D l2dCookie4 : register(t32);
Texture2D l2dCookie5 : register(t33);
Texture2D l2dCookie6 : register(t34);
Texture2D l2dCookie7 : register(t35);
Texture2D l2dRcGi : register(t36);
struct SpriteIn { float3 pos : POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; float4 axis : TEXCOORD1; };
struct SpriteOut {
    float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; float4 axis : TEXCOORD1; float3 wpos : TEXCOORD2;
};
SpriteOut VSSprite(SpriteIn i) {
    SpriteOut o;
    float4 wp = mul(float4(i.pos, 1.0), world);
    o.pos = mul(wp, viewProj);
    o.uv = i.uv;
    o.col = i.col;
    o.axis = float4(mul(float4(i.axis.xy, 0.0, 0.0), world).xy, i.axis.zw);
    o.wpos = wp.xyz;
    return o;
}
// Bit `layer` of a mask with 8 bits per component.
bool L2DBit(float4 mask, float layer) {
    int l = (int)layer;
    float c = mask[clamp(l / 8, 0, 3)];
    return fmod(floor(c / exp2((float)(l % 8))), 2.0) >= 1.0;
}
float L2DShadowRow(int row, float2 d, float r, float outer, float caster) {
    float bins = l2dCount.y;
    float u = (atan2(d.y, d.x) / 6.2831853 + 0.5) * bins;
    float dist = r / max(outer, 1e-4);
    float s = 0.0;
    [unroll] for (int t = -1; t <= 1; t++) {
        int bin = ((int)floor(u) + t + (int)bins) % (int)bins;
        float2 m = l2dShadow.Load(int3(bin, row, 0));
        bool own = caster > 0.5 && abs(m.y - caster) < 0.5;
        s += (!own && dist > m.x + 0.01) ? 1.0 : 0.0;
    }
    return s / 3.0;
}
float2 L2DPoint(int e) {
    return l2dPolyTex.Load(int3(e % 256, e / 256, 0));
}
// Freeform light at p: 1 inside its polygon, fading with the distance to it over the falloff size outside.
float L2DFreeform(float4 shape, float falloffExp, float2 p) {
    int first = (int)shape.x;
    int n = (int)shape.y;
    float dmin = 1e9;
    bool inside = false;
    float2 b = L2DPoint(first + n - 1);
    for (int i = 0; i < n; i++) {
        float2 a = L2DPoint(first + i);
        float2 ab = b - a;
        float t = saturate(dot(p - a, ab) / max(dot(ab, ab), 1e-8));
        dmin = min(dmin, length(p - a - ab * t));
        if ((a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y)) inside = !inside;
        b = a;
    }
    if (inside) return 1.0;
    float size = shape.z;
    return size > 1e-4 ? pow(1.0 - saturate(dmin / size), falloffExp) : 0.0;
}
float4 L2DCookie(float slot, float2 uv) {
    if (slot < 0.5) return l2dCookie0.Sample(samUI, uv);
    if (slot < 1.5) return l2dCookie1.Sample(samUI, uv);
    if (slot < 2.5) return l2dCookie2.Sample(samUI, uv);
    if (slot < 3.5) return l2dCookie3.Sample(samUI, uv);
    if (slot < 4.5) return l2dCookie4.Sample(samUI, uv);
    if (slot < 5.5) return l2dCookie5.Sample(samUI, uv);
    if (slot < 6.5) return l2dCookie6.Sample(samUI, uv);
    return l2dCookie7.Sample(samUI, uv);
}
// The light reaching a point of sorting layer `layer` with normal N (z toward the viewer).
float3 Light2DAt(float3 wpos, float3 N, bool normalMapped, float layer, float caster) {
    float3 sum = 0.0;
    int n = (int)l2dCount.x;
    for (int k = 0; k < n; k++) {
        float4 layers = l2dData.Load(int3(4, k, 0));
        if (!L2DBit(layers, layer)) continue;
        float4 pos = l2dData.Load(int3(0, k, 0));
        float type = pos.w;
        float4 col4 = l2dData.Load(int3(1, k, 0));
        float3 col = col4.rgb;
        if (type > 3.5) {   // global
            sum += col;
            continue;
        }
        float2 d = wpos.xy - pos.xy;
        float4 vol = l2dData.Load(int3(5, k, 0));
        if (vol.z > 0.0 && dot(d, d) > vol.z * vol.z) continue;
        float4 shape = l2dData.Load(int3(2, k, 0));
        float4 dir = l2dData.Load(int3(3, k, 0));
        float att = 0.0;
        if (type > 2.5) {   // point
            float r = length(d);
            float inner = shape.x;
            float outer = max(shape.y, inner + 1e-4);
            att = pow(1.0 - saturate((r - inner) / (outer - inner)), dir.z);
            float c = r > 1e-4 ? dot(d / r, dir.xy) : 1.0;
            att *= saturate((c - shape.w) / max(shape.z - shape.w, 1e-4));
            if (col4.w >= 0.0 && dir.w > 0.0 && att > 0.0) att *= 1.0 - dir.w * L2DShadowRow((int)col4.w, d, r, outer, caster);
        } else if (type < 1.5) {    // freeform
            att = L2DFreeform(shape, dir.z, wpos.xy);
            if (col4.w >= 0.0 && dir.w > 0.0 && att > 0.0) att *= 1.0 - dir.w * L2DShadowRow((int)col4.w, d, length(d), dir.x, caster);
        } else {            // sprite: its cookie over the light's rectangle
            float2 ax = dir.xy;
            float2 ay = float2(-ax.y, ax.x);
            float2 uv = float2(dot(d, ax) / shape.x, -dot(d, ay) / shape.y) * 0.5 + 0.5;
            if (any(uv < 0.0) || any(uv > 1.0)) continue;
            float4 ck = L2DCookie(shape.z, uv);
            col *= ck.rgb * ck.a;
            att = 1.0;
        }
        float h = pos.z;
        if (normalMapped && h > 0.0) att *= saturate(dot(N, normalize(float3(-d, h))));
        sum += col * att;
    }
    return sum;
}
// One exit, no early return: naga wraps an early return in a do/while(false) block, and ANGLE's [loop] on it with
// the light loop inside crashes the Direct3D shader compiler (web builds on Chrome and Edge for Windows).
float4 PSSprite(SpriteOut i) : SV_Target {
    float4 c = albedoTex.Sample(samUI, i.uv) * i.col;
    if (tint.w < 0.5 && l2dCount.x > 0.5 && L2DBit(l2dLit, tint.x)) {   // unlit flag or layer without 2D light stays unlit
        bool normalMapped = tint.z > 0.5;
        float3 N = float3(0.0, 0.0, 1.0);
        if (normalMapped) {
            // The normal map is in the sprite's space (x right, y up, flips mirror it): into the 2D world frame.
            float3 n = ZEngineUnpackNormal(normalTex.Sample(samUI, i.uv));
            float2 right = normalize(i.axis.xy);
            float2 up = float2(-right.y, right.x);
            N = normalize(float3(right * (n.x * i.axis.z) + up * (n.y * i.axis.w), max(n.z, 0.0)));
        }
        float3 lighting = Light2DAt(i.wpos, N, normalMapped, tint.x, tint.y);
        if (l2dRc.x > 0.5) {
            float4 clip = mul(float4(i.wpos, 1.0), viewProj);
            float invW = 1.0 / max(abs(clip.w), 1e-4);
            float2 rcUv = float2(clip.x * invW * 0.5 + 0.5, 0.5 - clip.y * invW * 0.5);
            lighting += l2dRcGi.SampleLevel(samUI, saturate(rcUv), 0).rgb;
        }
        c.rgb *= lighting;
    }
    return c;
}
// Additive volumetric 2D light beam & shadow pass: one quad per volumetric light (`axis.x` = light index,
// `axis.y` = volume intensity, `axis.z` = shadow volume intensity). Single exit for WebGL/ANGLE compatibility.
float4 PSLight2DVolumetric(SpriteOut i) : SV_Target {
    int k = (int)round(i.axis.x);
    float volInt = i.axis.y;
    float volShd = i.axis.z;
    float4 pos = l2dData.Load(int3(0, k, 0));
    float4 col4 = l2dData.Load(int3(1, k, 0));
    float4 shape = l2dData.Load(int3(2, k, 0));
    float4 dir = l2dData.Load(int3(3, k, 0));
    float type = pos.w;
    float3 col = col4.rgb * volInt;
    float2 d = i.wpos.xy - pos.xy;
    float att = 0.0;
    if (type > 2.5 && type < 3.5) {         // point
        float r = length(d);
        float inner = shape.x;
        float outer = max(shape.y, inner + 1e-4);
        att = pow(1.0 - saturate((r - inner) / (outer - inner)), dir.z);
        float c = r > 1e-4 ? dot(d / r, dir.xy) : 1.0;
        att *= saturate((c - shape.w) / max(shape.z - shape.w, 1e-4));
        if (col4.w >= 0.0 && volShd > 0.0 && att > 0.0) {
            att *= 1.0 - volShd * L2DShadowRow((int)col4.w, d, r, outer, 0.0);
        }
    } else if (type < 1.5) {                // freeform
        att = L2DFreeform(shape, dir.z, i.wpos.xy);
        if (col4.w >= 0.0 && volShd > 0.0 && att > 0.0) {
            att *= 1.0 - volShd * L2DShadowRow((int)col4.w, d, length(d), dir.x, 0.0);
        }
    } else if (type < 2.5) {                // sprite cookie
        float2 ax = dir.xy;
        float2 ay = float2(-ax.y, ax.x);
        float2 uv = float2(dot(d, ax) / shape.x, -dot(d, ay) / shape.y) * 0.5 + 0.5;
        if (all(uv >= 0.0) && all(uv <= 1.0)) {
            float4 ck = L2DCookie(shape.z, uv);
            col *= ck.rgb * ck.a;
            att = 1.0;
        }
    }
    return float4(col * att, 1.0);
}

// ---- UI (pixel coordinates, colours are already linear) ----
// Batched like Unity's UI Toolkit: one draw samples up to 8 textures (the vertex picks one, 255: untextured) and
// clips to a per-vertex rectangle in target pixels, so texture and clip changes don't split draws.
cbuffer UiCB : register(b3) { float2 uiScreen; float2 uiPad; };
Texture2D uiTex0 : register(t0);
Texture2D uiTex1 : register(t1);
Texture2D uiTex2 : register(t2);
Texture2D uiTex3 : register(t3);
Texture2D uiTex4 : register(t4);
Texture2D uiTex5 : register(t5);
Texture2D uiTex6 : register(t6);
Texture2D uiTex7 : register(t7);
struct UIIn { float2 pos : POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; float4 clip : TEXCOORD1; uint slot : TEXCOORD2; };
struct UIOut {
    float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0;
    nointerpolation float4 clip : TEXCOORD1; nointerpolation uint slot : TEXCOORD2;
};
UIOut VSUI(UIIn i) {
    UIOut o;
    o.pos = float4(i.pos.x / uiScreen.x * 2.0 - 1.0, 1.0 - i.pos.y / uiScreen.y * 2.0, 0.0, 1.0);
    o.uv = i.uv;
    o.col = i.col;
    o.clip = i.clip;
    o.slot = i.slot;
    return o;
}
float4 PSUI(UIOut i) : SV_Target {
    // Gradients before any branch: the slot switch samples with explicit derivatives.
    float2 dx = ddx(i.uv), dy = ddy(i.uv);
    // Same pixels as a scissor rectangle (x0, y0, x1, y1): pixel centres sit at .5.
    if (any(i.pos.xy < i.clip.xy) || any(i.pos.xy >= i.clip.zw)) discard;
    float4 t = 1.0;
    switch (i.slot & 255) {
        case 0: t = uiTex0.SampleGrad(samUI, i.uv, dx, dy); break;
        case 1: t = uiTex1.SampleGrad(samUI, i.uv, dx, dy); break;
        case 2: t = uiTex2.SampleGrad(samUI, i.uv, dx, dy); break;
        case 3: t = uiTex3.SampleGrad(samUI, i.uv, dx, dy); break;
        case 4: t = uiTex4.SampleGrad(samUI, i.uv, dx, dy); break;
        case 5: t = uiTex5.SampleGrad(samUI, i.uv, dx, dy); break;
        case 6: t = uiTex6.SampleGrad(samUI, i.uv, dx, dy); break;
        case 7: t = uiTex7.SampleGrad(samUI, i.uv, dx, dy); break;
        default: break;
    }
    // Single-channel R8 font coverage atlas: white RGB with coverage in R -> alpha.
    if ((i.slot & 512) != 0) t = float4(1.0, 1.0, 1.0, t.r);
    // A render target that reads decoded (OpenGL), drawn into a target that does not encode.
    if ((i.slot & 256) != 0) t.rgb = EncodeSrgb(t.rgb);
    return t * i.col;
}
