// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional 1.0.2.1 radio music replacement. Layout reference and live precedent:
//! https://kerosene.gg/research/handbook/radio-and-audio/
//! Resolve from the private station every packet. A table emitter and an Opus
//! lane are both reusable, so neither alone authorizes a write.
use crate::{
    SERVICES, Services,
    backend::*,
    table_probe::Candidate,
    title::{HandleStatus, STATION_KEY},
};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
};

static WAIT_SINCE: AtomicU64 = AtomicU64::new(0);
const TUNER_GRACE_NS: u64 = 1_200_000_000;
static STATION: AtomicUsize = AtomicUsize::new(0);
static ROUTE: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicBool = AtomicBool::new(false);

pub fn requested(s: &Services, tap: bool) -> bool {
    let path = Path::new(OsStr::from_bytes(s.data.as_bytes())).join("native-radio.enabled");
    if !path.is_file() {
        return false;
    }
    let checks: &[(usize, &[u8])] = &[
        (0xf3d623, &[0x48, 0xc7, 0x42, 0x30, 0x3c, 0, 0, 0]),
        (0x242ed11, &[0xc6, 0x86, 0x51, 6, 0, 0, 1]),
        (
            0x1cb294,
            &[0x8a, 0x8e, 0x4e, 6, 0, 0, 0x8a, 0x96, 0x52, 6, 0, 0],
        ),
        (0xa32755, &[0x89, 0x91, 0x1c, 6, 0, 0]),
        (0x51030b4, &[0x48, 0x8b, 0x43, 0x18, 0x4e, 0x8b, 0x24, 0xf8]),
        (0x51818fa, &[0x0f, 0xb7, 0x80, 0xb4, 0, 0, 0]),
        (0x7fc97, &[0x0f, 0xb7, 0x51, 0x78]),
        (0x4ee9a04, &[0xc7, 0x41, 8, 11, 0, 0, 0]),
        (
            0x4f20b64,
            &[
                0x48, 0x8b, 0x0d, 0x3d, 0x8d, 0xbc, 4, 0x69, 0xc0, 0, 0x1e, 0,
            ],
        ),
    ];
    if !tap || checks.iter().any(|(r, b)| !s.matches(*r, b)) {
        s.host
            .log("Spotify Radio: native trial unavailable (tap or layout), keeping host playback");
        return false;
    }
    NORM.load_saved(s);
    true
}

// The two trailing sections are read even when zero-length. Bound BEFORE
// following counts and verify them against the final copy to avoid torn data.
pub fn copy_music_record(s: &Services, at: usize, order: u32) -> Option<Box<[u8]>> {
    if !at.is_multiple_of(4) || order >= 99999 {
        return None;
    }
    let mut end = 0x3cusize;
    let mut counts = [(0, 0); 3];
    for (i, stride) in [12usize, 8, 12].into_iter().enumerate() {
        let n = s.u32(at.checked_add(end)?)?;
        if i == 0 && n == 0 {
            return None;
        }
        counts[i] = (end, n);
        end = end
            .checked_add(4)?
            .checked_add((n as usize).checked_mul(stride)?)?;
        if end > 65536 {
            return None;
        }
    }
    let mut copy = vec![0; end].into_boxed_slice();
    s.bytes(at, &mut copy)?;
    if copy[0] != 0x10
        || copy[1] & 0x3c != 0
        || copy[12..16] != order.to_le_bytes()
        || counts
            .iter()
            .any(|&(off, n)| copy[off..off + 4] != n.to_le_bytes())
    {
        return None;
    }
    copy[8..12].copy_from_slice(&STATION_KEY.to_le_bytes());
    copy[12..16].copy_from_slice(&(order + 1).to_le_bytes());
    copy[0x1c..0x20].copy_from_slice(&u32::MAX.to_le_bytes());
    Some(copy)
}

fn slot(s: &Services, station: usize) -> Option<u32> {
    if station == 0 {
        return None;
    }
    let manager = s.ptr(s.host.base.checked_add(0xab5cdf8)?)?;
    let slot = s.u32(station.checked_add(0x61c)?)?;
    if slot >= 8
        || {
            let count = crate::title::unlocked_count(s)? as usize;
            s.ptr(manager.checked_add(0x40 + (count - 1) * 8)?) != Some(station)
                && !(0..count - 1).any(|i| {
                    manager.checked_add(0x40 + i * 8).and_then(|a| s.ptr(a)) == Some(station)
                })
        }
        || s.u32(s.ptr(station.checked_add(0x360)?)?.checked_add(8)?)? != STATION_KEY
    {
        return None;
    }
    let mut table = [0u8; 128];
    s.bytes(manager.checked_add(0x980)?, &mut table)?;
    let mut found = false;
    for row in table.chunks_exact(16) {
        let ours = row[..8] == station.to_le_bytes();
        let same = row[8..12] == slot.to_le_bytes();
        if ours != same || (ours && found) {
            return None;
        }
        found |= ours;
    }
    found.then_some(slot)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Voice {
    slot: u32,
    item: usize,
    path: u32,
    handle: HandleStatus,
    parent: usize,
    wave: usize,
    wave_ref: u32,
    player: Candidate,
}

fn sound(s: &Services, addr: usize, vt: usize, typ: u8, pool: u8) -> Option<()> {
    (s.ptr(addr)? == s.host.base.checked_add(vt)?
        && s.u8(s.ptr(addr.checked_add(0x18)?)?)? == typ
        && s.u8(addr.checked_add(0x7e)?)? == pool)
        .then_some(())
}

fn from_handle(s: &Services, slot: u32, item: usize, path: u32, lane: Option<u8>) -> Option<Voice> {
    let at = item.checked_add(0x340 + ((path >> 8) & 1) as usize * 8)?;
    let handle = s.read_handle(at);
    let HandleStatus::Valid { pool, index, .. } = handle else {
        return None;
    };
    let pools = s.ptr(s.host.base.checked_add(0xab73aa0)?)?;
    let array = s.ptr(pools.checked_add(pool as usize * 0x8ad0 + 0x8ab8)?)?;
    let stride = s.u32(s.host.base.checked_add(0xab73a88)?)? as usize;
    if !(0x1d0..=0x10000).contains(&stride) {
        return None;
    }
    let parent = array.checked_add(index as usize * stride)?;
    sound(s, parent, 0x65f9580, 8, pool)?;
    let mut children = [0; 32];
    s.bytes(parent.checked_add(0xb4)?, &mut children)?;
    for (i, child) in children.chunks_exact(2).enumerate() {
        if path >> 16 != 0 && path >> 16 != i as u32 + 1 {
            continue;
        }
        let idx = u16::from_le_bytes([child[0], child[1]]);
        if idx >= 0x500 {
            continue;
        }
        let wave = array.checked_add(idx as usize * stride)?;
        if sound(s, wave, 0x65f9010, 12, pool).is_none() {
            continue;
        }
        let Some(id) = s.u16(wave.checked_add(0x12e)?) else {
            continue;
        };
        let Some(wave_ref) = s.u32(wave.checked_add(0x118)?) else {
            continue;
        };
        if wave_ref as u16 == 0xffff || wave_ref >> 16 == 0xffff {
            continue;
        }
        let Some(player) = s.music_player(id, wave_ref) else {
            continue;
        };
        if lane.is_none() || player.lane == lane {
            return Some(Voice {
                slot,
                item,
                path: path | ((i as u32 + 1) << 16),
                handle,
                parent,
                wave,
                wave_ref,
                player,
            });
        }
    }
    None
}

fn find(s: &Services, station: usize, lane: Option<u8>) -> Option<Voice> {
    resolve(s, station, lane, 0)
}

// Indexed by Opus lane. Bits 0..7 = item index + 1, bit 8 = handle,
// bits 16..23 = child index + 1. Zero requests a full search.
static PATHS: [AtomicU32; 256] = [const { AtomicU32::new(0) }; 256];
fn resolve(s: &Services, station: usize, lane: Option<u8>, hint: u32) -> Option<Voice> {
    let slot = slot(s, station)?;
    let count = s.u32(station.checked_add(0x14)?)? as usize;
    if !(1..=16).contains(&count) {
        return None;
    }
    let items = s.ptr(station.checked_add(0x18)?)?;
    for i in (0..count).rev() {
        if hint != 0 && (hint & 255) != i as u32 + 1 {
            continue;
        }
        let Some(item) = s.ptr(items.checked_add(i * 8)?) else {
            continue;
        };
        // 0x80ebc2 dereferences the back-reference before reading +0x61c.
        if s.ptr(item) != s.host.base.checked_add(0x61da120)
            || s.ptr(item.checked_add(0x78)?).and_then(|p| s.ptr(p)) != Some(station)
        {
            continue;
        }
        for path in [i as u32 + 1, (i as u32 + 1) | 256] {
            if hint != 0 && hint & 0xffff != path {
                continue;
            }
            if let Some(v) = from_handle(s, slot, item, path | hint, lane) {
                return Some(v);
            }
        }
    }
    None
}

// 0x4f20a60 allocates one of 128 output slots. 0x4f20b64 passes this exact
// address to the APU. Refuse scratch buffers, other connections and old jobs.
fn packet(s: &Services, lane: u8) -> Option<usize> {
    let idx = s.u32(
        s.host
            .base
            .checked_add(0x9ae8960 + 0x338 + lane as usize * 12)?,
    )? as usize;
    if idx >= 128 {
        return None;
    }
    s.ptr(s.host.base.checked_add(0x9ae98a8)?)?
        .checked_add(0x14000 + idx * 0x1e00)
}

fn verified(s: &Services, station: usize, lane: u8, pcm: usize) -> Option<Voice> {
    if packet(s, lane) != Some(pcm) {
        WRONG_BUFFER.fetch_add(1, Relaxed);
        return None;
    }
    let cached = &PATHS[lane as usize];
    let hint = cached.load(Relaxed);
    let voice = resolve(s, station, Some(lane), hint).or_else(|| {
        if hint == 0 {
            return None;
        }
        cached.store(0, Relaxed);
        find(s, station, Some(lane))
    })?;
    if resolve(s, station, Some(lane), voice.path) != Some(voice) || packet(s, lane) != Some(pcm) {
        return None;
    }
    if voice.path != hint {
        cached.store(voice.path, Relaxed);
    }
    Some(voice)
}

pub fn is_active() -> bool {
    STATION.load(Relaxed) != 0
}
pub fn start(station: usize) {
    STATION.store(station, Release);
}
pub fn stop() {
    if let Some(s) = SERVICES.get() {
        NORM.save(s);
    }
    WAIT_SINCE.store(0, Relaxed);
    STATION.store(0, Release);
    LIVE.store(false, Release);
    ROUTE.store(false, Release);
    NORM.reset();
    flush();
}

fn within_grace(start: &AtomicU64, now: u64) -> bool {
    let first = start
        .compare_exchange(0, now, Relaxed, Relaxed)
        .err()
        .unwrap_or(now);
    now.saturating_sub(first) < TUNER_GRACE_NS
}

pub fn route(s: &Services, state: &State) {
    let st = STATION.load(Acquire);
    if st == 0 {
        return;
    }
    // The automatic on-foot receiver can start before its slot is published.
    // Buffer into the native ring during acquisition. Manual shortcuts without
    // a game tuner keep immediate host playback. Never relax packet ownership.
    let personal = state.flags & (HEADPHONES | PORTABLE) != 0;
    let assigned = !personal || slot(s, st).is_some();
    let waiting = !assigned
        && state.flags & NATIVE_TUNER != 0
        && radio_on(state.flags)
        && state.flags & PAUSED == 0;
    let native = assigned || waiting && within_grace(&WAIT_SINCE, state.timestamp_ns);
    if !waiting {
        WAIT_SINCE.store(0, Relaxed);
    }
    let live =
        native && radio_on(state.flags) && state.flags & PAUSED == 0 && state.radio_volume > 0.;
    if !live && LIVE.swap(false, AcqRel) {
        flush();
    }
    ROUTE.store(native, Release);
    if live {
        LIVE.store(true, Release);
    }
}

// Tick thread only. Keep the realtime capture and decode paths free of
// logging and count frames relative to this tuning session.
#[derive(Default)]
pub struct Startup {
    start: Option<(u64, u64, u64)>,
    last: Option<(u32, bool, bool, bool, bool, bool, bool)>,
    budget: u8,
    status: Option<[u8; 256]>,
}
impl Startup {
    pub fn sample(&mut self, s: &Services, state: &State, info: Option<&Info>) {
        if !is_active() || state.flags & SELECTED == 0 {
            self.start = None;
            self.last = None;
            return;
        }
        let captured = RING.end.load(Relaxed);
        let replaced = REPLACED.load(Relaxed);
        let (start, c0, r0) = *self
            .start
            .get_or_insert((state.timestamp_ns, captured, replaced));
        let ms = state.timestamp_ns.saturating_sub(start) / 1_000_000;
        if ms > 3000 || self.budget >= 48 {
            return;
        }
        let Some(info) = info else { return };
        let native = ROUTE.load(Acquire);
        let pending = WAIT_SINCE.load(Relaxed) != 0;
        let title = info.title[0] != 0;
        let routed = info.routed > 0;
        let flags = state.flags
            & (POWERED | PORTABLE | HEADPHONES | INTERIOR | TABLE_RADIO | NATIVE_TUNER | PAUSED);
        let event = (
            flags,
            native,
            pending,
            title,
            routed,
            captured > c0,
            replaced > r0,
        );
        if self.last.replace(event) == Some(event) && self.status == Some(info.status) {
            return;
        }
        self.status = Some(info.status);
        let status =
            String::from_utf8_lossy(info.status.split(|b| *b == 0).next().unwrap_or_default());
        self.budget += 1;
        s.host.log(&format!("Spotify Radio: startup ms={ms} status={status:?} flags={flags:#x} native={native} pending={pending} title={title} routed={routed} captured={} replaced={}",captured.saturating_sub(c0),replaced.saturating_sub(r0)));
    }
}

pub fn save_if_live(s: &Services) {
    if LIVE.load(Acquire) {
        NORM.save(s);
    }
}

pub fn report(s: &Services) {
    let st = STATION.load(Acquire);
    if st == 0 {
        return;
    }
    let v = find(s, st, None);
    s.host.log(&format!("Spotify Radio: native slot={:?} items={:?} player={:?} lane={:?} live={} rms={:.3} gain={:.2} captured={} replaced={} silence={} underruns={} buffer_rejects={}",
        slot(s,st),s.u32(st+0x14),v.and_then(|v|v.player.index),v.and_then(|v|v.player.lane),
        LIVE.load(Relaxed),NORM.rms(),NORM.gain(),RING.end.load(Relaxed),REPLACED.load(Relaxed),SILENCE.load(Relaxed),UNDERRUNS.load(Relaxed),WRONG_BUFFER.load(Relaxed)));
}

// PipeWire is the only writer. Each atomic word carries a stereo S16 pair
// plus a sequence tag so a wrap cannot splice different blocks together.
const CAP: usize = 16384;
const PACKET: u64 = 960;
const PREFILL: u64 = 3 * PACKET; // start at 60 ms
const MAX_PREFILL: u64 = 6 * PACKET; // cap recovery at 120 ms
struct Ring {
    data: [AtomicU64; CAP],
    end: AtomicU64,
    floor: AtomicU64,
}
impl Ring {
    const fn new() -> Self {
        Self {
            data: [const { AtomicU64::new(0) }; CAP],
            end: AtomicU64::new(0),
            floor: AtomicU64::new(0),
        }
    }
    #[cfg(test)]
    fn push(&self, input: &[i16]) {
        let mut p = self.end.load(Relaxed);
        for f in input.chunks_exact(2) {
            let pair = f[0] as u16 as u64 | ((f[1] as u16 as u64) << 16);
            self.data[p as usize % CAP].store((p << 32) | pair, Relaxed);
            p += 1;
        }
        self.end.store(p, Release);
    }
    fn clear(&self) {
        self.floor.fetch_max(self.end.load(Acquire), AcqRel);
    }
}

// Native GTA VI radio Opus decodes sit around 0.169 median RMS (~-15.4 dBFS)
// with ~0.79 peak. Capture in full 32-bit float from PipeWire and normalize
// with staged RMS averaging before storing in the S16 ring. MPRIS volume
// changes restart fast tracking, but gain always comes from captured audio.
const TARGET_RMS: f32 = 0.169;
const MIN_GAIN: f32 = 0.75;
const MAX_GAIN: f32 = 100.0;
const PEAK_CEILING: f32 = 0.94;
const HARD_LIMIT: f32 = 0.98;
const MIN_BLOCK_POWER: f32 = 1.0e-7;
const TAUS: [f32; 7] = [0.03, 0.09, 0.27, 0.81, 2.43, 7.29, 10.0];
const LAST: usize = TAUS.len() - 1;

#[unsafe(no_mangle)]
extern "C" fn sr_native_volume(volume: f32) {
    NORM.volume.store(volume.to_bits(), Relaxed);
}

// Report and capture run on different threads. Persist a coherent pair.
fn calibration(power: f32, volume: f32) -> u64 {
    power.to_bits() as u64 | ((volume.to_bits() as u64) << 32)
}
fn parse_calibration(text: &str) -> Option<(f32, f32)> {
    let mut fields = text.split_whitespace();
    let power = fields.next()?.parse().ok()?;
    // Legacy files contain only the power.
    let volume = fields
        .next()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| *v > 0. && *v <= 16.)
        .unwrap_or(-1.);
    Some((power, volume))
}
const SAMPLE_RATE: f32 = 48000.0;

// One-pole low shelf after RMS gain, so normalization does not undo the cut.
// Bilinear low-pass at 150 Hz / 48 kHz, -0.3 dB at DC and unity at Nyquist.
fn trim_bass(sample: f32, state: &mut f32) -> f32 {
    const K: f32 = 0.00972234; // tan(pi*150/48000) / (1 + tan(pi*150/48000))
    const CUT: f32 = 0.03394912; // 1 - 10^(-0.3/20)
    let delta = K * (sample - *state);
    let low = *state + delta;
    *state = low + delta;
    (sample - CUT * low).clamp(-HARD_LIMIT, HARD_LIMIT)
}

// x86-64 guarantees SSE2. Accumulate in f64 as in the scalar path.
fn measure(input: &[f32]) -> (f64, f32) {
    #[cfg(target_arch = "x86_64")]
    let (mut energy, mut peak, tail) = {
        use std::arch::x86_64::*;
        // SAFETY: chunks_exact supplies four readable floats per unaligned load.
        unsafe {
            let mut chunks = input.chunks_exact(4);
            let mut sum = _mm_setzero_pd();
            let mut max = _mm_setzero_ps();
            for chunk in &mut chunks {
                let x = _mm_loadu_ps(chunk.as_ptr());
                let abs = _mm_andnot_ps(_mm_set1_ps(-0.0), x);
                let valid = _mm_cmple_ps(abs, _mm_set1_ps(f32::MAX));
                let v = _mm_and_ps(abs, valid);
                max = _mm_max_ps(max, v);
                let lo = _mm_cvtps_pd(v);
                let hi = _mm_cvtps_pd(_mm_movehl_ps(v, v));
                sum = _mm_add_pd(sum, _mm_add_pd(_mm_mul_pd(lo, lo), _mm_mul_pd(hi, hi)));
            }
            let mut sums = [0.; 2];
            _mm_storeu_pd(sums.as_mut_ptr(), sum);
            let mut peaks = [0.; 4];
            _mm_storeu_ps(peaks.as_mut_ptr(), max);
            (
                sums[0] + sums[1],
                peaks.into_iter().fold(0., f32::max),
                chunks.remainder(),
            )
        }
    };
    #[cfg(not(target_arch = "x86_64"))]
    let (mut energy, mut peak, tail) = (0.0f64, 0.0f32, input);
    for &x in tail {
        if x.is_finite() {
            peak = peak.max(x.abs());
            energy += f64::from(x) * f64::from(x);
        }
    }
    (energy, peak)
}

// Inputs have already passed the hard limit. Add signed half in double
// precision so truncation matches f32::round, including exact ties.
#[inline]
fn pack_stereo(l: f32, r: f32) -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: register-only SSE2 operations, no memory accesses.
        unsafe {
            let scaled = _mm_mul_ps(_mm_set_ps(0., 0., r, l), _mm_set1_ps(32767.));
            let x = _mm_cvtps_pd(scaled);
            let half = _mm_or_pd(_mm_and_pd(x, _mm_set1_pd(-0.)), _mm_set1_pd(0.5));
            let ints = _mm_cvttpd_epi32(_mm_add_pd(x, half));
            _mm_cvtsi128_si32(_mm_packs_epi32(ints, ints)) as u32
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        pack_scalar(l, r)
    }
}

#[cfg(any(test, not(target_arch = "x86_64")))]
fn pack_scalar(l: f32, r: f32) -> u32 {
    let sample = |x: f32| (x * 32767.).round() as i16 as u16 as u32;
    sample(l) | (sample(r) << 16)
}

struct Normalizer {
    bass: [AtomicU32; 2],
    stages: [AtomicU32; TAUS.len()],
    active_secs: AtomicU32,
    saved: AtomicU64,
    calibration: AtomicU64,
    volume: AtomicU32,
    gain: AtomicU32,
    last_gain: AtomicU32,
}
impl Normalizer {
    const fn new() -> Self {
        Self {
            bass: [const { AtomicU32::new(0) }; 2],
            stages: [const { AtomicU32::new(0) }; TAUS.len()],
            active_secs: AtomicU32::new(0),
            saved: AtomicU64::new(0),
            calibration: AtomicU64::new(0),
            volume: AtomicU32::new((-1f32).to_bits()),
            gain: AtomicU32::new(1.0f32.to_bits()),
            last_gain: AtomicU32::new(1.0f32.to_bits()),
        }
    }
    fn reset(&self) {
        for s in &self.stages {
            s.store(0, Relaxed);
        }
        self.active_secs.store(0, Relaxed);
        self.saved.store(0, Relaxed);
        self.calibration.store(0, Relaxed);
        self.volume.store((-1f32).to_bits(), Relaxed);
        self.gain.store(1.0f32.to_bits(), Relaxed);
        self.last_gain.store(1.0f32.to_bits(), Relaxed);
    }
    fn seed(&self, power: f32, volume: f32) {
        if !(MIN_BLOCK_POWER..=1.0).contains(&power) || !power.is_finite() {
            return;
        }
        let bits = power.to_bits();
        for s in &self.stages {
            s.store(bits, Relaxed);
        }
        let gain = (TARGET_RMS / power.sqrt())
            .clamp(MIN_GAIN, MAX_GAIN)
            .to_bits();
        self.active_secs.store(TAUS[LAST].to_bits(), Relaxed);
        self.calibration.store(calibration(power, volume), Relaxed);
        self.gain.store(gain, Relaxed);
        self.last_gain.store(gain, Relaxed);
    }
    fn load_saved(&self, s: &Services) {
        let path = Path::new(OsStr::from_bytes(s.data.as_bytes())).join("norm-power");
        if let Ok(text) = std::fs::read_to_string(path)
            && let Some((power, volume)) = parse_calibration(&text)
        {
            self.seed(power, volume);
            self.saved.store(self.calibration.load(Relaxed), Relaxed);
        }
    }
    fn dirty(&self, pair: u64) -> bool {
        let saved = self.saved.load(Relaxed);
        let old = f32::from_bits(saved as u32);
        let new = f32::from_bits(pair as u32);
        // Persist slider changes immediately at the next checkpoint. Ignore
        // RMS drift below 0.5 dB relative to the last successful write.
        saved >> 32 != pair >> 32 || new > old * 1.1220185 || old > new * 1.1220185
    }
    fn save(&self, s: &Services) {
        let pair = self.calibration.load(Relaxed);
        let power = f32::from_bits(pair as u32);
        let volume = f32::from_bits((pair >> 32) as u32);
        if !(MIN_BLOCK_POWER..=1.0).contains(&power) || !power.is_finite() {
            return;
        }
        if !self.dirty(pair) {
            return;
        }
        let dir = Path::new(OsStr::from_bytes(s.data.as_bytes()));
        let tmp = dir.join("norm-power.tmp");
        let dst = dir.join("norm-power");
        if std::fs::write(&tmp, format!("{power:.9} {volume}\n")).is_ok()
            && std::fs::rename(&tmp, &dst).is_ok()
        {
            self.saved.store(pair, Relaxed);
        }
    }
    fn push_f32(&self, ring: &Ring, input: &[f32]) {
        if input.len() < 2 {
            return;
        }
        let frames = (input.len() / 2) as f32;
        let dt = frames / SAMPLE_RATE;
        let (energy, peak) = measure(input);
        let block_power = (energy / input.len() as f64) as f32;
        let pair = self.calibration.load(Relaxed);
        let prev_power = f32::from_bits(pair as u32);
        let previous_volume = f32::from_bits((pair >> 32) as u32);
        let volume = f32::from_bits(self.volume.load(Relaxed));
        let first = prev_power <= 0.0 || !prev_power.is_finite();
        if block_power.is_finite() && block_power > MIN_BLOCK_POWER {
            let mut vals = [0.0f32; TAUS.len()];
            for (i, &tau) in TAUS.iter().enumerate() {
                let prev = f32::from_bits(self.stages[i].load(Relaxed));
                vals[i] = if first || prev <= 0.0 || !prev.is_finite() {
                    block_power
                } else {
                    let alpha = 1.0 - (-dt / tau).exp();
                    prev + alpha * (block_power - prev)
                };
            }
            let mut elapsed = if first {
                0.0
            } else {
                f32::from_bits(self.active_secs.load(Relaxed)) + dt
            };
            // Slider updates and PCM can arrive in either order. Follow the
            // 30 ms envelope instead of multiplying an already adjusted gain.
            // Ignore zero (mute) and missing properties as slider events.
            let changed =
                volume > 0. && previous_volume > 0. && (volume - previous_volume).abs() > 0.0001;
            if !first && changed {
                vals = [vals[0]; TAUS.len()];
                elapsed = 0.;
            } else if !first && (vals[2] > vals[LAST] * 4. || vals[LAST] > vals[2] * 4.) {
                // Missing/stale MPRIS or a sustained change in programme level.
                // Keep the 90 ms estimate here to avoid chasing individual beats.
                vals = [vals[1]; TAUS.len()];
                elapsed = TAUS[1];
            }
            // During acquisition, seed slower filters from the fast one.
            // Otherwise a pre-change block can pull gain back for seconds.
            if elapsed < TAUS[1] {
                vals = [vals[0]; TAUS.len()];
            }
            for (i, v) in vals.into_iter().enumerate() {
                self.stages[i].store(v.to_bits(), Relaxed);
            }
            self.active_secs
                .store(elapsed.min(TAUS[LAST]).to_bits(), Relaxed);
            let power = if elapsed <= TAUS[0] {
                vals[0]
            } else if elapsed >= TAUS[LAST] {
                vals[LAST]
            } else {
                let mut blended = vals[LAST];
                for i in 0..LAST {
                    if elapsed < TAUS[i + 1] {
                        let t = (elapsed - TAUS[i]) / (TAUS[i + 1] - TAUS[i]);
                        blended = vals[i] + (vals[i + 1] - vals[i]) * t;
                        break;
                    }
                }
                blended
            };
            self.calibration.store(calibration(power, volume), Relaxed);
            let gain = (TARGET_RMS / power.sqrt()).clamp(MIN_GAIN, MAX_GAIN);
            self.gain.store(gain.to_bits(), Relaxed);
        }
        let target = self.gain();
        let block_gain = if peak * target > PEAK_CEILING {
            PEAK_CEILING / peak
        } else {
            target
        };
        let prev_gain = if first {
            block_gain
        } else {
            let g = f32::from_bits(self.last_gain.load(Relaxed));
            if g.is_finite() { g } else { block_gain }
        };
        self.last_gain.store(block_gain.to_bits(), Relaxed);
        let mut p = ring.end.load(Relaxed);
        // Preserve independent channel histories across PipeWire blocks,
        // discarding them on the first block after a route flush.
        let mut bass = if ring.floor.load(Acquire) == p {
            [0.; 2]
        } else {
            self.bass
                .each_ref()
                .map(|v| f32::from_bits(v.load(Relaxed)))
        };
        for (i, f) in input.chunks_exact(2).enumerate() {
            let g = prev_gain + (block_gain - prev_gain) * ((i + 1) as f32 / frames);
            let l = if f[0].is_finite() {
                (f[0] * g).clamp(-HARD_LIMIT, HARD_LIMIT)
            } else {
                0.0
            };
            let r = if f[1].is_finite() {
                (f[1] * g).clamp(-HARD_LIMIT, HARD_LIMIT)
            } else {
                0.0
            };
            let l = trim_bass(l, &mut bass[0]);
            let r = trim_bass(r, &mut bass[1]);
            let pair = pack_stereo(l, r) as u64;
            ring.data[p as usize % CAP].store((p << 32) | pair, Relaxed);
            p += 1;
        }
        for (slot, value) in self.bass.iter().zip(bass) {
            slot.store(value.to_bits(), Relaxed);
        }
        ring.end.store(p, Release);
    }
    fn gain(&self) -> f32 {
        let g = f32::from_bits(self.gain.load(Relaxed));
        if g.is_finite() {
            g.clamp(MIN_GAIN, MAX_GAIN)
        } else {
            1.0
        }
    }
    fn rms(&self) -> f32 {
        let p = f32::from_bits(self.calibration.load(Relaxed) as u32);
        if p > 0.0 && p.is_finite() {
            p.sqrt()
        } else {
            0.0
        }
    }
}

struct Reader {
    decoder: AtomicUsize,
    generation: AtomicU64,
    next: AtomicU64,
    resume: AtomicU64,
    target: AtomicU64,
    stable: AtomicU64,
}
impl Reader {
    const fn new() -> Self {
        Self {
            decoder: AtomicUsize::new(0),
            generation: AtomicU64::new(0),
            next: AtomicU64::new(u64::MAX),
            resume: AtomicU64::new(0),
            target: AtomicU64::new(PREFILL),
            stable: AtomicU64::new(0),
        }
    }
    // The host serializes Opus packets on each connection/lane. Different
    // voices get independent cursors, including overlaps during track changes.
    fn read(&self, ring: &Ring, decoder: usize, generation: u64, out: &mut [f32]) -> bool {
        let floor = ring.floor.load(Acquire);
        let end = ring.end.load(Acquire);
        let frames = (out.len() / 2) as u64;
        let mut p = self.next.load(Relaxed);
        if self.decoder.swap(decoder, Relaxed) != decoder
            || self.generation.load(Relaxed) != generation
        {
            self.generation.store(generation, Relaxed);
            self.resume.store(0, Relaxed);
            self.target.store(PREFILL, Relaxed);
            self.stable.store(0, Relaxed);
            p = u64::MAX;
        }
        if p == u64::MAX || p < floor || end.saturating_sub(p) > CAP as u64 / 2 {
            self.next.store(u64::MAX, Relaxed);
            let target = self.target.load(Relaxed);
            if end.saturating_sub(floor.max(self.resume.load(Relaxed))) < target {
                return false;
            }
            p = end - target;
        }
        if end.saturating_sub(p) < frames {
            let target = self.target.load(Relaxed);
            self.target
                .store((target + PACKET).min(MAX_PREFILL), Relaxed);
            self.stable.store(0, Relaxed);
            UNDERRUNS.fetch_add(1, Relaxed);
            self.next.store(u64::MAX, Relaxed);
            self.resume.store(end, Relaxed);
            return false;
        }
        for f in out.chunks_exact_mut(2) {
            let pair = ring.data[p as usize % CAP].load(Relaxed);
            if (pair >> 32) as u32 != p as u32 {
                self.next.store(u64::MAX, Relaxed);
                return false;
            }
            f[0] = (pair as i16) as f32 / 32768.;
            f[1] = ((pair >> 16) as i16) as f32 / 32768.;
            p += 1;
        }
        // Lower only the next refill target. Never skip or repeat live PCM.
        let target = self.target.load(Relaxed);
        if target > PREFILL {
            let stable = self.stable.load(Relaxed) + frames;
            if stable >= 30 * SAMPLE_RATE as u64 {
                self.target.store(target - PACKET, Relaxed);
                self.stable.store(0, Relaxed);
            } else {
                self.stable.store(stable, Relaxed);
            }
        }
        self.next.store(p, Relaxed);
        ring.floor.load(Acquire) == floor
    }
}
static RING: Ring = Ring::new();
static NORM: Normalizer = Normalizer::new();
static READERS: [Reader; 256] = [const { Reader::new() }; 256];
static REPLACED: AtomicU64 = AtomicU64::new(0);
static SILENCE: AtomicU64 = AtomicU64::new(0);
static UNDERRUNS: AtomicU64 = AtomicU64::new(0);
static WRONG_BUFFER: AtomicU64 = AtomicU64::new(0);
pub fn flush() {
    RING.clear();
}

// Called only from the Rust-linked PipeWire backend, before host DSP.
#[unsafe(no_mangle)]
unsafe extern "C" fn sr_native_capture(data: *const f32, frames: u32) -> bool {
    if !ROUTE.load(Acquire) {
        return false;
    }
    if LIVE.load(Acquire) && !data.is_null() && (1..=8192).contains(&frames) {
        // SAFETY: render() copied exactly frames*2 float samples into its private array.
        let samples = unsafe { std::slice::from_raw_parts(data, frames as usize * 2) };
        NORM.push_f32(&RING, samples);
        if !LIVE.load(Acquire) {
            flush();
        }
    }
    true
}

pub fn process(lane: u8, pcm: &mut [f32]) {
    let st = STATION.load(Acquire);
    if st == 0 {
        return;
    }
    let Some(s) = SERVICES.get() else { return };
    apply(s, st, lane, pcm);
}

fn apply(s: &Services, st: usize, lane: u8, pcm: &mut [f32]) {
    let Some(v) = verified(s, st, lane, pcm.as_ptr() as usize) else {
        return;
    };
    if STATION.load(Acquire) != st {
        return;
    }
    let HandleStatus::Valid {
        pool,
        index,
        generation,
    } = v.handle
    else {
        return;
    };
    let key = (pool as u64) << 48 | (index as u64) << 32 | generation as u64;
    let frames = (pcm.len() / 2) as u64;
    if LIVE.load(Acquire)
        && READERS[lane as usize].read(&RING, v.player.decoder, key, pcm)
        && LIVE.load(Acquire)
    {
        REPLACED.fetch_add(frames, Relaxed);
    } else {
        pcm.fill(0.);
        SILENCE.fetch_add(frames, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{CHANGE_AFTER_READ, TEST_LOCK, decoder_owner, put, registry_services};

    #[test]
    fn music_clone_keeps_all_three_sections_and_leaves_template_alone() {
        let s = registry_services();
        let a = 0x200000;
        let mut original = [0xa5; 0x78];
        original[0] = 0x10;
        original[1] = 0;
        original[12..16].copy_from_slice(&23000u32.to_le_bytes());
        for (off, n) in [(0x3c, 2u32), (0x58, 1), (0x64, 1)] {
            original[off..off + 4].copy_from_slice(&n.to_le_bytes());
        }
        put(a, &original);
        let d = copy_music_record(&s, a, 23000).unwrap();
        assert_eq!(&d[0x20..], &original[0x20..0x74]);
        assert_eq!(&d[8..12], &STATION_KEY.to_le_bytes());
        assert_eq!(&d[12..16], &23001u32.to_le_bytes());
        assert_eq!(&d[28..32], &[255; 4]);
        assert_eq!(s.u32(a + 28), Some(0xa5a5a5a5));
        for off in [0x64, 0x58, 0x3c] {
            put(a + off, &u32::MAX.to_le_bytes());
            assert!(copy_music_record(&s, a, 23000).is_none());
        }
        put(a + 0x3c, &0u32.to_le_bytes());
        assert!(copy_music_record(&s, a, 23000).is_none());
    }

    #[test]
    fn delayed_stereo_cursors_prefill_wrap_and_flush_without_replay() {
        let r = Ring::new();
        let a = Reader::new();
        let b = Reader::new();
        let mut out = [0.; 1920];
        r.push(&[123; 2048]);
        assert!(!a.read(&r, 1, 1, &mut out));
        r.clear();
        for n in 1..=28i16 {
            r.push(&[n, -n].repeat(960));
            if n < 3 {
                continue;
            }
            for c in [&a, &b] {
                assert!(c.read(&r, 1, 1, &mut out));
                let x = (n - 2) as f32 / 32768.;
                assert!(out.chunks_exact(2).all(|p| p == [x, -x]));
            }
        }
        for _ in 0..2 {
            assert!(a.read(&r, 1, 1, &mut out));
        }
        assert!(!a.read(&r, 1, 1, &mut out));
        assert_eq!(a.target.load(Relaxed), 4 * PACKET);
        r.push(&[0; 5760]);
        assert!(!a.read(&r, 1, 1, &mut out));
        r.push(&[0; 1920]);
        assert!(a.read(&r, 1, 1, &mut out));
        a.stable.store(30 * 48000 - PACKET, Relaxed);
        assert!(a.read(&r, 1, 1, &mut out));
        assert_eq!(a.target.load(Relaxed), PREFILL);
        r.clear();
        assert!(!b.read(&r, 2, 2, &mut out));
    }

    #[test]
    fn vector_measurement_and_packing_match_scalar_reference() {
        let input = [
            f32::NAN,
            -0.5,
            0.25,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.75,
            0.5,
            0.,
            1.,
            -0.25,
        ];
        for n in 0..=input.len() {
            let mut expected = (0f64, 0f32);
            for &v in &input[..n] {
                if v.is_finite() {
                    expected.0 += f64::from(v).powi(2);
                    expected.1 = expected.1.max(v.abs());
                }
            }
            assert_eq!(measure(&input[..n]), expected);
        }
        for i in -32000..32000 {
            let x = (i as f32 + 0.5) / 32767.;
            let y = -x * 0.709;
            assert_eq!(pack_stereo(x, y), pack_scalar(x, y));
        }
    }

    #[test]
    fn calibration_threshold_tracks_last_successful_write() {
        let n = Normalizer::new();
        n.saved.store(calibration(0.01, 0.5), Relaxed);
        assert!(!n.dirty(calibration(0.011, 0.5)));
        assert!(n.dirty(calibration(0.012, 0.5)));
        assert!(n.dirty(calibration(0.008, 0.5)));
        assert!(n.dirty(calibration(0.01, 0.6)));
    }

    #[test]
    fn slider_change_tracks_pcm_and_reuses_saved_calibration() {
        let r = Ring::new();
        let n = Normalizer::new();
        assert_eq!(parse_calibration("0.01\n"), Some((0.01, -1.)));
        let (power, volume) = parse_calibration("0.01 0.5\n").unwrap();
        n.seed(power, volume);
        n.volume.store(volume.to_bits(), Relaxed);
        n.push_f32(&r, &[0.1; 960]);
        assert_eq!(f32::from_bits(n.active_secs.load(Relaxed)), 10.);
        n.volume.store(0.25f32.to_bits(), Relaxed);
        n.push_f32(&r, &[0.; 960]);
        assert_eq!(n.calibration.load(Relaxed) >> 32, volume.to_bits() as u64);
        // Notification precedes the audible step by one 10 ms block.
        n.push_f32(&r, &[0.1; 960]);
        assert!((n.gain() - 1.69).abs() < 0.001);
        for i in 1..=1000 {
            n.push_f32(&r, &[0.05; 960]);
            if i >= 10 {
                assert!((n.gain() / 3.38 - 1.).abs() < 0.11, "{i} {}", n.gain());
            }
        }
        assert_eq!(n.calibration.load(Relaxed) >> 32, 0.25f32.to_bits() as u64);
        n.volume.store(0.5f32.to_bits(), Relaxed);
        for _ in 0..10 {
            n.push_f32(&r, &[0.1; 960]);
        }
        assert!((n.gain() - 1.69).abs() < 0.1);
    }

    #[test]
    fn missing_mpris_tracks_sustained_level_changes() {
        let r = Ring::new();
        let n = Normalizer::new();
        n.seed(0.01, -1.);
        for _ in 0..70 {
            n.push_f32(&r, &[0.025; 960]);
        }
        assert!((n.gain() / 6.76 - 1.).abs() < 0.1);
    }

    #[test]
    fn bass_trim_frequency_response() {
        for (hz, expected) in [(50., -0.269), (100., -0.205), (1000., -0.006), (8000., 0.)] {
            let mut state = 0.;
            let mut energy = 0.;
            for i in 0..9600 {
                let x = 0.5 * (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE).sin();
                let y = trim_bass(x, &mut state);
                if i >= 4800 {
                    energy += y * y;
                }
            }
            let db = 10. * (energy / 600.).log10();
            println!("{hz} Hz: {db:.3} dB");
            assert!((db - expected).abs() < 0.05);
        }
    }

    #[test]
    fn normalizer_boosts_quiet_f32_limits_peaks_and_ignores_silence() {
        let r = Ring::new();
        let norm = Normalizer::new();
        let reader = Reader::new();
        let mut out = [0.; 1920];
        // Silence must not pump gain up.
        norm.push_f32(&r, &[0.0f32; 1920]);
        assert_eq!(norm.gain(), 1.0);
        r.clear();
        // Very quiet 20%-slider float input (0.005 RMS) boosted cleanly (33.8x -> 0.169 RMS).
        let quiet = [0.005f32, -0.005].repeat(PREFILL as usize);
        norm.push_f32(&r, &quiet);
        assert!((norm.gain() - 33.8).abs() < 0.01);
        assert!(reader.read(&r, 1, 1, &mut out));
        assert!((out[0].abs() - 0.169).abs() < 0.0003);
        assert!((out[1918] - 0.169 * 0.966051).abs() < 0.0001);
        // Sudden full-scale transient must be peak-limited without clipping.
        let mut spike = vec![0.0f32; 1920];
        spike[0] = 0.99;
        spike[1] = -0.99;
        norm.push_f32(&r, &spike);
        for _ in 0..2 {
            assert!(reader.read(&r, 1, 1, &mut out));
        }
        assert!(reader.read(&r, 1, 1, &mut out));
        let max_abs = out.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
        assert!(max_abs <= HARD_LIMIT);
        assert!(max_abs >= 0.85);
        norm.reset();
        assert_eq!(norm.gain(), 1.0);
    }

    const ST: usize = 0x200000;
    const MAN: usize = 0x210000;
    const ITEM: usize = 0x220000;
    const POOLS: usize = 0x230000;
    const HEADER: usize = POOLS + 5 * 0x8ad0;
    const OWNER: usize = 0x140000000 + 0xc000000 + 293 * 0x300;
    const WAVE: usize = 0x300600;
    const GEN: usize = HEADER + 0x6208 + 4;
    fn setup(address: usize) -> Services {
        let s = decoder_owner::fixture();
        let base = s.host.base;
        put(base + 0xab5cdf8, &MAN.to_le_bytes());
        put(MAN + 0x840, &142u32.to_le_bytes());
        put(MAN + 0x964, &23u32.to_le_bytes());
        put(MAN + 0x40 + 22 * 8, &ST.to_le_bytes());
        put(MAN + 0x980, &[255; 128]);
        put(MAN + 0x990, &ST.to_le_bytes());
        put(MAN + 0x998, &7u32.to_le_bytes());
        put(ST + 0x61c, &7u32.to_le_bytes());
        put(ST + 0x360, &(ST + 0x800).to_le_bytes());
        put(ST + 0x808, &STATION_KEY.to_le_bytes());
        put(ST + 0x14, &1u32.to_le_bytes());
        put(ST + 0x18, &(ST + 0x900).to_le_bytes());
        put(ST + 0x900, &ITEM.to_le_bytes());
        put(ITEM, &(base + 0x61da120).to_le_bytes());
        put(ITEM + 0x78, &ST.to_le_bytes());
        put(ST, &ST.to_le_bytes());
        put(ITEM + 0x340, &[9, 0, 0, 0, 1, 0, 5, 0]);
        put(base + 0xab73aa0, &POOLS.to_le_bytes());
        put(base + 0xab73a88, &0x300u32.to_le_bytes());
        put(GEN, &9u32.to_le_bytes());
        put(HEADER + 0x8ab8, &0x300000usize.to_le_bytes());
        let parent = WAVE - 0x300;
        for (obj, vt, kind) in [(parent, 0x65f9580, 8), (WAVE, 0x65f9010, 12)] {
            put(obj, &(base + vt).to_le_bytes());
            put(obj + 0x18, &(obj + 0x200).to_le_bytes());
            put(obj + 0x200, &[kind]);
            put(obj + 0x7e, &[5]);
        }
        put(parent + 0xb4, &[255; 32]);
        put(parent + 0xd2, &2u16.to_le_bytes());
        put(WAVE + 0x12e, &293u16.to_le_bytes());
        put(WAVE + 0x118, &[4, 1, 5, 0]);
        put(OWNER + 0x68, &[4, 1, 5, 0]);
        put(base + 0x9aeb630 + 0xaa8 + 293, &[0]);
        put(base + 0x9ae8960 + 0x338 + 98 * 12, &3u32.to_le_bytes());
        put(
            base + 0x9ae98a8,
            &(address - 0x14000 - 3 * 0x1e00).to_le_bytes(),
        );
        s
    }

    #[test]
    fn native_slot_tracks_unlock_reordering_and_rejects_hidden_station() {
        let s = setup(0x600000);
        assert_eq!(slot(&s, ST), Some(7));
        put(MAN + 0x964, &24u32.to_le_bytes());
        put(MAN + 0x40 + 23 * 8, &123usize.to_le_bytes());
        assert_eq!(slot(&s, ST), Some(7));
        put(MAN + 0x40 + 22 * 8, &123usize.to_le_bytes());
        put(MAN + 0x40 + 23 * 8, &ST.to_le_bytes());
        assert_eq!(slot(&s, ST), Some(7));
        put(MAN + 0x964, &23u32.to_le_bytes());
        assert_eq!(slot(&s, ST), None);
    }

    #[test]
    fn rejects_foreign_packet_changed_generation_player_and_slot() {
        let addr = 0x600000;
        let s = setup(addr);
        let check = || verified(&s, ST, 98, addr);
        assert!(check().is_some());
        // The wave moved to another child slot without changing the lane.
        put(WAVE - 0x300 + 0xd2, &u16::MAX.to_le_bytes());
        put(WAVE - 0x300 + 0xb4, &2u16.to_le_bytes());
        assert_eq!(check().unwrap().path >> 16, 1);
        assert!(verified(&s, ST, 98, addr + 4).is_none());
        assert!(verified(&s, ST, 99, addr).is_none());
        CHANGE_AFTER_READ.with(|c| *c.borrow_mut() = Some((GEN, 10)));
        assert!(check().is_none());
        put(GEN, &9u32.to_le_bytes());
        put(OWNER + 0x68, &[4, 1, 6, 0]);
        assert!(check().is_none());
        put(OWNER + 0x68, &[4, 1, 5, 0]);
        assert!(check().is_some());
        put(MAN + 0x998, &3u32.to_le_bytes());
        assert!(check().is_none());
    }

    #[test]
    fn native_tune_buffers_until_slot_but_shortcuts_remain_immediate() {
        let _lock = TEST_LOCK.lock().unwrap();
        let s = setup(0x600000);
        put(MAN + 0x998, &3u32.to_le_bytes());
        start(ST);
        let mut state = State::new();
        state.flags = VALID | SELECTED | POWERED | PORTABLE;
        route(&s, &state);
        assert!(!ROUTE.load(Acquire));
        state.flags |= NATIVE_TUNER;
        route(&s, &state);
        assert!(LIVE.load(Acquire) && ROUTE.load(Acquire));
        assert!(verified(&s, ST, 98, 0x600000).is_none());
        state.timestamp_ns += TUNER_GRACE_NS;
        route(&s, &state);
        assert!(!ROUTE.load(Acquire));
        put(MAN + 0x998, &7u32.to_le_bytes());
        route(&s, &state);
        assert!(ROUTE.load(Acquire));
        stop();
    }

    #[test]
    fn capture_replaces_only_owned_packet_and_silences_during_pause() {
        let _lock = TEST_LOCK.lock().unwrap();
        let mut out = [0.35; 1920];
        let s = setup(out.as_ptr() as usize);
        let mut state = State::new();
        state.flags = VALID | SELECTED | POWERED | TABLE_RADIO;
        start(ST);
        route(&s, &state);
        let input = [0.25f32, -0.5].repeat(PREFILL as usize);
        assert!(unsafe { sr_native_capture(input.as_ptr(), PREFILL as u32) });
        apply(&s, ST, 98, &mut out);
        for (i, pair) in out.chunks_exact(2).enumerate() {
            let gain = MIN_GAIN * (0.966051 + 0.033949 * (-0.019635 * (i as f32 + 0.5)).exp());
            assert!((pair[0] - 0.25 * gain).abs() < 0.0001);
            assert!((pair[1] + 0.5 * gain).abs() < 0.0001);
        }
        state.flags |= PAUSED;
        route(&s, &state);
        apply(&s, ST, 98, &mut out);
        assert_eq!(out, [0.; 1920]);
        put(ST + 0x808, &0x89290e4eu32.to_le_bytes());
        out.fill(0.35);
        apply(&s, ST, 98, &mut out);
        stop();
        assert_eq!(out, [0.35; 1920]);
    }

    #[test]
    #[ignore = "release microbenchmark"]
    fn audio_bench() {
        use std::{hint::black_box, time::Instant};
        let r = Ring::new();
        let n = Normalizer::new();
        let input: Vec<_> = (0..1920).map(|i| (i as f32 * 0.073).sin() * 0.12).collect();
        let addr = 0x600000;
        let s = setup(addr);
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..15000 {
                n.push_f32(&r, black_box(&input));
            }
            let capture = start.elapsed().as_nanos() / 15000;
            let start = Instant::now();
            for _ in 0..5000 {
                assert!(black_box(verified(&s, ST, 98, addr)).is_some());
            }
            println!(
                "capture {capture} ns, fixture verification {} ns",
                start.elapsed().as_nanos() / 5000
            );
        }
        // A three-item station with the owned lane behind two inactive items.
        put(ST + 0x14, &3u32.to_le_bytes());
        for i in 1..=2usize {
            let item = ITEM + 0x10000 * i;
            put(ST + 0x900 + i * 8, &item.to_le_bytes());
            put(item, &(s.host.base + 0x61da120).to_le_bytes());
            put(item + 0x78, &ST.to_le_bytes());
            put(item + 0x340, &[255; 16]);
        }
        let uncached = || {
            let voice = find(&s, ST, Some(98))?;
            (packet(&s, 98) == Some(addr)
                && find(&s, ST, Some(98)) == Some(voice)
                && packet(&s, 98) == Some(addr))
            .then_some(voice)
        };
        assert_eq!(uncached(), verified(&s, ST, 98, addr));
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..5000 {
                assert!(black_box(uncached()).is_some());
            }
            let full = start.elapsed().as_nanos() / 5000;
            let start = Instant::now();
            for _ in 0..5000 {
                assert!(black_box(verified(&s, ST, 98, addr)).is_some());
            }
            println!(
                "three items: full {full} ns, cached {} ns",
                start.elapsed().as_nanos() / 5000
            );
        }
    }
}
