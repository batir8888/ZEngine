// The few Basis Universal entry points ZEngine uses, as plain C functions (no bindgen on the Rust side).

#include "../basis_universal/transcoder/basisu_transcoder.h"
#ifdef ZENGINE_BASISU_ENCODER
#include "../basis_universal/encoder/basisu_comp.h"
#endif

#include <mutex>

extern "C" {

void zb_transcoder_init() {
    static std::once_flag once;
    std::call_once(once, [] { basist::basisu_transcoder_init(); });
}

// Opens a KTX2 file held in `data` (which must outlive the handle) and starts transcoding. Null when it is not a
// KTX2 file the transcoder reads.
void* zb_ktx2_open(const uint8_t* data, uint32_t len, uint32_t* width, uint32_t* height, uint32_t* levels,
                   uint32_t* alpha) {
    auto* t = new basist::ktx2_transcoder();
    if (!t->init(data, len) || !t->start_transcoding()) {
        delete t;
        return nullptr;
    }
    *width = t->get_width();
    *height = t->get_height();
    *levels = t->get_levels();
    *alpha = t->get_has_alpha() ? 1 : 0;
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

#ifdef ZENGINE_BASISU_ENCODER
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
        memcpy(images[i].get_ptr(), levels[i], size_t(widths[i]) * heights[i] * 4);
    }
    uint32_t flags = basisu::cFlagKTX2 | (srgb ? basisu::cFlagSRGB : 0);
    basisu::image_stats stats;
    return basisu::basis_compress_internal(basist::basis_tex_format::cETC1S, &images, nullptr, flags, 0.0f, size,
                                           &stats, quality, effort);
}

void zb_free(void* p) { basisu::basis_free_data(p); }
#endif
}
