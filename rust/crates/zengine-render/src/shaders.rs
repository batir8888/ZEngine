//! Shader assets of a project: parsed `.shader` files and compiled shader graphs, reloaded when the file (or a
//! sub graph a graph calls) changes, plus in-memory shaders for editor previews.
//!
//! Port of AssetDatabase::LoadShader / ShaderStamp / LoadComputeShader of the C++ engine (the asset database
//! does not know shader types in Rust; it supplies paths and file stamps).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use zengine_assets::{AssetDatabase, AssetType};
use zengine_core::{Json, files};

use crate::shader::{ComputeShaderAsset, ShaderAsset};
use crate::shadergraph::{ShaderGraph, database_loader, generate_shader};

/// Built-in 4-layer RGBA splatmap PBR shader reference used automatically by multi-layer `Terrain` components.
pub const BUILTIN_TERRAIN_SPLAT_REF: &str = "builtin:TerrainSplat";

const TERRAIN_SPLAT_SHADER: &str = r#"Shader "ZEngine/TerrainSplat" {
    Properties {
        _SplatMap ("Splat Map (RGBA)", 2D) = "white" {}
        _Layer0Albedo ("Layer 0 Albedo", 2D) = "white" {}
        _Layer1Albedo ("Layer 1 Albedo", 2D) = "white" {}
        _Layer2Albedo ("Layer 2 Albedo", 2D) = "white" {}
        _Layer3Albedo ("Layer 3 Albedo", 2D) = "white" {}
        _Layer0Normal ("Layer 0 Normal", 2D) = "bump" {}
        _Layer1Normal ("Layer 1 Normal", 2D) = "bump" {}
        _Layer2Normal ("Layer 2 Normal", 2D) = "bump" {}
        _Layer3Normal ("Layer 3 Normal", 2D) = "bump" {}
        _LayerTile ("Layer Tile Repeats", Vector) = (20, 20, 20, 20)
        _LayerRoughness ("Layer Roughness", Vector) = (0.85, 0.80, 0.78, 0.72)
        _LayerMetallic ("Layer Metallic", Vector) = (0, 0, 0, 0)
        _UvRepeat ("Terrain Base UV Repeat", Float) = 25.0
        _AntiTilingParams ("Anti-Tiling (Strength, MacroScale, MacroStrength, 0)", Vector) = (0, 0.15, 0, 0)
        _SlopeParams ("Slope Blend (Strength, Start, End, Layer)", Vector) = (0, 0.35, 0.65, 2)
        _HeightParams ("Height Blend (Strength, Start, End, Layer)", Vector) = (0, 0.6, 0.85, 3)
        _TerrainHeight ("Terrain Height", Float) = 30.0
    }
    SubShader {
        Tags { "Queue" = "Geometry" "RenderType" = "Opaque" }
        Pass {
            ZWrite On
            ZTest LEqual
            Cull Back
            HLSLPROGRAM
            #pragma vertex VS
            #pragma fragment PS
            #include "ZEngine.hlsl"

            struct VSIn {
                float3 pos : POSITION;
                float3 nrm : NORMAL;
                float2 uv  : TEXCOORD0;
            };
            struct VSOut {
                float4 pos    : SV_Position;
                float3 wpos   : TEXCOORD0;
                float3 wnrm   : TEXCOORD1;
                float2 uv     : TEXCOORD2;
                float  localH : TEXCOORD3;
            };

            VSOut VS(VSIn v) {
                VSOut o;
                float4 wp = mul(float4(v.pos, 1.0), world);
                o.pos    = mul(wp, viewProj);
                o.wpos   = wp.xyz;
                o.wnrm   = normalize(mul(v.nrm, (float3x3)worldInvT));
                o.uv     = v.uv;
                o.localH = v.pos.y;
                return o;
            }

            float3 DecodeTerrainNormal(float3 enc) {
                float2 xy = enc.xy * 2.0 - 1.0;
                return float3(xy, sqrt(saturate(1.0 - dot(xy, xy))));
            }

            float2 TerrainHash22(float2 p) {
                float3 p3 = frac(float3(p.xyx) * float3(0.1031, 0.1030, 0.0973));
                p3 += dot(p3, p3.yzx + 33.33);
                return frac((p3.xx + p3.yz) * p3.zy);
            }

            float2 TerrainRotate2D(float2 v, float angle) {
                float s = sin(angle);
                float c = cos(angle);
                return float2(c * v.x - s * v.y, s * v.x + c * v.y);
            }

            float4 TerrainLayerMask(float idx) {
                float i = floor(clamp(idx, 0.0, 3.0) + 0.5);
                return float4(
                    i < 0.5 ? 1.0 : 0.0,
                    (i >= 0.5 && i < 1.5) ? 1.0 : 0.0,
                    (i >= 1.5 && i < 2.5) ? 1.0 : 0.0,
                    i >= 2.5 ? 1.0 : 0.0
                );
            }

            struct TerrainLattice {
                float2 uv0;
                float2 uv1;
                float2 uv2;
                float ang0;
                float ang1;
                float ang2;
                float3 w;
            };

            TerrainLattice ComputeTerrainLattice(float2 uv) {
                // Skewed 2D triangle lattice: 3 isotropic rotated/offset taps with seamless boundaries.
                float2 skewed = float2(uv.x + 0.57735027 * uv.y, 1.15470054 * uv.y);
                float2 baseId = floor(skewed);
                float2 f = frac(skewed);
                float upper = f.x > f.y ? 1.0 : 0.0;
                float2 v0 = baseId;
                float2 v1 = baseId + float2(upper, 1.0 - upper);
                float2 v2 = baseId + float2(1.0, 1.0);
                float3 bw = upper > 0.5
                    ? float3(1.0 - f.x, f.x - f.y, f.y)
                    : float3(1.0 - f.y, f.y - f.x, f.x);
                bw = bw * bw * bw;
                bw /= max(bw.x + bw.y + bw.z, 1e-5);

                float2 h0 = TerrainHash22(v0);
                float2 h1 = TerrainHash22(v1);
                float2 h2 = TerrainHash22(v2);

                TerrainLattice L;
                L.ang0 = h0.x * 6.2831853;
                L.ang1 = h1.x * 6.2831853;
                L.ang2 = h2.x * 6.2831853;
                L.uv0 = TerrainRotate2D(uv, L.ang0) + h0;
                L.uv1 = TerrainRotate2D(uv, L.ang1) + h1;
                L.uv2 = TerrainRotate2D(uv, L.ang2) + h2;
                L.w = bw;
                return L;
            }

            float4 PS(VSOut i) : SV_Target {
                float2 splatUv = saturate(i.uv / max(_UvRepeat, 1e-4));
                float4 w = _SplatMap.Sample(sampler_SplatMap, splatUv);
                float wSum = w.r + w.g + w.b + w.a;
                w = wSum > 1e-4 ? (w / wSum) : float4(1.0, 0.0, 0.0, 0.0);

                float3 N = normalize(i.wnrm);
                float slopeAmt = saturate(_SlopeParams.x);
                if (slopeAmt > 1e-4) {
                    float slope = 1.0 - saturate(N.y);
                    float s0 = _SlopeParams.y;
                    float s1 = max(_SlopeParams.z, s0 + 1e-4);
                    float sMask = smoothstep(s0, s1, slope) * slopeAmt;
                    w = lerp(w, TerrainLayerMask(_SlopeParams.w), sMask);
                }
                float heightAmt = saturate(_HeightParams.x);
                if (heightAmt > 1e-4) {
                    float h01 = saturate(i.localH / max(_TerrainHeight, 1e-4));
                    float h0 = _HeightParams.y;
                    float h1 = max(_HeightParams.z, h0 + 1e-4);
                    float hMask = smoothstep(h0, h1, h01) * heightAmt;
                    w = lerp(w, TerrainLayerMask(_HeightParams.w), hMask);
                }
                float wNorm = w.r + w.g + w.b + w.a;
                w = wNorm > 1e-4 ? (w / wNorm) : float4(1.0, 0.0, 0.0, 0.0);

                // Compute UVs and screen-space gradients unconditionally before layer-weight branches.
                float2 uv0 = splatUv * _LayerTile.x;
                float2 uv1 = splatUv * _LayerTile.y;
                float2 uv2 = splatUv * _LayerTile.z;
                float2 uv3 = splatUv * _LayerTile.w;
                float2 dx0 = ddx(uv0), dy0 = ddy(uv0);
                float2 dx1 = ddx(uv1), dy1 = ddy(uv1);
                float2 dx2 = ddx(uv2), dy2 = ddy(uv2);
                float2 dx3 = ddx(uv3), dy3 = ddy(uv3);

                float antiTiling = saturate(_AntiTilingParams.x);
                float macroScale = max(_AntiTilingParams.y, 1e-3);
                float macroStrength = saturate(_AntiTilingParams.z);

                float3 albedo = float3(0.0, 0.0, 0.0);
                float3 tsN = float3(0.0, 0.0, 0.0);

                if (w.r > 1e-4) {
                    float3 a = float3(0.0, 0.0, 0.0);
                    float3 n = float3(0.0, 0.0, 1.0);
                    if (antiTiling > 1e-4) {
                        TerrainLattice L = ComputeTerrainLattice(uv0);
                        float3 sa = _Layer0Albedo.SampleGrad(sampler_Layer0Albedo, L.uv0, TerrainRotate2D(dx0, L.ang0), TerrainRotate2D(dy0, L.ang0)).rgb * L.w.x
                                  + _Layer0Albedo.SampleGrad(sampler_Layer0Albedo, L.uv1, TerrainRotate2D(dx0, L.ang1), TerrainRotate2D(dy0, L.ang1)).rgb * L.w.y
                                  + _Layer0Albedo.SampleGrad(sampler_Layer0Albedo, L.uv2, TerrainRotate2D(dx0, L.ang2), TerrainRotate2D(dy0, L.ang2)).rgb * L.w.z;
                        float3 n0 = DecodeTerrainNormal(_Layer0Normal.SampleGrad(sampler_Layer0Normal, L.uv0, TerrainRotate2D(dx0, L.ang0), TerrainRotate2D(dy0, L.ang0)).xyz);
                        float3 n1 = DecodeTerrainNormal(_Layer0Normal.SampleGrad(sampler_Layer0Normal, L.uv1, TerrainRotate2D(dx0, L.ang1), TerrainRotate2D(dy0, L.ang1)).xyz);
                        float3 n2 = DecodeTerrainNormal(_Layer0Normal.SampleGrad(sampler_Layer0Normal, L.uv2, TerrainRotate2D(dx0, L.ang2), TerrainRotate2D(dy0, L.ang2)).xyz);
                        n0.xy = TerrainRotate2D(n0.xy, -L.ang0);
                        n1.xy = TerrainRotate2D(n1.xy, -L.ang1);
                        n2.xy = TerrainRotate2D(n2.xy, -L.ang2);
                        float3 sn = normalize(n0 * L.w.x + n1 * L.w.y + n2 * L.w.z);
                        if (antiTiling < 0.9999) {
                            a = lerp(_Layer0Albedo.SampleGrad(sampler_Layer0Albedo, uv0, dx0, dy0).rgb, sa, antiTiling);
                            n = normalize(lerp(DecodeTerrainNormal(_Layer0Normal.SampleGrad(sampler_Layer0Normal, uv0, dx0, dy0).xyz), sn, antiTiling));
                        } else {
                            a = sa;
                            n = sn;
                        }
                    } else {
                        a = _Layer0Albedo.SampleGrad(sampler_Layer0Albedo, uv0, dx0, dy0).rgb;
                        n = DecodeTerrainNormal(_Layer0Normal.SampleGrad(sampler_Layer0Normal, uv0, dx0, dy0).xyz);
                    }
                    if (macroStrength > 1e-4) {
                        float3 ma = _Layer0Albedo.SampleGrad(sampler_Layer0Albedo, uv0 * macroScale + float2(0.37, 0.71), dx0 * macroScale, dy0 * macroScale).rgb;
                        a = lerp(a, lerp(a, ma, 0.5), macroStrength);
                    }
                    albedo += a * w.r;
                    tsN += n * w.r;
                }

                if (w.g > 1e-4) {
                    float3 a = float3(0.0, 0.0, 0.0);
                    float3 n = float3(0.0, 0.0, 1.0);
                    if (antiTiling > 1e-4) {
                        TerrainLattice L = ComputeTerrainLattice(uv1);
                        float3 sa = _Layer1Albedo.SampleGrad(sampler_Layer1Albedo, L.uv0, TerrainRotate2D(dx1, L.ang0), TerrainRotate2D(dy1, L.ang0)).rgb * L.w.x
                                  + _Layer1Albedo.SampleGrad(sampler_Layer1Albedo, L.uv1, TerrainRotate2D(dx1, L.ang1), TerrainRotate2D(dy1, L.ang1)).rgb * L.w.y
                                  + _Layer1Albedo.SampleGrad(sampler_Layer1Albedo, L.uv2, TerrainRotate2D(dx1, L.ang2), TerrainRotate2D(dy1, L.ang2)).rgb * L.w.z;
                        float3 n0 = DecodeTerrainNormal(_Layer1Normal.SampleGrad(sampler_Layer1Normal, L.uv0, TerrainRotate2D(dx1, L.ang0), TerrainRotate2D(dy1, L.ang0)).xyz);
                        float3 n1 = DecodeTerrainNormal(_Layer1Normal.SampleGrad(sampler_Layer1Normal, L.uv1, TerrainRotate2D(dx1, L.ang1), TerrainRotate2D(dy1, L.ang1)).xyz);
                        float3 n2 = DecodeTerrainNormal(_Layer1Normal.SampleGrad(sampler_Layer1Normal, L.uv2, TerrainRotate2D(dx1, L.ang2), TerrainRotate2D(dy1, L.ang2)).xyz);
                        n0.xy = TerrainRotate2D(n0.xy, -L.ang0);
                        n1.xy = TerrainRotate2D(n1.xy, -L.ang1);
                        n2.xy = TerrainRotate2D(n2.xy, -L.ang2);
                        float3 sn = normalize(n0 * L.w.x + n1 * L.w.y + n2 * L.w.z);
                        if (antiTiling < 0.9999) {
                            a = lerp(_Layer1Albedo.SampleGrad(sampler_Layer1Albedo, uv1, dx1, dy1).rgb, sa, antiTiling);
                            n = normalize(lerp(DecodeTerrainNormal(_Layer1Normal.SampleGrad(sampler_Layer1Normal, uv1, dx1, dy1).xyz), sn, antiTiling));
                        } else {
                            a = sa;
                            n = sn;
                        }
                    } else {
                        a = _Layer1Albedo.SampleGrad(sampler_Layer1Albedo, uv1, dx1, dy1).rgb;
                        n = DecodeTerrainNormal(_Layer1Normal.SampleGrad(sampler_Layer1Normal, uv1, dx1, dy1).xyz);
                    }
                    if (macroStrength > 1e-4) {
                        float3 ma = _Layer1Albedo.SampleGrad(sampler_Layer1Albedo, uv1 * macroScale + float2(0.37, 0.71), dx1 * macroScale, dy1 * macroScale).rgb;
                        a = lerp(a, lerp(a, ma, 0.5), macroStrength);
                    }
                    albedo += a * w.g;
                    tsN += n * w.g;
                }

                if (w.b > 1e-4) {
                    float3 a = float3(0.0, 0.0, 0.0);
                    float3 n = float3(0.0, 0.0, 1.0);
                    if (antiTiling > 1e-4) {
                        TerrainLattice L = ComputeTerrainLattice(uv2);
                        float3 sa = _Layer2Albedo.SampleGrad(sampler_Layer2Albedo, L.uv0, TerrainRotate2D(dx2, L.ang0), TerrainRotate2D(dy2, L.ang0)).rgb * L.w.x
                                  + _Layer2Albedo.SampleGrad(sampler_Layer2Albedo, L.uv1, TerrainRotate2D(dx2, L.ang1), TerrainRotate2D(dy2, L.ang1)).rgb * L.w.y
                                  + _Layer2Albedo.SampleGrad(sampler_Layer2Albedo, L.uv2, TerrainRotate2D(dx2, L.ang2), TerrainRotate2D(dy2, L.ang2)).rgb * L.w.z;
                        float3 n0 = DecodeTerrainNormal(_Layer2Normal.SampleGrad(sampler_Layer2Normal, L.uv0, TerrainRotate2D(dx2, L.ang0), TerrainRotate2D(dy2, L.ang0)).xyz);
                        float3 n1 = DecodeTerrainNormal(_Layer2Normal.SampleGrad(sampler_Layer2Normal, L.uv1, TerrainRotate2D(dx2, L.ang1), TerrainRotate2D(dy2, L.ang1)).xyz);
                        float3 n2 = DecodeTerrainNormal(_Layer2Normal.SampleGrad(sampler_Layer2Normal, L.uv2, TerrainRotate2D(dx2, L.ang2), TerrainRotate2D(dy2, L.ang2)).xyz);
                        n0.xy = TerrainRotate2D(n0.xy, -L.ang0);
                        n1.xy = TerrainRotate2D(n1.xy, -L.ang1);
                        n2.xy = TerrainRotate2D(n2.xy, -L.ang2);
                        float3 sn = normalize(n0 * L.w.x + n1 * L.w.y + n2 * L.w.z);
                        if (antiTiling < 0.9999) {
                            a = lerp(_Layer2Albedo.SampleGrad(sampler_Layer2Albedo, uv2, dx2, dy2).rgb, sa, antiTiling);
                            n = normalize(lerp(DecodeTerrainNormal(_Layer2Normal.SampleGrad(sampler_Layer2Normal, uv2, dx2, dy2).xyz), sn, antiTiling));
                        } else {
                            a = sa;
                            n = sn;
                        }
                    } else {
                        a = _Layer2Albedo.SampleGrad(sampler_Layer2Albedo, uv2, dx2, dy2).rgb;
                        n = DecodeTerrainNormal(_Layer2Normal.SampleGrad(sampler_Layer2Normal, uv2, dx2, dy2).xyz);
                    }
                    if (macroStrength > 1e-4) {
                        float3 ma = _Layer2Albedo.SampleGrad(sampler_Layer2Albedo, uv2 * macroScale + float2(0.37, 0.71), dx2 * macroScale, dy2 * macroScale).rgb;
                        a = lerp(a, lerp(a, ma, 0.5), macroStrength);
                    }
                    albedo += a * w.b;
                    tsN += n * w.b;
                }

                if (w.a > 1e-4) {
                    float3 a = float3(0.0, 0.0, 0.0);
                    float3 n = float3(0.0, 0.0, 1.0);
                    if (antiTiling > 1e-4) {
                        TerrainLattice L = ComputeTerrainLattice(uv3);
                        float3 sa = _Layer3Albedo.SampleGrad(sampler_Layer3Albedo, L.uv0, TerrainRotate2D(dx3, L.ang0), TerrainRotate2D(dy3, L.ang0)).rgb * L.w.x
                                  + _Layer3Albedo.SampleGrad(sampler_Layer3Albedo, L.uv1, TerrainRotate2D(dx3, L.ang1), TerrainRotate2D(dy3, L.ang1)).rgb * L.w.y
                                  + _Layer3Albedo.SampleGrad(sampler_Layer3Albedo, L.uv2, TerrainRotate2D(dx3, L.ang2), TerrainRotate2D(dy3, L.ang2)).rgb * L.w.z;
                        float3 n0 = DecodeTerrainNormal(_Layer3Normal.SampleGrad(sampler_Layer3Normal, L.uv0, TerrainRotate2D(dx3, L.ang0), TerrainRotate2D(dy3, L.ang0)).xyz);
                        float3 n1 = DecodeTerrainNormal(_Layer3Normal.SampleGrad(sampler_Layer3Normal, L.uv1, TerrainRotate2D(dx3, L.ang1), TerrainRotate2D(dy3, L.ang1)).xyz);
                        float3 n2 = DecodeTerrainNormal(_Layer3Normal.SampleGrad(sampler_Layer3Normal, L.uv2, TerrainRotate2D(dx3, L.ang2), TerrainRotate2D(dy3, L.ang2)).xyz);
                        n0.xy = TerrainRotate2D(n0.xy, -L.ang0);
                        n1.xy = TerrainRotate2D(n1.xy, -L.ang1);
                        n2.xy = TerrainRotate2D(n2.xy, -L.ang2);
                        float3 sn = normalize(n0 * L.w.x + n1 * L.w.y + n2 * L.w.z);
                        if (antiTiling < 0.9999) {
                            a = lerp(_Layer3Albedo.SampleGrad(sampler_Layer3Albedo, uv3, dx3, dy3).rgb, sa, antiTiling);
                            n = normalize(lerp(DecodeTerrainNormal(_Layer3Normal.SampleGrad(sampler_Layer3Normal, uv3, dx3, dy3).xyz), sn, antiTiling));
                        } else {
                            a = sa;
                            n = sn;
                        }
                    } else {
                        a = _Layer3Albedo.SampleGrad(sampler_Layer3Albedo, uv3, dx3, dy3).rgb;
                        n = DecodeTerrainNormal(_Layer3Normal.SampleGrad(sampler_Layer3Normal, uv3, dx3, dy3).xyz);
                    }
                    if (macroStrength > 1e-4) {
                        float3 ma = _Layer3Albedo.SampleGrad(sampler_Layer3Albedo, uv3 * macroScale + float2(0.37, 0.71), dx3 * macroScale, dy3 * macroScale).rgb;
                        a = lerp(a, lerp(a, ma, 0.5), macroStrength);
                    }
                    albedo += a * w.a;
                    tsN += n * w.a;
                }

                tsN = length(tsN) > 1e-5 ? normalize(tsN) : float3(0.0, 0.0, 1.0);
                float3 upRef = abs(N.x) < 0.99 ? float3(1.0, 0.0, 0.0) : float3(0.0, 0.0, 1.0);
                float3 T = normalize(upRef - N * dot(upRef, N));
                float3 B = cross(N, T);
                float3 worldN = normalize(T * tsN.x + B * tsN.y + N * tsN.z);

                float rough = dot(_LayerRoughness, w);
                float metal = dot(_LayerMetallic, w);
                float3 col = ZEnginePBR(albedo, metal, rough, 1.0, 0.0, worldN, i.wpos);
                return float4(ZEngineApplyFog(col, i.wpos), 1.0);
            }
            ENDHLSL
        }
    }
}
"#;

#[derive(Default)]
pub struct ShaderLibrary {
    shaders: HashMap<String, (u64, Arc<ShaderAsset>)>,
    compute: HashMap<String, (u64, Arc<ComputeShaderAsset>)>,
    /// (stamp epoch, stamp) per reference.
    stamps: HashMap<String, (u64, u64)>,
    /// Graph file stamp -> the sub graphs it calls.
    graph_deps: HashMap<String, (u64, Vec<String>)>,
    transient: HashMap<String, (u64, Arc<ShaderAsset>)>,
    /// Shaders whose passes a shader takes with UsePass (references).
    use_deps: HashMap<String, Vec<String>>,
    /// Shaders being loaded (UsePass cycles).
    loading: Vec<String>,
}

fn is_graph(path: &str) -> bool {
    path.ends_with(".shadergraph") || path.ends_with(".shadersubgraph")
}

impl ShaderLibrary {
    /// In-memory shaders (editor previews), looked up before files; `None` removes one.
    pub fn register_transient(&mut self, r: &str, shader: Option<Arc<ShaderAsset>>, version: u64) {
        match shader {
            Some(s) => self.transient.insert(r.to_owned(), (version, s)),
            None => self.transient.remove(r),
        };
    }

    /// Changes when a shader or anything it is generated from (sub graphs of a shader graph) changes. Files are
    /// checked once per stamp epoch of the asset database.
    pub fn stamp(&mut self, db: &AssetDatabase, r: &str) -> u64 {
        if let Some((v, _)) = self.transient.get(r) {
            return *v;
        }
        let epoch = db.stamp_epoch();
        if let Some(&(e, s)) = self.stamps.get(r)
            && e == epoch
        {
            return s;
        }
        let s = self.compute_stamp(db, r);
        self.stamps.insert(r.to_owned(), (epoch, s));
        s
    }

    fn compute_stamp(&mut self, db: &AssetDatabase, r: &str) -> u64 {
        let mut stamp = db.asset_file_stamp(r);
        let path = db.path_from_ref(r);
        if stamp == 0 || !is_graph(&path) {
            // The shaders it takes passes from.
            for d in self.use_deps.get(r).into_iter().flatten() {
                stamp = stamp.wrapping_mul(1099511628211) ^ db.asset_file_stamp(d);
            }
            return stamp;
        }
        // Graphs: also the sub graphs they call (recursively, at most a few levels). A graph's sub graph list
        // is parsed again only when its file changed.
        let mut todo = vec![r.to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(cur) = todo.pop() {
            if seen.len() >= 64 || !seen.insert(cur.clone()) {
                continue;
            }
            let own = if cur == r { stamp } else { db.asset_file_stamp(&cur) };
            if cur != r {
                stamp = stamp.wrapping_mul(1099511628211) ^ own;
            }
            let deps = self.graph_deps.entry(cur.clone()).or_default();
            if deps.0 != own || own == 0 {
                *deps = (own, Vec::new());
                let text = files::read_text_file(db.absolute_path(&db.path_from_ref(&cur))).unwrap_or_default();
                if let Ok(j) = serde_json::from_str::<Json>(&text) {
                    for n in j.get("nodes").and_then(Json::as_array).into_iter().flatten() {
                        if n.get("type").and_then(Json::as_str) == Some("SubGraph") {
                            let a = n.get("params").and_then(|p| p.get("asset")).and_then(Json::as_str).unwrap_or("");
                            deps.1.push(a.to_owned());
                        }
                    }
                }
            }
            todo.extend(deps.1.iter().cloned());
        }
        stamp
    }

    /// The parsed shader (errors are kept in the result); `None` when the file is missing.
    pub fn load(&mut self, db: &AssetDatabase, r: &str) -> Option<Arc<ShaderAsset>> {
        if r == BUILTIN_TERRAIN_SPLAT_REF {
            return Some(
                self.shaders
                    .entry(r.to_owned())
                    .or_insert_with(|| (1, Arc::new(ShaderAsset::parse(TERRAIN_SPLAT_SHADER, r))))
                    .1
                    .clone(),
            );
        }
        if let Some((_, s)) = self.transient.get(r) {
            return Some(s.clone());
        }
        let stamp = self.stamp(db, r);
        if stamp == 0 {
            return None;
        }
        if let Some((s, a)) = self.shaders.get(r)
            && *s == stamp
        {
            return Some(a.clone());
        }
        let path = db.path_from_ref(r);
        let text = files::read_text_file(db.absolute_path(&path)).ok()?;
        let asset = if is_graph(&path) {
            // Shader graphs are compiled to shader code first.
            match serde_json::from_str::<Json>(&text).ok().and_then(|j| ShaderGraph::from_json(&j)) {
                None => ShaderAsset {
                    path: path.clone(),
                    errors: vec![format!("{path}: not a valid shader graph")],
                    ..Default::default()
                },
                Some(g) => {
                    let stem =
                        Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let loader = database_loader(db);
                    let out = generate_shader(&g, &format!("Shader Graphs/{stem}"), &path, None, 0, &loader);
                    let mut s = ShaderAsset::parse(&out.shader_text, &path);
                    s.errors.extend(out.errors.iter().map(|e| format!("{path}: {e}")));
                    s
                }
            }
        } else {
            let mut s = ShaderAsset::parse(&text, &path);
            self.resolve_use_passes(db, r, &mut s);
            s
        };
        let a = Arc::new(asset);
        self.shaders.insert(r.to_owned(), (stamp, a.clone()));
        Some(a)
    }

    /// Replaces the UsePass placeholders of `s` (loaded from `r`) with the named passes of other shaders (found by
    /// their `Shader "..."` names among the project's shaders).
    fn resolve_use_passes(&mut self, db: &AssetDatabase, r: &str, s: &mut ShaderAsset) {
        if s.passes.iter().all(|p| p.use_pass.is_empty()) {
            self.use_deps.remove(r);
            return;
        }
        self.loading.push(r.to_owned());
        let shaders: Vec<String> = db
            .all()
            .iter()
            .filter(|a| a.asset_type == AssetType::Shader)
            .map(|a| a.guid.to_string())
            .filter(|g| !self.loading.contains(g))
            .collect();
        let mut deps = Vec::new();
        let mut passes = Vec::with_capacity(s.passes.len());
        for p in std::mem::take(&mut s.passes) {
            if p.use_pass.is_empty() {
                passes.push(p);
                continue;
            }
            let (shader_name, pass_name) = p.use_pass.rsplit_once('/').unwrap_or(("", p.use_pass.as_str()));
            let mut found = None;
            for g in &shaders {
                if let Some(other) = self.load(db, g).filter(|o| o.name == shader_name) {
                    found = other
                        .passes
                        .iter()
                        .find(|q| q.use_pass.is_empty() && q.name.eq_ignore_ascii_case(pass_name))
                        .map(|q| (g.clone(), other.clone(), q.clone()));
                    break;
                }
            }
            match found {
                Some((g, other, mut q)) => {
                    if q.origin.is_none() {
                        q.origin = Some((other.path.clone(), other.includes.clone()));
                    }
                    deps.push(g);
                    passes.push(q);
                }
                None => s.errors.push(format!("{}: UsePass \"{}\": no such shader or pass", s.path, p.use_pass)),
            }
        }
        s.passes = passes;
        s.summarize();
        self.loading.pop();
        self.use_deps.insert(r.to_owned(), deps);
    }

    /// The parsed .compute asset; reloaded when the file changes.
    pub fn load_compute(&mut self, db: &mut AssetDatabase, r: &str) -> Option<Arc<ComputeShaderAsset>> {
        let stamp = db.cached_file_stamp(r);
        if stamp == 0 {
            return None;
        }
        if let Some((s, a)) = self.compute.get(r)
            && *s == stamp
        {
            return Some(a.clone());
        }
        let path = db.path_from_ref(r);
        let text = files::read_text_file(db.absolute_path(&path)).ok()?;
        let a = Arc::new(ComputeShaderAsset::parse(&text, &path));
        self.compute.insert(r.to_owned(), (stamp, a.clone()));
        Some(a)
    }

    pub fn clear(&mut self) {
        self.use_deps.clear();
        self.shaders.clear();
        self.compute.clear();
        self.stamps.clear();
    }
}
