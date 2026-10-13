// Prism Engine — shader assets (FR-GFX-04).
//
// A .shader file declares material properties, render states and one HLSL program:
//
//   Shader "Custom/Dissolve"
//   Properties {
//       _Color ("Tint", Color) = (1, 1, 1, 1)
//       _MainTex ("Albedo", 2D) = "white" {}
//       _Amount ("Amount", Range(0, 1)) = 0.5
//       _Speed ("Speed", Float) = 1
//       _Offset ("Offset", Vector) = (0, 0, 0, 0)
//   }
//   Cull Back      Off | Front | Back
//   ZWrite On      On | Off
//   ZTest LEqual   LEqual | Always
//   Blend Off      Off | Alpha | Additive | Premultiplied
//   Queue Geometry Geometry | AlphaTest | Transparent | <number>
//   HLSLPROGRAM
//   #pragma vertex vert
//   #pragma fragment frag
//   #pragma multi_compile _ GLOW_ON
//   #include "Prism.hlsl"            // engine inputs, transforms, lighting, shadows, fog, time
//   #include "Assets/Shaders/Common.hlsl"
//   ...
//   ENDHLSL
//
// Properties become a constant buffer (one float4 slot each) and textures t4.. with samplers s4..; a texture
// property also gets <name>_ST (tiling xy, offset zw). Keywords from multi_compile / shader_feature select variants,
// compiled on first use. .compute files hold compute kernels: `#pragma kernel CSMain`.
#pragma once

#include <map>
#include <set>

#include "prism/Core.h"
#include "prism/Math.h"

namespace prism {

struct ShaderProperty {
    enum Type { Float, Range, Int, Color, Vector, Texture };
    std::string name, display;
    Type type = Float;
    float min = 0, max = 1;
    float value[4] = {0, 0, 0, 0};
    std::string texture = "white";   // default texture: white, black, gray, bump
};

struct ShaderAsset {
    std::string name, path;   // display name ("Custom/Dissolve"), project-relative file
    std::vector<ShaderProperty> properties;
    int cull = 2;             // 0 off, 1 front, 2 back
    bool zwrite = true;
    int ztest = 0;            // 0 less-equal, 1 always
    int blend = 0;            // 0 off, 1 alpha, 2 additive, 3 premultiplied
    int queue = 2000;
    std::string vertexEntry = "vert", fragmentEntry = "frag";
    std::vector<std::vector<std::string>> keywordSets;   // each set: one keyword is active ("_" = none)
    std::string program;      // HLSL between HLSLPROGRAM and ENDHLSL (pragmas removed)
    int programLine = 1;      // line of the program in the file (for error messages)
    std::vector<std::string> errors;
    std::string source;       // the whole file (for shader graphs: the generated code)

    bool Transparent() const { return blend != 0 || queue >= 2500; }
    // Every keyword that selects a variant.
    std::set<std::string> Keywords() const;
    // Active keywords for a material: per set, the first enabled one (or the set's default).
    std::vector<std::string> ResolveKeywords(const std::set<std::string>& enabled) const;
    // Constant buffer and texture declarations prepended to the program.
    std::string GeneratedHeader() const;
    int CBufferFloats() const;          // size of the property constant buffer in floats
    int PropertySlot(const std::string& name) const;   // float4 slot of a property (textures: their _ST), -1 if unknown
    int TextureIndex(const std::string& name) const;   // 0-based texture slot (t4 + index), -1 if not a texture

    static bool Parse(const std::string& text, const std::string& path, ShaderAsset& out);
};

struct ComputeShaderAsset {
    std::string path;
    std::vector<std::string> kernels;
    std::string source;
    std::vector<std::string> errors;
    static bool Parse(const std::string& text, const std::string& path, ComputeShaderAsset& out);
};

// Global shader state (Shader.EnableKeyword / Shader.SetGlobalFloat ...).
struct ShaderGlobals {
    static std::set<std::string>& Keywords();
    static std::map<std::string, Vec4>& Values();
    static uint64_t& Version();
};

// The engine include (FrameCB, ObjectCB, transforms, lighting, shadows, fog, _Time) used by #include "Prism.hlsl".
const char* PrismShaderLibrary();
// Resolves an #include: "Prism.hlsl", project paths ("Assets/...", "Packages/...") or paths relative to `fromFile`.
bool ResolveShaderInclude(const std::string& name, const std::string& fromFile, std::string& text, std::string& resolvedPath);

}  // namespace prism
