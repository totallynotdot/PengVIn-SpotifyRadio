#pragma once

#include <algorithm>
#include <cmath>

namespace spotify_radio {
struct Position { float x, y, z; };
struct StereoGain { float left, right; };

inline StereoGain spatialGain(Position vehicle, Position player, Position camera,
                              Position cameraRight, bool inVehicle, bool radioOn, float range = 35.0f) {
    if (!radioOn) return {};
    if (inVehicle) return {1, 1};
    const float dx = vehicle.x - player.x, dy = vehicle.y - player.y, dz = vehicle.z - player.z;
    const float metres = std::sqrt(dx*dx + dy*dy + dz*dz);
    if (!std::isfinite(metres) || metres >= range) return {};
    const float cx = vehicle.x - camera.x, cy = vehicle.y - camera.y;
    const float planar = std::hypot(cx, cy);
    const float horizontalRight = std::hypot(cameraRight.x, cameraRight.y);
    const bool directional = std::isfinite(planar) && planar >= 0.01f &&
                             std::isfinite(horizontalRight) && horizontalRight >= 0.01f;
    const float rx = cameraRight.x / horizontalRight, ry = cameraRight.y / horizontalRight;
    const float pan = directional
        ? std::clamp((cx / planar) * rx + (cy / planar) * ry, -1.0f, 1.0f)
        : 0.0f;
    // Camera forward in GTA XY plane (right-handed Z-up: forward = (-ry, rx)).
    const float fwdDot = directional
        ? std::clamp((cx / planar) * (-ry) + (cy / planar) * rx, -1.0f, 1.0f)
        : 1.0f;
    // Slight head-shadow attenuation when the radio is behind the camera.
    const float rear = 0.72f + 0.28f * (0.5f * (fwdDot + 1.0f));
    const float normalized = metres / range;
    const float taper = (1.0f - normalized) * (1.0f - normalized);
    // Natural inverse-distance room rolloff (half-distance ~3.5 m) * outer taper.
    const float dist = 1.0f / (1.0f + (metres / 3.5f) * (metres / 3.5f));
    const float gain = taper * dist * rear;
    // Stronger stereo separation (linear-blended constant-power) for clear 3D feel.
    const float leftPan = std::pow(0.5f * (1.0f - pan), 0.75f);
    const float rightPan = std::pow(0.5f * (1.0f + pan), 0.75f);
    return {gain * leftPan, gain * rightPan};
}
}
