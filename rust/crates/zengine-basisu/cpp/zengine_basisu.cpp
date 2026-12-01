// The few Basis Universal entry points ZEngine uses, as plain C functions (no bindgen on the Rust side).

#include "../basis_universal/transcoder/basisu_transcoder.h"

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

}
