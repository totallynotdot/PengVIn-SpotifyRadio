// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <ctime>
#include "spotify_radio.h"
#include "mpris.h"
#include "SpatialMix.h"
namespace radio {
inline uint64_t monotonicNs() noexcept {
    timespec ts{}; clock_gettime(CLOCK_MONOTONIC, &ts);
    return uint64_t(ts.tv_sec)*1000000000ull + uint64_t(ts.tv_nsec);
}
// Short retries for a cold connection. Persistent failures back off to
// the original interval. Only the displayed metadata survives a brief gap.
class ConnectionRetry {
    uint64_t retryAt{}, keepUntil{};
    unsigned failures{};
public:
    bool ready(uint64_t now) const { return now>=retryAt; }
    bool keepDisplay(uint64_t now) const { return failures && now<keepUntil; }
    void failed(uint64_t now) {
        constexpr uint64_t delaysMs[]={50,150,450,1000,2000};
        if (!failures) keepUntil=now+750000000ull;
        retryAt=now+delaysMs[failures]*1000000ull;
        if (failures<4) ++failures;
    }
    void connected() { *this={}; }
};
struct MixState {
    uint64_t time{};
    spotify_radio::StereoGain gain{};
    int32_t mode{};
    bool hardMute{true};
    uint64_t lifetime{400000000};
    float volume{1};
    float tableDistance{-1};
};
inline bool fresh(const sr_state& state, uint64_t now) {
    const uint64_t ttl = state.flags & (SR_INTERIOR | SR_HEADPHONES) ? 2500000000ull : 400000000ull;
    return (state.flags & SR_VALID) && state.timestamp_ns <= now && now-state.timestamp_ns <= ttl;
}
inline MixState mixState(const sr_state& s, uint64_t now) {
    MixState m; m.time = s.timestamp_ns; m.volume = s.radio_volume;
    const auto f = s.flags;
    m.lifetime = f & (SR_INTERIOR | SR_HEADPHONES) ? 2500000000ull : 400000000ull;
    m.hardMute = !fresh(s, now) || !(f & SR_POWERED) || (f & SR_PAUSED) || s.radio_volume == 0;
    m.mode = ((f & (SR_INTERIOR | SR_HEADPHONES)) ? 1 : 0) | ((f & SR_DIALOGUE) ? 2 : 0) | ((f & SR_CINEMATIC) ? 4 : 0);
    if (m.hardMute || !(f & SR_SELECTED)) return m;
    const auto pos = [](sr_vec3 p) { return spotify_radio::Position{p.x,p.y,p.z}; };
    m.gain = spotify_radio::spatialGain(pos(s.source), pos(s.listener), pos(s.camera), pos(s.camera_right),
        f & (SR_INTERIOR | SR_HEADPHONES), true, 35.f);
    if ((f & SR_TABLE_RADIO) && !(m.mode & 1)) {
        m.tableDistance = std::hypot(s.source.x - s.listener.x, s.source.y - s.listener.y,
                                     s.source.z - s.listener.z);
    }
    m.gain.left *= s.receiver_volume; m.gain.right *= s.receiver_volume;
    return m;
}
// Decision and acknowledgement are separate: a failed D-Bus request never owns
// a pause. Session-owner changes and explicit user transport invalidate ownership.
class PlaybackPolicy {
    bool owned_{}, autoTried_{};
    unsigned playAttempts_{};
    uint64_t retryPlayAt_{};
    void arm() { autoTried_=false; playAttempts_=0; retryPlayAt_=0; }
    void finishStart() { autoTried_=true; playAttempts_=0; retryPlayAt_=0; }
    std::string owner_, track_, pending_, pendingTrack_;
    uint64_t deadline_{};
public:
    void reset() { arm(); owned_=false; owner_.clear(); track_.clear(); pending_.clear(); deadline_=0; }
    void userAction() { finishStart(); owned_ = false; pending_.clear(); }
    bool pending() const { return !pending_.empty(); }
    void sent(const std::string& method, uint64_t now, const Track& track) {
        pending_=method; pendingTrack_=track.id; deadline_=now+1000000000ull;
    }
    void observe(const Track& track, uint64_t now) {
        if (pending_.empty()) return;
        if (now>deadline_ || track.id!=pendingTrack_) {
            pending_.clear(); owned_=false; return;
        }
        if ((pending_=="Pause" && track.status=="Paused") || (pending_=="Play" && track.status=="Playing")) {
            acknowledged(pending_,track); pending_.clear();
        }
    }
    bool ownsPause() const { return owned_; }
    void acknowledged(const std::string& method, const Track& track) {
        if (method == "Pause") { owned_ = true; track_ = track.id; }
        else if (method == "Play") { owned_=false; finishStart(); }
    }
    std::string update(const sr_state& state, uint64_t now, const std::string& owner,
                       const Track& track, bool autoplay) {
        if (owner != owner_) { reset(); owner_ = owner; }
        if (owned_ && (track.status != "Paused" || track.id != track_)) owned_ = false;
        if (!fresh(state, now)) return {};
        const auto f = state.flags;
        // A stopped car receiver can retain SELECTED across a vehicle change.
        // Observe power even while waiting for the previous Pause acknowledgement.
        if (!(f & SR_SELECTED) || !(f & (SR_PAUSED | SR_POWERED))) arm();
        if (!pending_.empty()) return {};
        if (!(f & SR_SELECTED)) {
            // Spotify belongs to the title while this mod is active, including
            // before the first tuning. Retry until the player acknowledges Pause.
            if (track.status == "Playing") return "Pause";
            return {};
        }
        const bool blocked = (f & SR_PAUSED) || !(f & SR_POWERED);
        if (blocked && track.status == "Playing") return "Pause";
        if (!blocked) {
            if (track.status == "Playing") finishStart();
            // The player can refuse Play briefly while rebuilding its audio stream.
            // Limit retries to this activation and never toggle a playing track.
            const bool resumable = track.status == "Paused" || track.status == "Stopped";
            if (resumable && (owned_ || (autoplay && !autoTried_))
                && now >= retryPlayAt_ && playAttempts_ < 4) {
                static constexpr uint64_t backoffNs[] = {
                    200000000ull, 500000000ull, 1000000000ull, 1000000000ull
                };
                retryPlayAt_ = now + backoffNs[playAttempts_++];
                return "Play";
            }
        }
        return {};
    }
};
}
