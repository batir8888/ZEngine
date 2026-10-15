#include "prism/Navigation.h"
#include "prism/Physics2D.h"
#include "prism/Tilemap.h"
#include "prism/UIDocument.h"
#include "prism/Engine.h"
#include "prism/Components.h"

#include "prism/Animation.h"
#include "prism/Assets.h"
#include "prism/UI.h"

namespace prism {

void PostSettings::Describe(IArchive& ar, uint32_t* overrides) {
    static const char* kTone[] = {"None", "ACES", "Reinhard"};
    auto group = [&](const char* name, Group g) {
        if (!overrides) return;
        bool on = (*overrides & g) != 0;
        ar.Bool(P(name), on);
        *overrides = on ? (*overrides | g) : (*overrides & ~g);
    };
    group("overrideExposure", kExposure);
    ar.Float(PRange("exposure", 0, 8), exposure);
    ar.Choice(P("tonemap"), tonemap, kTone, 3);
    group("overrideBloom", kBloom);
    ar.Bool(P("bloom"), bloom);
    ar.Float(PRange("bloomThreshold", 0, 8), bloomThreshold);
    ar.Float(PRange("bloomIntensity", 0, 4), bloomIntensity);
    group("overrideColorGrading", kGrading);
    ar.Float(PRange("saturation", 0, 2), saturation);
    ar.Float(PRange("contrast", 0.5f, 1.5f), contrast);
    ar.Colour(P("colorFilter"), colorFilter);
    ar.Float(PRange("hueShift", -180, 180), hueShift);
    ar.Float(PRange("temperature", -1, 1), temperature);
    ar.Float(PRange("tint", -1, 1), tint);
    group("overrideVignette", kVignette);
    ar.Float(PRange("vignette", 0, 1), vignette);
    group("overrideDepthOfField", kDof);
    ar.Bool(P("depthOfField"), dof);
    ar.Float(P("focusDistance"), focusDistance);
    ar.Float(P("focusRange"), focusRange);
    ar.Float(PRange("dofMaxBlur", 0, 1), dofMaxBlur);
    group("overrideMotionBlur", kMotion);
    ar.Bool(P("motionBlur"), motionBlur);
    ar.Float(PRange("motionBlurIntensity", 0, 2), motionBlurIntensity);
    group("overrideAmbientOcclusion", kAo);
    ar.Bool(P("ambientOcclusion"), ssao);
    ar.Float(PRange("aoRadius", 0.05f, 4), ssaoRadius);
    ar.Float(PRange("aoIntensity", 0, 2), ssaoIntensity);
    group("overrideLens", kLens);
    ar.Float(PRange("chromaticAberration", 0, 1), chromaticAberration);
    ar.Float(PRange("grain", 0, 1), grain);
}

void PostProcess::Describe(IArchive& ar) { settings.Describe(ar); }

void LODGroup::Describe(IArchive& ar) {
    PropInfo l = P("lods");
    l.hidden = true;   // edited by the LOD Group inspector
    ar.Raw(l, lods);
    ar.Bool(P("crossFade"), crossFade);
    ar.Float(PRange("fadeWidth", 0, 1), fadeWidth);
    ar.Float(P("size"), size);
}

void Volume::Describe(IArchive& ar) {
    ar.Bool(P("isGlobal"), isGlobal);
    ar.Float(P("priority"), priority);
    ar.Float(PRange("weight", 0, 1), weight);
    ar.Float(P("blendDistance"), blendDistance);
    ar.Vector(P("size"), size);
    profile.Describe(ar, &overrides);
}

PostSettings ResolvePostSettings(Scene& scene, const GameObject* camera, const Vec3& cameraPos) {
    PostSettings s;
    bool any = false;
    if (camera)
        if (auto* pp = camera->GetComponent<PostProcess>(); pp && pp->enabled) { s = pp->ToSettings(); any = true; }
    std::vector<Volume*> volumes;
    for (GameObject* go : scene.Objects()) {
        if (!go->ActiveInHierarchy()) continue;
        if (auto* v = go->GetComponent<Volume>(); v && v->enabled && v->weight > 0) volumes.push_back(v);
    }
    std::stable_sort(volumes.begin(), volumes.end(), [](Volume* a, Volume* b) { return a->priority < b->priority; });
    auto mix = [](float a, float b, float t) { return a + (b - a) * t; };
    for (Volume* v : volumes) {
        float t = std::clamp(v->weight, 0.0f, 1.0f);
        if (!v->isGlobal) {
            // Distance from the camera to the volume's box (0 inside).
            const Mat4& w = v->gameObject->transform->LocalToWorld();
            Vec3 local = w.Inverse().TransformPoint(cameraPos), h = v->size * 0.5f;
            Vec3 c{std::clamp(local.x, -h.x, h.x), std::clamp(local.y, -h.y, h.y), std::clamp(local.z, -h.z, h.z)};
            float d = Length(cameraPos - w.TransformPoint(c));
            float f = v->blendDistance > 0 ? 1.0f - std::clamp(d / v->blendDistance, 0.0f, 1.0f) : (d <= 1e-4f ? 1.0f : 0.0f);
            t *= f;
        }
        if (t <= 0) continue;
        any = true;
        const PostSettings& p = v->profile;
        uint32_t o = v->overrides;
        // Effects switched on by a volume fade in with its weight; switched off when it dominates.
        auto effect = [&](bool& on, bool target, float& amount, float targetAmount) {
            if (target && !on) { on = true; amount = targetAmount * t; }
            else if (target) amount = mix(amount, targetAmount, t);
            else if (t > 0.5f) on = false;
        };
        if (o & PostSettings::kExposure) {
            s.exposure = mix(s.exposure, p.exposure, t);
            if (t > 0.5f) s.tonemap = p.tonemap;
        }
        if (o & PostSettings::kBloom) {
            effect(s.bloom, p.bloom, s.bloomIntensity, p.bloomIntensity);
            s.bloomThreshold = mix(s.bloomThreshold, p.bloomThreshold, t);
        }
        if (o & PostSettings::kGrading) {
            s.saturation = mix(s.saturation, p.saturation, t);
            s.contrast = mix(s.contrast, p.contrast, t);
            s.colorFilter = {mix(s.colorFilter.r, p.colorFilter.r, t), mix(s.colorFilter.g, p.colorFilter.g, t),
                             mix(s.colorFilter.b, p.colorFilter.b, t), 1};
            s.hueShift = mix(s.hueShift, p.hueShift, t);
            s.temperature = mix(s.temperature, p.temperature, t);
            s.tint = mix(s.tint, p.tint, t);
        }
        if (o & PostSettings::kVignette) s.vignette = mix(s.vignette, p.vignette, t);
        if (o & PostSettings::kDof) {
            effect(s.dof, p.dof, s.dofMaxBlur, p.dofMaxBlur);
            s.focusDistance = mix(s.focusDistance, p.focusDistance, t);
            s.focusRange = mix(s.focusRange, p.focusRange, t);
        }
        if (o & PostSettings::kMotion) effect(s.motionBlur, p.motionBlur, s.motionBlurIntensity, p.motionBlurIntensity);
        if (o & PostSettings::kAo) {
            effect(s.ssao, p.ssao, s.ssaoIntensity, p.ssaoIntensity);
            s.ssaoRadius = mix(s.ssaoRadius, p.ssaoRadius, t);
        }
        if (o & PostSettings::kLens) {
            s.chromaticAberration = mix(s.chromaticAberration, p.chromaticAberration, t);
            s.grain = mix(s.grain, p.grain, t);
        }
    }
    s.enabled = any;
    return s;
}

void Camera::Describe(IArchive& ar) {
    ar.Float(PRange("fieldOfView", 1, 179), fieldOfView);
    ar.Float(P("nearClip"), nearClip);
    ar.Float(P("farClip"), farClip);
    ar.Bool(P("orthographic"), orthographic);
    ar.Float(P("orthoSize"), orthoSize);
    ar.Colour(P("background"), background);
    ar.Bool(P("useSkybox"), useSkybox);
    ar.Int(P("depth"), depth);
    PropInfo mask = P("cullingMask");
    mask.layerMask = true;
    ar.Int(mask, cullingMask);
}

Mat4 Camera::View() const {
    Transform* t = gameObject->transform;
    Vec3 p = t->Position();
    Quat r = t->Rotation();
    return Mat4::LookAtLH(p, p + r.Rotate({0, 0, 1}), r.Rotate({0, 1, 0}));
}

Mat4 Camera::Projection(float aspect) const {
    if (orthographic) return Mat4::OrthoLH(orthoSize * 2.0f * aspect, orthoSize * 2.0f, nearClip, farClip);
    return Mat4::PerspectiveFovLH(fieldOfView * kDeg2Rad, aspect, nearClip, farClip);
}

void Light::Describe(IArchive& ar) {
    static const char* kTypes[] = {"Directional", "Point", "Spot"};
    ar.Choice(P("type"), type, kTypes, 3);
    ar.Colour(P("color"), color);
    ar.Float(PRange("intensity", 0, 20), intensity);
    ar.Float(P("range"), range);
    ar.Float(PRange("spotAngle", 1, 179), spotAngle);
    ar.Bool(P("shadows"), shadows);
    ar.Float(PRange("shadowStrength", 0, 1), shadowStrength);
    ar.Float(PRange("shadowBias", 0, 4), shadowBias);
}

void MeshRenderer::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("mesh", "Mesh"), mesh);
    ar.AssetRef(PAsset("material", "Material"), material);
    ar.Colour(P("tint"), tint);
    ar.Bool(P("castShadows"), castShadows);
    ar.Bool(P("receiveShadows"), receiveShadows);
}

// ---- terrain ----------------------------------------------------------------------------------
void Terrain::Describe(IArchive& ar) {
    int oldRes = resolution;
    Vec3 oldSize = size;
    ar.Int(P("resolution"), resolution);
    ar.Vector(P("size"), size);
    ar.AssetRef(PAsset("material", "Material"), material);
    ar.AssetRef(PAsset("heightmap", "Texture"), heightmap);
    ar.Float(P("uvRepeat"), uvRepeat);
    PropInfo h = P("heights");
    h.hidden = true;
    if (!ar.Reading() && encodedRevision != revision && !data.empty()) {
        heights = Base64Encode(reinterpret_cast<const uint8_t*>(data.data()), data.size() * sizeof(uint16_t));
        encodedRevision = revision;
    }
    ar.Text(h, heights);
    if (ar.Reading()) {
        resolution = std::clamp(resolution, 3, 513);
        if (resolution != oldRes || !heights.empty()) {
            // New serialized data: rebuild from it on next use.
            data.clear();
            encodedRevision = ~0u;
        }
        (void)oldSize;
        meshDirty = true;
        ++revision;
    }
}

void Terrain::EnsureData() {
    size_t n = (size_t)resolution * (size_t)resolution;
    if (data.size() == n) return;
    data.assign(n, 0);
    if (!heights.empty()) {
        std::vector<uint8_t> raw;
        Base64Decode(heights, raw);
        if (raw.size() == n * sizeof(uint16_t)) {
            std::memcpy(data.data(), raw.data(), raw.size());
            return;
        }
    }
    if (!heightmap.empty()) {
        if (auto tex = AssetDatabase::Get().LoadTexture(heightmap); tex && tex->rgba.size() >= (size_t)tex->width * tex->height * 4) {
            for (int j = 0; j < resolution; ++j)
                for (int i = 0; i < resolution; ++i) {
                    int x = std::min(tex->width - 1, i * tex->width / resolution);
                    int y = std::min(tex->height - 1, j * tex->height / resolution);
                    uint8_t g = tex->rgba[((size_t)y * (size_t)tex->width + (size_t)x) * 4];
                    data[(size_t)j * (size_t)resolution + (size_t)i] = (uint16_t)(g * 257);
                }
            ++revision;
        }
    }
}

std::shared_ptr<Mesh> Terrain::GetMesh() {
    EnsureData();
    if (mesh && !meshDirty) return mesh;
    if (!mesh) mesh = std::make_shared<Mesh>();
    const int n = resolution;
    mesh->vertices.assign((size_t)n * (size_t)n, Vertex{});
    mesh->indices.clear();
    mesh->skin.clear();
    auto h = [&](int i, int j) {
        i = std::clamp(i, 0, n - 1);
        j = std::clamp(j, 0, n - 1);
        return (float)data[(size_t)j * (size_t)n + (size_t)i] / 65535.0f * size.y;
    };
    float dx = size.x / (float)(n - 1), dz = size.z / (float)(n - 1);
    for (int j = 0; j < n; ++j)
        for (int i = 0; i < n; ++i) {
            Vertex& v = mesh->vertices[(size_t)j * (size_t)n + (size_t)i];
            v.position = {(float)i * dx, h(i, j), (float)j * dz};
            Vec3 nrm{h(i - 1, j) - h(i + 1, j), 2.0f * dx, h(i, j - 1) - h(i, j + 1)};
            // Central differences scaled to world units (dx == dz for square cells; handles the general case).
            nrm = {(h(i - 1, j) - h(i + 1, j)) * dz, 2.0f * dx * dz, (h(i, j - 1) - h(i, j + 1)) * dx};
            v.normal = Normalize(nrm);
            v.uv = {(float)i / (float)(n - 1) * uvRepeat, (float)j / (float)(n - 1) * uvRepeat};
        }
    mesh->indices.reserve((size_t)(n - 1) * (size_t)(n - 1) * 6);
    for (int j = 0; j + 1 < n; ++j)
        for (int i = 0; i + 1 < n; ++i) {
            uint32_t p00 = (uint32_t)(j * n + i), p10 = p00 + 1, p01 = (uint32_t)((j + 1) * n + i), p11 = p01 + 1;
            // Front faces point up (+Y): clockwise as seen from above.
            mesh->indices.insert(mesh->indices.end(), {p00, p01, p10, p10, p01, p11});
        }
    mesh->RecalculateBounds();
    mesh->gpuDirty = true;
    meshDirty = false;
    return mesh;
}

float Terrain::HeightAtLocal(float x, float z) {
    EnsureData();
    const int n = resolution;
    float fx = Clamp(x / size.x, 0.0f, 1.0f) * (float)(n - 1), fz = Clamp(z / size.z, 0.0f, 1.0f) * (float)(n - 1);
    int i = std::min((int)fx, n - 2), j = std::min((int)fz, n - 2);
    float tx = fx - (float)i, tz = fz - (float)j;
    auto s = [&](int a, int b) { return (float)data[(size_t)b * (size_t)n + (size_t)a] / 65535.0f * size.y; };
    float h0 = Lerp(s(i, j), s(i + 1, j), tx), h1 = Lerp(s(i, j + 1), s(i + 1, j + 1), tx);
    return Lerp(h0, h1, tz);
}

void Terrain::Brush(float x, float z, float radius, float amount, int mode, float target) {
    EnsureData();
    const int n = resolution;
    float dx = size.x / (float)(n - 1), dz = size.z / (float)(n - 1);
    int i0 = std::max(0, (int)std::floor((x - radius) / dx)), i1 = std::min(n - 1, (int)std::ceil((x + radius) / dx));
    int j0 = std::max(0, (int)std::floor((z - radius) / dz)), j1 = std::min(n - 1, (int)std::ceil((z + radius) / dz));
    std::vector<uint16_t> src = data;   // smoothing reads the unmodified heights
    for (int j = j0; j <= j1; ++j)
        for (int i = i0; i <= i1; ++i) {
            float px = (float)i * dx - x, pz = (float)j * dz - z;
            float d = std::sqrt(px * px + pz * pz);
            if (d > radius) continue;
            float falloff = 1.0f - d / radius;
            falloff = falloff * falloff * (3.0f - 2.0f * falloff);   // smoothstep
            size_t idx = (size_t)j * (size_t)n + (size_t)i;
            float cur = (float)src[idx] / 65535.0f * size.y;
            float next = cur;
            if (mode == 0) {
                next = cur + amount * falloff;
            } else if (mode == 1) {
                float sum = 0;
                int count = 0;
                for (int b = -1; b <= 1; ++b)
                    for (int a = -1; a <= 1; ++a) {
                        int ii = std::clamp(i + a, 0, n - 1), jj = std::clamp(j + b, 0, n - 1);
                        sum += (float)src[(size_t)jj * (size_t)n + (size_t)ii] / 65535.0f * size.y;
                        ++count;
                    }
                next = Lerp(cur, sum / (float)count, Clamp(std::fabs(amount) * falloff, 0.0f, 1.0f));
            } else {
                next = Lerp(cur, target, Clamp(std::fabs(amount) * falloff, 0.0f, 1.0f));
            }
            next = Clamp(next, 0.0f, size.y);
            data[idx] = (uint16_t)std::lround(next / std::max(size.y, 1e-4f) * 65535.0f);
        }
    meshDirty = true;
    ++revision;
}

void SpriteRenderer::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("sprite", "Texture"), sprite);
    ar.Colour(P("color"), color);
    ar.Bool(P("flipX"), flipX);
    ar.Bool(P("flipY"), flipY);
    PropInfo sl = P("sortingLayer");
    sl.sortingLayer = true;
    ar.Text(sl, sortingLayer);
    ar.Int(P("sortingOrder"), sortingOrder);
    ar.Float(P("pixelsPerUnit"), pixelsPerUnit);
    ar.Int(P("columns"), columns);
    ar.Int(P("rows"), rows);
    ar.Int(P("frame"), frame);
    ar.Bool(P("pointFilter"), pointFilter);
}

void PlayableDirector::Describe(IArchive& ar) {
    static const char* kWrap[] = {"Hold", "Loop", "None"};
    static const char* kUpdate[] = {"Game Time", "Unscaled Game Time", "Manual"};
    ar.AssetRef(PAsset("timeline", "Timeline"), timeline);
    ar.Bool(P("playOnAwake"), playOnAwake);
    ar.Choice(P("wrapMode"), wrapMode, kWrap, 3);
    ar.Float(P("initialTime"), initialTime);
    ar.Choice(P("updateMode"), updateMode, kUpdate, 3);
    PropInfo b = P("bindings");
    b.hidden = true;
    ar.Raw(b, bindings);
    if (ar.Reading() && !bindings.is_object()) bindings = Json::object();
}

void PlayableDirector::RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) {
    for (auto& [k, v] : bindings.items())
        if (v.is_object() && v.contains("$ref") && v["$ref"].is_number_integer()) v["$ref"] = map(v["$ref"].get<ObjectId>());
}

void WindZone::Describe(IArchive& ar) {
    static const char* kModes[] = {"Directional", "Spherical"};
    ar.Choice(P("mode"), mode, kModes, 2);
    ar.Float(P("radius"), radius);   // spherical zones
    ar.Float(P("main"), main);
    ar.Float(P("turbulence"), turbulence);
    ar.Float(P("pulseMagnitude"), pulseMagnitude);
    ar.Float(P("pulseFrequency"), pulseFrequency);
}

std::vector<WindZone*> WindZone::Collect(Scene& scene) {
    std::vector<WindZone*> v;
    for (GameObject* go : scene.Objects())
        if (auto* w = go->GetComponent<WindZone>(); w && w->enabled && go->ActiveInHierarchy()) v.push_back(w);
    return v;
}

Vec3 WindZone::WindAt(const std::vector<WindZone*>& zones, Vec3 p, float t) {
    Vec3 total{0, 0, 0};
    for (WindZone* z : zones) {
        Transform* tr = z->gameObject->transform;
        float pulse = 1.0f + z->pulseMagnitude * std::sin(t * z->pulseFrequency * 6.2831853f * 60.0f) * 0.5f;
        // Cheap smooth turbulence: a few sines over space and time.
        Vec3 turb{std::sin(p.x * 0.37f + t * 1.7f) + std::sin(p.z * 0.23f + t * 2.3f), std::sin(p.y * 0.31f + t * 1.3f) * 0.5f,
                  std::sin(p.z * 0.41f + t * 1.9f) + std::sin(p.x * 0.29f + t * 2.9f)};
        if (z->mode == 0) {
            Vec3 dir = tr->Rotation().Rotate({0, 0, 1});
            total += dir * (z->main * pulse) + turb * (z->turbulence * 0.5f);
        } else {
            Vec3 d = p - tr->Position();
            float dist = Length(d);
            if (dist >= z->radius || z->radius <= 0) continue;
            float fall = 1.0f - dist / z->radius;
            Vec3 dir = dist > 1e-4f ? d * (1.0f / dist) : Vec3{0, 1, 0};
            total += (dir * (z->main * pulse) + turb * (z->turbulence * 0.5f)) * fall;
        }
    }
    return total;
}

void SortingGroup::Describe(IArchive& ar) {
    PropInfo sl = P("sortingLayer");
    sl.sortingLayer = true;
    ar.Text(sl, sortingLayer);
    ar.Int(P("sortingOrder"), sortingOrder);
}

// ---- particles --------------------------------------------------------------------------------
void ParticleSystem::Describe(IArchive& ar) {
    static const char* kShapes[] = {"Cone", "Sphere", "Box"};
    static const char* kBlend[] = {"Alpha", "Additive"};
    ar.Float(P("duration"), duration);
    ar.Bool(P("looping"), looping);
    ar.Bool(P("playOnAwake"), playOnAwake);
    ar.Float(P("rate"), rate);
    ar.Int(P("burst"), burst);
    ar.Int(P("maxParticles"), maxParticles);
    ar.Choice(P("shape"), shape, kShapes, 3);
    ar.Float(PRange("angle", 0, 90), angle);
    ar.Float(P("radius"), radius);
    ar.Vector(P("boxSize"), boxSize);
    ar.Float(P("lifetimeMin"), lifetimeMin);
    ar.Float(P("lifetimeMax"), lifetimeMax);
    ar.Float(P("speedMin"), speedMin);
    ar.Float(P("speedMax"), speedMax);
    ar.Float(P("sizeMin"), sizeMin);
    ar.Float(P("sizeMax"), sizeMax);
    ar.Float(P("rotationSpeed"), rotationSpeed);
    ar.Bool(P("randomRotation"), randomRotation);
    ar.Colour(P("startColor"), startColor);
    ar.Colour(P("endColor"), endColor);
    ar.Float(P("sizeEnd"), sizeEnd);
    ar.Float(P("gravity"), gravity);
    ar.Float(PRange("externalForces", 0, 5), externalForces);
    ar.Bool(P("worldSpace"), worldSpace);
    ar.AssetRef(PAsset("texture", "Texture"), texture);
    ar.Choice(P("blend"), blend, kBlend, 2);
}

float ParticleSystem::Rand() {
    // xorshift32
    rngState ^= rngState << 13;
    rngState ^= rngState >> 17;
    rngState ^= rngState << 5;
    return (float)(rngState & 0xFFFFFFu) / 16777216.0f;
}

void ParticleSystem::Play() {
    playing = true;
    systemTime = 0;
    emitAccumulator = 0;
    if (burst > 0) Emit(burst);
}

void ParticleSystem::Stop(bool clear) {
    playing = false;
    if (clear) particles.clear();
}

void ParticleSystem::Emit(int count) {
    if (!gameObject) return;
    const Transform& t = *gameObject->transform;
    Quat rot = t.Rotation();
    Vec3 origin = t.Position();
    Vec3 scale = t.LossyScale();
    for (int i = 0; i < count; ++i) {
        if ((int)particles.size() >= std::max(maxParticles, 1)) break;
        Particle p;
        // Emission position and direction in the emitter's local space (+Z is the emission axis).
        Vec3 localPos{0, 0, 0}, dir{0, 0, 1};
        if (shape == 0) {
            float a = Rand(0, 6.2831853f), r = std::sqrt(Rand()) * radius;
            localPos = {std::cos(a) * r, std::sin(a) * r, 0};
            float cone = angle * kDeg2Rad * Rand();
            float phi = Rand(0, 6.2831853f);
            dir = {std::sin(cone) * std::cos(phi), std::sin(cone) * std::sin(phi), std::cos(cone)};
        } else if (shape == 1) {
            Vec3 d{Rand(-1, 1), Rand(-1, 1), Rand(-1, 1)};
            while (Length(d) > 1.0f || Length(d) < 1e-3f) d = {Rand(-1, 1), Rand(-1, 1), Rand(-1, 1)};
            dir = Normalize(d);
            localPos = dir * radius;
        } else {
            localPos = {Rand(-0.5f, 0.5f) * boxSize.x, Rand(-0.5f, 0.5f) * boxSize.y, Rand(-0.5f, 0.5f) * boxSize.z};
            dir = {0, 0, 1};
        }
        p.lifetime = std::max(0.01f, Rand(lifetimeMin, lifetimeMax));
        float speed = Rand(speedMin, speedMax);
        p.size = Rand(sizeMin, sizeMax);
        p.rotation = randomRotation ? Rand(0, 360.0f) : 0.0f;
        p.angularVelocity = rotationSpeed * (Rand() < 0.5f ? -1.0f : 1.0f) * Rand();
        p.color0 = startColor;
        p.color1 = endColor;
        if (worldSpace) {
            p.position = origin + rot.Rotate(Mul(localPos, scale));
            p.velocity = rot.Rotate(dir) * speed;
        } else {
            p.position = localPos;
            p.velocity = dir * speed;
        }
        particles.push_back(p);
    }
}

void ParticleSystem::Simulate(float dt, const Vec3& worldGravity, const std::vector<WindZone*>* wind) {
    if (dt <= 0) return;
    if (playing) {
        systemTime += dt;
        emitAccumulator += rate * dt;
        int n = (int)emitAccumulator;
        emitAccumulator -= (float)n;
        Emit(n);
        if (systemTime >= duration) {
            if (looping) {
                systemTime -= duration;
                if (burst > 0) Emit(burst);
            } else {
                playing = false;
            }
        }
    }
    Vec3 g = worldGravity * gravity;
    bool windy = wind && !wind->empty() && externalForces != 0.0f;
    Transform* tr = gameObject ? gameObject->transform : nullptr;
    for (size_t i = 0; i < particles.size();) {
        Particle& p = particles[i];
        p.age += dt;
        if (p.age >= p.lifetime) {
            particles[i] = particles.back();
            particles.pop_back();
            continue;
        }
        p.velocity += g * dt;
        if (windy) {
            Vec3 world = worldSpace || !tr ? p.position : tr->LocalToWorld().TransformPoint(p.position);
            Vec3 w = WindZone::WindAt(*wind, world, systemTime + p.age) * externalForces;
            if (!worldSpace && tr) w = tr->Rotation().Inverse().Rotate(w);
            p.velocity += w * dt;
        }
        p.position += p.velocity * dt;
        p.rotation += p.angularVelocity * dt;
        ++i;
    }
}

void SkinnedMeshRenderer::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("mesh", "Mesh"), mesh);
    ar.AssetRef(PAsset("material", "Material"), material);
    ar.Colour(P("tint"), tint);
    ar.Bool(P("castShadows"), castShadows);
    ar.Bool(P("receiveShadows"), receiveShadows);
    PropInfo b = P("bones");
    b.hidden = true;
    ar.Raw(b, bones);
    if (ar.Reading() && !bones.is_array()) bones = Json::array();
    if (ar.Reading()) boneVersion_ = ~0ull;
}

void SkinnedMeshRenderer::RemapObjectRefs(const std::function<ObjectId(ObjectId)>& map) {
    boneVersion_ = ~0ull;
    if (!bones.is_array()) return;
    for (Json& b : bones)
        if (b.is_object() && b.contains("$ref") && b["$ref"].is_number_integer()) b["$ref"] = map(b["$ref"].get<ObjectId>());
}

const std::vector<Transform*>& SkinnedMeshRenderer::BoneTransforms() const {
    Scene* scene = gameObject ? gameObject->scene : nullptr;
    size_t count = bones.is_array() ? bones.size() : 0;
    if (scene && boneVersion_ == scene->StructureVersion() && boneTransforms_.size() == count) return boneTransforms_;
    boneTransforms_.assign(count, nullptr);
    for (size_t i = 0; i < count && scene; ++i) {
        const Json& b = bones[i];
        ObjectId id = b.is_object() && b.contains("$ref") && b["$ref"].is_number_integer() ? b["$ref"].get<ObjectId>() : 0;
        if (GameObject* bone = id ? scene->Find(id) : nullptr) boneTransforms_[i] = bone->transform;
    }
    boneVersion_ = scene ? scene->StructureVersion() : ~0ull;
    return boneTransforms_;
}

void Rigidbody::Describe(IArchive& ar) {
    ar.Float(P("mass"), mass);
    ar.Float(PRange("drag", 0, 10), drag);
    ar.Float(PRange("angularDrag", 0, 10), angularDrag);
    ar.Bool(P("useGravity"), useGravity);
    ar.Bool(P("isKinematic"), isKinematic);
    ar.Bool(P("freezeRotation"), freezeRotation);
    ar.Bool(P("continuous"), continuous);
    ar.Bool(P("freezePosX"), freezePosition[0]);
    ar.Bool(P("freezePosY"), freezePosition[1]);
    ar.Bool(P("freezePosZ"), freezePosition[2]);
    ar.Bool(P("freezeRotX"), freezeRotationAxis[0]);
    ar.Bool(P("freezeRotY"), freezeRotationAxis[1]);
    ar.Bool(P("freezeRotZ"), freezeRotationAxis[2]);
}

void MeshCollider::Describe(IArchive& ar) {
    Collider::Describe(ar);
    ar.AssetRef(PAsset("mesh", "Mesh"), mesh);
    ar.Bool(P("convex"), convex);
}

void CharacterController::Describe(IArchive& ar) {
    ar.Float(P("height"), height);
    ar.Float(P("radius"), radius);
    ar.Vector(P("center"), center);
    ar.Float(PRange("slopeLimit", 0, 89), slopeLimit);
    ar.Float(P("stepOffset"), stepOffset);
    ar.Float(P("skinWidth"), skinWidth);
}

void Joint::Describe(IArchive& ar) {
    ar.ObjectRef(P("connectedBody"), connectedBody);
    ar.Vector(P("anchor"), anchor);
    ar.Bool(P("enableCollision"), enableCollision);
}

void HingeJoint::Describe(IArchive& ar) {
    Joint::Describe(ar);
    ar.Vector(P("axis"), axis);
    ar.Bool(P("useLimits"), useLimits);
    ar.Float(PRange("minAngle", -180, 180), minAngle);
    ar.Float(PRange("maxAngle", -180, 180), maxAngle);
}

void SpringJoint::Describe(IArchive& ar) {
    Joint::Describe(ar);
    ar.Float(P("frequency"), frequency);
    ar.Float(PRange("damping", 0, 1), damping);
    ar.Float(P("minDistance"), minDistance);
    ar.Float(P("maxDistance"), maxDistance);
}

void Collider::Describe(IArchive& ar) {
    ar.Bool(P("isTrigger"), isTrigger);
    ar.Vector(P("center"), center);
    ar.Float(PRange("friction", 0, 2), friction);
    ar.Float(PRange("bounciness", 0, 1), bounciness);
}

void BoxCollider::Describe(IArchive& ar) {
    Collider::Describe(ar);
    ar.Vector(P("size"), size);
}

void SphereCollider::Describe(IArchive& ar) {
    Collider::Describe(ar);
    ar.Float(P("radius"), radius);
}

void CapsuleCollider::Describe(IArchive& ar) {
    Collider::Describe(ar);
    ar.Float(P("radius"), radius);
    ar.Float(P("height"), height);
}

void AudioSource::Describe(IArchive& ar) {
    ar.AssetRef(PAsset("clip", "Audio"), clip);
    ar.Float(PRange("volume", 0, 1), volume);
    ar.Float(PRange("pitch", 0.1f, 3), pitch);
    ar.Bool(P("loop"), loop);
    ar.Bool(P("playOnAwake"), playOnAwake);
    ar.Text(P("group"), group);
    ar.Float(PRange("spatialBlend", 0, 1), spatialBlend);
    ar.Float(P("minDistance"), minDistance);
    ar.Float(P("maxDistance"), maxDistance);
    ar.Bool(P("mute"), mute);
    ar.Int(P("priority"), priority);
    ar.Float(PRange("dopplerLevel", 0, 5), dopplerLevel);
    static const char* kRolloff[] = {"Logarithmic", "Linear", "Custom"};
    ar.Choice(P("rolloffMode"), rolloffMode, kRolloff, 3);
    PropInfo curve = P("customRolloff");
    curve.hidden = true;
    ar.Raw(curve, customRolloff);
}

void AudioReverbZone::Describe(IArchive& ar) {
    ar.Float(P("minDistance"), minDistance);
    ar.Float(P("maxDistance"), maxDistance);
    ar.Float(PRange("roomSize", 0, 1), roomSize);
    ar.Float(PRange("damping", 0, 1), damping);
    ar.Float(PRange("wet", 0, 1), wet);
}

void ScriptComponent::Describe(IArchive& ar) {
    PropInfo t = P("scriptType");
    t.hidden = true;
    ar.Text(t, scriptType);
    PropInfo f = P("fields");
    f.hidden = true;
    ar.Raw(f, fields);
    if (ar.Reading() && !fields.is_object()) fields = Json::object();
}

void AddPrimitiveCollider(GameObject& go, const std::string& m) {
    if (m == "Cube") {
        go.AddComponent("BoxCollider");
    } else if (m == "Sphere") {
        go.AddComponent("SphereCollider");
    } else if (m == "Capsule") {
        go.AddComponent("CapsuleCollider");
    } else if (m == "Cylinder") {
        auto* c = static_cast<CapsuleCollider*>(go.AddComponent("CapsuleCollider"));
        c->radius = 0.5f;
        c->height = 2.0f;
    } else if (m == "Plane") {
        auto* b = static_cast<BoxCollider*>(go.AddComponent("BoxCollider"));
        b->size = {10, 0.02f, 10};
    } else if (m == "Quad") {
        auto* b = static_cast<BoxCollider*>(go.AddComponent("BoxCollider"));
        b->size = {1, 1, 0.02f};
    }
}

void RegisterBuiltinComponents() {
    static bool done = false;
    if (done) return;
    done = true;
    ComponentRegistry::Register<Transform>("Transform", false);
    RegisterNavigationComponents();
    RegisterPhysics2DComponents();
    RegisterTilemapComponents();
    RegisterUIDocumentComponents();
    ComponentRegistry::Register<Camera>("Camera");
    ComponentRegistry::Register<Light>("Light");
    ComponentRegistry::Register<PostProcess>("PostProcess");
    ComponentRegistry::Register<Volume>("Volume");
    ComponentRegistry::Register<LODGroup>("LODGroup");
    ComponentRegistry::Register<MeshRenderer>("MeshRenderer");
    ComponentRegistry::Register<SkinnedMeshRenderer>("SkinnedMeshRenderer", false);
    ComponentRegistry::Register<Rigidbody>("Rigidbody");
    ComponentRegistry::Register<BoxCollider>("BoxCollider");
    ComponentRegistry::Register<SphereCollider>("SphereCollider");
    ComponentRegistry::Register<CapsuleCollider>("CapsuleCollider");
    ComponentRegistry::Register<Terrain>("Terrain");
    ComponentRegistry::Register<SpriteRenderer>("SpriteRenderer");
    ComponentRegistry::Register<SortingGroup>("SortingGroup");
    ComponentRegistry::Register<WindZone>("WindZone");
    ComponentRegistry::Register<PlayableDirector>("PlayableDirector");
    ComponentRegistry::Register<ParticleSystem>("ParticleSystem");
    ComponentRegistry::Register<MeshCollider>("MeshCollider");
    ComponentRegistry::Register<CharacterController>("CharacterController");
    ComponentRegistry::Register<FixedJoint>("FixedJoint");
    ComponentRegistry::Register<HingeJoint>("HingeJoint");
    ComponentRegistry::Register<SpringJoint>("SpringJoint");
    ComponentRegistry::Register<AudioSource>("AudioSource");
    ComponentRegistry::Register<AudioListener>("AudioListener");
    ComponentRegistry::Register<AudioReverbZone>("AudioReverbZone");
    ComponentRegistry::Register<Animator>("Animator");
    RegisterUIComponents();
    ComponentRegistry::Register<ScriptComponent>("Script", false);  // added through the script picker
}

}  // namespace prism
