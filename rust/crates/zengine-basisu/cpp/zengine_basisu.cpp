// The few Basis Universal entry points ZEngine uses, as plain C functions (no bindgen on the Rust side).

#include "../basis_universal/transcoder/basisu_transcoder.h"
#include "../basis_universal/transcoder/basisu_transcoder_internal.h"

#include <cmath>
#include <cstring>
#include <mutex>

extern "C" {

void zb_transcoder_init() {
    static std::once_flag once;
    std::call_once(once, [] { basist::basisu_transcoder_init(); });
}

// Opens a KTX2 file held in `data` (which must outlive the handle) and starts transcoding. Null when it is not a
// KTX2 file the transcoder reads.
void* zb_ktx2_open(const uint8_t* data, uint32_t len, uint32_t* width, uint32_t* height, uint32_t* levels,
                   uint32_t* alpha, uint32_t* is_uastc) {
    auto* t = new basist::ktx2_transcoder();
    if (!t->init(data, len) || !t->start_transcoding()) {
        delete t;
        return nullptr;
    }
    *width = t->get_width();
    *height = t->get_height();
    *levels = t->get_levels();
    *alpha = t->get_has_alpha() ? 1 : 0;
    *is_uastc = t->is_uastc() ? 1 : 0;
    return t;
}

void zb_ktx2_close(void* t) { delete static_cast<basist::ktx2_transcoder*>(t); }

// Bytes level `level` takes in transcoder format `format`, or 0 when the level does not exist.
uint32_t zb_ktx2_level_size(void* t, uint32_t level, uint32_t format) {
    basist::ktx2_image_level_info info;
    if (!static_cast<basist::ktx2_transcoder*>(t)->get_image_level_info(info, level, 0, 0)) {
        return 0;
    }
    return basist::basis_compute_transcoded_image_size_in_bytes(
        static_cast<basist::transcoder_texture_format>(format), info.m_orig_width, info.m_orig_height);
}

// Transcodes level `level` into `out` (`zb_ktx2_level_size` bytes). Zero on failure.
uint32_t zb_ktx2_transcode(void* t, uint32_t level, uint32_t format, uint8_t* out, uint32_t out_size) {
    auto fmt = static_cast<basist::transcoder_texture_format>(format);
    uint32_t units = basist::basis_transcoder_format_is_uncompressed(fmt)
                         ? out_size / basist::basis_get_uncompressed_bytes_per_pixel(fmt)
                         : out_size / basist::basis_get_bytes_per_block_or_pixel(fmt);
    return static_cast<basist::ktx2_transcoder*>(t)->transcode_image_level(level, 0, 0, out, units, fmt) ? 1 : 0;
}

// Unpacks one 4x4 block of BC1 (1), BC3 (3), BC4 (4), BC5 (5) or BC7 (7) into 16 RGBA8 pixels (64 bytes).
// For BC5, B holds reconstructed tangent-space Z so RGBA8 fallbacks work with both RG and RGB normal readers.
// Returns 1 on success, 0 on unknown format.
uint32_t zb_unpack_bc_block(uint32_t format, const uint8_t* block, uint8_t* out_rgba) {
    zb_transcoder_init();
    basist::color_rgba pixels[16];
    switch (format) {
        case 1:
            basist::bcu::unpack_bc1(block, pixels, true, false);
            break;
        case 3:
            basist::bcu::unpack_bc3(block, pixels);
            break;
        case 4:
            for (int i = 0; i < 16; i++) {
                pixels[i].set(0, 0, 0, 255);
            }
            basist::bcu::unpack_bc4(block, &pixels[0].r, sizeof(basist::color_rgba));
            break;
        case 5:
            for (int i = 0; i < 16; i++) {
                pixels[i].set(128, 128, 255, 255);
            }
            basist::bcu::unpack_bc5(block, pixels);
            for (int i = 0; i < 16; i++) {
                float x = pixels[i].r * (2.0f / 255.0f) - 1.0f;
                float y = pixels[i].g * (2.0f / 255.0f) - 1.0f;
                float z2 = 1.0f - x * x - y * y;
                float z = z2 > 0.0f ? std::sqrt(z2) : 0.0f;
                int b = static_cast<int>(std::lround((z * 0.5f + 0.5f) * 255.0f));
                pixels[i].b = static_cast<uint8_t>(b < 0 ? 0 : (b > 255 ? 255 : b));
                pixels[i].a = 255;
            }
            break;
        case 7:
            if (!basist::bc7u::unpack_bc7(block, pixels)) {
                return 0;
            }
            break;
        default:
            return 0;
    }
    std::memcpy(out_rgba, pixels, 64);
    return 1;
}

}
