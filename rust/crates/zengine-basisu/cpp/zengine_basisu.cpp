// The few Basis Universal entry points ZEngine uses, as plain C functions (no bindgen on the Rust side).

#include "../basis_universal/transcoder/basisu_transcoder.h"
#include "../basis_universal/transcoder/basisu_transcoder_internal.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <mutex>
#if !defined(__EMSCRIPTEN__)
#include <condition_variable>
#include <functional>
#include <thread>
#include <vector>
#endif

namespace {

inline uint8_t clamp_u8(int v) { return static_cast<uint8_t>(v < 0 ? 0 : (v > 255 ? 255 : v)); }

inline int extend_4to8(int v) { return (v << 4) | v; }
inline int extend_5to8(int v) { return (v << 3) | (v >> 2); }
inline int extend_6to8(int v) { return (v << 2) | (v >> 4); }
inline int extend_7to8(int v) { return (v << 1) | (v >> 6); }

// Decodes one 8-byte ETC1 / ETC2 RGB8 4x4 block into 16 RGBA8 pixels (alpha forced to 255).
void unpack_etc2_rgb_block(const uint8_t* block, basist::color_rgba* out) {
    static constexpr int kEtc1Mod[8][4] = {
        {2, 8, -2, -8},       {5, 17, -5, -17},    {9, 29, -9, -29},     {13, 42, -13, -42},
        {18, 60, -18, -60},   {24, 80, -24, -80},  {33, 106, -33, -106}, {47, 183, -47, -183},
    };
    static constexpr int kEtc2Dist[8] = {3, 6, 11, 16, 23, 32, 41, 64};

    const uint32_t hi = (static_cast<uint32_t>(block[0]) << 24) | (static_cast<uint32_t>(block[1]) << 16) |
                        (static_cast<uint32_t>(block[2]) << 8) | static_cast<uint32_t>(block[3]);
    const uint32_t lo = (static_cast<uint32_t>(block[4]) << 24) | (static_cast<uint32_t>(block[5]) << 16) |
                        (static_cast<uint32_t>(block[6]) << 8) | static_cast<uint32_t>(block[7]);

    const bool diff = ((hi >> 1) & 1u) != 0;
    auto sign3 = [](int v) -> int { return (v & 4) ? (v - 8) : v; };

    if (diff) {
        const int r = static_cast<int>((hi >> 27) & 31u);
        const int dr = sign3(static_cast<int>((hi >> 24) & 7u));
        const int g = static_cast<int>((hi >> 19) & 31u);
        const int dg = sign3(static_cast<int>((hi >> 16) & 7u));
        const int b = static_cast<int>((hi >> 11) & 31u);
        const int db = sign3(static_cast<int>((hi >> 8) & 7u));
        const int r2 = r + dr;
        const int g2 = g + dg;
        const int b2 = b + db;

        if (r2 < 0 || r2 > 31) {
            // ETC2 T mode
            const int r1a = static_cast<int>(((hi >> 27) & 3u) << 2) | static_cast<int>((hi >> 24) & 3u);
            const int g1 = static_cast<int>((hi >> 20) & 15u);
            const int b1 = static_cast<int>((hi >> 16) & 15u);
            const int r2t = static_cast<int>((hi >> 12) & 15u);
            const int g2t = static_cast<int>((hi >> 8) & 15u);
            const int b2t = static_cast<int>((hi >> 4) & 15u);
            const int d = kEtc2Dist[((hi >> 2) & 6u) | (hi & 1u)];
            const int c1[3] = {extend_4to8(r1a), extend_4to8(g1), extend_4to8(b1)};
            const int c2[3] = {extend_4to8(r2t), extend_4to8(g2t), extend_4to8(b2t)};
            const int pal[4][3] = {
                {c1[0], c1[1], c1[2]},
                {clamp_u8(c2[0] + d), clamp_u8(c2[1] + d), clamp_u8(c2[2] + d)},
                {c2[0], c2[1], c2[2]},
                {clamp_u8(c2[0] - d), clamp_u8(c2[1] - d), clamp_u8(c2[2] - d)},
            };
            for (int y = 0; y < 4; ++y) {
                for (int x = 0; x < 4; ++x) {
                    const int bit = x * 4 + y;
                    const uint32_t idx = (((lo >> (bit + 16)) & 1u) << 1) | ((lo >> bit) & 1u);
                    out[y * 4 + x].set(static_cast<uint8_t>(pal[idx][0]), static_cast<uint8_t>(pal[idx][1]),
                                       static_cast<uint8_t>(pal[idx][2]), 255);
                }
            }
            return;
        }
        if (g2 < 0 || g2 > 31) {
            // ETC2 H mode
            const int r1h = static_cast<int>((hi >> 27) & 15u);
            const int g1h = static_cast<int>(((hi >> 24) & 7u) << 1) | static_cast<int>((hi >> 20) & 1u);
            const int b1h = static_cast<int>(((hi >> 19) & 1u) << 3) | static_cast<int>((hi >> 15) & 7u);
            const int r2h = static_cast<int>((hi >> 11) & 15u);
            const int g2h = static_cast<int>((hi >> 7) & 15u);
            const int b2h = static_cast<int>((hi >> 3) & 15u);
            const uint32_t c0v = (static_cast<uint32_t>(extend_4to8(r1h)) << 16) |
                                 (static_cast<uint32_t>(extend_4to8(g1h)) << 8) | static_cast<uint32_t>(extend_4to8(b1h));
            const uint32_t c1v = (static_cast<uint32_t>(extend_4to8(r2h)) << 16) |
                                 (static_cast<uint32_t>(extend_4to8(g2h)) << 8) | static_cast<uint32_t>(extend_4to8(b2h));
            const uint32_t da = ((hi >> 2) & 1u) ? 4u : 0u;
            const uint32_t db_ = ((hi & 1u) ? 2u : 0u) | (c0v >= c1v ? 1u : 0u);
            const int d = kEtc2Dist[da | db_];
            const int c1[3] = {extend_4to8(r1h), extend_4to8(g1h), extend_4to8(b1h)};
            const int c2[3] = {extend_4to8(r2h), extend_4to8(g2h), extend_4to8(b2h)};
            const int pal[4][3] = {
                {clamp_u8(c1[0] + d), clamp_u8(c1[1] + d), clamp_u8(c1[2] + d)},
                {clamp_u8(c1[0] - d), clamp_u8(c1[1] - d), clamp_u8(c1[2] - d)},
                {clamp_u8(c2[0] + d), clamp_u8(c2[1] + d), clamp_u8(c2[2] + d)},
                {clamp_u8(c2[0] - d), clamp_u8(c2[1] - d), clamp_u8(c2[2] - d)},
            };
            for (int y = 0; y < 4; ++y) {
                for (int x = 0; x < 4; ++x) {
                    const int bit = x * 4 + y;
                    const uint32_t idx = (((lo >> (bit + 16)) & 1u) << 1) | ((lo >> bit) & 1u);
                    out[y * 4 + x].set(static_cast<uint8_t>(pal[idx][0]), static_cast<uint8_t>(pal[idx][1]),
                                       static_cast<uint8_t>(pal[idx][2]), 255);
                }
            }
            return;
        }
        if (b2 < 0 || b2 > 31) {
            // ETC2 Planar mode
            const uint64_t all = (static_cast<uint64_t>(hi) << 32) | static_cast<uint64_t>(lo);
            const int ro = extend_6to8(static_cast<int>((all >> 57) & 63u));
            const int go1 = static_cast<int>((all >> 56) & 1u);
            const int go = extend_7to8((go1 << 6) | static_cast<int>((all >> 49) & 63u));
            const int bo = extend_6to8((static_cast<int>((all >> 48) & 1u) << 5) |
                                       (static_cast<int>((all >> 43) & 3u) << 3) |
                                       static_cast<int>((all >> 39) & 7u));
            const int rh = extend_6to8((static_cast<int>((all >> 34) & 31u) << 1) |
                                       static_cast<int>((all >> 32) & 1u));
            const int gh = extend_7to8(static_cast<int>((all >> 25) & 127u));
            const int bh = extend_6to8(static_cast<int>((all >> 19) & 63u));
            const int rv = extend_6to8(static_cast<int>((all >> 13) & 63u));
            const int gv = extend_7to8(static_cast<int>((all >> 6) & 127u));
            const int bv = extend_6to8(static_cast<int>(all & 63u));
            for (int y = 0; y < 4; ++y) {
                for (int x = 0; x < 4; ++x) {
                    const int pr = clamp_u8((x * (rh - ro) + y * (rv - ro) + 4 * ro + 2) >> 2);
                    const int pg = clamp_u8((x * (gh - go) + y * (gv - go) + 4 * go + 2) >> 2);
                    const int pb = clamp_u8((x * (bh - bo) + y * (bv - bo) + 4 * bo + 2) >> 2);
                    out[y * 4 + x].set(static_cast<uint8_t>(pr), static_cast<uint8_t>(pg), static_cast<uint8_t>(pb), 255);
                }
            }
            return;
        }
    }

    int base[2][3];
    if (diff) {
        const int r = static_cast<int>((hi >> 27) & 31u);
        const int g = static_cast<int>((hi >> 19) & 31u);
        const int b = static_cast<int>((hi >> 11) & 31u);
        const int dr = sign3(static_cast<int>((hi >> 24) & 7u));
        const int dg = sign3(static_cast<int>((hi >> 16) & 7u));
        const int db = sign3(static_cast<int>((hi >> 8) & 7u));
        base[0][0] = extend_5to8(r);
        base[0][1] = extend_5to8(g);
        base[0][2] = extend_5to8(b);
        base[1][0] = extend_5to8(r + dr);
        base[1][1] = extend_5to8(g + dg);
        base[1][2] = extend_5to8(b + db);
    } else {
        base[0][0] = extend_4to8(static_cast<int>((hi >> 28) & 15u));
        base[0][1] = extend_4to8(static_cast<int>((hi >> 20) & 15u));
        base[0][2] = extend_4to8(static_cast<int>((hi >> 12) & 15u));
        base[1][0] = extend_4to8(static_cast<int>((hi >> 24) & 15u));
        base[1][1] = extend_4to8(static_cast<int>((hi >> 16) & 15u));
        base[1][2] = extend_4to8(static_cast<int>((hi >> 8) & 15u));
    }

    const uint32_t tab[2] = {(hi >> 5) & 7u, (hi >> 2) & 7u};
    const bool flip = (hi & 1u) != 0;
    for (int y = 0; y < 4; ++y) {
        for (int x = 0; x < 4; ++x) {
            const int sub = flip ? (y >= 2 ? 1 : 0) : (x >= 2 ? 1 : 0);
            const int bit = x * 4 + y;
            const uint32_t idx = (((lo >> (bit + 16)) & 1u) << 1) | ((lo >> bit) & 1u);
            const int delta = kEtc1Mod[tab[sub]][idx];
            out[y * 4 + x].set(clamp_u8(base[sub][0] + delta), clamp_u8(base[sub][1] + delta),
                               clamp_u8(base[sub][2] + delta), 255);
        }
    }
}

// Decodes one 8-byte EAC unsigned 8-bit alpha block into the `.a` channel of 16 RGBA8 pixels.
void unpack_eac_alpha_block(const uint8_t* block, basist::color_rgba* out) {
    static constexpr int kEacMod[16][8] = {
        {-3, -6, -9, -15, 2, 5, 8, 14},     {-3, -7, -10, -13, 2, 6, 9, 12},
        {-2, -5, -8, -13, 1, 4, 7, 12},     {-2, -4, -6, -13, 1, 3, 5, 12},
        {-3, -6, -8, -12, 2, 5, 7, 11},     {-3, -7, -9, -11, 2, 6, 8, 10},
        {-4, -7, -8, -11, 3, 6, 7, 10},     {-3, -5, -8, -11, 2, 4, 7, 10},
        {-2, -6, -8, -10, 1, 5, 7, 9},      {-2, -5, -8, -10, 1, 4, 7, 9},
        {-2, -4, -8, -10, 1, 3, 7, 9},      {-2, -5, -7, -10, 1, 4, 6, 9},
        {-3, -4, -7, -10, 2, 3, 6, 9},      {-1, -2, -3, -10, 0, 1, 2, 9},
        {-4, -6, -8, -9, 3, 5, 7, 8},       {-3, -5, -7, -9, 2, 4, 6, 8},
    };
    const int base = block[0];
    const int mult = (block[1] >> 4) & 15;
    const int table = block[1] & 15;
    uint64_t bits = 0;
    for (int i = 2; i < 8; ++i) {
        bits = (bits << 8) | static_cast<uint64_t>(block[i]);
    }
    for (int x = 0; x < 4; ++x) {
        for (int y = 0; y < 4; ++y) {
            const int pixel = x * 4 + y;
            const int shift = 45 - pixel * 3;
            const int idx = static_cast<int>((bits >> shift) & 7u);
            out[y * 4 + x].a = clamp_u8(base + kEacMod[table][idx] * mult);
        }
    }
}

struct ReusableTranscoder {
    basist::ktx2_transcoder transcoder;
    bool in_use = false;
};

thread_local ReusableTranscoder g_tls_transcoder;

// Lazily initialized 64 KiB LUT for BC5 normal-map tangent-space Z reconstruction (bit-exact with sqrt + lround,
// removing per-pixel float sqrt/lround in hot unpack loops; backlog I-1.2).
struct Bc5ZLut {
    uint8_t table[256][256];
    Bc5ZLut() {
        for (int r = 0; r < 256; r++) {
            const float x = r * (2.0f / 255.0f) - 1.0f;
            const float x2 = x * x;
            for (int g = 0; g < 256; g++) {
                const float y = g * (2.0f / 255.0f) - 1.0f;
                const float z2 = 1.0f - x2 - y * y;
                const float z = z2 > 0.0f ? std::sqrt(z2) : 0.0f;
                const int b = static_cast<int>(std::lround((z * 0.5f + 0.5f) * 255.0f));
                table[r][g] = static_cast<uint8_t>(b < 0 ? 0 : (b > 255 ? 255 : b));
            }
        }
    }
};

inline const Bc5ZLut& bc5_z_lut() {
    static const Bc5ZLut lut;
    return lut;
}

#if !defined(__EMSCRIPTEN__)
// Lightweight immortal worker pool for parallel mip transcoding and large 4x4 block image unpacking (backlog I-1.2).
class TranscodePool {
public:
    TranscodePool() {
        const unsigned hw = std::max(1u, std::thread::hardware_concurrency());
        const unsigned workers = hw > 1 ? std::min(hw - 1, 7u) : 0u;
        workers_.reserve(workers);
        for (unsigned i = 0; i < workers; i++) {
            workers_.emplace_back([this]() { worker_loop(); });
        }
    }

    uint32_t total_threads() const { return static_cast<uint32_t>(workers_.size() + 1); }

    template <typename Fn>
    void parallel_for(uint32_t count, const Fn& fn) {
        if (count <= 1 || workers_.empty()) {
            for (uint32_t i = 0; i < count; i++) fn(i);
            return;
        }
        std::unique_lock<std::mutex> lease(lease_mtx_, std::try_to_lock);
        if (!lease.owns_lock()) {
            for (uint32_t i = 0; i < count; i++) fn(i);
            return;
        }
        std::atomic<uint32_t> next{0};
        std::function<void()> task = [&]() {
            for (;;) {
                const uint32_t i = next.fetch_add(1, std::memory_order_relaxed);
                if (i >= count) break;
                fn(i);
            }
        };
        {
            std::lock_guard<std::mutex> lk(mtx_);
            current_task_ = &task;
            ++generation_;
            active_workers_ = static_cast<uint32_t>(workers_.size());
        }
        work_cv_.notify_all();
        task();
        {
            std::unique_lock<std::mutex> lk(mtx_);
            done_cv_.wait(lk, [&]() { return active_workers_ == 0; });
            current_task_ = nullptr;
        }
    }

private:
    void worker_loop() {
        uint64_t seen = 0;
        for (;;) {
            std::function<void()>* fn = nullptr;
            {
                std::unique_lock<std::mutex> lk(mtx_);
                work_cv_.wait(lk, [&]() { return generation_ != seen; });
                seen = generation_;
                fn = current_task_;
            }
            if (fn) {
                (*fn)();
            }
            {
                std::lock_guard<std::mutex> lk(mtx_);
                if (--active_workers_ == 0) {
                    done_cv_.notify_one();
                }
            }
        }
    }

    std::mutex lease_mtx_;
    std::mutex mtx_;
    std::condition_variable work_cv_;
    std::condition_variable done_cv_;
    std::function<void()>* current_task_ = nullptr;
    uint64_t generation_ = 0;
    uint32_t active_workers_ = 0;
    std::vector<std::thread> workers_;
};

inline TranscodePool& transcode_pool() {
    static TranscodePool* pool = new TranscodePool();
    return *pool;
}
#endif

}  // namespace

extern "C" {

void zb_transcoder_init() {
    static std::once_flag once;
    std::call_once(once, [] { basist::basisu_transcoder_init(); });
}

// Opens a KTX2 file held in `data` (which must outlive the handle) and starts transcoding. Null when it is not a
// KTX2 file the transcoder reads. Reuses a thread-local transcoder instance when uncontended to avoid repeated
// heap allocations across textures during startup.
void* zb_ktx2_open(const uint8_t* data, uint32_t len, uint32_t* width, uint32_t* height, uint32_t* levels,
                   uint32_t* alpha, uint32_t* is_uastc) {
    basist::ktx2_transcoder* t = nullptr;
    bool borrowed = false;
    if (!g_tls_transcoder.in_use) {
        g_tls_transcoder.in_use = true;
        t = &g_tls_transcoder.transcoder;
        borrowed = true;
    } else {
        t = new basist::ktx2_transcoder();
    }
    if (!t->init(data, len) || !t->start_transcoding()) {
        if (borrowed) {
            t->clear();
            g_tls_transcoder.in_use = false;
        } else {
            delete t;
        }
        return nullptr;
    }
    *width = t->get_width();
    *height = t->get_height();
    *levels = t->get_levels();
    *alpha = t->get_has_alpha() ? 1 : 0;
    *is_uastc = t->is_uastc() ? 1 : 0;
    return t;
}

void zb_ktx2_close(void* ptr) {
    auto* t = static_cast<basist::ktx2_transcoder*>(ptr);
    if (t == &g_tls_transcoder.transcoder) {
        t->clear();
        g_tls_transcoder.in_use = false;
    } else {
        delete t;
    }
}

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
    auto* kt = static_cast<basist::ktx2_transcoder*>(t);
    auto fmt = static_cast<basist::transcoder_texture_format>(format);
    uint32_t units = basist::basis_transcoder_format_is_uncompressed(fmt)
                         ? out_size / basist::basis_get_uncompressed_bytes_per_pixel(fmt)
                         : out_size / basist::basis_get_bytes_per_block_or_pixel(fmt);
    // Skip ETC1S -> BC7 neighbor chroma filtering pass to avoid per-mip scratch allocations and speed up web load.
    const uint32_t flags = (!kt->is_uastc() && fmt == basist::transcoder_texture_format::cTFBC7_RGBA)
                               ? basist::cDecodeFlagsNoETC1SChromaFiltering
                               : 0;
    return kt->transcode_image_level(level, 0, 0, out, units, fmt, flags) ? 1 : 0;
}

// Transcodes levels `0..level_count` into `outs[i]` (`out_sizes[i]` bytes each), parallelizing across mip levels
// on native platforms with per-worker `ktx2_transcoder_state` (backlog I-1.2). Returns 1 if all levels succeed.
uint32_t zb_ktx2_transcode_levels(void* t, uint32_t level_count, uint32_t format, uint8_t* const* outs,
                                  const uint32_t* out_sizes) {
    if (!t || !outs || !out_sizes || level_count == 0) {
        return 0;
    }
    auto* kt = static_cast<basist::ktx2_transcoder*>(t);
    auto fmt = static_cast<basist::transcoder_texture_format>(format);
    const uint32_t unit_bytes = basist::basis_transcoder_format_is_uncompressed(fmt)
                                    ? basist::basis_get_uncompressed_bytes_per_pixel(fmt)
                                    : basist::basis_get_bytes_per_block_or_pixel(fmt);
    if (unit_bytes == 0) {
        return 0;
    }
    const uint32_t flags = (!kt->is_uastc() && fmt == basist::transcoder_texture_format::cTFBC7_RGBA)
                               ? basist::cDecodeFlagsNoETC1SChromaFiltering
                               : 0;
#if !defined(__EMSCRIPTEN__)
    if (level_count > 1 && out_sizes[0] >= 4096) {
        std::atomic<bool> ok{true};
        transcode_pool().parallel_for(level_count, [&](uint32_t level) {
            if (!ok.load(std::memory_order_relaxed)) return;
            basist::ktx2_transcoder_state state;
            const uint32_t units = out_sizes[level] / unit_bytes;
            if (!kt->transcode_image_level(level, 0, 0, outs[level], units, fmt, flags, 0, 0, -1, -1, &state)) {
                ok.store(false, std::memory_order_relaxed);
            }
        });
        return ok.load(std::memory_order_acquire) ? 1 : 0;
    }
#endif
    for (uint32_t level = 0; level < level_count; level++) {
        const uint32_t units = out_sizes[level] / unit_bytes;
        if (!kt->transcode_image_level(level, 0, 0, outs[level], units, fmt, flags)) {
            return 0;
        }
    }
    return 1;
}

// Unpacks one 4x4 block of BC1 (1), BC3 (3), BC4 (4), BC5 (5) or BC7 (7) into 16 RGBA8 pixels (64 bytes).
// For BC5, B holds reconstructed tangent-space Z so RGBA8 fallbacks work with both RG and RGB normal readers.
// Returns 1 on success, 0 on unknown format.
static inline uint32_t unpack_block_inner(uint32_t format, const uint8_t* block, basist::color_rgba pixels[16]) {
    switch (format) {
        case 1:
            basist::bcu::unpack_bc1(block, pixels, true, false);
            return 1;
        case 3:
            basist::bcu::unpack_bc3(block, pixels);
            return 1;
        case 4:
            for (int i = 0; i < 16; i++) {
                pixels[i].set(0, 0, 0, 255);
            }
            basist::bcu::unpack_bc4(block, &pixels[0].r, sizeof(basist::color_rgba));
            return 1;
        case 5: {
            for (int i = 0; i < 16; i++) {
                pixels[i].set(128, 128, 255, 255);
            }
            basist::bcu::unpack_bc5(block, pixels);
            const auto& lut = bc5_z_lut();
            for (int i = 0; i < 16; i++) {
                pixels[i].b = lut.table[pixels[i].r][pixels[i].g];
                pixels[i].a = 255;
            }
            return 1;
        }
        case 7:
            return basist::bc7u::unpack_bc7(block, pixels) ? 1 : 0;
        case 10:
            unpack_etc2_rgb_block(block, pixels);
            return 1;
        case 11:
            unpack_etc2_rgb_block(block + 8, pixels);
            unpack_eac_alpha_block(block, pixels);
            return 1;
        case 12: {
            astc_helpers::log_astc_block log_blk;
            if (!astc_helpers::unpack_block(block, log_blk, 4, 4) ||
                !astc_helpers::decode_block(log_blk, pixels, 4, 4, astc_helpers::cDecodeModeLDR8)) {
                return 0;
            }
            return 1;
        }
        default:
            return 0;
    }
}

uint32_t zb_unpack_bc_block(uint32_t format, const uint8_t* block, uint8_t* out_rgba) {
    if (format > 7u) return 0;
    zb_transcoder_init();
    basist::color_rgba pixels[16];
    if (!unpack_block_inner(format, block, pixels)) return 0;
    std::memcpy(out_rgba, pixels, 64);
    return 1;
}

// Unpacks one 4x4 compressed block of `format`: BC1/3/4/5/7, Etc2Rgb (10), Etc2Rgba (11) or Astc4x4 (12)
// into 16 RGBA8 pixels (64 bytes). Returns 1 on success, 0 on error or unknown format.
uint32_t zb_unpack_block(uint32_t format, const uint8_t* block, uint8_t* out_rgba) {
    zb_transcoder_init();
    basist::color_rgba pixels[16];
    if (!unpack_block_inner(format, block, pixels)) return 0;
    std::memcpy(out_rgba, pixels, 64);
    return 1;
}

// Unpacks an entire `width x height` image of 4x4 blocks in a single FFI call (one init, direct row writes,
// parallelized across block rows on native platforms; backlog I-1.2).
uint32_t zb_unpack_image(uint32_t format, const uint8_t* blocks, uint32_t width, uint32_t height, uint32_t stride,
                         uint8_t* out_rgba) {
    zb_transcoder_init();
    const uint32_t bx = (width + 3) / 4;
    const uint32_t by = (height + 3) / 4;
    auto unpack_rows = [&](uint32_t y0, uint32_t y1) -> bool {
        basist::color_rgba pixels[16];
        for (uint32_t y = y0; y < y1; y++) {
            const uint32_t rows = (height - y * 4 < 4) ? (height - y * 4) : 4;
            for (uint32_t x = 0; x < bx; x++) {
                const uint8_t* blk = blocks + (size_t(y) * bx + x) * stride;
                if (!unpack_block_inner(format, blk, pixels)) return false;
                const uint32_t cols = (width - x * 4 < 4) ? (width - x * 4) : 4;
                for (uint32_t j = 0; j < rows; j++) {
                    uint8_t* dst = out_rgba + (size_t(y * 4 + j) * width + x * 4) * 4;
                    std::memcpy(dst, &pixels[j * 4], size_t(cols) * 4);
                }
            }
        }
        return true;
    };
#if !defined(__EMSCRIPTEN__)
    const uint32_t num_blocks = bx * by;
    if (num_blocks >= 1024 && by >= 8) {
        const uint32_t chunks = std::min(by, transcode_pool().total_threads() * 2);
        const uint32_t rows_per = (by + chunks - 1) / chunks;
        const uint32_t chunk_count = (by + rows_per - 1) / rows_per;
        std::atomic<bool> ok{true};
        transcode_pool().parallel_for(chunk_count, [&](uint32_t c) {
            if (!ok.load(std::memory_order_relaxed)) return;
            const uint32_t y0 = c * rows_per;
            const uint32_t y1 = std::min(by, y0 + rows_per);
            if (!unpack_rows(y0, y1)) {
                ok.store(false, std::memory_order_relaxed);
            }
        });
        return ok.load(std::memory_order_acquire) ? 1 : 0;
    }
#endif
    return unpack_rows(0, by) ? 1 : 0;
}

}
