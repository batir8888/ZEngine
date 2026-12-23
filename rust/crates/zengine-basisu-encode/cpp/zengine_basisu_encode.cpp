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
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>

namespace {

// Guards against nested thread oversubscription when Rust's JobSystem invokes encoders in parallel across textures.
std::atomic<uint32_t> g_active_encodes{0};
std::mutex g_shared_pool_mtx;

// Immortal persistent job_pool so repeated mip/texture encodes never spawn/join OS threads or deadlock at CRT exit.
basisu::job_pool* shared_job_pool() {
    static basisu::job_pool* pool = []() {
        const uint32_t hw = std::max(1u, std::thread::hardware_concurrency());
        return new basisu::job_pool(hw);
    }();
    return pool;
}

// Single-threaded job_pool (spawns zero worker threads) used when another thread is already encoding concurrently.
basisu::job_pool* inline_job_pool() {
    thread_local basisu::job_pool pool(1);
    return &pool;
}

struct PoolLease {
    basisu::job_pool* pool = nullptr;
    bool owns_shared = false;
    bool multithreaded = false;

    explicit PoolLease(bool allow_mt) {
        const uint32_t active = g_active_encodes.fetch_add(1, std::memory_order_acq_rel) + 1;
        if (allow_mt && active == 1 && std::thread::hardware_concurrency() > 1 && g_shared_pool_mtx.try_lock()) {
            pool = shared_job_pool();
            owns_shared = true;
            multithreaded = pool->get_total_threads() > 1;
        } else {
            pool = inline_job_pool();
        }
    }

    ~PoolLease() {
        if (owns_shared) {
            g_shared_pool_mtx.unlock();
        }
        g_active_encodes.fetch_sub(1, std::memory_order_acq_rel);
    }

    PoolLease(const PoolLease&) = delete;
    PoolLease& operator=(const PoolLease&) = delete;
};

// Encodes a pre-built mip chain directly through basisu::basis_compressor: single mip copy (no intermediate vector),
// reusable thread pool (zero nested oversubscription), and stats disabled (avoids wasted PSNR-HVS-M decode pass).
void* compress_ktx2_direct(basist::basis_tex_format mode, const uint8_t* const* levels, const uint32_t* widths,
                           const uint32_t* heights, uint32_t count, uint32_t srgb, int quality, int effort,
                           uint32_t pack_level, float rdo_quality, size_t* size) {
    if (!size || count == 0 || !levels || !widths || !heights) {
        return nullptr;
    }
    *size = 0;

    const bool want_mt = (size_t(widths[0]) * heights[0]) >= (64 * 64);
    PoolLease lease(want_mt);

    basisu::basis_compressor_params params;
    params.set_format_mode(mode);
    params.m_pJob_pool = lease.pool;
    params.m_multithreading = lease.multithreaded;
    params.m_create_ktx2_file = true;
    params.m_write_output_basis_or_ktx2_files = false;
    params.m_compute_stats = false;
    params.m_print_stats = false;
    params.m_status_output = false;

    const bool srgb_flag = srgb != 0;
    params.m_perceptual = srgb_flag;
    params.m_ktx2_and_basis_srgb_transfer_function = srgb_flag;
    params.m_mip_srgb = srgb_flag;
    params.set_ldr_srgb_channel_weights(srgb_flag);

    params.m_source_images.resize(1);
    params.m_source_images[0].resize(widths[0], heights[0]);
    std::memcpy(params.m_source_images[0].get_ptr(), levels[0], size_t(widths[0]) * heights[0] * 4);

    if (count > 1) {
        params.m_source_mipmap_images.resize(1);
        params.m_source_mipmap_images[0].resize(count - 1);
        for (uint32_t i = 1; i < count; i++) {
            params.m_source_mipmap_images[0][i - 1].resize(widths[i], heights[i]);
            std::memcpy(params.m_source_mipmap_images[0][i - 1].get_ptr(), levels[i],
                        size_t(widths[i]) * heights[i] * 4);
        }
    }

    if (mode == basist::basis_tex_format::cUASTC_LDR_4x4) {
        params.m_pack_uastc_ldr_4x4_flags = pack_level & basisu::cPackUASTCLevelMask;
        if (rdo_quality > 0.0f) {
            params.m_rdo_uastc_ldr_4x4 = true;
            params.m_rdo_uastc_ldr_4x4_quality_scalar = rdo_quality;
        }
    } else if (quality != -1 || effort != -1) {
        params.set_format_mode_and_quality_effort(mode, quality, effort, false);
    }

    basisu::basis_compressor comp;
    if (!comp.init(params) || comp.process() != basisu::basis_compressor::cECSuccess) {
        return nullptr;
    }
    const basisu::uint8_vec& out_vec = comp.get_output_ktx2_file();
    void* out = std::malloc(out_vec.size());
    if (!out) {
        return nullptr;
    }
    if (!out_vec.empty()) {
        std::memcpy(out, out_vec.get_ptr(), out_vec.size());
    }
    *size = out_vec.size();
    return out;
}

inline void extract_block_rgba(const uint8_t* rgba, uint32_t width, uint32_t height, uint32_t bx_idx, uint32_t by_idx,
                               basisu::color_rgba dst[16]) {
    const uint32_t px0 = bx_idx * 4;
    const uint32_t py0 = by_idx * 4;
    if (px0 + 4 <= width && py0 + 4 <= height) {
        const size_t row_stride = size_t(width) * 4;
        const uint8_t* src = rgba + (size_t(py0) * width + px0) * 4;
        std::memcpy(&dst[0], src, 16);
        std::memcpy(&dst[4], src + row_stride, 16);
        std::memcpy(&dst[8], src + row_stride * 2, 16);
        std::memcpy(&dst[12], src + row_stride * 3, 16);
    } else {
        for (uint32_t j = 0; j < 4; j++) {
            const uint32_t sy = std::min(py0 + j, height - 1);
            for (uint32_t i = 0; i < 4; i++) {
                const uint32_t sx = std::min(px0 + i, width - 1);
                const uint8_t* s = rgba + (size_t(sy) * width + sx) * 4;
                dst[j * 4 + i].set(s[0], s[1], s[2], s[3]);
            }
        }
    }
}

}  // namespace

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
    return compress_ktx2_direct(basist::basis_tex_format::cETC1S, levels, widths, heights, count, srgb, quality, effort,
                                0, 0.0f, size);
}

// Encodes a mip chain of RGBA8 levels to a UASTC LDR 4x4 KTX2 file (with RDO when rdo_quality > 0; no KTX2 Zstd
// supercompression because ZENGPAK2 deflates .ptex files itself). Returns a buffer to free with zb_free, null on error.
void* zb_encode_uastc(const uint8_t* const* levels, const uint32_t* widths, const uint32_t* heights, uint32_t count,
                      uint32_t srgb, uint32_t pack_level, float rdo_quality, size_t* size) {
    return compress_ktx2_direct(basist::basis_tex_format::cUASTC_LDR_4x4, levels, widths, heights, count, srgb, -1, -1,
                                pack_level, rdo_quality, size);
}

// Encodes a width x height RGBA8 image to tightly-packed 4x4 BC blocks (edges clamped).
// format: 1=BC1 (8B), 3=BC3 (16B), 4=BC4 (8B), 5=BC5 (16B), 7=BC7 (16B).
// quality: 0=fast/normal, 1=higher (for BC3/4/5 refit; for BC7: 0=veryfast, 1=fast, 2=basic).
// Fuses L1-resident 4x4 tile swizzle + block encoding in chunks across the shared pool (backlog I-1.1).
uint32_t zb_encode_bc(uint32_t format, const uint8_t* rgba, uint32_t width, uint32_t height, uint32_t srgb,
                      uint32_t quality, uint8_t* out_blocks) {
    if (width == 0 || height == 0 || !rgba || !out_blocks) {
        return 0;
    }
    if (format != 1 && format != 3 && format != 4 && format != 5 && format != 7) {
        return 0;
    }
    zb_encoder_init();
    const uint32_t bx = (width + 3) / 4;
    const uint32_t by = (height + 3) / 4;
    const uint32_t num_blocks = bx * by;
    const size_t block_bytes = (format == 1 || format == 4) ? 8 : 16;

    bc7e_scalar::bc7e_compress_block_params bc7_params;
    if (format == 7) {
        const bool perceptual = srgb != 0;
        if (quality == 0) {
            bc7e_scalar::bc7e_compress_block_params_init_veryfast(&bc7_params, perceptual);
        } else if (quality == 1) {
            bc7e_scalar::bc7e_compress_block_params_init_fast(&bc7_params, perceptual);
        } else {
            bc7e_scalar::bc7e_compress_block_params_init_basic(&bc7_params, perceptual);
        }
    }

    auto encode_range = [&](uint32_t start, uint32_t count) {
        constexpr uint32_t kTileBatch = 256;
        basisu::color_rgba scratch[kTileBatch * 16];
        uint32_t done = 0;
        while (done < count) {
            const uint32_t n = std::min(kTileBatch, count - done);
            for (uint32_t k = 0; k < n; k++) {
                const uint32_t idx = start + done + k;
                extract_block_rgba(rgba, width, height, idx % bx, idx / bx, &scratch[k * 16]);
            }
            uint8_t* dst = out_blocks + size_t(start + done) * block_bytes;
            switch (format) {
                case 1:
                    basisu::bc_spmd::encode_bc1(dst, scratch, n, true);
                    break;
                case 3:
                    basisu::bc_spmd::encode_bc3(dst, scratch, n, true, quality > 0);
                    break;
                case 4:
                    basisu::bc_spmd::encode_bc4(dst, scratch, n, true, quality > 0);
                    break;
                case 5:
                    basisu::bc_spmd::encode_bc5(dst, scratch, n, true, quality > 0);
                    break;
                case 7:
                    bc7e_scalar::bc7e_compress_blocks(n, reinterpret_cast<uint64_t*>(dst),
                                                      reinterpret_cast<const uint32_t*>(scratch), &bc7_params);
                    break;
            }
            done += n;
        }
    };

    const bool want_mt = num_blocks >= 512;
    PoolLease lease(want_mt);
    const uint32_t threads =
        lease.multithreaded ? std::min<uint32_t>(uint32_t(lease.pool->get_total_threads()), num_blocks / 256) : 1;
    if (threads <= 1) {
        encode_range(0, num_blocks);
    } else {
        const uint32_t per = (num_blocks + threads - 1) / threads;
        for (uint32_t t = 1; t < threads; t++) {
            const uint32_t s = t * per;
            if (s >= num_blocks) break;
            const uint32_t c = std::min(per, num_blocks - s);
            lease.pool->add_job([&, s, c]() { encode_range(s, c); });
        }
        encode_range(0, std::min(per, num_blocks));
        lease.pool->wait_for_all();
    }
    return 1;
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

    const bool want_mt = num_blocks >= 256 && by >= 4;
    PoolLease lease(want_mt);
    const uint32_t threads =
        lease.multithreaded ? std::min<uint32_t>(uint32_t(lease.pool->get_total_threads()), by) : 1;
    if (threads <= 1) {
        encode_rows(0, by);
    } else {
        const uint32_t per = (by + threads - 1) / threads;
        for (uint32_t t = 1; t < threads; t++) {
            const uint32_t y0 = t * per;
            if (y0 >= by) break;
            const uint32_t y1 = std::min(by, y0 + per);
            lease.pool->add_job([&, y0, y1]() { encode_rows(y0, y1); });
        }
        encode_rows(0, std::min(per, by));
        lease.pool->wait_for_all();
    }
    return failed.load(std::memory_order_relaxed) ? 0 : 1;
}

void zb_free(void* p) { basisu::basis_free_data(p); }

}
