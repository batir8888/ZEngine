#pragma once
#include "prism/Core.h"

namespace prism {
// Writes an RGBA8 image as PNG.
bool SavePng(const fs::path& path, int width, int height, const uint8_t* rgba);
}  // namespace prism
