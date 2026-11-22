// ZEngine stub, not zstd: only basisu_xbc7_encode.cpp includes this header unconditionally, and with
// BASISD_SUPPORT_KTX2_ZSTD=0 (build.rs) its XUBC7 encoder refuses to run before it would call these.
#pragma once
#include <stddef.h>

static inline size_t ZSTD_compressBound(size_t srcSize) { return srcSize; }
static inline size_t ZSTD_compress(void*, size_t, const void*, size_t, int) { return (size_t)-1; }
static inline unsigned ZSTD_isError(size_t code) { return code == (size_t)-1; }
