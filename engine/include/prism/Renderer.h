// Prism Engine — Direct3D 11 forward renderer.
#pragma once

#include <d3d11_1.h>
#include <dxgi1_2.h>
#include <wrl/client.h>

#include "prism/Assets.h"
#include "prism/Core.h"
#include "prism/Math.h"
#include "prism/Picking.h"
#include "prism/Scene.h"
#include "prism/UI.h"

namespace prism {

using Microsoft::WRL::ComPtr;

struct RenderTarget {
    int width = 0, height = 0;
    ComPtr<ID3D11Texture2D> color;
    ComPtr<ID3D11Texture2D> depth;
    ComPtr<ID3D11RenderTargetView> rtv;     // sRGB view (linear lighting, hardware gamma encode)
    ComPtr<ID3D11ShaderResourceView> srv;   // UNORM view (already encoded; ready for UI display)
    ComPtr<ID3D11DepthStencilView> dsv;
    ComPtr<ID3D11ShaderResourceView> depthSrv;   // scene depth for post-processing
    Mat4 prevViewProj;                           // last frame's camera (motion blur)
    bool hasPrev = false;
};

// Scene view draw modes (FR-SV-05).
enum class DrawMode : int {
    Shaded = 0, Wireframe = 1, ShadedWireframe = 2, Unlit = 3, LightingOnly = 4, Normals = 5, UVChecker = 6, Overdraw = 7, Mipmaps = 8
};

struct ViewParams {
    Mat4 view;
    Mat4 proj;
    Vec3 cameraPos;
    Color clearColor{0.19f, 0.30f, 0.47f, 1.0f};
    bool useSkybox = true;
    bool drawDebugLines = true;
    bool shadows = true;
    bool wireframe = false;            // same as drawMode = Wireframe
    DrawMode drawMode = DrawMode::Shaded;
    PostSettings post;                 // HDR + image effects when post.enabled
    const std::unordered_set<ObjectId>* hidden = nullptr;   // editor scene visibility: objects not drawn
    int cullingMask = -1;              // camera culling mask: objects on layers outside it are not drawn
    // Editor Scene view switches: scene lights (off: one white directional light along defaultLightDir), fog, particles.
    bool sceneLighting = true, fog = true, particles = true;
    Vec3 defaultLightDir{0.3f, -0.8f, 0.5f};
};

struct RendererStats {
    int drawCalls = 0;
    int triangles = 0;
    int objects = 0;
    int lights = 0;
    int culled = 0;    // outside the camera frustum
};

// One recorded draw (or pass) of a captured frame (frame debugger, FR-GFX-13).
struct FrameEvent {
    std::string pass, name, mesh, material, shader;
    std::string blend, depth, raster;
    int triangles = 0, vertices = 0;
};

class Renderer {
public:
    Renderer();
    ~Renderer();

    // `hwnd` may be null for a headless device (offscreen only).
    bool Init(HWND hwnd, int width, int height);
    void Shutdown();

    // --- presentation --------------------------------------------------
    void ResizeBackbuffer(int width, int height);
    void BeginBackbuffer(const float rgba[4]);  // binds and clears the swapchain
    void Present(bool vsync);

    // --- targets -------------------------------------------------------
    std::shared_ptr<RenderTarget> CreateRenderTarget(int width, int height);
    std::vector<std::weak_ptr<RenderTarget>> targets_;
    void ResizeRenderTarget(RenderTarget& rt, int width, int height);
    bool ReadbackRGBA(RenderTarget& rt, std::vector<uint8_t>& rgba);

    // Render target wrapping the swapchain back buffer (linear rendering, hardware sRGB encode).
    RenderTarget& Backbuffer();
    // Without a window (headless runs): an offscreen texture stands in for the swap chain's buffer (BeginBackbuffer,
    // Backbuffer, ReadbackBackbuffer, ResizeBackbuffer work as usual), and Present waits for the GPU to finish the
    // previous frame instead of presenting, so the CPU stays at most one frame ahead as with a swap chain.
    void UseOffscreenBackbuffer(int width, int height);
    // Copies the current back buffer contents (call before Present).
    bool ReadbackBackbuffer(std::vector<uint8_t>& rgba, int& width, int& height);

    // --- scene ---------------------------------------------------------
    void RenderScene(Scene& scene, const ViewParams& view, RenderTarget& target);
    const RendererStats& Stats() const { return stats_; }
    // Video memory this process uses on the GPU's local segment (DXGI budget query), in megabytes; 0 if unknown.
    double GpuMemoryMB() const;

    // Draws UI geometry (pixel coordinates) on top of `target`.
    void DrawUI(const UIDrawData& data, RenderTarget& target);
    // Draws UI geometry with gamma-space colours straight into the back buffer (the editor's interface).
    void DrawUIGamma(const UIDrawData& data);
    // Frame debugger: while on, the next RenderScene (+ DrawUI) of a view is recorded.
    void SetFrameCapture(bool on, int limit = -1) { capture_ = on; captureLimit_ = limit; }
    const std::vector<FrameEvent>& FrameEvents() const { return frameEvents_; }
    void RestoreStats(const RendererStats& s) { stats_ = s; }
    // ---- compute shaders (.compute assets) ----
    // The renderer whose device runs compute work (the last one initialised).
    static Renderer* Current();
    int ComputeFindKernel(const std::string& shaderRef, const std::string& kernel);   // -1 when missing / not compiled
    bool ComputeThreadGroupSize(const std::string& shaderRef, int kernel, int out[3]);
    void ComputeSetValue(const std::string& shaderRef, const std::string& name, const void* data, size_t bytes);
    void ComputeSetBuffer(const std::string& shaderRef, int kernel, const std::string& name, int buffer);
    bool ComputeDispatch(const std::string& shaderRef, int kernel, int x, int y, int z);
    int ComputeCreateBuffer(int count, int stride);
    bool ComputeSetData(int buffer, const void* data, size_t bytes, size_t offset = 0);
    bool ComputeGetData(int buffer, void* data, size_t bytes, size_t offset = 0);
    void ComputeReleaseBuffer(int buffer);
    // Last compile error of a shader asset (empty when it compiled), and dropping compiled variants.
    std::string ShaderError(const std::string& projectPath) const;
    void ReloadShaders();
    // Back-to-front drawing order of the scene's sprites (sorting groups, sorting layers, order in layer, depth).
    // SpriteRenderers and TilemapRenderers in drawing order (sorting group, sorting layer / order, then depth).
    static std::vector<class Component*> Draw2DOrder(Scene& scene, Vec3 cameraPos, Vec3 cameraForward, const struct ProjectSettings& settings);
    // Render targets and internal buffers (memory profiler).
    void MemoryItems(std::vector<MemoryItem>& out);

    // --- debug drawing (world space, cleared after each RenderScene) -----
    void DrawLine(const Vec3& a, const Vec3& b, const Color& c, bool depthTest = true);
    void DrawBox(const AABB& box, const Color& c, bool depthTest = true);
    void DrawBox(const Mat4& world, const Vec3& center, const Vec3& extents, const Color& c, bool depthTest = true);
    void DrawCircle(const Vec3& center, const Vec3& axisU, const Vec3& axisV, float radius, const Color& c, bool depthTest = true, int segments = 48);
    void DrawArrowHead(const Vec3& tip, const Vec3& dir, float length, float radius, const Color& c, bool depthTest = false);
    // Sets the queued lines aside (e.g. lines meant for another view) and brings them back later.
    void StashLines() { stashDepth_.swap(linesDepth_); stashOverlay_.swap(linesOverlay_); linesDepth_.clear(); linesOverlay_.clear(); }
    void RestoreLines() {
        linesDepth_.insert(linesDepth_.end(), stashDepth_.begin(), stashDepth_.end());
        linesOverlay_.insert(linesOverlay_.end(), stashOverlay_.begin(), stashOverlay_.end());
        stashDepth_.clear();
        stashOverlay_.clear();
    }

    // GPU view of a texture asset (created on demand), e.g. for UI thumbnails. May return null.
    ID3D11ShaderResourceView* TextureView(Texture& tex);

    ID3D11Device* Device() const { return device_.Get(); }
    ID3D11DeviceContext* Context() const { return context_.Get(); }
    int BackbufferWidth() const { return bbWidth_; }
    int BackbufferHeight() const { return bbHeight_; }

private:
    // Spot and point light shadows: one depth slice per spot light, six per point light, allocated on first use.
    static constexpr int kLocalShadowSize = 1024, kLocalShadowSlices = 16;
    struct GpuMesh;
    struct GpuTexture;
    struct LineVertex { Vec3 pos; Color color; };

    bool CreateShaders();
    bool CreateStates();
    void CreateBackbufferViews();
    GpuMesh* EnsureMesh(Mesh& mesh);
    GpuTexture* EnsureTexture(Texture& tex);
    void UpdateCB(ID3D11Buffer* cb, const void* data, size_t size);
    // Frame capture: records the events of the views rendered while it is on; drawing stops after event `limit` (>= 0).
    bool RecordEvent(FrameEvent ev);
    void Marker(const wchar_t* name);   // PIX/RenderDoc event markers; also GPU-timed into Profiler "GPU.<name>"
    void EndMarker();
    struct GpuQuery {
        ComPtr<ID3D11Query> disjoint, begin, end;
        bool pending = false;
    };
    struct GpuTimer {
        const char* track = nullptr;
        const char* cpuTrack = nullptr;   // "CPU.<pass>": time spent submitting the pass
        GpuQuery ring[8];
        int next = 0;
    };
    std::unordered_map<const wchar_t*, std::unique_ptr<GpuTimer>> gpuTimers_;
    std::vector<GpuQuery*> gpuStack_;   // null entries: the slot was still in flight, this pass is not timed
    std::vector<std::pair<const char*, std::chrono::steady_clock::time_point>> cpuStack_;
    ComPtr<ID3DUserDefinedAnnotation> annotation_;
    bool capture_ = false, capturing_ = false;
    int captureLimit_ = -1, lastPostEvent_ = -1;
    std::vector<FrameEvent> frameEvents_, recording_;
    ID3D11SamplerState* SamplerFor(const Texture& tex);   // per import settings (filter, wrap, anisotropy), cached
    bool IsHidden(const GameObject* go) const {
        return (hidden_ && hidden_->count(go->id) != 0) || ((cullingMask_ >> (go->layer & 31)) & 1) == 0 || lodHidden_.count(go->id) != 0;
    }
    void FlushLines(const ViewParams& view);
    // Directional light cascades for this view: fills the cascade constants (cascadeVP[] etc.) of the frame block.
    void RenderCascades(const ViewParams& vp, const Vec3& lightDir, const AABB& sceneBounds, void* frameCB);
    // Depth-only pass of the shadow casters into `dsv`; casters outside the sphere (when given) are skipped.
    struct DrawRec;
    // `casters`: the draws to consider (null: every draw of the frame), e.g. those within a point light's range,
    // gathered once for its six faces.
    void RenderShadowDepth(const Mat4& viewProj, ID3D11DepthStencilView* dsv, int size, const Vec3* cullCenter, float cullRadius,
                           const std::vector<const DrawRec*>* casters = nullptr);
    std::vector<const DrawRec*> lightCasters_;   // reused per local light
    bool EnsureLocalShadowMap();
    // Uploads bone matrices of a skinned renderer; returns false when the mesh cannot be skinned.
    // Renderable objects of the view being drawn: gathered once per RenderScene (renderer, mesh, material, world
    // bounds, skinning palette) and shared by the shadow passes and the main pass.
    struct DrawRec {
        GameObject* go = nullptr;
        class MeshRenderer* mr = nullptr;
        class SkinnedMeshRenderer* sm = nullptr;
        class Terrain* terrain = nullptr;
        std::shared_ptr<Mesh> mesh;
        GpuMesh* gpu = nullptr;
        std::shared_ptr<class Material> mat;     // null: default material
        AABB bounds;                             // world space (invalid: unknown, never culled)
        Color tint{1, 1, 1, 1};
        bool castShadows = false;                // shadow caster (an opaque material)
        bool receiveShadows = true;
        std::vector<Mat4> skin;                  // skinned: bone palette (bind pose * bone world)
    };
    std::vector<DrawRec> frameDraws_;

    // Sprite / tilemap / particle vertices (world space, linear colour) and texture batches of the 2D pass.
    struct SpriteVert { float x, y, z, u, v, r, g, b, a; };
    struct SpriteBatch { Texture* tex; bool point; size_t count; };
    std::vector<SpriteVert> spriteVerts_;   // CPU vertices of the sprite and particle passes (reused)
    // Rectangle tilemaps keep their quads between frames in 16x16-cell chunks (rebuilt when the tilemap, its
    // transform or the tile assets change; chunks with animated tiles every frame); chunks outside the view are
    // skipped.
    struct TileChunk {
        AABB bounds;
        std::vector<int64_t> cells;
        std::vector<SpriteVert> verts;
        std::vector<SpriteBatch> batches;
        bool animated = false;
    };
    struct TilemapCache {
        const void* map = nullptr;
        uint64_t revision = 0, tiles = 0, assets = 0, lastFrame = 0;
        float key[24] = {};            // transform, colours, anchor, cell size / gap, filter
        std::vector<std::shared_ptr<Texture>> textures;
        std::vector<TileChunk> chunks;
    };
    std::unordered_map<ObjectId, TilemapCache> tilemapCache_;
    uint64_t renderFrame_ = 0;
    void AppendTilemap(class TilemapRenderer& tr, class Tilemap& map, class Grid& grid, float now, const Vec4* frustum,
                       std::vector<SpriteVert>& verts, std::vector<SpriteBatch>& batches);
    void GatherDraws(Scene& scene);
    // Uploads the bone palette of a skinned record; false when it cannot be skinned.
    bool UploadBones(const DrawRec& rec);
    bool UploadInstances(const void* data, size_t count);   // InstanceData records (Renderer.cpp)
    std::vector<const DrawRec*> shadowBatch_;               // reused per shadow view
    std::vector<uint8_t> instanceScratch_;

    const std::unordered_set<ObjectId>* hidden_ = nullptr;   // ViewParams::hidden of the frame being drawn
    int cullingMask_ = -1;
    ComPtr<ID3D11Device> device_;
    ComPtr<ID3D11DeviceContext> context_;
    ComPtr<IDXGISwapChain1> swapchain_;
    bool allowTearing_ = false;   // flip-model swap chain that may present uncapped (Present(false))
    ComPtr<ID3D11RenderTargetView> bbRtv_;
    ComPtr<ID3D11Texture2D> bbTexture_;
    RenderTarget bbTarget_;
    bool offscreenBackbuffer_ = false;
    ComPtr<ID3D11Query> frameQueries_[2];   // offscreen pacing: end-of-frame events
    int frameQuery_ = 0;
    bool prevFrameIssued_ = false;
    int bbWidth_ = 0, bbHeight_ = 0;

    ComPtr<ID3D11VertexShader> vsMesh_, vsSky_, vsLine_, vsShadow_;
    ComPtr<ID3D11PixelShader> psMesh_, psSky_, psLine_;
    ComPtr<ID3D11InputLayout> layoutMesh_, layoutLine_;
    ComPtr<ID3D11Buffer> cbFrame_, cbObject_, cbMaterial_, cbShadow_;
    ComPtr<ID3D11RasterizerState> rsSolid_, rsNoCull_, rsWire_, rsShadow_, rsWireOverlay_;
    ComPtr<ID3D11RasterizerState> rsScissor_;   // UI batches with a clip rectangle
    ComPtr<ID3D11DepthStencilState> dsDefault_, dsLines_, dsOff_;
    ComPtr<ID3D11BlendState> bsOpaque_, bsAlpha_;
    ComPtr<ID3D11SamplerState> samLinear_;
    ComPtr<ID3D11SamplerState> samShadow_;
    ComPtr<ID3D11Texture2D> shadowTex_;
    ComPtr<ID3D11DepthStencilView> shadowDsv_[4];   // one per cascade slice
    ComPtr<ID3D11ShaderResourceView> shadowSrv_;
    ComPtr<ID3D11Texture2D> localShadowTex_;
    ComPtr<ID3D11DepthStencilView> localShadowDsv_[kLocalShadowSlices];
    ComPtr<ID3D11ShaderResourceView> localShadowSrv_;
    ComPtr<ID3D11ShaderResourceView> whiteSrv_, blackSrv_, graySrv_, bumpSrv_;
    // Custom shaders (.shader assets): compiled variants by shader + file stamp + keywords.
    struct CustomProgram;
    std::unordered_map<std::string, std::unique_ptr<CustomProgram>> programs_;
    struct ComputeState;
    struct ComputeBufferGpu;
    std::unordered_map<std::string, std::unique_ptr<ComputeState>> compute_;
    std::unordered_map<int, std::unique_ptr<ComputeBufferGpu>> computeBuffers_;
    int nextComputeBuffer_ = 1;
    ComputeState* GetCompute(const std::string& shaderRef);
    std::unordered_map<std::string, std::string> shaderErrors_;
    std::string CompileShaderVariant(const struct ShaderAsset& s, const std::vector<std::string>& keywords, const char* entry, const char* profile,
                                     ComPtr<ID3DBlob>& code);
    CustomProgram* GetProgram(const struct ShaderAsset& s, const std::string& key, const std::vector<std::string>& keywords);
    bool DrawCustom(const std::shared_ptr<struct ShaderAsset>& shader, const class Material& mat, const class MeshRenderer* mr);
    ComPtr<ID3D11Buffer> lineVb_;
    ComPtr<ID3D11VertexShader> vsUi_, vsSkinned_;
    // GPU instancing of built-in-material meshes: VSMeshInst with a per-instance vertex stream.
    ComPtr<ID3D11VertexShader> vsMeshInst_;
    ComPtr<ID3D11InputLayout> layoutMeshInst_;
    ComPtr<ID3D11Buffer> instanceVb_;
    size_t instanceCap_ = 0;
    ComPtr<ID3D11InputLayout> layoutSkinned_;
    ComPtr<ID3D11Buffer> cbBones_;
    ComPtr<ID3D11VertexShader> vsParticle_;
    ComPtr<ID3D11PixelShader> psParticle_;
    ComPtr<ID3D11InputLayout> layoutParticle_;
    ComPtr<ID3D11Buffer> particleVb_;
    // Post processing.
    ComPtr<ID3D11VertexShader> vsFull_;
    ComPtr<ID3D11PixelShader> psBright_, psBlur_, psComposite_, psSsao_;
    ComPtr<ID3D11Buffer> cbPost_;
    struct PostTarget {
        ComPtr<ID3D11Texture2D> tex;
        ComPtr<ID3D11RenderTargetView> rtv;
        ComPtr<ID3D11ShaderResourceView> srv;
        int w = 0, h = 0;
    };
    PostTarget hdr_, bloomA_, bloomB_, aoA_, aoB_, dofA_, dofB_;
    void ComputeLods(Scene& scene, const ViewParams& vp);
    std::unordered_map<ObjectId, std::pair<float, bool>> lodFade_;   // object -> (kept part, complementary)
    std::unordered_set<ObjectId> lodHidden_;
    float timeSeconds_ = 0;
    bool EnsurePostTarget(PostTarget& t, int w, int h);
    void RunPostProcess(const PostSettings& post, RenderTarget& rt, const ViewParams& vp);
    ComPtr<ID3D11BlendState> bsAdditive_;
    size_t particleVbCapacity_ = 0;
    ComPtr<ID3D11PixelShader> psUi_;
    ComPtr<ID3D11InputLayout> layoutUi_;
    ComPtr<ID3D11Buffer> cbUi_, uiVb_;
    ComPtr<ID3D11SamplerState> samUi_, samPoint_;
    std::unordered_map<uint32_t, ComPtr<ID3D11SamplerState>> samplerCache_;
    size_t uiVbCapacity_ = 0;
    size_t lineVbCapacity_ = 0;
    std::vector<LineVertex> linesDepth_, linesOverlay_;
    std::vector<LineVertex> stashDepth_, stashOverlay_;
    RendererStats stats_;
    static constexpr int kShadowSize = 2048;
    static constexpr int kShadowCascades = 4;
};

}  // namespace prism
