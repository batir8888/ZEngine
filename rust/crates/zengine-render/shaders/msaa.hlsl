// Hardware multisample coverage, resolved in linear space. Reversed Z keeps the closest sample.
Texture2DMS<float4, 4> sceneColor : register(t0);
Texture2DMS<float, 4> sceneDepth : register(t1);
float4 VSResolve4(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
float4 PSResolve4(float4 pos : SV_Position, out float depth : SV_Depth) : SV_Target {
    float4 color = 0;
    depth = 0;
    [unroll] for (int i = 0; i < 4; ++i) {
        color += sceneColor.Load(int2(pos.xy), i);
        depth = max(depth, sceneDepth.Load(int2(pos.xy), i));
    }
    return color * 0.25;
}
