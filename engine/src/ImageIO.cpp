#include "prism/ImageIO.h"

#define STB_IMAGE_WRITE_IMPLEMENTATION
#define STBI_WRITE_NO_STDIO
#include <stb/stb_image_write.h>

namespace prism {

bool SavePng(const fs::path& path, int width, int height, const uint8_t* rgba) {
    std::vector<uint8_t> out;
    auto write = [](void* ctx, void* data, int size) {
        auto* v = static_cast<std::vector<uint8_t>*>(ctx);
        v->insert(v->end(), (uint8_t*)data, (uint8_t*)data + size);
    };
    if (!stbi_write_png_to_func(write, &out, width, height, 4, rgba, width * 4)) return false;
    return WriteTextFile(path, std::string_view((const char*)out.data(), out.size()));
}

}  // namespace prism
