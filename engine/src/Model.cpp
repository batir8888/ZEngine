#include "prism/Model.h"

#include <stb/stb_image.h>

#include <cstring>

#include "prism/Components.h"

namespace prism {

namespace {

// ---- base64 ---------------------------------------------------------------------------------
bool DecodeBase64(std::string_view in, std::vector<uint8_t>& out) {
    static int8_t table[256];
    static bool init = false;
    if (!init) {
        std::memset(table, -1, sizeof(table));
        const char* chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for (int i = 0; i < 64; ++i) table[(unsigned char)chars[i]] = (int8_t)i;
        init = true;
    }
    out.clear();
    out.reserve(in.size() * 3 / 4);
    uint32_t buf = 0;
    int bits = 0;
    for (char c : in) {
        if (c == '=') break;
        int v = table[(unsigned char)c];
        if (v < 0) continue;
        buf = (buf << 6) | (uint32_t)v;
        bits += 6;
        if (bits >= 8) {
            bits -= 8;
            out.push_back((uint8_t)((buf >> bits) & 0xFF));
        }
    }
    return true;
}

std::string UrlDecode(const std::string& s) {
    std::string out;
    for (size_t i = 0; i < s.size(); ++i) {
        if (s[i] == '%' && i + 2 < s.size()) {
            out += (char)std::strtol(s.substr(i + 1, 2).c_str(), nullptr, 16);
            i += 2;
        } else {
            out += s[i];
        }
    }
    return out;
}

// ---- glTF reader ------------------------------------------------------------------------------
struct GltfReader {
    Json doc;
    std::vector<std::vector<uint8_t>> buffers;
    fs::path baseDir;
    std::string error;

    bool Fail(const std::string& e) {
        error = e;
        return false;
    }

    bool LoadBuffers(const std::vector<uint8_t>* glbBin) {
        buffers.clear();
        if (!doc.contains("buffers")) return true;
        for (const Json& b : doc["buffers"]) {
            std::vector<uint8_t> data;
            if (b.contains("uri") && b["uri"].is_string()) {
                std::string uri = b["uri"].get<std::string>();
                if (uri.rfind("data:", 0) == 0) {
                    size_t comma = uri.find(',');
                    if (comma == std::string::npos) return Fail("malformed data URI");
                    DecodeBase64(std::string_view(uri).substr(comma + 1), data);
                } else if (!ReadBinaryFile(baseDir / fs::path(Widen(UrlDecode(uri))), data)) {
                    return Fail("cannot read buffer '" + uri + "'");
                }
            } else if (glbBin) {
                data = *glbBin;
            } else {
                return Fail("buffer without data");
            }
            buffers.push_back(std::move(data));
        }
        return true;
    }

    // Raw bytes of a buffer view.
    bool View(int index, const uint8_t*& ptr, size_t& size, int& stride) const {
        if (!doc.contains("bufferViews") || index < 0 || index >= (int)doc["bufferViews"].size()) return false;
        const Json& v = doc["bufferViews"][(size_t)index];
        int buf = v.value("buffer", 0);
        if (buf < 0 || buf >= (int)buffers.size()) return false;
        size_t off = v.value("byteOffset", 0u), len = v.value("byteLength", 0u);
        if (off + len > buffers[(size_t)buf].size()) return false;
        ptr = buffers[(size_t)buf].data() + off;
        size = len;
        stride = v.value("byteStride", 0);
        return true;
    }

    // Reads an accessor into floats (normalized integer types are converted to 0..1 / -1..1).
    bool ReadFloats(int accessorIndex, std::vector<float>& out, int& comps, int* count = nullptr) const {
        if (!doc.contains("accessors") || accessorIndex < 0 || accessorIndex >= (int)doc["accessors"].size()) return false;
        const Json& a = doc["accessors"][(size_t)accessorIndex];
        std::string type = a.value("type", std::string("SCALAR"));
        comps = type == "SCALAR" ? 1 : type == "VEC2" ? 2 : type == "VEC3" ? 3 : type == "VEC4" ? 4 : type == "MAT4" ? 16 : type == "MAT3" ? 9 : 4;
        int n = a.value("count", 0);
        if (count) *count = n;
        int ct = a.value("componentType", 5126);
        bool normalized = a.value("normalized", false);
        int csize = (ct == 5120 || ct == 5121) ? 1 : (ct == 5122 || ct == 5123) ? 2 : 4;
        out.assign((size_t)n * (size_t)comps, 0.0f);
        if (!a.contains("bufferView")) return true;   // all zeros
        const uint8_t* p;
        size_t size;
        int stride;
        if (!View(a["bufferView"].get<int>(), p, size, stride)) return false;
        size_t base = a.value("byteOffset", 0u);
        size_t elem = (size_t)csize * (size_t)comps;
        size_t step = stride > 0 ? (size_t)stride : elem;
        if (n > 0 && base + step * (size_t)(n - 1) + elem > size) return false;
        for (int i = 0; i < n; ++i) {
            const uint8_t* e = p + base + step * (size_t)i;
            for (int c = 0; c < comps; ++c) {
                const uint8_t* q = e + (size_t)csize * (size_t)c;
                float v = 0;
                switch (ct) {
                    case 5126: { float f; std::memcpy(&f, q, 4); v = f; break; }
                    case 5121: v = normalized ? *q / 255.0f : (float)*q; break;
                    case 5120: { int8_t s = (int8_t)*q; v = normalized ? std::max(s / 127.0f, -1.0f) : (float)s; break; }
                    case 5123: { uint16_t s; std::memcpy(&s, q, 2); v = normalized ? s / 65535.0f : (float)s; break; }
                    case 5122: { int16_t s; std::memcpy(&s, q, 2); v = normalized ? std::max(s / 32767.0f, -1.0f) : (float)s; break; }
                    case 5125: { uint32_t s; std::memcpy(&s, q, 4); v = (float)s; break; }
                    default: break;
                }
                out[(size_t)i * (size_t)comps + (size_t)c] = v;
            }
        }
        return true;
    }

    bool ReadIndices(int accessorIndex, std::vector<uint32_t>& out) const {
        std::vector<float> f;
        int comps;
        if (!ReadFloats(accessorIndex, f, comps) || comps != 1) return false;
        out.resize(f.size());
        for (size_t i = 0; i < f.size(); ++i) out[i] = (uint32_t)f[i];
        return true;
    }
};

// Right-handed (glTF) to left-handed (engine): mirror X.
Vec3 FlipPos(float x, float y, float z) { return {-x, y, z}; }
Quat FlipRot(float x, float y, float z, float w) { return {x, -y, -z, w}; }

Mat4 FlipMatrix(const float* colMajor) {
    Mat4 m;
    std::memcpy(&m.m[0][0], colMajor, 16 * sizeof(float));   // columns of M become rows: the row-vector form of M
    const float f[4] = {-1, 1, 1, 1};
    for (int i = 0; i < 4; ++i)
        for (int j = 0; j < 4; ++j) m.m[i][j] *= f[i] * f[j];
    return m;
}

}  // namespace

std::string ModelData::NodePath(int node) const {
    std::vector<std::string> parts;
    for (int n = node; n >= 0; n = nodes[(size_t)n].parent) parts.push_back(nodes[(size_t)n].name);
    std::string out;
    for (auto it = parts.rbegin(); it != parts.rend(); ++it) out += (out.empty() ? "" : "/") + *it;
    return out;
}

std::shared_ptr<ModelData> LoadGltf(const fs::path& file, const std::string& modelRef, std::string& error) {
    std::vector<uint8_t> bytes;
    if (!ReadBinaryFile(file, bytes) || bytes.size() < 12) {
        error = "cannot read file";
        return nullptr;
    }
    GltfReader r;
    r.baseDir = file.parent_path();
    std::vector<uint8_t> glbBin;
    bool haveBin = false;
    bool isGlb = std::memcmp(bytes.data(), "glTF", 4) == 0;
    if (isGlb) {
        size_t pos = 12;
        std::string jsonText;
        while (pos + 8 <= bytes.size()) {
            uint32_t len, type;
            std::memcpy(&len, &bytes[pos], 4);
            std::memcpy(&type, &bytes[pos + 4], 4);
            pos += 8;
            if (pos + len > bytes.size()) break;
            if (type == 0x4E4F534A) jsonText.assign((const char*)&bytes[pos], len);
            else if (type == 0x004E4942 && !haveBin) { glbBin.assign(bytes.begin() + (std::ptrdiff_t)pos, bytes.begin() + (std::ptrdiff_t)(pos + len)); haveBin = true; }
            pos += (len + 3) & ~3u;
        }
        r.doc = Json::parse(jsonText, nullptr, false);
    } else {
        r.doc = Json::parse(bytes.begin(), bytes.end(), nullptr, false);
    }
    if (r.doc.is_discarded() || !r.doc.is_object()) {
        error = "not a valid glTF document";
        return nullptr;
    }
    if (!r.LoadBuffers(haveBin ? &glbBin : nullptr)) {
        error = r.error;
        return nullptr;
    }

    auto model = std::make_shared<ModelData>();
    model->name = file.stem().string();

    // ---- textures ----------------------------------------------------------------------------
    std::vector<int> imageToTexture;   // image index -> texture index in model->textures
    std::vector<std::shared_ptr<Texture>> images;
    if (r.doc.contains("images")) {
        for (const Json& im : r.doc["images"]) {
            auto tex = std::make_shared<Texture>();
            tex->name = im.value("name", std::string("Image"));
            std::vector<uint8_t> data;
            if (im.contains("uri") && im["uri"].is_string()) {
                std::string uri = im["uri"].get<std::string>();
                if (uri.rfind("data:", 0) == 0) {
                    size_t comma = uri.find(',');
                    if (comma != std::string::npos) DecodeBase64(std::string_view(uri).substr(comma + 1), data);
                } else {
                    ReadBinaryFile(r.baseDir / fs::path(Widen(UrlDecode(uri))), data);
                }
            } else if (im.contains("bufferView")) {
                const uint8_t* p;
                size_t size;
                int stride;
                if (r.View(im["bufferView"].get<int>(), p, size, stride)) data.assign(p, p + size);
            }
            if (!data.empty()) {
                int w, h, c;
                if (stbi_uc* px = stbi_load_from_memory(data.data(), (int)data.size(), &w, &h, &c, 4)) {
                    tex->width = w;
                    tex->height = h;
                    tex->rgba.assign(px, px + (size_t)w * h * 4);
                    stbi_image_free(px);
                }
            }
            if (tex->rgba.empty()) tex = nullptr;
            images.push_back(tex);
        }
    }
    if (r.doc.contains("textures")) {
        for (const Json& t : r.doc["textures"]) {
            int src = t.value("source", -1);
            std::shared_ptr<Texture> tex = (src >= 0 && src < (int)images.size()) ? images[(size_t)src] : nullptr;
            model->textures.push_back(tex);
        }
    }

    // ---- materials -----------------------------------------------------------------------------
    auto texRef = [&](int texIndex) { return modelRef + "#tex" + std::to_string(texIndex); };
    if (r.doc.contains("materials")) {
        for (const Json& mj : r.doc["materials"]) {
            auto m = std::make_shared<Material>();
            m->name = mj.value("name", std::string("Material"));
            if (mj.contains("pbrMetallicRoughness")) {
                const Json& pbr = mj["pbrMetallicRoughness"];
                if (pbr.contains("baseColorFactor") && pbr["baseColorFactor"].size() >= 4)
                    m->color = {pbr["baseColorFactor"][0].get<float>(), pbr["baseColorFactor"][1].get<float>(),
                                pbr["baseColorFactor"][2].get<float>(), pbr["baseColorFactor"][3].get<float>()};
                if (pbr.contains("baseColorTexture")) {
                    int ti = pbr["baseColorTexture"].value("index", -1);
                    if (ti >= 0 && ti < (int)model->textures.size() && model->textures[(size_t)ti]) m->albedoMap = texRef(ti);
                }
                if (mj.contains("normalTexture")) {
                    int ni = mj["normalTexture"].value("index", -1);
                    if (ni >= 0 && ni < (int)model->textures.size() && model->textures[(size_t)ni]) {
                        m->normalMap = texRef(ni);
                        m->normalScale = mj["normalTexture"].value("scale", 1.0f);
                    }
                }
                m->metallic = std::clamp(pbr.value("metallicFactor", 1.0f), 0.0f, 1.0f);
                m->roughness = std::clamp(pbr.value("roughnessFactor", 1.0f), 0.0f, 1.0f);
                if (pbr.contains("metallicRoughnessTexture")) {
                    int mi = pbr["metallicRoughnessTexture"].value("index", -1);
                    if (mi >= 0 && mi < (int)model->textures.size() && model->textures[(size_t)mi]) m->metallicRoughnessMap = texRef(mi);
                }
            }
            if (mj.contains("occlusionTexture")) {
                int oi = mj["occlusionTexture"].value("index", -1);
                if (oi >= 0 && oi < (int)model->textures.size() && model->textures[(size_t)oi]) {
                    m->occlusionMap = texRef(oi);
                    m->occlusionStrength = std::clamp(mj["occlusionTexture"].value("strength", 1.0f), 0.0f, 1.0f);
                }
            }
            if (mj.contains("emissiveFactor") && mj["emissiveFactor"].size() >= 3)
                m->emission = {mj["emissiveFactor"][0].get<float>(), mj["emissiveFactor"][1].get<float>(), mj["emissiveFactor"][2].get<float>(), 1};
            m->doubleSided = mj.value("doubleSided", false);
            std::string alpha = mj.value("alphaMode", std::string("OPAQUE"));
            if (alpha == "MASK") { m->blendMode = 1; m->cutoff = mj.value("alphaCutoff", 0.5f); }
            else if (alpha == "BLEND") m->blendMode = 2;
            model->materials.push_back(m);
        }
    }

    // ---- meshes ------------------------------------------------------------------------------------
    if (r.doc.contains("meshes")) {
        int meshIndex = 0;
        for (const Json& mj : r.doc["meshes"]) {
            ModelMesh mm;
            mm.name = mj.value("name", "Mesh" + std::to_string(meshIndex));
            if (mj.contains("primitives")) {
                for (const Json& pj : mj["primitives"]) {
                    ModelPrimitive prim;
                    prim.material = pj.value("material", -1);
                    const Json& attrs = pj.contains("attributes") ? pj["attributes"] : Json::object();
                    if (!attrs.contains("POSITION")) continue;
                    int mode = pj.value("mode", 4);
                    if (mode != 4 && mode != 5 && mode != 6) continue;   // triangles, strips, fans only

                    std::vector<float> pos, nrm, uv, jnt, wgt;
                    int pc = 0, nc = 0, uc = 0, jc = 0, wc = 0, count = 0;
                    if (!r.ReadFloats(attrs["POSITION"].get<int>(), pos, pc, &count) || pc != 3) continue;
                    bool hasN = attrs.contains("NORMAL") && r.ReadFloats(attrs["NORMAL"].get<int>(), nrm, nc) && nc == 3;
                    bool hasUv = attrs.contains("TEXCOORD_0") && r.ReadFloats(attrs["TEXCOORD_0"].get<int>(), uv, uc) && uc == 2;
                    bool hasSkin = attrs.contains("JOINTS_0") && attrs.contains("WEIGHTS_0") &&
                                   r.ReadFloats(attrs["JOINTS_0"].get<int>(), jnt, jc) && jc == 4 &&
                                   r.ReadFloats(attrs["WEIGHTS_0"].get<int>(), wgt, wc) && wc == 4;

                    auto mesh = std::make_shared<Mesh>();
                    mesh->name = mm.name;
                    mesh->vertices.resize((size_t)count);
                    for (int i = 0; i < count; ++i) {
                        Vertex& v = mesh->vertices[(size_t)i];
                        v.position = FlipPos(pos[(size_t)i * 3], pos[(size_t)i * 3 + 1], pos[(size_t)i * 3 + 2]);
                        if (hasN) v.normal = FlipPos(nrm[(size_t)i * 3], nrm[(size_t)i * 3 + 1], nrm[(size_t)i * 3 + 2]);
                        if (hasUv) v.uv = {uv[(size_t)i * 2], uv[(size_t)i * 2 + 1]};
                    }
                    std::vector<uint32_t> src;
                    if (pj.contains("indices")) {
                        if (!r.ReadIndices(pj["indices"].get<int>(), src)) continue;
                    } else {
                        src.resize((size_t)count);
                        for (int i = 0; i < count; ++i) src[(size_t)i] = (uint32_t)i;
                    }
                    std::vector<uint32_t> tri;
                    if (mode == 4) {
                        tri = src;
                    } else if (mode == 5) {
                        for (size_t i = 2; i < src.size(); ++i) {
                            if (i & 1) { tri.push_back(src[i - 1]); tri.push_back(src[i - 2]); tri.push_back(src[i]); }
                            else { tri.push_back(src[i - 2]); tri.push_back(src[i - 1]); tri.push_back(src[i]); }
                        }
                    } else {
                        for (size_t i = 2; i < src.size(); ++i) { tri.push_back(src[0]); tri.push_back(src[i - 1]); tri.push_back(src[i]); }
                    }
                    // Mirroring X reverses the winding.
                    for (size_t i = 0; i + 2 < tri.size(); i += 3) {
                        uint32_t a = tri[i], b = tri[i + 1], c = tri[i + 2];
                        if (a >= (uint32_t)count || b >= (uint32_t)count || c >= (uint32_t)count) continue;
                        mesh->indices.push_back(a);
                        mesh->indices.push_back(c);
                        mesh->indices.push_back(b);
                    }
                    if (!hasN) mesh->RecalculateNormals();
                    mesh->RecalculateBounds();
                    if (hasSkin) {
                        mesh->skin.resize((size_t)count);
                        for (int i = 0; i < count; ++i) {
                            SkinWeight& s = mesh->skin[(size_t)i];
                            float sum = 0;
                            for (int k = 0; k < 4; ++k) {
                                s.joints[k] = (uint8_t)std::min(255.0f, jnt[(size_t)i * 4 + (size_t)k]);
                                s.weights[k] = wgt[(size_t)i * 4 + (size_t)k];
                                sum += s.weights[k];
                            }
                            if (sum > 1e-6f) for (int k = 0; k < 4; ++k) s.weights[k] /= sum;
                            else { s.weights[0] = 1; }
                        }
                    }
                    prim.mesh = mesh;
                    mm.primitives.push_back(std::move(prim));
                }
            }
            model->meshes.push_back(std::move(mm));
            ++meshIndex;
        }
    }

    // ---- nodes --------------------------------------------------------------------------------------
    if (r.doc.contains("nodes")) {
        const Json& nodes = r.doc["nodes"];
        model->nodes.resize(nodes.size());
        for (size_t i = 0; i < nodes.size(); ++i) {
            const Json& nj = nodes[i];
            ModelNode& n = model->nodes[i];
            n.name = nj.value("name", std::string());
            n.mesh = nj.value("mesh", -1);
            n.skin = nj.value("skin", -1);
            if (nj.contains("matrix") && nj["matrix"].size() == 16) {
                float m[16];
                for (int k = 0; k < 16; ++k) m[k] = nj["matrix"][(size_t)k].get<float>();
                FlipMatrix(m).Decompose(n.translation, n.rotation, n.scale);
            } else {
                if (nj.contains("translation") && nj["translation"].size() == 3)
                    n.translation = FlipPos(nj["translation"][0].get<float>(), nj["translation"][1].get<float>(), nj["translation"][2].get<float>());
                if (nj.contains("rotation") && nj["rotation"].size() == 4)
                    n.rotation = FlipRot(nj["rotation"][0].get<float>(), nj["rotation"][1].get<float>(), nj["rotation"][2].get<float>(),
                                         nj["rotation"][3].get<float>()).Normalized();
                if (nj.contains("scale") && nj["scale"].size() == 3)
                    n.scale = {nj["scale"][0].get<float>(), nj["scale"][1].get<float>(), nj["scale"][2].get<float>()};
            }
            if (nj.contains("children"))
                for (const Json& c : nj["children"]) {
                    int ci = c.get<int>();
                    if (ci >= 0 && ci < (int)nodes.size()) n.children.push_back(ci);
                }
        }
        for (size_t i = 0; i < model->nodes.size(); ++i)
            for (int c : model->nodes[i].children) model->nodes[(size_t)c].parent = (int)i;

        // Unique, non-empty names among siblings so that animation paths resolve unambiguously.
        auto fixNames = [&](const std::vector<int>& siblings) {
            std::unordered_set<std::string> used;
            for (int idx : siblings) {
                ModelNode& n = model->nodes[(size_t)idx];
                if (n.name.empty()) n.name = "Node" + std::to_string(idx);
                std::string base = n.name;
                int k = 1;
                while (used.contains(n.name)) n.name = base + "_" + std::to_string(k++);
                used.insert(n.name);
            }
        };
        std::vector<int> roots;
        int scene = r.doc.value("scene", 0);
        if (r.doc.contains("scenes") && scene >= 0 && scene < (int)r.doc["scenes"].size() && r.doc["scenes"][(size_t)scene].contains("nodes")) {
            for (const Json& n : r.doc["scenes"][(size_t)scene]["nodes"]) roots.push_back(n.get<int>());
        } else {
            for (size_t i = 0; i < model->nodes.size(); ++i)
                if (model->nodes[i].parent < 0) roots.push_back((int)i);
        }
        model->roots = roots;
        fixNames(roots);
        for (auto& n : model->nodes) fixNames(n.children);
    }

    // ---- skins -----------------------------------------------------------------------------------------
    if (r.doc.contains("skins")) {
        for (const Json& sj : r.doc["skins"]) {
            ModelSkin skin;
            if (sj.contains("joints")) for (const Json& j : sj["joints"]) skin.joints.push_back(j.get<int>());
            // Inverse bind matrices are stored with the mesh primitives that use the skin (below).
            std::vector<float> ibm;
            int comps = 0;
            std::vector<Mat4> bind;
            if (sj.contains("inverseBindMatrices") && r.ReadFloats(sj["inverseBindMatrices"].get<int>(), ibm, comps) && comps == 16) {
                for (size_t i = 0; i + 16 <= ibm.size(); i += 16) bind.push_back(FlipMatrix(&ibm[i]));
            }
            bind.resize(skin.joints.size());   // identity for missing entries
            // Attach to every mesh used by a node that references this skin.
            int skinIndex = (int)model->skins.size();
            for (auto& n : model->nodes) {
                if (n.skin != skinIndex || n.mesh < 0 || n.mesh >= (int)model->meshes.size()) continue;
                for (auto& prim : model->meshes[(size_t)n.mesh].primitives)
                    if (prim.mesh && prim.mesh->bindPoses.empty()) prim.mesh->bindPoses = bind;
            }
            model->skins.push_back(std::move(skin));
        }
    }

    // ---- animations ------------------------------------------------------------------------------------
    if (r.doc.contains("animations")) {
        int animIndex = 0;
        for (const Json& aj : r.doc["animations"]) {
            auto clip = std::make_shared<AnimationClip>();
            clip->name = aj.value("name", "Take " + std::to_string(animIndex + 1));
            clip->loop = true;
            if (aj.contains("channels") && aj.contains("samplers")) {
                for (const Json& ch : aj["channels"]) {
                    if (!ch.contains("target") || !ch.contains("sampler")) continue;
                    int node = ch["target"].value("node", -1);
                    std::string path = ch["target"].value("path", std::string());
                    int si = ch["sampler"].get<int>();
                    if (node < 0 || node >= (int)model->nodes.size() || si < 0 || si >= (int)aj["samplers"].size()) continue;
                    const Json& sj = aj["samplers"][(size_t)si];
                    std::vector<float> times, values;
                    int tc = 0, vc = 0;
                    if (!r.ReadFloats(sj.value("input", -1), times, tc) || !r.ReadFloats(sj.value("output", -1), values, vc)) continue;
                    std::string interp = sj.value("interpolation", std::string("LINEAR"));
                    int mode = interp == "STEP" ? (int)KeyMode::Constant : (int)KeyMode::Linear;
                    bool cubic = interp == "CUBICSPLINE";
                    size_t n = times.size();
                    if (n == 0) continue;
                    std::string nodePath = model->NodePath(node);
                    auto addCurve = [&](const char* prop, auto&& valueOf) {
                        AnimationBinding& b = clip->GetOrAdd(nodePath, "Transform", prop);
                        b.curve.keys.clear();
                        for (size_t k = 0; k < n; ++k) {
                            Keyframe kf;
                            kf.time = times[k];
                            kf.value = valueOf(k);
                            kf.mode = mode;
                            b.curve.keys.push_back(kf);
                        }
                    };
                    // CUBICSPLINE outputs hold (in-tangent, value, out-tangent) triplets; keep the values.
                    auto at = [&](size_t k, int comp, int width) -> float {
                        size_t idx = cubic ? (k * 3 + 1) : k;
                        return values[idx * (size_t)width + (size_t)comp];
                    };
                    if (path == "translation" && vc == 3) {
                        addCurve("localPosition.x", [&](size_t k) { return -at(k, 0, 3); });
                        addCurve("localPosition.y", [&](size_t k) { return at(k, 1, 3); });
                        addCurve("localPosition.z", [&](size_t k) { return at(k, 2, 3); });
                    } else if (path == "rotation" && vc == 4) {
                        addCurve("localRotation.x", [&](size_t k) { return at(k, 0, 4); });
                        addCurve("localRotation.y", [&](size_t k) { return -at(k, 1, 4); });
                        addCurve("localRotation.z", [&](size_t k) { return -at(k, 2, 4); });
                        addCurve("localRotation.w", [&](size_t k) { return at(k, 3, 4); });
                    } else if (path == "scale" && vc == 3) {
                        addCurve("localScale.x", [&](size_t k) { return at(k, 0, 3); });
                        addCurve("localScale.y", [&](size_t k) { return at(k, 1, 3); });
                        addCurve("localScale.z", [&](size_t k) { return at(k, 2, 3); });
                    }
                }
            }
            clip->RecalculateLength();
            model->clips.push_back(clip);
            ++animIndex;
        }
    }
    return model;
}

// ---- import settings (FR-AST-05) ---------------------------------------------------------
Json ModelImportSettings::ToJson() const {
    Json clipsJ = Json::array();
    for (auto& c : clips) clipsJ.push_back(Json::object({{"name", c.name}, {"rename", c.rename}, {"import", c.import}, {"loop", c.loop}}));
    Json remapJ = Json::object();
    for (auto& [k, v] : remap) remapJ[k] = v;
    return Json::object({{"type", "model"}, {"scale", scale}, {"normals", normals}, {"smoothingAngle", smoothingAngle},
                         {"weldVertices", weldVertices}, {"generateColliders", generateColliders}, {"rig", rig},
                         {"importAnimation", importAnimation}, {"clips", clipsJ}, {"materials", materials}, {"remap", remapJ}});
}

ModelImportSettings ModelImportSettings::FromJson(const Json& j) {
    ModelImportSettings s;
    if (!j.is_object()) return s;
    s.scale = std::clamp(j.value("scale", 1.0f), 1e-4f, 1e4f);
    s.normals = std::clamp(j.value("normals", 0), 0, 1);
    s.smoothingAngle = std::clamp(j.value("smoothingAngle", 60.0f), 0.0f, 180.0f);
    s.weldVertices = j.value("weldVertices", false);
    s.generateColliders = j.value("generateColliders", false);
    s.rig = std::clamp(j.value("rig", 1), 0, 1);
    s.importAnimation = j.value("importAnimation", true);
    if (j.contains("clips") && j["clips"].is_array())
        for (auto& c : j["clips"])
            if (c.is_object())
                s.clips.push_back({c.value("name", std::string()), c.value("rename", std::string()), c.value("import", true), c.value("loop", true)});
    s.materials = std::clamp(j.value("materials", 0), 0, 1);
    if (j.contains("remap") && j["remap"].is_object())
        for (auto& [k, v] : j["remap"].items()) if (v.is_string() && !v.get<std::string>().empty()) s.remap[k] = v.get<std::string>();
    return s;
}

namespace {

struct VertexKey {
    int64_t p[3];
    bool operator==(const VertexKey& o) const { return p[0] == o.p[0] && p[1] == o.p[1] && p[2] == o.p[2]; }
};
struct VertexKeyHash {
    size_t operator()(const VertexKey& k) const { return (size_t)(k.p[0] * 73856093 ^ k.p[1] * 19349663 ^ k.p[2] * 83492791); }
};
VertexKey KeyOf(const Vec3& v) { return {{std::llround(v.x * 1e4), std::llround(v.y * 1e4), std::llround(v.z * 1e4)}}; }

// Merges vertices with identical position, normal, uv and skinning.
void Weld(Mesh& m) {
    std::vector<Vertex> verts;
    std::vector<SkinWeight> skin;
    std::unordered_map<std::string, uint32_t> seen;
    std::vector<uint32_t> remap(m.vertices.size());
    for (size_t i = 0; i < m.vertices.size(); ++i) {
        const Vertex& v = m.vertices[i];
        std::string key((const char*)&v, sizeof(Vertex));
        if (m.IsSkinned()) key.append((const char*)&m.skin[i], sizeof(SkinWeight));
        auto [it, inserted] = seen.emplace(key, (uint32_t)verts.size());
        if (inserted) {
            verts.push_back(v);
            if (m.IsSkinned()) skin.push_back(m.skin[i]);
        }
        remap[i] = it->second;
    }
    for (auto& idx : m.indices) idx = remap[idx];
    m.vertices = std::move(verts);
    if (m.IsSkinned()) m.skin = std::move(skin);
}

// Normals from the faces around each corner; faces meeting at more than `angle` degrees keep a hard edge.
void CalculateNormals(Mesh& m, float angle) {
    size_t triCount = m.indices.size() / 3;
    std::vector<Vertex> verts;
    std::vector<SkinWeight> skin;
    verts.reserve(m.indices.size());
    std::vector<Vec3> faceN(triCount);
    std::unordered_map<VertexKey, std::vector<uint32_t>, VertexKeyHash> cornersAt;   // position -> corners
    for (size_t t = 0; t < triCount; ++t) {
        const Vec3& a = m.vertices[m.indices[t * 3]].position;
        const Vec3& b = m.vertices[m.indices[t * 3 + 1]].position;
        const Vec3& c = m.vertices[m.indices[t * 3 + 2]].position;
        faceN[t] = Cross(b - a, c - a);   // area weighted
        for (int k = 0; k < 3; ++k) {
            uint32_t src = m.indices[t * 3 + k];
            verts.push_back(m.vertices[src]);
            if (m.IsSkinned()) skin.push_back(m.skin[src]);
            cornersAt[KeyOf(m.vertices[src].position)].push_back((uint32_t)(t * 3 + k));
        }
    }
    float cosLimit = std::cos(angle * kDeg2Rad);
    for (size_t corner = 0; corner < verts.size(); ++corner) {
        size_t t = corner / 3;
        Vec3 fn = Normalize(faceN[t]), sum{0, 0, 0};
        for (uint32_t other : cornersAt[KeyOf(verts[corner].position)]) {
            const Vec3& on = faceN[other / 3];
            if (Dot(Normalize(on), fn) >= cosLimit - 1e-4f) sum += on;
        }
        verts[corner].normal = Length(sum) > 1e-12f ? Normalize(sum) : fn;
    }
    m.vertices = std::move(verts);
    if (m.IsSkinned()) m.skin = std::move(skin);
    m.indices.resize(m.vertices.size());
    for (size_t i = 0; i < m.indices.size(); ++i) m.indices[i] = (uint32_t)i;
    Weld(m);
}

}  // namespace

void ApplyModelImportSettings(ModelData& model, const ModelImportSettings& s) {
    // Meshes are shared by the primitives that use them: process each once.
    std::unordered_set<Mesh*> done;
    for (auto& mesh : model.meshes)
        for (auto& prim : mesh.primitives) {
            if (!prim.mesh || !done.insert(prim.mesh.get()).second) continue;
            Mesh& m = *prim.mesh;
            if (s.scale != 1.0f) {
                for (auto& v : m.vertices) v.position = v.position * s.scale;
                for (auto& bp : m.bindPoses) { bp.m[3][0] *= s.scale; bp.m[3][1] *= s.scale; bp.m[3][2] *= s.scale; }
            }
            if (s.rig == 0) { m.skin.clear(); m.bindPoses.clear(); }
            if (s.normals == 1) CalculateNormals(m, s.smoothingAngle);
            else if (s.weldVertices) Weld(m);
            m.RecalculateBounds();
            m.gpuDirty = true;
        }
    if (s.scale != 1.0f) {
        for (auto& n : model.nodes) n.translation = n.translation * s.scale;
        for (auto& clip : model.clips) {
            if (!clip) continue;
            for (auto& b : clip->bindings)
                if (b.component == "Transform" && b.property.rfind("localPosition.", 0) == 0)
                    for (auto& k : b.curve.keys) k.value *= s.scale;
        }
    }
    if (s.rig == 0) {
        for (auto& n : model.nodes) n.skin = -1;
        model.skins.clear();
    }
    // Animation clips keep their indices (sub-asset references): left-out clips become empty slots.
    for (auto& clip : model.clips) {
        if (!clip) continue;
        if (!s.importAnimation) { clip.reset(); continue; }
        for (auto& c : s.clips) {
            if (c.name != clip->name) continue;
            if (!c.import) { clip.reset(); break; }
            clip->loop = c.loop;
            if (!c.rename.empty()) clip->name = c.rename;
            break;
        }
    }
}

GameObject* InstantiateModel(Scene& scene, const std::string& modelRef, Transform* parent) {
    auto& db = AssetDatabase::Get();
    auto model = db.LoadModel(modelRef);
    if (!model) return nullptr;
    ModelImportSettings settings = db.GetModelImportSettings(db.PathFromRef(modelRef));

    GameObject* container = scene.Create(model->name, parent);
    std::vector<GameObject*> nodeObjects(model->nodes.size(), nullptr);

    std::function<void(int, Transform*)> build = [&](int ni, Transform* par) {
        const ModelNode& n = model->nodes[(size_t)ni];
        GameObject* go = scene.Create(n.name, par);
        go->transform->localPosition = n.translation;
        go->transform->localRotation = n.rotation;
        go->transform->localScale = n.scale;
        go->transform->MarkDirty();
        nodeObjects[(size_t)ni] = go;
        for (int c : n.children) build(c, go->transform);
    };
    for (int root : model->roots) build(root, container->transform);

    // Mesh renderers (after all node objects exist so skins can reference their bones).
    for (size_t ni = 0; ni < model->nodes.size(); ++ni) {
        const ModelNode& n = model->nodes[ni];
        GameObject* go = nodeObjects[ni];
        if (!go || n.mesh < 0 || n.mesh >= (int)model->meshes.size()) continue;
        const ModelMesh& mesh = model->meshes[(size_t)n.mesh];
        for (size_t pi = 0; pi < mesh.primitives.size(); ++pi) {
            const ModelPrimitive& prim = mesh.primitives[pi];
            GameObject* target = go;
            if (mesh.primitives.size() > 1) {
                target = scene.Create(mesh.name + "_" + std::to_string(pi), go->transform);
            }
            std::string meshRef = modelRef + "#m" + std::to_string(n.mesh) + "." + std::to_string(pi);
            std::string matRef = prim.material >= 0 ? modelRef + "#mat" + std::to_string(prim.material) : std::string("builtin:Default");
            if (n.skin >= 0 && n.skin < (int)model->skins.size() && prim.mesh && prim.mesh->IsSkinned()) {
                auto* smr = static_cast<SkinnedMeshRenderer*>(target->AddComponent("SkinnedMeshRenderer"));
                smr->mesh = meshRef;
                smr->material = matRef;
                Json bones = Json::array();
                for (int j : model->skins[(size_t)n.skin].joints) {
                    GameObject* b = (j >= 0 && j < (int)nodeObjects.size()) ? nodeObjects[(size_t)j] : nullptr;
                    bones.push_back(Json::object({{"$ref", b ? b->id : 0u}}));
                }
                smr->bones = std::move(bones);
            } else {
                auto* mr = static_cast<MeshRenderer*>(target->AddComponent("MeshRenderer"));
                mr->mesh = meshRef;
                mr->material = matRef;
                if (settings.generateColliders) {
                    auto* mc = static_cast<MeshCollider*>(target->AddComponent("MeshCollider"));
                    mc->mesh = meshRef;
                    mc->convex = false;
                }
            }
        }
    }

    for (size_t i = 0; i < model->clips.size(); ++i) {   // the first imported clip plays
        if (!model->clips[i]) continue;
        auto* anim = static_cast<Animator*>(container->AddComponent("Animator"));
        anim->clip = modelRef + "#anim" + std::to_string(i);
        break;
    }
    return container;
}

}  // namespace prism
