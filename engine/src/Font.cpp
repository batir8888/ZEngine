#include "prism/Font.h"

#define STB_TRUETYPE_IMPLEMENTATION
#include <stb/stb_truetype.h>

namespace prism {

// ------------------------------- atlas --------------------------------------
struct FontAtlas::Impl {
    std::shared_ptr<std::vector<uint8_t>> bytes;   // keeps the font file alive
    stbtt_fontinfo info{};
    float scale = 0;
};

const GlyphInfo* FontAtlas::Glyph(uint32_t cp) const {
    auto it = glyphs.find(cp);
    if (it != glyphs.end()) return &it->second;
    it = glyphs.find('?');
    return it != glyphs.end() ? &it->second : nullptr;
}

float FontAtlas::Kerning(uint32_t a, uint32_t b) const {
    if (!impl) return 0;
    return (float)stbtt_GetCodepointKernAdvance(&impl->info, (int)a, (int)b) * impl->scale;
}

// ------------------------------ library -------------------------------------
struct FontLibrary::FontData {
    std::shared_ptr<std::vector<uint8_t>> bytes;
    stbtt_fontinfo info{};
};

FontLibrary& FontLibrary::Get() {
    static FontLibrary lib;
    return lib;
}

void FontLibrary::SetDefaultFont(const fs::path& ttf) {
    defaultPath_ = ttf;
    Clear();
}

void FontLibrary::Clear() {
    fonts_.clear();
    atlases_.clear();
}

std::shared_ptr<FontLibrary::FontData> FontLibrary::Load(const std::string& ref) {
    std::string key = ref.empty() ? "builtin:Default" : ref;
    auto it = fonts_.find(key);
    if (it != fonts_.end()) return it->second;

    fs::path file;
    if (key == "builtin:Default") {
        file = defaultPath_;
    } else if (key.starts_with("file:")) {   // absolute font file (editor UI fonts)
        file = fs::u8path(key.substr(5));
    } else if (!key.starts_with("builtin:")) {
        std::string rel = AssetDatabase::Get().PathFromRef(key);
        if (!rel.empty()) file = AssetDatabase::Get().AbsolutePath(rel);
    }
    std::shared_ptr<FontData> fd;
    auto tryFile = [&](const fs::path& p) -> std::shared_ptr<FontData> {
        if (p.empty()) return nullptr;
        auto bytes = std::make_shared<std::vector<uint8_t>>();
        if (!ReadBinaryFile(p, *bytes) || bytes->empty()) return nullptr;
        auto d = std::make_shared<FontData>();
        d->bytes = bytes;
        int off = stbtt_GetFontOffsetForIndex(bytes->data(), 0);
        if (off < 0 || !stbtt_InitFont(&d->info, bytes->data(), off)) return nullptr;
        return d;
    };
    fd = tryFile(file);
    if (!fd && key != "builtin:Default") fd = fonts_.count("builtin:Default") ? fonts_["builtin:Default"] : Load("builtin:Default");
    if (!fd && key == "builtin:Default") {
        // Last resort: a system font so text still shows up when the bundled one is missing.
        for (const char* f : {"C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\arial.ttf"}) {
            fd = tryFile(f);
            if (fd) break;
        }
    }
    fonts_[key] = fd;
    return fd;
}

std::shared_ptr<FontAtlas> FontLibrary::Atlas(const std::string& fontRef, int pixelSize) {
    pixelSize = std::clamp(pixelSize, 6, 128);
    std::string key = (fontRef.empty() ? std::string("builtin:Default") : fontRef) + "@" + std::to_string(pixelSize);
    auto it = atlases_.find(key);
    if (it != atlases_.end()) return it->second;

    std::shared_ptr<FontAtlas> atlas;
    if (auto fd = Load(fontRef)) {
        // Candidate code points: Latin, Latin-1, Latin Extended-A, Cyrillic, a few symbols.
        std::vector<std::pair<uint32_t, uint32_t>> candidates = {
            {0x20, 0x7E}, {0xA0, 0xFF}, {0x100, 0x17F}, {0x400, 0x4FF}, {0x2010, 0x2027}, {0x20AC, 0x20AC}, {0x2190, 0x2193}};
        std::vector<stbtt_pack_range> ranges;
        std::vector<std::vector<stbtt_packedchar>> data;
        std::vector<std::pair<uint32_t, uint32_t>> runs;   // (first, count)
        for (auto [lo, hi] : candidates) {
            uint32_t runStart = 0, runLen = 0;
            for (uint32_t cp = lo; cp <= hi; ++cp) {
                bool has = stbtt_FindGlyphIndex(&fd->info, (int)cp) != 0 || cp == 0x20;
                if (has) {
                    if (runLen == 0) runStart = cp;
                    ++runLen;
                } else if (runLen) {
                    runs.push_back({runStart, runLen});
                    runLen = 0;
                }
            }
            if (runLen) runs.push_back({runStart, runLen});
        }
        data.resize(runs.size());
        ranges.resize(runs.size());
        for (size_t i = 0; i < runs.size(); ++i) {
            data[i].resize(runs[i].second);
            ranges[i] = {};
            ranges[i].font_size = (float)pixelSize;
            ranges[i].first_unicode_codepoint_in_range = (int)runs[i].first;
            ranges[i].num_chars = (int)runs[i].second;
            ranges[i].chardata_for_range = data[i].data();
        }

        std::vector<uint8_t> bitmap;
        int size = 0;
        bool packed = false;
        for (int s : {512, 1024, 2048, 4096}) {
            bitmap.assign((size_t)s * s, 0);
            stbtt_pack_context pc;
            if (!stbtt_PackBegin(&pc, bitmap.data(), s, s, 0, 1, nullptr)) continue;
            stbtt_PackSetOversampling(&pc, 1, 1);
            int ok = stbtt_PackFontRanges(&pc, fd->bytes->data(), 0, ranges.data(), (int)ranges.size());
            stbtt_PackEnd(&pc);
            if (ok) { packed = true; size = s; break; }
        }
        if (packed) {
            atlas = std::make_shared<FontAtlas>();
            atlas->pixelSize = pixelSize;
            auto impl = std::make_shared<FontAtlas::Impl>();
            impl->bytes = fd->bytes;
            impl->info = fd->info;
            impl->scale = stbtt_ScaleForPixelHeight(&fd->info, (float)pixelSize);
            int asc, desc, gap;
            stbtt_GetFontVMetrics(&fd->info, &asc, &desc, &gap);
            atlas->ascent = (float)asc * impl->scale;
            atlas->descent = (float)-desc * impl->scale;
            atlas->lineHeight = (float)(asc - desc + gap) * impl->scale;
            atlas->impl = impl;

            auto tex = std::make_shared<Texture>();
            tex->name = "FontAtlas";
            tex->width = tex->height = size;
            tex->srgb = false;
            tex->rgba.resize((size_t)size * size * 4);
            for (size_t i = 0; i < bitmap.size(); ++i) {
                tex->rgba[i * 4 + 0] = tex->rgba[i * 4 + 1] = tex->rgba[i * 4 + 2] = 255;
                tex->rgba[i * 4 + 3] = bitmap[i];
            }
            atlas->texture = tex;

            for (size_t r = 0; r < runs.size(); ++r) {
                for (uint32_t k = 0; k < runs[r].second; ++k) {
                    float x = 0, y = 0;
                    stbtt_aligned_quad q;
                    stbtt_GetPackedQuad(data[r].data(), size, size, (int)k, &x, &y, &q, 0);
                    GlyphInfo g;
                    g.u0 = q.s0; g.v0 = q.t0; g.u1 = q.s1; g.v1 = q.t1;
                    g.x0 = q.x0; g.y0 = q.y0; g.x1 = q.x1; g.y1 = q.y1;
                    g.advance = data[r][k].xadvance;
                    atlas->glyphs[runs[r].first + k] = g;
                }
            }
        } else {
            Log::Error("Could not pack font atlas at {} px", pixelSize);
        }
    }
    atlases_[key] = atlas;
    return atlas;
}

uint32_t NextCodepoint(const std::string& s, size_t& i) {
    unsigned char c = (unsigned char)s[i++];
    if (c < 0x80) return c;
    int extra = c >= 0xF0 ? 3 : c >= 0xE0 ? 2 : c >= 0xC0 ? 1 : 0;
    uint32_t cp = extra == 3 ? (c & 0x07) : extra == 2 ? (c & 0x0F) : extra == 1 ? (c & 0x1F) : c;
    for (int k = 0; k < extra && i < s.size(); ++k) cp = (cp << 6) | ((unsigned char)s[i++] & 0x3F);
    return cp;
}

}  // namespace prism
