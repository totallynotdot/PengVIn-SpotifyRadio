// SPDX-License-Identifier: GPL-3.0-or-later
//! Diagnostic over the PengVIn APU Opus PCM tap (v2).
//!
//! v1 keyed a tiny evicting slot table by a churning stream id (seen ranging to
//! 114+ at ~30k decode calls / 5 s), so almost every read saw one call per id
//! and the "dropped" figure double-counted already-consumed samples. v2 keeps a
//! fixed, directly indexed per-id table (0..=IDS-1) with no eviction: every id
//! folds into its own cell, out-of-range ids fold into one overflow cell, and
//! true interval deltas come from per-id cumulative baselines on the reader.
//!
//! The tap callback runs on decoder threads, concurrently with the title and
//! with each other, for every decoded Opus frame. It stays strictly lock-free
//! and allocation-free, measures PCM before optional private replacement, and
//! makes no game calls, no I/O and no backend calls. A stream id is treated as
//! neither stable nor unique and is NOT assumed to be one audio source: the
//! reader reports per-id rates so phases can be compared without that
//! assumption.

use crate::Services;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Directly indexed id capacity. The live run showed ids to ~114; 1024 leaves
/// ample headroom and costs a fixed, small static table. Ids at or above this
/// fold into the overflow cell and are reported separately (never mixed).
const IDS: usize = 1024;

/// One id's cumulative counters. Mono and stereo are kept apart because the
/// native radio voices decode mono while our stereo capture path differs; a
/// single id could in principle carry either across time, so both are counted.
#[repr(C)]
struct IdCell {
    // Per-channel-config tap invocations and decoded frames, cumulative.
    mono_calls: AtomicU64,
    mono_frames: AtomicU64,
    stereo_calls: AtomicU64,
    stereo_frames: AtomicU64,
    // Sample-weighted sum of squares in micro-units (mean_sq * samples * 1e6),
    // cumulative and saturating; the reader divides by interval samples for a
    // sample-weighted mean energy that is unbiased across uneven frame counts.
    energy_u: AtomicU64,
    samples: AtomicU64,
    // Peak absolute sample in milli-units for the current interval. The reader
    // swaps it to zero each snapshot, so it is a true per-interval peak.
    peak_milli: AtomicU32,
    _pad: AtomicU32,
}

impl IdCell {
    const fn new() -> Self {
        Self {
            mono_calls: AtomicU64::new(0),
            mono_frames: AtomicU64::new(0),
            stereo_calls: AtomicU64::new(0),
            stereo_frames: AtomicU64::new(0),
            energy_u: AtomicU64::new(0),
            samples: AtomicU64::new(0),
            peak_milli: AtomicU32::new(0),
            _pad: AtomicU32::new(0),
        }
    }
}

static TABLE: [IdCell; IDS] = [const { IdCell::new() }; IDS];
/// The overflow cell for ids >= IDS, plus a count of out-of-range tap calls so
/// the reader can show that some ids could not be tracked by index.
static OVERFLOW: IdCell = IdCell::new();
static OVERFLOW_CALLS: AtomicU64 = AtomicU64::new(0);
/// Cumulative tap invocations and decoded frames across all ids, for totals and
/// a sanity cross-check against the per-id sums.
static TOTAL_CALLS: AtomicU64 = AtomicU64::new(0);
static TOTAL_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Fold one decode into the cumulative counters. Read-only over `pcm`.
fn fold(
    cell: &IdCell,
    channels: u16,
    frame_count: usize,
    sumsq_u: u64,
    samples: u64,
    peak_milli: u32,
) {
    if channels == 1 {
        cell.mono_calls.fetch_add(1, Ordering::Relaxed);
        cell.mono_frames
            .fetch_add(frame_count as u64, Ordering::Relaxed);
    } else {
        cell.stereo_calls.fetch_add(1, Ordering::Relaxed);
        cell.stereo_frames
            .fetch_add(frame_count as u64, Ordering::Relaxed);
    }
    cell.energy_u.fetch_add(sumsq_u, Ordering::Relaxed);
    cell.samples.fetch_add(samples, Ordering::Relaxed);
    let mut cur = cell.peak_milli.load(Ordering::Relaxed);
    while peak_milli > cur {
        match cell.peak_milli.compare_exchange_weak(
            cur,
            peak_milli,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(observed) => cur = observed,
        }
    }
}

// Playback needs no per-stream diagnostics. Reject mono and unrelated ids
// before constructing a slice or scanning any samples.
extern "C" fn playback(_: usize, id: u32, channels: u16, pcm: *mut f32, frames: usize) {
    if channels == 2 && id < 256 && (1..=960).contains(&frames) && !pcm.is_null() {
        // SAFETY: the APU owns an exclusive stereo buffer for this callback.
        let samples = unsafe { std::slice::from_raw_parts_mut(pcm, frames * 2) };
        crate::native::process(id as u8, samples);
    }
}

/// The registered diagnostic tap. Reads `pcm` (interleaved `frame_count * channels` f32),
/// folds bounded counters, then dispatches the opt-in native path. No locks, allocation, I/O or
/// game/backend calls. `user` is unused; state lives in process statics so the
/// callback stays valid for every copy of the SDK table.
extern "C" fn tap(_user: usize, stream_id: u32, channels: u16, pcm: *mut f32, frame_count: usize) {
    if pcm.is_null() || frame_count == 0 || channels == 0 || channels > 2 {
        return;
    }
    if frame_count > 5760 {
        return;
    }
    let samples = frame_count * channels as usize;
    // SAFETY: the APU contract hands us exactly `frame_count * channels`
    // readable, exclusively-borrowed interleaved f32 samples for this call.
    let pcm = unsafe { std::slice::from_raw_parts_mut(pcm, samples) };

    let mut sumsq = 0.0f64;
    let mut peak = 0.0f32;
    for &s in pcm.iter() {
        if s.is_finite() {
            let a = s.abs();
            if a > peak {
                peak = a;
            }
            sumsq += (s as f64) * (s as f64);
        }
    }
    // Sample-weighted: store the summed squares (scaled), not the per-call mean,
    // so the interval mean is sum(sq)/sum(samples) regardless of frame counts.
    let sumsq_u = (sumsq * 1.0e6).clamp(0.0, u64::MAX as f64) as u64;
    let peak_milli = (peak * 1000.0).clamp(0.0, u32::MAX as f32) as u32;

    TOTAL_CALLS.fetch_add(1, Ordering::Relaxed);
    TOTAL_FRAMES.fetch_add(frame_count as u64, Ordering::Relaxed);

    let id = stream_id as usize;
    if id < IDS {
        fold(
            &TABLE[id],
            channels,
            frame_count,
            sumsq_u,
            samples as u64,
            peak_milli,
        );
    } else {
        OVERFLOW_CALLS.fetch_add(1, Ordering::Relaxed);
        fold(
            &OVERFLOW,
            channels,
            frame_count,
            sumsq_u,
            samples as u64,
            peak_milli,
        );
    }
    if channels == 2 && frame_count <= 960 && stream_id < 256 {
        crate::native::process(stream_id as u8, pcm);
    }
}

/// One id's interval snapshot for the log.
#[derive(Clone, Copy)]
pub struct StreamStat {
    pub stream_id: u32,
    pub mono_calls: u64,
    pub mono_frames: u64,
    pub stereo_calls: u64,
    pub stereo_frames: u64,
    /// Sample-weighted mean energy over the interval in micro-units (mean square
    /// x1e6): interval sum(sq) / interval samples.
    pub mean_energy_u: u64,
    pub peak_milli: u32,
}

impl StreamStat {
    pub fn calls(&self) -> u64 {
        self.mono_calls + self.stereo_calls
    }
    /// True when this id carried mono decodes with no stereo this interval.
    pub fn sustained_mono(&self) -> bool {
        self.mono_calls > 0 && self.stereo_calls == 0
    }
    pub fn has_stereo(&self) -> bool {
        self.stereo_calls > 0
    }
    /// A mixed window: both mono and stereo decodes landed on this id this
    /// interval, so the id is not one stable channel configuration.
    pub fn mixed(&self) -> bool {
        self.mono_calls > 0 && self.stereo_calls > 0
    }
}

/// A read-and-reset-peak snapshot over all ids active since the previous call.
pub struct Snapshot {
    pub total_calls: u64,
    pub total_frames: u64,
    /// Tap calls this interval whose id was out of range and folded into the
    /// overflow cell. A true interval figure, distinct from cumulative totals.
    pub overflow_calls: u64,
    /// Count of distinct in-range ids active this interval.
    pub active_ids: usize,
    pub active: Vec<StreamStat>,
}

/// Reader-side cumulative baselines, one per id plus overflow. Lives on the tick
/// thread only; the atomics it reads are updated by the tap threads.
pub struct Probe {
    diagnostics: bool,
    handle: Option<u64>,
    base_mono_calls: Box<[u64; IDS]>,
    base_mono_frames: Box<[u64; IDS]>,
    base_stereo_calls: Box<[u64; IDS]>,
    base_stereo_frames: Box<[u64; IDS]>,
    base_energy: Box<[u64; IDS]>,
    base_samples: Box<[u64; IDS]>,
    base_overflow_calls: u64,
}

impl Default for Probe {
    fn default() -> Self {
        Probe {
            diagnostics: false,
            handle: None,
            base_mono_calls: Box::new([0; IDS]),
            base_mono_frames: Box::new([0; IDS]),
            base_stereo_calls: Box::new([0; IDS]),
            base_stereo_frames: Box::new([0; IDS]),
            base_energy: Box::new([0; IDS]),
            base_samples: Box::new([0; IDS]),
            base_overflow_calls: 0,
        }
    }
}

impl Probe {
    /// Registers the tap. Returns a disabled probe (no handle) if the APU tap is
    /// unavailable, so the caller silently continues without diagnostics.
    pub fn start(s: &Services) -> Self {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};
        let dir = Path::new(OsStr::from_bytes(s.data.as_bytes()));
        let diagnostics = dir.join("apu-probe.enabled").is_file();
        let handle = if diagnostics {
            s.apu.register(tap, 0)
        } else if dir.join("native-radio.enabled").is_file() {
            s.apu.register(playback, 0)
        } else {
            None
        };
        let mut probe = Probe::default();
        probe.handle = handle;
        probe.diagnostics = diagnostics && handle.is_some();
        probe
    }

    pub fn diagnostics(&self) -> bool {
        self.diagnostics
    }

    pub fn enabled(&self) -> bool {
        self.handle.is_some()
    }

    /// Computes per-id interval deltas from cumulative counters. Because every id
    /// owns a fixed cell with no eviction, deltas are exact with zero loss; the
    /// only bounded loss is out-of-range ids, surfaced as `overflow_calls`.
    pub fn snapshot(&mut self) -> Snapshot {
        let mut active = Vec::new();
        for id in 0..IDS {
            let cell = &TABLE[id];
            let mono_calls = cell.mono_calls.load(Ordering::Relaxed);
            let stereo_calls = cell.stereo_calls.load(Ordering::Relaxed);
            // Cheap early-out for the vast majority of idle ids.
            if mono_calls == self.base_mono_calls[id] && stereo_calls == self.base_stereo_calls[id]
            {
                continue;
            }
            let mono_frames = cell.mono_frames.load(Ordering::Relaxed);
            let stereo_frames = cell.stereo_frames.load(Ordering::Relaxed);
            let energy = cell.energy_u.load(Ordering::Relaxed);
            let samples = cell.samples.load(Ordering::Relaxed);
            // Interval deltas; saturating_sub guards the impossible wrap.
            let d_mono_calls = mono_calls.saturating_sub(self.base_mono_calls[id]);
            let d_mono_frames = mono_frames.saturating_sub(self.base_mono_frames[id]);
            let d_stereo_calls = stereo_calls.saturating_sub(self.base_stereo_calls[id]);
            let d_stereo_frames = stereo_frames.saturating_sub(self.base_stereo_frames[id]);
            let d_energy = energy.saturating_sub(self.base_energy[id]);
            let d_samples = samples.saturating_sub(self.base_samples[id]);
            self.base_mono_calls[id] = mono_calls;
            self.base_mono_frames[id] = mono_frames;
            self.base_stereo_calls[id] = stereo_calls;
            self.base_stereo_frames[id] = stereo_frames;
            self.base_energy[id] = energy;
            self.base_samples[id] = samples;
            // Swap the interval peak to zero so it is per-interval.
            let peak_milli = cell.peak_milli.swap(0, Ordering::Relaxed);
            active.push(StreamStat {
                stream_id: id as u32,
                mono_calls: d_mono_calls,
                mono_frames: d_mono_frames,
                stereo_calls: d_stereo_calls,
                stereo_frames: d_stereo_frames,
                mean_energy_u: if d_samples > 0 {
                    d_energy / d_samples
                } else {
                    0
                },
                peak_milli,
            });
        }
        // Most active first; stable by id for repeatable rows.
        active.sort_by(|a, b| {
            b.calls()
                .cmp(&a.calls())
                .then(a.stream_id.cmp(&b.stream_id))
        });
        let active_ids = active.len();
        let overflow_total = OVERFLOW_CALLS.load(Ordering::Relaxed);
        let overflow_calls = overflow_total.saturating_sub(self.base_overflow_calls);
        self.base_overflow_calls = overflow_total;
        Snapshot {
            total_calls: TOTAL_CALLS.load(Ordering::Relaxed),
            total_frames: TOTAL_FRAMES.load(Ordering::Relaxed),
            overflow_calls,
            active_ids,
            active,
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            // Unregister first so no tap thread touches our statics afterwards.
            let _ = crate::SERVICES.get().map(|s| s.apu.unregister(handle));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The table and counters are process-global statics; serialise the tests
    // that mutate them so parallel execution cannot interleave.
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn reset_table() {
        for cell in TABLE.iter().chain(std::iter::once(&OVERFLOW)) {
            cell.mono_calls.store(0, Ordering::Relaxed);
            cell.mono_frames.store(0, Ordering::Relaxed);
            cell.stereo_calls.store(0, Ordering::Relaxed);
            cell.stereo_frames.store(0, Ordering::Relaxed);
            cell.energy_u.store(0, Ordering::Relaxed);
            cell.samples.store(0, Ordering::Relaxed);
            cell.peak_milli.store(0, Ordering::Relaxed);
        }
        TOTAL_CALLS.store(0, Ordering::Relaxed);
        TOTAL_FRAMES.store(0, Ordering::Relaxed);
        OVERFLOW_CALLS.store(0, Ordering::Relaxed);
    }

    #[test]
    fn playback_only_does_not_collect_diagnostics() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_table();
        let mut pcm = [0.25; 1920];
        playback(0, 7, 2, pcm.as_mut_ptr(), 960);
        playback(0, 7, 1, pcm.as_mut_ptr(), 960);
        assert_eq!(TOTAL_CALLS.load(Ordering::Relaxed), 0);
        assert_eq!(pcm, [0.25; 1920]);
    }

    #[test]
    fn sample_weighted_energy_and_interval_peak() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_table();
        let mut probe = Probe::default();
        // Stereo frame of constant 0.5 -> mean square 0.25 -> 250000 u.
        let mut pcm = [0.5f32; 8];
        tap(0, 7, 2, pcm.as_mut_ptr(), 4);
        let snap = probe.snapshot();
        assert_eq!(snap.total_calls, 1);
        assert_eq!(snap.active_ids, 1);
        let st = snap.active[0];
        assert_eq!(st.stream_id, 7);
        assert!(st.has_stereo() && !st.sustained_mono() && !st.mixed());
        assert_eq!((st.stereo_calls, st.stereo_frames), (1, 4));
        assert!(
            (240_000..=260_000).contains(&st.mean_energy_u),
            "{}",
            st.mean_energy_u
        );
        assert!((490..=510).contains(&st.peak_milli), "{}", st.peak_milli);
        // Peak resets per interval; no new calls -> id omitted next snapshot.
        let next = probe.snapshot();
        assert!(next.active.is_empty());
    }

    #[test]
    fn non_finite_samples_are_ignored_and_never_panic() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_table();
        let mut probe = Probe::default();
        let mut pcm = [f32::NAN, f32::INFINITY, 0.25, -0.25];
        tap(0, 42, 2, pcm.as_mut_ptr(), 2);
        let snap = probe.snapshot();
        assert_eq!(snap.active_ids, 1);
        // Two finite samples: sum sq (0.0625+0.0625)=0.125 over 4 samples -> 0.03125.
        let st = snap.active[0];
        assert!(
            (28_000..=35_000).contains(&st.mean_energy_u),
            "{}",
            st.mean_energy_u
        );
    }

    #[test]
    fn mono_and_stereo_tracked_separately_and_mixed_flagged() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_table();
        let mut probe = Probe::default();
        let mut mono = [0.3f32; 4];
        let mut stereo = [0.3f32; 8];
        tap(0, 5, 1, mono.as_mut_ptr(), 4);
        tap(0, 5, 2, stereo.as_mut_ptr(), 4);
        let st = probe.snapshot().active[0];
        assert_eq!((st.mono_calls, st.stereo_calls), (1, 1));
        assert!(st.mixed());
        reset_table();
        let mut p2 = Probe::default();
        tap(0, 9, 1, mono.as_mut_ptr(), 4);
        tap(0, 9, 1, mono.as_mut_ptr(), 4);
        let st = p2.snapshot().active[0];
        assert!(st.sustained_mono() && !st.mixed());
        assert_eq!(st.mono_calls, 2);
    }

    #[test]
    fn out_of_range_ids_fold_to_overflow_only() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_table();
        let mut probe = Probe::default();
        let mut pcm = [0.1f32; 2];
        tap(0, IDS as u32, 2, pcm.as_mut_ptr(), 1);
        tap(0, (IDS as u32) + 500, 2, pcm.as_mut_ptr(), 1);
        let snap = probe.snapshot();
        assert_eq!(snap.active_ids, 0, "no in-range id tracked");
        assert_eq!(snap.overflow_calls, 2);
        // Overflow is a true interval figure: next snapshot shows zero.
        assert_eq!(probe.snapshot().overflow_calls, 0);
    }

    #[test]
    fn interleaved_128_streams_over_intervals_have_zero_loss_and_exact_delta() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_table();
        let mut probe = Probe::default();
        let mut pcm = [0.2f32; 960];
        const STREAMS: u32 = 160; // > 128 interleaved, all in range.
        // Interval 1: every stream decodes a different number of mono frames.
        let mut expect_calls = [0u64; STREAMS as usize];
        let mut expect_frames = [0u64; STREAMS as usize];
        for round in 0..20 {
            for id in 0..STREAMS {
                // Interleave ids each round; vary frame count per id.
                let frames = 160 + ((id as usize + round) % 5) * 160; // 160..=800
                tap(0, id, 1, pcm.as_mut_ptr(), frames);
                expect_calls[id as usize] += 1;
                expect_frames[id as usize] += frames as u64;
            }
        }
        let snap = probe.snapshot();
        assert_eq!(snap.active_ids, STREAMS as usize);
        assert_eq!(snap.overflow_calls, 0);
        // Per-id delta must exactly equal what we injected, with no loss.
        let mut seen = 0u64;
        for st in &snap.active {
            let i = st.stream_id as usize;
            assert_eq!(st.mono_calls, expect_calls[i], "id {i} calls");
            assert_eq!(st.mono_frames, expect_frames[i], "id {i} frames");
            seen += st.mono_calls;
        }
        assert_eq!(seen, (STREAMS as u64) * 20);
        assert_eq!(snap.total_calls, (STREAMS as u64) * 20);

        // Interval 2: only even ids decode; deltas must isolate just those.
        for id in (0..STREAMS).step_by(2) {
            tap(0, id, 1, pcm.as_mut_ptr(), 320);
        }
        let snap2 = probe.snapshot();
        assert_eq!(snap2.active_ids as u32, STREAMS / 2);
        for st in &snap2.active {
            assert_eq!(st.stream_id % 2, 0);
            assert_eq!(st.mono_calls, 1);
            assert_eq!(st.mono_frames, 320);
        }
    }
}
