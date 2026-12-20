#pragma once
#include "SpatialMix.h"
#include "../../src/spatial-radio/SpatialParameters.h"
#include "TableRoom.h"
#include <cstdint>

namespace spotify_radio {
class SpatialProcessor {
public:
    explicit SpatialProcessor(SpatialParameters config, float rate = 44100.0f) : settings(config),
        sampleRate(std::isfinite(rate) && rate >= 8000 && rate <= 384000 ? rate : 44100.0f),
        lowPass(1.0f - std::exp(-6.2831853f * std::min(settings.cutoff, sampleRate * 0.49f) / sampleRate)),
        tableRoom(sampleRate) {}

    void setRadioVolume(float volume) { settings.radioVolume = std::clamp(volume, 0.0f, 2.0f); }

    bool render(const short* input, float* output, unsigned frames, StereoGain gain, int32_t mode,
                float tableDistance = -1.f) {
        if (!frames) return false;
        const bool table = tableDistance >= 0 && !(mode & 1);
        if (table != wasTable) {
            tableRoom.reset();
            std::fill_n(roomBuf, kRoomBuf, 0.f);
            std::fill_n(itdBuf, kItdBuf, 0.f);
            roomDamp = tableDepth = 0;
            wasTable = table;
        }
        // The title adapter already applies the table's Low/Medium/Loud setting.
        const float volume = ((mode & 1) ? settings.interior : settings.exterior) * settings.radioVolume;
        const float duck = (mode & 4) ? settings.cinematic : ((mode & 2) ? settings.dialogue : 1.0f);
        gain = {gain.left * volume * duck, gain.right * volume * duck};
        if (quiet(gain) && quiet(previous)) {
            filtered = 0;
            return false;
        }

        float peak = 0;
        double energy = 0;
        if (input) {
            for (unsigned i = 0; i < 2 * frames; ++i) {
                const float sample = input[i] / 32768.0f;
                peak = (std::max)(peak, std::abs(sample));
                energy += sample * sample;
            }
        }
        const float seconds = frames / sampleRate;
        const float blockPower = static_cast<float>(energy / (2 * frames));
        if (blockPower > 0.0001f) {
            if (power <= 0) power = blockPower;
            power += (1.0f - std::exp(-seconds / 4.0f)) * (blockPower - power);
        }
        const float norm = settings.targetRms > 0 && power > 0
            ? std::clamp(settings.targetRms / std::sqrt(power), settings.minNormalizationGain, 1.45f) : 1.0f;
        const float blend = 1.0f - std::exp(-seconds * 1000.0f / settings.fadeMs);
        const StereoGain next{previous.left + (gain.left - previous.left) * blend,
                              previous.right + (gain.right - previous.right) * blend};
        const float nextCabin = cabin + (((mode & 1) ? 1.0f : 0.0f) - cabin) * blend;
        const float depth = std::clamp((tableDistance - .5f) / 5.f, 0.f, 1.f);
        const float nextDepth = tableDepth + (depth - tableDepth) * blend;
        // Limit the dry path here. pcm() also bounds the summed reflections.
        const float gainPeak = (std::max)({previous.left, previous.right, next.left, next.right});
        const float mixedPeak = (std::max)(peak, std::abs(filtered));
        const float scale = mixedPeak * gainPeak * norm > 0.94f
            ? 0.94f / (mixedPeak * gainPeak) : norm;

        for (unsigned i = 0; i < frames; ++i) {
            const float left = input ? input[2*i] / 32768.0f : 0;
            const float right = input ? input[2*i+1] / 32768.0f : 0;
            const float mono = (left + right) * 0.5f;
            filtered += (mono - filtered) * lowPass;
            // Tabletop/exterior speaker EQ: high-pass ~165 Hz to remove headphone sub-bass.
            hpState += (filtered - hpState) * highPass;
            const float speaker = filtered - hpState;
            const float t = float(i+1) / frames;
            const float dry = cabin + (nextCabin - cabin) * t;
            const float gL = previous.left + (next.left - previous.left) * t;
            const float gR = previous.right + (next.right - previous.right) * t;

            // Inter-aural Time Delay (ITD, up to ~0.6 ms) + short room air reflections
            // active only when exterior/table radio (dry < 1.0).
            float extL = speaker * gL;
            float extR = speaker * gR;
            if (dry < 0.999f) {
                const float gSum = gL + gR;
                const float panEst = gSum > 0.0001f ? std::clamp((gR - gL) / gSum, -1.0f, 1.0f) : 0.0f;
                const float maxItd = std::min(static_cast<float>(kItdBuf - 2), sampleRate * 0.00062f);
                const float dL = panEst > 0.0f ? panEst * maxItd : 0.0f;
                const float dR = panEst < 0.0f ? (-panEst) * maxItd : 0.0f;
                itdBuf[itdPos] = speaker;
                auto readItd = [&](float d) {
                    const int i0 = static_cast<int>(d);
                    const float frac = d - static_cast<float>(i0);
                    const float s0 = itdBuf[(itdPos - i0) & (kItdBuf - 1)];
                    const float s1 = itdBuf[(itdPos - i0 - 1) & (kItdBuf - 1)];
                    return s0 + (s1 - s0) * frac;
                };
                const float directL = readItd(dL), directR = readItd(dR);
                itdPos = (itdPos + 1) & (kItdBuf - 1);
                // Short 4-tap early room reflections + subtle damped air tail (13/23/37/53 ms).
                const int r1 = static_cast<int>(sampleRate * 0.013f);
                const int r2 = static_cast<int>(sampleRate * 0.023f);
                const int r3 = static_cast<int>(sampleRate * 0.037f);
                const int r4 = static_cast<int>(sampleRate * 0.053f);
                const float tap1 = roomBuf[(roomPos - r1) & (kRoomBuf - 1)];
                const float tap2 = roomBuf[(roomPos - r2) & (kRoomBuf - 1)];
                const float tap3 = roomBuf[(roomPos - r3) & (kRoomBuf - 1)];
                const float tap4 = roomBuf[(roomPos - r4) & (kRoomBuf - 1)];
                roomDamp += ((tap3 + tap4) * 0.5f - roomDamp) * 0.35f;
                roomBuf[roomPos] = table ? speaker : speaker + roomDamp * 0.32f;
                roomPos = (roomPos + 1) & (kRoomBuf - 1);
                const float earlyL = (tap1 * 0.42f + tap3 * 0.28f + tap4 * 0.18f);
                const float earlyR = (tap2 * 0.42f + tap4 * 0.28f + tap3 * 0.18f);
                if (table) {
                    const float distance = tableDepth + (nextDepth - tableDepth) * t;
                    const auto mix = tableRoom.process(speaker, directL, directR, gL, gR,
                                                       earlyL, earlyR, distance);
                    extL = mix.left;
                    extR = mix.right;
                } else {
                    const float roomGain = 0.26f * std::max(gL, gR);
                    extL = directL * gL + earlyL * roomGain;
                    extR = directR * gR + earlyR * roomGain;
                }
            }
            const float outL = (extL + (left * gL - extL) * dry) * scale;
            const float outR = (extR + (right * gR - extR) * dry) * scale;
            output[2*i] = pcm(outL);
            output[2*i+1] = pcm(outR);
        }
        previous = next;
        cabin = nextCabin;
        tableDepth = nextDepth;
        return true;
    }

private:
    static constexpr int kItdBuf = 64;
    static constexpr int kRoomBuf = 4096;
    static float pcm(float value) { return std::clamp(value, -0.98f, 0.98f); }
    static bool quiet(StereoGain gain) { return gain.left < 0.0001f && gain.right < 0.0001f; }
    SpatialParameters settings;
    float sampleRate;
    float lowPass, highPass = 0.022f, filtered = 0, hpState = 0, power = 0, cabin = 0;
    float itdBuf[kItdBuf]{};
    int itdPos = 0;
    float roomBuf[kRoomBuf]{};
    int roomPos = 0;
    float roomDamp = 0;
    TableRoom tableRoom;
    float tableDepth = 0;
    bool wasTable = false;
    StereoGain previous{};
};
}
