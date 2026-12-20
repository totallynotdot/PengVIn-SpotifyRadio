// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "SpatialMix.h"

namespace spotify_radio {
// Four damped, unequal delay lines. The orthogonal feedback matrix spreads
// each wall reflection across the other delays without building up energy.
class TableRoom {
public:
    explicit TableRoom(float rate) {
        constexpr float seconds[] = {.0263f, .0307f, .0361f, .0413f};
        for (int i = 0; i < 4; ++i)
            lengths[i] = int(seconds[i] * std::min(rate, 48000.f));
    }

    void reset() {
        for (auto& line : lines) std::fill_n(line, capacity, 0.f);
        std::fill_n(damped, 4, 0.f);
        air = left = right = 0;
    }

    StereoGain process(float speaker, float directL, float directR, float gL, float gR,
                       float earlyL, float earlyR, float distance) {
        // Less treble and a higher reflected/direct ratio across the room.
        air += (.65f - .38f * distance) * (speaker - air);
        const float side = (gR - gL) / std::max(gL + gR, .0001f);
        const float brightness = .85f - .48f * distance;
        left += brightness * (1.f - .58f * std::max(side, 0.f)) * (directL - left);
        right += brightness * (1.f + .58f * std::min(side, 0.f)) * (directR - right);
        for (int i = 0; i < 4; ++i) {
            const float delayed = lines[i][(cursor - lengths[i]) & (capacity - 1)];
            damped[i] += .35f * (delayed - damped[i]);
        }
        const float a = damped[0], b = damped[1], c = damped[2], d = damped[3];
        const float send = .5f * air;
        // Hadamard transform scaled by 0.5 and feedback of 0.61 (~0.47 s decay).
        lines[0][cursor] = send + .305f * (a + b + c + d);
        lines[1][cursor] = send + .305f * (a - b + c - d);
        lines[2][cursor] = send + .305f * (a + b - c - d);
        lines[3][cursor] = -send + .305f * (a - b - c + d);
        cursor = (cursor + 1) & (capacity - 1);

        const float direct = .82f - .34f * distance;
        const float room = (.58f + .30f * distance) * std::max(gL, gR);
        return {direct * left * gL + room * (earlyL + .42f * (a + b - c + d)),
                direct * right * gR + room * (earlyR + .42f * (a - b + c + d))};
    }

private:
    static constexpr int capacity = 2048;
    float lines[4][capacity]{}, damped[4]{}, air{}, left{}, right{};
    int lengths[4]{}, cursor{};
};
}
