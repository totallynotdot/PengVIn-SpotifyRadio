// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone backend tests run without the Rust adapter.
#include <cstdint>
extern "C" bool sr_native_capture(const float*, uint32_t) noexcept { return false; }
extern "C" void sr_native_volume(float) noexcept {}
