// Basis Universal ETC1S encoder entry points for ZEngine web builds.

#include "../../zengine-basisu/basis_universal/encoder/basisu_comp.h"

#include <cstring>
#include <mutex>

extern "C" {

void zb_encoder_init() {
    static std::once_flag once;
    std::call_once(once, [] { basisu::basisu_encoder_init(false, false); });
}

// Encodes a mip chain of RGBA8 levels (`count` levels, level i is widths[i] x heights[i] at levels[i]) to an ETC1S
// KTX2 file. Returns a buffer to free with zb_free, null on failure.
void* zb_encode_etc1s(const uint8_t* const* levels, const uint32_t* widths, const uint32_t* heights, uint32_t count,
                      uint32_t srgb, int quality, int effort, size_t* size) {
    basisu::vector<basisu::image> images;
    images.resize(count);
    for (uint32_t i = 0; i < count; i++) {
        images[i].resize(widths[i], heights[i]);
        std::memcpy(images[i].get_ptr(), levels[i], size_t(widths[i]) * heights[i] * 4);
    }
    uint32_t flags = basisu::cFlagKTX2 | (srgb ? basisu::cFlagSRGB : 0);
    basisu::image_stats stats;
    return basisu::basis_compress_internal(basist::basis_tex_format::cETC1S, &images, nullptr, flags, 0.0f, size,
                                           &stats, quality, effort);
}

void zb_free(void* p) { basisu::basis_free_data(p); }

}
