// Prism Engine — TrueType fonts rasterised into glyph atlases (used by the UI system).
#pragma once

#include "prism/Assets.h"
#include "prism/Core.h"

namespace prism {

struct GlyphInfo {
    float u0 = 0, v0 = 0, u1 = 0, v1 = 0;   // atlas rectangle
    float x0 = 0, y0 = 0, x1 = 0, y1 = 0;   // quad relative to the pen position (y down, baseline at 0)
    float advance = 0;
};

// One font rasterised at one pixel size. The texture is RGBA with white colour and the coverage in alpha.
class FontAtlas {
public:
    int pixelSize = 0;
    float ascent = 0;      // pixels above the baseline (positive)
    float descent = 0;     // pixels below the baseline (positive)
    float lineHeight = 0;  // baseline-to-baseline distance
    std::shared_ptr<Texture> texture;

    const GlyphInfo* Glyph(uint32_t codepoint) const;
    float Kerning(uint32_t a, uint32_t b) const;

    // Opaque stb_truetype font handle and per-codepoint data (implementation detail).
    struct Impl;
    std::shared_ptr<Impl> impl;
    std::unordered_map<uint32_t, GlyphInfo> glyphs;
};

class FontLibrary {
public:
    static FontLibrary& Get();

    // File used for "builtin:Default" (and as a fallback for missing fonts).
    void SetDefaultFont(const fs::path& ttf);
    bool HasDefaultFont() const { return !defaultPath_.empty(); }

    // `fontRef` is "", "builtin:Default" or a font asset GUID. Returns null when no font can be loaded.
    std::shared_ptr<FontAtlas> Atlas(const std::string& fontRef, int pixelSize);
    void Clear();

private:
    struct FontData;
    std::shared_ptr<FontData> Load(const std::string& fontRef);

    fs::path defaultPath_;
    std::unordered_map<std::string, std::shared_ptr<FontData>> fonts_;
    std::unordered_map<std::string, std::shared_ptr<FontAtlas>> atlases_;
};

// Decodes one UTF-8 code point starting at `s[i]`, advancing `i`.
uint32_t NextCodepoint(const std::string& s, size_t& i);

struct TextMetrics {
    float width = 0, height = 0;
    int lines = 0;
};

}  // namespace prism
