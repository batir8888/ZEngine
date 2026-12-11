// Basis Universal encoders for ZEngine: ETC1S / UASTC KTX2 (web builds), BC1/BC3/BC4/BC5/BC7 (desktop textures)
// and BC6H (desktop HDR lightmaps).

#include "../../zengine-basisu/basis_universal/encoder/basisu_bc15_spmd.h"
#include "../../zengine-basisu/basis_universal/encoder/basisu_bc7e_scalar.h"
#include "../../zengine-basisu/basis_universal/encoder/basisu_comp.h"
#include "../../zengine-basisu/basis_universal/encoder/basisu_gpu_texture.h"
#include "../../zengine-basisu/basis_universal/encoder/basisu_uastc_hdr_4x4_enc.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>

extern "C" {

void zb_encoder_init() {
    static std::once_flag once;
    std::call_once(once, [] {
        basisu::basisu_encoder_init(false, false);
        basisu::bc_spmd::init();
        bc7e_scalar::bc7e_compress_block_init();
    });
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
    uint32_t flags = basisu::cFlagKTX2 | basisu::cFlagThreaded | (srgb ? basisu::cFlagSRGB : 0);
    basisu::image_stats stats;
    return basisu::basis_compress_internal(basist::basis_tex_format::cETC1S, &images, nullptr, flags, 0.0f, size,
                                           &stats, quality, effort);
}

// Encodes a mip chain of RGBA8 levels to a UASTC LDR 4x4 KTX2 file (with RDO when rdo_quality > 0; no KTX2 Zstd
// supercompression because ZENGPAK2 deflates .ptex files itself). Returns a buffer to free with zb_free, null on error.
void* zb_encode_uastc(const uint8_t* const* levels, const uint32_t* widths, const uint32_t* heights, uint32_t count,
                      uint32_t srgb, uint32_t pack_level, float rdo_quality, size_t* size) {
    basisu::vector<basisu::image> images;
    images.resize(count);
    for (uint32_t i = 0; i < count; i++) {
        images[i].resize(widths[i], heights[i]);
        std::memcpy(images[i].get_ptr(), levels[i], size_t(widths[i]) * heights[i] * 4);
    }
    uint32_t flags = basisu::cFlagKTX2 | basisu::cFlagThreaded | (srgb ? basisu::cFlagSRGB : 0) |
                     (pack_level & basisu::cPackUASTCLevelMask);
    basisu::image_stats stats;
    return basisu::basis_compress_internal(basist::basis_tex_format::cUASTC_LDR_4x4, &images, nullptr, flags,
                                           rdo_quality, size, &stats, -1, -1);
}

// Encodes a width x height RGBA8 image to tightly-packed 4x4 BC blocks (edges clamped).
// format: 1=BC1 (8B), 3=BC3 (16B), 4=BC4 (8B), 5=BC5 (16B), 7=BC7 (16B).
// quality: 0=fast/normal, 1=higher (for BC3/4/5 refit; for BC7: 0=veryfast, 1=fast, 2=basic).
// Returns 1 on success, 0 on invalid format.
uint32_t zb_encode_bc(uint32_t format, const uint8_t* rgba, uint32_t width, uint32_t height, uint32_t srgb,
                      uint32_t quality, uint8_t* out_blocks) {
    if (width == 0 || height == 0 || !rgba || !out_blocks) {
        return 0;
    }
    zb_encoder_init();
    const uint32_t bx = (width + 3) / 4;
    const uint32_t by = (height + 3) / 4;
    const uint32_t num_blocks = bx * by;
    std::vector<basisu::color_rgba> pixels(size_t(num_blocks) * 16);
    for (uint32_t y = 0; y < by; y++) {
        for (uint32_t x = 0; x < bx; x++) {
            basisu::color_rgba* dst = &pixels[(size_t(y) * bx + x) * 16];
            for (uint32_t j = 0; j < 4; j++) {
                uint32_t sy = y * 4 + j;
                if (sy >= height) sy = height - 1;
                for (uint32_t i = 0; i < 4; i++) {
                    uint32_t sx = x * 4 + i;
                    if (sx >= width) sx = width - 1;
                    const uint8_t* s = rgba + (size_t(sy) * width + sx) * 4;
                    dst[j * 4 + i].set(s[0], s[1], s[2], s[3]);
                }
            }
        }
    }
    switch (format) {
        case 1:
            basisu::bc_spmd::encode_bc1(out_blocks, pixels.data(), num_blocks, true);
            return 1;
        case 3:
            basisu::bc_spmd::encode_bc3(out_blocks, pixels.data(), num_blocks, true, quality > 0);
            return 1;
        case 4:
            basisu::bc_spmd::encode_bc4(out_blocks, pixels.data(), num_blocks, true, quality > 0);
            return 1;
        case 5:
            basisu::bc_spmd::encode_bc5(out_blocks, pixels.data(), num_blocks, true, quality > 0);
            return 1;
        case 7: {
            bc7e_scalar::bc7e_compress_block_params p;
            const bool perceptual = srgb != 0;
            if (quality == 0) {
                bc7e_scalar::bc7e_compress_block_params_init_veryfast(&p, perceptual);
            } else if (quality == 1) {
                bc7e_scalar::bc7e_compress_block_params_init_fast(&p, perceptual);
            } else {
                bc7e_scalar::bc7e_compress_block_params_init_basic(&p, perceptual);
            }
            const unsigned hw = std::max(1u, std::thread::hardware_concurrency());
            const unsigned threads = (num_blocks >= 512 && hw > 1) ? std::min(hw, num_blocks / 256) : 1;
            if (threads <= 1) {
                bc7e_scalar::bc7e_compress_blocks(num_blocks, reinterpret_cast<uint64_t*>(out_blocks),
                                                  reinterpret_cast<const uint32_t*>(pixels.data()), &p);
            } else {
                std::vector<std::thread> pool;
                pool.reserve(threads - 1);
                auto run_range = [&](uint32_t start, uint32_t count) {
                    bc7e_scalar::bc7e_compress_blocks(
                        count, reinterpret_cast<uint64_t*>(out_blocks + size_t(start) * 16),
                        reinterpret_cast<const uint32_t*>(pixels.data() + size_t(start) * 16), &p);
                };
                const uint32_t per = (num_blocks + threads - 1) / threads;
                for (unsigned t = 1; t < threads; t++) {
                    uint32_t s = t * per;
                    if (s >= num_blocks) break;
                    uint32_t c = std::min(per, num_blocks - s);
                    pool.emplace_back(run_range, s, c);
                }
                run_range(0, std::min(per, num_blocks));
                for (auto& th : pool) th.join();
            }
            return 1;
        }
        default:
            return 0;
    }
}

// Encodes a width x height HDR RGB f32 image (width * height * 3 floats, non-negative) to BC6H UF16 blocks
// (16 bytes per 4x4 block). level is uastc_hdr_4x4 quality level (0..4; 0 is fastest, 1 is default).
uint32_t zb_encode_bc6h(const float* rgb_f32, uint32_t width, uint32_t height, int level, uint8_t* out_blocks) {
    if (width == 0 || height == 0 || !rgb_f32 || !out_blocks) {
        return 0;
    }
    zb_encoder_init();
    basisu::uastc_hdr_4x4_codec_options opts;
    opts.init();
    opts.set_quality_level(level);
    opts.m_bc6h_err_weight = 1.0f;

    const uint32_t bx = (width + 3) / 4;
    const uint32_t by = (height + 3) / 4;
    const uint32_t num_blocks = bx * by;

    auto sanitize = [](float v) -> float {
        if (!std::isfinite(v) || v <= 0.0f) return 0.0f;
        if (v > 65504.0f) return 65504.0f;
        return v;
    };

    std::atomic<bool> failed{false};
    auto encode_rows = [&](uint32_t y0, uint32_t y1) {
        basisu::vector<basisu::astc_hdr_4x4_pack_results> all_results;
        all_results.reserve(64);
        for (uint32_t y = y0; y < y1 && !failed.load(std::memory_order_relaxed); y++) {
            for (uint32_t x = 0; x < bx; x++) {
                float rgb_pixels[16 * 3];
                basist::half_float half_pixels[16 * 3];
                for (uint32_t j = 0; j < 4; j++) {
                    uint32_t sy = y * 4 + j;
                    if (sy >= height) sy = height - 1;
                    for (uint32_t i = 0; i < 4; i++) {
                        uint32_t sx = x * 4 + i;
                        if (sx >= width) sx = width - 1;
                        const float* s = rgb_f32 + (size_t(sy) * width + sx) * 3;
                        const uint32_t k = (j * 4 + i) * 3;
                        for (uint32_t c = 0; c < 3; c++) {
                            float v = sanitize(s[c]);
                            rgb_pixels[k + c] = v;
                            half_pixels[k + c] = basisu::float_to_half_non_neg_no_nan_inf(v);
                        }
                    }
                }
                all_results.resize(0);
                if (!basisu::astc_hdr_4x4_enc_block(rgb_pixels, half_pixels, opts, all_results) ||
                    all_results.empty()) {
                    failed.store(true, std::memory_order_relaxed);
                    return;
                }
                double best_err = 1e+30;
                size_t best_idx = 0;
                for (size_t i = 0; i < all_results.size(); i++) {
                    basist::half_float unpacked[16 * 3];
                    basisu::unpack_bc6h(&all_results[i].m_bc6h_block, unpacked, false);
                    double err = basisu::compute_block_error(16, half_pixels, unpacked, opts);
                    if (i == 0 || err < best_err) {
                        best_err = err;
                        best_idx = i;
                    }
                }
                std::memcpy(out_blocks + (size_t(y) * bx + x) * 16, &all_results[best_idx].m_bc6h_block, 16);
            }
        }
    };

    const unsigned hw = std::max(1u, std::thread::hardware_concurrency());
    const unsigned threads = (num_blocks >= 256 && by >= 4 && hw > 1) ? std::min(hw, by) : 1;
    if (threads <= 1) {
        encode_rows(0, by);
    } else {
        std::vector<std::thread> pool;
        pool.reserve(threads - 1);
        const uint32_t per = (by + threads - 1) / threads;
        for (unsigned t = 1; t < threads; t++) {
            uint32_t y0 = t * per;
            if (y0 >= by) break;
            uint32_t y1 = std::min(by, y0 + per);
            pool.emplace_back(encode_rows, y0, y1);
        }
        encode_rows(0, std::min(per, by));
        for (auto& th : pool) th.join();
    }
    return failed.load(std::memory_order_relaxed) ? 0 : 1;
}

void zb_free(void* p) { basisu::basis_free_data(p); }

}
