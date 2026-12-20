// SPDX-License-Identifier: GPL-3.0-or-later
// Title 1.0.2.1 contracts ported from RadioTrial.cpp, VehiclePosition.h and PauseSignal.h.
use crate::{
    Services,
    backend::{self, *},
};
use pengvin_mod::Install;
use std::sync::atomic::{AtomicU64, Ordering};
pub static HOOK_GATE: AtomicU64 = AtomicU64::new(0);
pub const WKTT_KEY: u32 = 0x8aa15692;
pub const STATION_KEY: u32 = 0x53504f54; // private Spotify label and station identity
const STOCK_COUNT: usize = 141;
const MIN_UNLOCKED: usize = 22;
const MAX_ALLOCATIONS: u8 = 8;
const TABLE_BYTES: usize = (STOCK_COUNT + 1) * 8;
const MANAGER: usize = 0xab5cdf8;
const NAMES: [&str; 13] = [
    "AUDIO::GET_NUM_UNLOCKED_RADIO_STATIONS",
    "AUDIO::GET_PLAYER_RADIO_STATION_INDEX",
    "AUDIO::GET_RADIO_STATION_NAME",
    "AUDIO::IS_RADIO_RETUNING",
    "PLAYER::PLAYER_PED_ID",
    "PED::IS_PED_SITTING_IN_ANY_VEHICLE",
    "PED::GET_VEHICLE_PED_IS_USING",
    "ENTITY::DOES_ENTITY_EXIST",
    "ENTITY::GET_ENTITY_COORDS",
    "AUDIO::DOES_PLAYER_VEH_HAVE_RADIO",
    "PED::IS_PED_ON_FOOT",
    "AUDIO::_GET_LOCAL_PLAYER_RADIO_IS_ON",
    "AUDIO::_IS_ANY_SPEECH_OR_CONVERSATION_PLAYING",
];
pub struct Title {
    natives: [u64; 13],
    cinematic: u64,
    vehicle: crate::receiver::Vehicle,
    pub station: usize,
    allocations: u8,
    pub native_music: bool,
    pub manager: usize,
    personal: usize,
    table: crate::receiver::TableRadio,
    /// Observed native receiver state of the nearest matched table radio, read
    /// with guarded reads during the scan. None when no table radio is matched.
    pub last_table: Option<TableObservation>,
}
pub(crate) fn unlocked_count(s: &Services) -> Option<u32> {
    let manager = s.ptr(s.host.base + MANAGER)?;
    let count = s.u32(manager + 0x964)?;
    (s.u32(manager + 0x840)? == (STOCK_COUNT + 1) as u32
        && (MIN_UNLOCKED as u32 + 1..=STOCK_COUNT as u32 + 1).contains(&count))
    .then_some(count)
}

/// What a guarded read of the matched table radio's native receiver saw, kept
/// apart from our custom-station registry identity so the probe can tell the
/// native state from our own tuning. The audio entity returned by the receiver
/// getter (pointer at component+0x68) carries BOTH the receiver fields and the
/// sound/emitter fields on one base (verified: 0x52682c0 passes the same base to
/// the station read +0x1c0 and the exterior sound path 0x42b9d0 which resolves
/// the handle at base+0x338 and uses volume +0x39c with profile +0x1c8).
/// Station key is the descriptor key at `station+0x360`+8.
#[derive(Clone, Copy)]
pub struct TableObservation {
    pub power: Option<u8>,
    pub station_key: Option<u32>,
    pub is_custom: bool,
    /// Decoded sound-handle status at base+0x338, +0x340 and +0x348.
    pub sound_338: HandleStatus,
    pub sound_340: HandleStatus,
    pub sound_348: HandleStatus,
    /// Native exterior volume at base+0x39c and the profile pointer at base+0x1c8.
    pub volume_39c: Option<f32>,
    pub profile_1c8: Option<usize>,
    // Last inputs stored by 0x52682c0. They can persist after power-off.
    pub exterior_input: Option<f32>,
    pub interior_input: Option<f32>,
    pub exterior_db: Option<f32>,
    pub setup_rvas: [Option<usize>; 4],
    /// Raw fields the emitter-fill 0x1834010 reads, recorded without semantic
    /// labels: receiver+0x3e8 (compared to 0 there, with a null fallback path),
    /// receiver+0x410 (a pointer it derefs; purpose unknown, possibly an
    /// effects/config object), and that object's +0xe0/+0x100. Stored as raw
    /// Option<u64> so a readable null (Some(0)) is distinct from an unreadable
    /// address (None). Every address is formed with checked_add.
    pub field_3e8: Option<u64>,
    pub field_410: Option<u64>,
    pub field_410_e0: Option<u64>,
    pub field_410_100: Option<u64>,
    /// The live resolved +0x338 sound object (via the pool handle), its vtable
    /// pointer, and the code RVAs of a few virtual methods including +0x18.
    /// Generation is re-validated after reading so a concurrent recycle is not
    /// mistaken for a live object.
    pub sound_object: SoundObject,
    /// Station descriptor (station+0x360) content count at desc+0x3c and the
    /// first 12-byte entry's ref (desc+0x40) and flags byte (desc+0x48). First
    /// entry is only read when the count is nonzero.
    pub desc_count: Option<u32>,
    pub first_ref: Option<u32>,
    pub first_flags: Option<u8>,
}

/// The live object that the +0x338 handle resolves to, if the handle is Valid
/// and the pool math lands on a readable object. Code RVAs are reported for
/// review; no virtual method is ever called. Generation is checked before and
/// after reading the object so a recycle during the read is reported as Recycled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SoundObject {
    /// Handle was not Valid, so nothing was resolved.
    NoHandle,
    /// Handle resolved to a pool slot whose object pointer could not be read.
    Unreadable,
    /// The object's generation changed between the two checks: a live recycle.
    Recycled,
    /// Resolved object with its vtable pointer and virtual-method code RVAs
    /// (vtable+0x00, +0x10, +0x18); each RVA is None when out of the image.
    Resolved {
        object: usize,
        vtable_rva: Option<usize>,
        vm0_rva: Option<usize>,
        vm10_rva: Option<usize>,
        vm18_rva: Option<usize>,
        candidate: crate::table_probe::Candidate,
    },
}

/// The decoded state of an 8-byte audio-source handle, per the resolver
/// 0x144da31b0: `[+0]` u32 generation, `[+4]` u16 index (`& 0x7ff`), `[+6]` byte
/// pool (`& 0xf`), bit `0x10` selects the alternative generation table. Nothing
/// here asserts that a Valid handle is the music PCM voice; it only reports that
/// the slot resolves and its generation matches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HandleStatus {
    /// The 8 handle bytes could not be read.
    Unreadable,
    /// Sentinel/empty: generation==0, index==0x7ff, or pool==0xf.
    Empty,
    /// Decodes but the pool generation table could not be read (bad math/ptr).
    Unverifiable {
        pool: u8,
        index: u16,
        generation: u32,
    },
    /// Decodes but the stored slot generation differs: a stale/freed handle.
    Stale {
        pool: u8,
        index: u16,
        generation: u32,
    },
    /// Decodes and the slot generation matches: a live slot (not proof of PCM).
    Valid {
        pool: u8,
        index: u16,
        generation: u32,
    },
}

impl HandleStatus {
    pub fn tag(&self) -> &'static str {
        match self {
            HandleStatus::Unreadable => "unreadable",
            HandleStatus::Empty => "empty",
            HandleStatus::Unverifiable { .. } => "unverifiable",
            HandleStatus::Stale { .. } => "stale",
            HandleStatus::Valid { .. } => "valid",
        }
    }
}

/// Decode an 8-byte audio-source handle exactly as resolver 0x144da31b0 does and
/// classify it. `read_gen` reads the u32 generation stored in the pool table for
/// a given pool/index/alt-table selection; it returns None if that address is
/// unreadable (the caller supplies guarded, bounds-checked reads). No PCM
/// identity is asserted: a Valid result only means the slot resolves and its
/// generation matches.
pub fn decode_handle(
    raw: Option<[u8; 8]>,
    read_gen: impl Fn(u8, u16, bool) -> Option<u32>,
) -> HandleStatus {
    let Some(raw) = raw else {
        return HandleStatus::Unreadable;
    };
    let generation = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let index = u16::from_le_bytes([raw[4], raw[5]]) & 0x7ff;
    let pool_byte = raw[6];
    let pool = pool_byte & 0xf;
    let alt = pool_byte & 0x10 != 0;
    // Sentinels: invalid pool, sentinel index, or zero generation.
    if pool == 0xf || index == 0x7ff || generation == 0 {
        return HandleStatus::Empty;
    }
    match read_gen(pool, index, alt) {
        None => HandleStatus::Unverifiable {
            pool,
            index,
            generation,
        },
        Some(stored) if stored == generation => HandleStatus::Valid {
            pool,
            index,
            generation,
        },
        Some(_) => HandleStatus::Stale {
            pool,
            index,
            generation,
        },
    }
}

impl Drop for Title {
    fn drop(&mut self) {
        unsafe { sr_personal_destroy(self.personal as *mut _) };
    }
}
impl Services {
    pub fn bytes(&self, address: usize, out: &mut [u8]) -> Option<()> {
        self.host.read(address, out).then_some(())
    }
    pub fn u8(&self, a: usize) -> Option<u8> {
        let mut b = [0; 1];
        self.bytes(a, &mut b)?;
        Some(b[0])
    }
    pub fn u16(&self, a: usize) -> Option<u16> {
        let mut b = [0; 2];
        self.bytes(a, &mut b)?;
        Some(u16::from_le_bytes(b))
    }
    pub fn u32(&self, a: usize) -> Option<u32> {
        let mut b = [0; 4];
        self.bytes(a, &mut b)?;
        Some(u32::from_le_bytes(b))
    }
    pub fn u64(&self, a: usize) -> Option<u64> {
        let mut b = [0; 8];
        self.bytes(a, &mut b)?;
        Some(u64::from_le_bytes(b))
    }
    pub fn ptr(&self, a: usize) -> Option<usize> {
        self.u64(a).map(|v| v as usize).filter(|v| *v != 0)
    }
    /// Reads and classifies an 8-byte audio-source handle at `address`,
    /// verifying its generation against the audio pool `*(base+0xab73aa0)` with
    /// fully checked address math and guarded reads. Pool stride 0x8ad0;
    /// generation tables at +0x6208 (or +0x7608 when the handle's 0x10 bit is
    /// set); entry is idx*4. Nothing is dereferenced beyond the computed,
    /// bounds-respecting addresses, and no game calls are made.
    pub fn read_handle(&self, address: usize) -> HandleStatus {
        let mut raw = [0u8; 8];
        let bytes = self.bytes(address, &mut raw).map(|_| raw);
        let pool_base = self
            .host
            .base
            .checked_add(0xab73aa0)
            .and_then(|a| self.ptr(a));
        decode_handle(bytes, |pool, index, alt| {
            // Each generation table spans 0x1400 bytes. The 11-bit
            // index mask alone also admits addresses in the next table.
            if index >= 0x500 {
                return None;
            }
            let base = pool_base?;
            let table = if alt { 0x7608usize } else { 0x6208usize };
            // Checked math; any overflow or out-of-image read yields None.
            let addr = base
                .checked_add((pool as usize).checked_mul(0x8ad0)?)?
                .checked_add(table)?
                .checked_add((index as usize).checked_mul(4)?)?;
            self.u32(addr)
        })
    }
    /// Follow the parameter lookup at 0x5172e60 and the half-precision
    /// level setter at 0x4e63040. This is a channel setting, before mixing.
    pub fn exterior_db(&self, address: usize, handle: HandleStatus) -> Option<f32> {
        let HandleStatus::Valid { pool, index, .. } = handle else {
            return None;
        };
        let raw = self.u64(address)?;
        let base = self.host.base;
        let pools = self.ptr(base.checked_add(0xab73aa0)?)?;
        let entry = |p: u8, offset: usize, stride_rva: usize, idx: u16, min: usize| {
            if p >= 15 || idx >= 0x500 {
                return None;
            }
            let header = pools.checked_add(usize::from(p) * 0x8ad0)?;
            let array = self.ptr(header.checked_add(offset)?)?;
            let stride = self.u32(base.checked_add(stride_rva)?)? as usize;
            if !(min..=0x10000).contains(&stride) {
                return None;
            }
            array.checked_add(usize::from(idx).checked_mul(stride)?)
        };
        let slot = entry(pool, 0x8ab8, 0xab73a88, index, 0xd6)?;
        let subpool = self.u8(slot.checked_add(0x7e)?)?;
        let param = self.u16(slot.checked_add(0xd4)?)?;
        // 0x4fa13f cycles the write bank modulo four.
        let selector = base.checked_add(0x764e82c)?;
        let bank = self.u32(selector)?;
        if bank > 3 {
            return None;
        }
        let offset = 0x3aa + bank as usize * 0xa0;
        let params = entry(subpool, 0x8ac0, 0xab73a8c, param, offset + 2)?;
        let bits = self.u16(params.checked_add(offset)?)?;
        if self.u32(selector)? != bank
            || self.u64(address)? != raw
            || self.read_handle(address) != handle
            || self.u8(slot.checked_add(0x7e)?)? != subpool
            || self.u16(slot.checked_add(0xd4)?)? != param
        {
            return None;
        }
        let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
        let fraction = f32::from(bits & 1023);
        let db = sign
            * match (bits >> 10) & 31 {
                31 => return None,
                0 => fraction * 2f32.powi(-24),
                e => (1024.0 + fraction) * 2f32.powi(i32::from(e) - 25),
            };
        (-300.0..=24.0).contains(&db).then_some(db)
    }
    /// Resolve the object a Valid handle points to (object array at pool header
    /// +0x8ab8, element stride *(base+0xab73a88)), read its vtable pointer and a
    /// few virtual-method entries (+0x00, +0x10, +0x18), and report their code
    /// RVAs. Re-validates the handle generation after reading so a concurrent
    /// recycle is reported rather than mistaken for a live object. No method is
    /// called; all math is checked and image-bounded.
    pub fn resolve_sound_object(&self, address: usize, handle: HandleStatus) -> SoundObject {
        let HandleStatus::Valid { pool, index, .. } = handle else {
            return SoundObject::NoHandle;
        };
        let base = self.host.base;
        let rva_of = |abs: usize| -> Option<usize> {
            let rva = abs.checked_sub(base)?;
            ((0x1000..0x5f40966).contains(&rva) && rva < self.host.image_size as usize)
                .then_some(rva)
        };
        let resolved = (|| {
            let pools = self.ptr(base.checked_add(0xab73aa0)?)?;
            if pool >= 15 || index >= 0x500 {
                return None;
            }
            let header = pools.checked_add(usize::from(pool) * 0x8ad0)?;
            let array = self.ptr(header.checked_add(0x8ab8)?)?;
            let stride = self.u32(base.checked_add(0xab73a88)?)? as usize;
            if !(0xd6..=0x10000).contains(&stride) {
                return None;
            }
            let object = array.checked_add(usize::from(index).checked_mul(stride)?)?;
            let vtable = self.ptr(object)?;
            self.table_rva(vtable)?;
            Some((object, vtable, stride))
        })();
        let Some((object, vtable, stride)) = resolved else {
            return SoundObject::Unreadable;
        };
        let vm0 = self.ptr(vtable);
        let vm10 = vtable.checked_add(0x10).and_then(|a| self.ptr(a));
        let vm18 = vtable.checked_add(0x18).and_then(|a| self.ptr(a));
        // A concurrent recycle between the handle check and these reads would
        // make the object meaningless; re-validate the generation now.
        let candidate = self.sound_candidate(object, stride);
        if self.ptr(object) != Some(vtable) || self.read_handle(address) != handle {
            return SoundObject::Recycled;
        }
        SoundObject::Resolved {
            object,
            vtable_rva: self.table_rva(vtable),
            candidate,
            vm0_rva: vm0.and_then(rva_of),
            vm10_rva: vm10.and_then(rva_of),
            vm18_rva: vm18.and_then(rva_of),
        }
    }

    /// Copies up to `max` world entity handle pairs for `kind`
    /// (0=Ped, 1=Veh, 2=Obj, 3=Pickup) via the loader's guarded pool reader.
    /// The loader validates each slot, so freed/invalid slots are never returned.
    pub fn world_objects(&self, kind: u32, max: usize) -> Vec<[u64; 2]> {
        let mut out = vec![[0u64; 2]; max];
        let count = unsafe { (self.world.world_get_all)(kind, out.as_mut_ptr(), max) }.min(max);
        out.truncate(count);
        out
    }
    pub fn matches(&self, rva: usize, expected: &[u8]) -> bool {
        if rva
            .checked_add(expected.len())
            .is_none_or(|end| end > self.host.image_size as usize)
        {
            return false;
        }
        let mut actual = vec![0; expected.len()];
        self.host.read(self.host.base + rva, &mut actual) && actual == expected
    }
    pub fn call(&self, rva: usize, args: &[u64]) -> Option<u64> {
        let mut result = 0;
        let mut signal = 0;
        unsafe {
            (self.memory.call_win64)(
                self.host.base + rva,
                args.as_ptr(),
                args.len(),
                &mut result,
                &mut signal,
            )
        }
        .then_some(result)
    }
    pub fn write(&self, address: usize, bytes: &[u8]) -> Option<()> {
        unsafe { (self.memory.write)(address, bytes.as_ptr(), bytes.len()) }.then_some(())
    }
    pub fn native(&self, hash: u64, args: &[u64]) -> Option<[u64; 4]> {
        let mut result = [0; 4];
        unsafe { (self.invoke)(hash, args.as_ptr(), args.len(), result.as_mut_ptr()) }
            .then_some(result)
    }
    fn lock(&self) -> Option<RadioLock<'_>> {
        self.call(0x4b40, &[(self.host.base + 0xaad44e0) as u64])?;
        Some(RadioLock(self))
    }
    // Stock radio calls 0x53a58c0 with category 1 (0x317c8e and 0x50e59b8).
    // Its settings callback at 0x57f9a20 publishes the 0..10 radio and master
    // sliders here. Mirror the native category * 0.01 * master calculation;
    // these cached values already reflect applied game settings.
    pub fn radio_volume(&self) -> Option<f32> {
        let radio = self.u32(self.host.base + 0x9f15e98)?;
        let master = self.u32(self.host.base + 0x9f15eac)?;
        if radio > 10 || master > 10 {
            return None;
        }
        Some((radio as f32 * 0.01) * master as f32)
    }
    // Guarded reads only: also used by the pause monitor when script ticks stop.
    pub fn paused(&self) -> Option<bool> {
        let manager = self.ptr(self.host.base + 0x999abd8)?;
        let table = self.ptr(manager + 0x20)?;
        let count = self.u16(manager + 0x28)? as usize;
        if count == 0 || count > 1024 {
            return None;
        }
        let mut paused = false;
        for key in [0x8646b488, 0x01c46ad2] {
            let (mut first, mut end) = (0, count);
            while first < end {
                let mid = first + (end - first) / 2;
                if self.u32(table + mid * 16)? < key {
                    first = mid + 1
                } else {
                    end = mid
                }
            }
            if first == count || self.u32(table + first * 16)? != key {
                continue;
            }
            let app = self.ptr(table + first * 16 + 8)?;
            let vtable = self.ptr(app)?;
            if self.ptr(vtable + 0x28)? != self.host.base + 0x4df8430 {
                return None;
            }
            paused |= self.u8(app + 0x3a)? >= 2;
        }
        if self.ptr(manager + 0x20)? != table || self.u16(manager + 0x28)? as usize != count {
            return None;
        }
        Some(paused)
    }
}
struct RadioLock<'a>(&'a Services);
impl Drop for RadioLock<'_> {
    fn drop(&mut self) {
        if self
            .0
            .call(0x4d9dab0, &[(self.0.host.base + 0xaad44e0) as u64])
            .is_none()
        {
            self.0.host.log("Spotify Radio: title lock release failed");
        }
    }
}
// Every private function and field contract is checked before staging changes.
pub const SIGNATURES: &[(usize, &[u8])] = &[
    // Native radio category, applied slider storage and scaling.
    (
        0x53a58c0,
        &[
            0x89, 0xc8, 0x48, 0x8d, 0x15, 0xcb, 0x05, 0xb7, 0x04, 0x8b, 0x04, 0x82, 0xc4, 0xe1,
            0xfa, 0x2a, 0xc0, 0xc5, 0xfa, 0x59, 0x05, 0x07, 0x61, 0xdb, 0x00, 0x8b, 0x05, 0xcd,
            0x05, 0xb7, 0x04, 0xc4, 0xe1, 0xf2, 0x2a, 0xc8, 0xc5, 0xfa, 0x59, 0xc1, 0xc3,
        ],
    ),
    (0x615b9e0, &[0x0b, 0xd7, 0x23, 0x3c]),
    (
        0x57f9a25,
        &[
            0x8b, 0x42, 0x34, 0x48, 0x89, 0xd6, 0x89, 0x05, 0x63, 0xc4, 0x71, 0x04, 0xc4, 0xe3,
            0x79, 0x04, 0x42, 0x38, 0x27, 0xc5, 0xf8, 0x11, 0x05, 0x58, 0xc4, 0x71, 0x04, 0x8b,
            0x42, 0x30, 0x89, 0x05, 0x63, 0xc4, 0x71, 0x04,
        ],
    ),
    (
        0x317c8e,
        &[0xb9, 0x01, 0x00, 0x00, 0x00, 0xe8, 0x28, 0xdc, 0x08, 0x05],
    ),
    (
        0x4c08390,
        &[
            0x48, 0x8b, 0x05, 0x61, 0x4a, 0xf5, 0x05, 0x8b, 0x80, 0x64, 0x09, 0, 0, 0xc3,
        ],
    ),
    (
        0x5335960,
        &[
            0x39, 0x91, 0x40, 0x08, 0, 0, 0x76, 0x08, 0x89, 0xd0, 0x48, 0x8b, 0x44, 0xc1, 0x40,
            0xc3, 0x31, 0xc0, 0xc3,
        ],
    ),
    (
        0x4f97130,
        &[0xba, 0x10, 0, 0, 0, 0xe9, 0x36, 0x50, 0xe0, 0xff],
    ),
    (
        0x1984410,
        &[
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x29, 0x74, 0x24,
            0x20, 0x48, 0x89, 0xd7, 0x48, 0x89, 0xce, 0xe8,
        ],
    ),
    (
        0x242ecb0,
        &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x80, 0,
            0, 0, 0xc5, 0xf9, 0x7f, 0x7c, 0x24, 0x70, 0xc5,
        ],
    ),
    (
        0x19843c9,
        &[
            0x48, 0x63, 0x87, 0x40, 0x08, 0, 0, 0x8d, 0x48, 0x01, 0x89, 0x8f, 0x40, 0x08, 0, 0,
            0x4c, 0x89, 0x64, 0xc7, 0x40,
        ],
    ),
    (
        0x4b40,
        &[
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69,
            0x1c, 0x48,
        ],
    ),
    (
        0x4d9dab0,
        &[
            0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0, 0, 0, 0, 0xff, 0xff,
        ],
    ),
    (
        0x350170,
        &[0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x56, 0x71, 0x0e, 0x00],
    ),
    (
        0x1be5130,
        &[
            0x0f, 0xb6, 0x41, 0x30, 0x49, 0x89, 0xc8, 0x83, 0xf8, 0x02, 0x75, 0x08,
        ],
    ),
    (0x4c083d2, &[0x8a, 0x80, 0xd7, 0x03, 0, 0]),
    (
        0x4c087fe,
        &[0x48, 0x8b, 0x80, 0xc0, 0x01, 0, 0, 0x48, 0x85, 0xc0],
    ),
    (
        0x55580,
        &[0xe8, 0x6b, 0xe0, 0x0c, 0x05, 0x84, 0xc0, 0x74, 0x38],
    ),
    (
        0x51235f0,
        &[
            0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x74, 0x3f,
        ],
    ),
    (
        0x5123651,
        &[
            0x8b, 0x80, 0x00, 0x02, 0x00, 0x00, 0x85, 0xc0, 0x0f, 0x45, 0xf8,
        ],
    ),
    (
        0x520bd90,
        &[
            0xc5, 0xf9, 0x6f, 0x15, 0xd8, 0x11, 0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x05, 0xb0, 0x11,
            0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x1d, 0x98, 0x11, 0xe2, 0x04,
        ],
    ),
    (
        0x6e640,
        &[0x56, 0x66, 0x85, 0xd2, 0x74, 0x57, 0x0f, 0xb7, 0xd2],
    ),
    (0x4ec8b50, &[0x48, 0x8b, 0x05, 0x81, 0x20, 0xad, 0x04, 0xc3]),
    (0x4df8430, &[0x48, 0x8d, 0x41, 0x18, 0xc3]),
    (
        0x119a790,
        &[
            0x0f, 0xb7, 0x50, 0x28, 0x48, 0x8b, 0x48, 0x20, 0x41, 0xb8, 0x88, 0xb4, 0x46, 0x86,
        ],
    ),
    (
        0x119a7b6,
        &[
            0x0f, 0xb7, 0x50, 0x28, 0x48, 0x8b, 0x48, 0x20, 0x41, 0xb8, 0xd2, 0x6a, 0xc4, 0x01,
        ],
    ),
    (
        0x12ac20,
        &[
            0x48, 0x8b, 0x05, 0xb1, 0xff, 0x86, 0x09, 0x0f, 0xb7, 0x50, 0x28, 0x41, 0xb8, 0x9c,
            0x0e, 0x79, 0x2c, 0x48, 0x8b, 0x48, 0x20, 0xe9, 0x76, 0xdb, 0xfb, 0xff,
        ],
    ),
    (
        0xe87b0,
        &[0x56, 0x66, 0x85, 0xd2, 0x74, 0x57, 0x0f, 0xb7, 0xd2],
    ),
    (0x5229600, &[0x80, 0xf9, 0x02, 0x0f, 0x94, 0xc0, 0xc3]),
];
impl Title {
    pub fn validate(s: &Services) -> Option<Self> {
        if s.host.base == 0
            || s.host.timestamp != 1794606036
            || s.host.image_size != 0x0b06d000
            || SIGNATURES.iter().any(|(r, b)| !s.matches(*r, b))
            || !crate::metadata::validate(s)
            || !crate::station_label::validate(s)
        {
            return None;
        }
        let mut natives = [0; 13];
        for (slot, name) in natives.iter_mut().zip(NAMES) {
            *slot = unsafe { (s.resolve)(name.as_ptr(), name.len()) };
            if *slot == 0 || !s.natives.exists(*slot) {
                s.host.log(&format!("Spotify Radio: missing native {name}"));
                return None;
            }
        }
        let name = "CAMERA::IS_CINEMATIC_CAM_RENDERING";
        let cinematic = unsafe { (s.resolve)(name.as_ptr(), name.len()) };
        if cinematic == 0 || !s.natives.exists(cinematic) {
            return None;
        }
        let personal = unsafe { sr_personal_create() } as usize;
        if personal == 0 {
            return None;
        }
        Some(Self {
            natives,
            cinematic,
            vehicle: crate::receiver::Vehicle::default(),
            station: 0,
            allocations: 0,
            native_music: false,
            manager: 0,
            personal,
            table: Default::default(),
            last_table: None,
        })
    }
    pub fn stage(&self, s: &Services, install: &mut Install) -> bool {
        crate::metadata::stage(s, install) && crate::station_label::stage(s, install)
    }
    fn n(&self, s: &Services, i: usize, args: &[u64]) -> Option<[u64; 4]> {
        s.native(self.natives[i], args)
    }
    pub fn register(&mut self, s: &Services) -> Result<bool, &'static str> {
        // All membership decisions use a locked live registry, including the
        // already-registered path: save loading can reorder or replace it.
        let _lock = s.lock().ok_or("radio lock unavailable")?;
        let Some(manager) = s.ptr(s.host.base + MANAGER) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        let Some(total) = s.u32(manager + 0x840) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        let Some(unlocked) = s.u32(manager + 0x964) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        if total == 0 || unlocked < MIN_UNLOCKED as u32 {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        }
        let unlocked = unlocked as usize;
        if unlocked > total as usize || !(STOCK_COUNT..=STOCK_COUNT + 1).contains(&(total as usize))
        {
            return Err("unsupported registry counts");
        }
        if self.station != 0 && total as usize == STOCK_COUNT + 1 {
            let mut current = [0; TABLE_BYTES];
            s.bytes(manager + 0x40, &mut current)
                .ok_or("unreadable station table")?;
            let mut slots = current.chunks_exact(8).enumerate().filter_map(|(i, p)| {
                (u64::from_le_bytes(p.try_into().unwrap()) == self.station as u64).then_some(i)
            });
            if slots.next().is_some_and(|slot| slot < unlocked) && slots.next().is_none() {
                self.manager = manager;
                HOOK_GATE.store(1, Ordering::Release);
                return Ok(true);
            }
            return Err("radio registry changed");
        }
        HOOK_GATE.store(0, Ordering::Release);
        if total as usize != STOCK_COUNT {
            return Err("unsupported registry counts");
        }
        // Existing unlocked indices stay unchanged; hidden receivers shift.
        let index = self.n(s, 1, &[]).ok_or("radio index unavailable")?[0];
        if index >= unlocked as u64 && index != 255 {
            return Ok(false);
        }
        let mut descriptor = None;
        let mut music_template = None;
        let mut original = vec![0; TABLE_BYTES];
        s.bytes(manager + 0x40, &mut original)
            .ok_or("unreadable station table")?;
        let mut order = 0u32;
        let mut plain = 0;
        let mut wktt = 0;
        for i in 0..STOCK_COUNT {
            let station = s.ptr(manager + 0x40 + i * 8).ok_or("unreadable station")?;
            let data = s.ptr(station + 0x360).ok_or("unreadable descriptor")?;
            let key = s.u32(data + 8).ok_or("unreadable station key")?;
            let flags = s.u32(data + 1).ok_or("unreadable flags")?;
            if s.u8(data) != Some(0x10) || key == STATION_KEY || station == self.station {
                return Err("unsupported registry identity");
            }
            if key == WKTT_KEY {
                wktt += 1;
                if i >= unlocked || s.u32(data + 12) != Some(22000) {
                    return Err("unsupported station order");
                }
            }
            if i < unlocked {
                plain += usize::from(flags & 0x3c == 0);
                let sort = s.u32(data + 12).ok_or("unreadable station order")?;
                if sort == 23000 && key == 0xacbc6409 {
                    music_template = Some(data);
                }
                order = order.max(sort);
            }
            if key == 0xc774fde1 && s.u32(data + 0x3c) == Some(0) {
                let mut d = Box::new([0; 80]);
                s.bytes(data, &mut *d).ok_or("unreadable template")?;
                d[1..5].copy_from_slice(&(flags & !0x3c).to_le_bytes());
                d[8..12].copy_from_slice(&STATION_KEY.to_le_bytes());
                descriptor = Some(d as Box<[u8]>);
            }
        }
        if wktt != 1 || plain < MIN_UNLOCKED {
            return Err("unsupported registry identity");
        }
        if self.allocations >= MAX_ALLOCATIONS {
            return Err("station allocation limit reached (8 per session)");
        }
        if self.station != 0 && self.native_music {
            crate::native::stop();
        }
        let music = self
            .native_music
            .then(|| {
                let mut record = crate::native::copy_music_record(s, music_template?, 23000)?;
                record[12..16].copy_from_slice(&order.checked_add(1)?.to_le_bytes());
                Some(record)
            })
            .flatten();
        if self.native_music && music.is_none() {
            s.host
                .log("Spotify Radio: unsupported packed music record, using host playback");
            self.native_music = false;
        }
        let d = if let Some(record) = music {
            record
        } else {
            let mut d = descriptor.ok_or("silent station template missing")?;
            d[12..16].copy_from_slice(
                &order
                    .checked_add(1000)
                    .ok_or("station order overflow")?
                    .to_le_bytes(),
            );
            d
        };
        self.allocations += 1;
        let station = s
            .call(0x4f97130, &[0x660])
            .filter(|v| *v != 0)
            .ok_or("station allocation failed")? as usize;
        // The title constructor retains the descriptor even on a later fault. Pin it now.
        let d = Box::leak(d);
        s.call(0x1984410, &[station as u64, d.as_ptr() as u64])
            .ok_or("station construction fault")?;
        if self.native_music {
            s.write(station + 0x652, &[1])
                .ok_or("music-only setup failed")?;
        }
        s.call(0x242ecb0, &[station as u64])
            .ok_or("station initialization fault")?;
        if self.native_music
            && (s.ptr(station + 0x360) != Some(d.as_ptr() as usize)
                || s.u8(station + 0x651) != Some(0)
                || s.u8(station + 0x652) != Some(1))
        {
            return Err("music station setup did not initialize a private list");
        }
        let mut current = vec![0; TABLE_BYTES];
        s.bytes(manager + 0x40, &mut current)
            .ok_or("unreadable station table")?;
        if current != original
            || s.ptr(s.host.base + MANAGER) != Some(manager)
            || s.u32(manager + 0x840) != Some(total)
            || s.u32(manager + 0x964) != Some(unlocked as u32)
        {
            return Err("station changed during construction");
        }
        let mut published = original.clone();
        published.copy_within(unlocked * 8..STOCK_COUNT * 8, (unlocked + 1) * 8);
        published[unlocked * 8..(unlocked + 1) * 8]
            .copy_from_slice(&(station as u64).to_le_bytes());
        if s.write(manager + 0x40, &published).is_none()
            || s.write(manager + 0x840, &((STOCK_COUNT + 1) as u32).to_le_bytes())
                .is_none()
            || s.write(manager + 0x964, &((unlocked + 1) as u32).to_le_bytes())
                .is_none()
        {
            // Restore the full original table, including its unused tail slot.
            let restored = s.write(manager + 0x40, &original).is_some()
                & s.write(manager + 0x840, &(STOCK_COUNT as u32).to_le_bytes())
                    .is_some()
                & s.write(manager + 0x964, &(unlocked as u32).to_le_bytes())
                    .is_some();
            return Err(if restored {
                "station publication failed; original registry restored"
            } else {
                "station publication and rollback failed"
            });
        }
        let recovered = self.station != 0;
        self.station = station;
        self.manager = manager;
        if recovered {
            self.vehicle = crate::receiver::Vehicle::default();
            let personal = unsafe { sr_personal_create() } as usize;
            if personal == 0 {
                return Err("personal receiver reset failed");
            }
            unsafe { sr_personal_destroy(self.personal as *mut _) };
            self.personal = personal;
        }
        if self.native_music {
            if let Some(key) = music_template.and_then(|data| s.u32(data + 8)) {
                crate::station_label::note_template(key);
                s.host.log(&format!(
                    "Spotify Radio: copied music template key={key:#010x}, order={order}"
                ));
            }
            crate::native::start(station);
            s.host
                .log("Spotify Radio: native music trial armed, waiting for owned stereo packets");
        }
        HOOK_GATE.store(1, Ordering::Release);
        s.host
            .log("Spotify Radio: Spotify station added; all unlocked stations retained");
        Ok(true)
    }
    pub fn restore(&self, s: &Services) {
        HOOK_GATE.store(0, Ordering::Release);
        if self.station == 0 {
            return;
        }
        let Some(_lock) = s.lock() else { return };
        let Some(manager) = s.ptr(s.host.base + MANAGER) else {
            return;
        };
        let Some(unlocked) = s.u32(manager + 0x964) else {
            return;
        };
        if s.u32(manager + 0x840) != Some((STOCK_COUNT + 1) as u32)
            || !(MIN_UNLOCKED + 1..=STOCK_COUNT + 1).contains(&(unlocked as usize))
        {
            return;
        }
        let mut current = vec![0; TABLE_BYTES];
        if s.bytes(manager + 0x40, &mut current).is_none() {
            return;
        }
        let slots: Vec<_> = current
            .chunks_exact(8)
            .enumerate()
            .filter(|(_, p)| u64::from_le_bytes((*p).try_into().unwrap()) == self.station as u64)
            .map(|(i, _)| i)
            .collect();
        let [slot] = slots.as_slice() else { return };
        if *slot >= unlocked as usize {
            return;
        }
        let mut removed = current.clone();
        removed.copy_within((slot + 1) * 8..TABLE_BYTES, slot * 8);
        removed[STOCK_COUNT * 8..].fill(0);
        if s.write(manager + 0x40, &removed).is_none()
            || s.write(manager + 0x840, &(STOCK_COUNT as u32).to_le_bytes())
                .is_none()
            || s.write(manager + 0x964, &(unlocked - 1).to_le_bytes())
                .is_none()
        {
            let restored = s.write(manager + 0x40, &current).is_some()
                & s.write(manager + 0x840, &((STOCK_COUNT + 1) as u32).to_le_bytes())
                    .is_some()
                & s.write(manager + 0x964, &unlocked.to_le_bytes()).is_some();
            s.host.log(if restored {
                "Spotify Radio: station removal failed; live registry restored"
            } else {
                "Spotify Radio: station removal and rollback failed"
            });
        }
        // The title may retain station/descriptor references; never free them.
    }
    fn coords(&self, s: &Services, entity: [u64; 2]) -> Option<Vec3> {
        let v = self.n(s, 8, &[entity[0], entity[1], 1])?;
        // Native Vector is packed f32 x,y,z,padding in the 4-cell result buffer.
        Some(Vec3 {
            x: f32::from_bits(v[0] as u32),
            y: f32::from_bits((v[0] >> 32) as u32),
            z: f32::from_bits(v[1] as u32),
        })
    }
    pub fn sample(
        &mut self,
        s: &Services,
        shortcut: u32,
        power: bool,
        probe_due: bool,
    ) -> Option<State> {
        self.last_table = None;
        let mut out = State::new();
        let paused = s.paused()?;
        out.radio_volume = s.radio_volume()?;
        out.flags =
            VALID | if paused { PAUSED } else { 0 } | if s.input.in_view() { FOCUSED } else { 0 };
        let p = self.n(s, 4, &[])?;
        let ped = [p[0], p[1]];
        if ped == [0; 2] {
            return None;
        }
        let seated = self.n(s, 5, &ped)?[0] & 255 != 0;
        let index = self.n(s, 1, &[])?[0] as u32;
        let selected = index < (STOCK_COUNT + 1) as u32
            && self.n(s, 2, &[index as u64])?[0] as u32 == STATION_KEY;
        let retuning = self.n(s, 3, &[])?[0] & 255 != 0;
        let on_foot = self.n(s, 10, &ped)?[0] & 255 != 0;
        let local_on = self.n(s, 11, &[])?[0] & 255 != 0;
        if selected {
            out.flags |= SELECTED
        }
        if self.n(s, 12, &[])?[0] & 255 != 0 {
            out.flags |= DIALOGUE
        }
        if s.native(self.cinematic, &[])?[0] & 255 != 0 {
            out.flags |= CINEMATIC
        }
        out.listener = self.coords(s, ped)?;
        let mut vehicle_ours = false;
        let mut vehicle_powered = false;
        // Query only the current occupied vehicle. Retaining its handle on foot
        // kept its receiver audible after exit even when the tuner was idle.
        if seated {
            let v = self.n(s, 6, &[ped[0], ped[1], 0])?;
            let vehicle = [v[0], v[1]];
            if vehicle != [0; 2] && self.n(s, 7, &vehicle)?[0] & 255 != 0 {
                out.source = self.coords(s, vehicle)?;
                let _lock = s.lock()?;
                let entity = s.call(0x350170, &[vehicle.as_ptr() as u64])?;
                let receiver = if entity != 0 {
                    s.call(0x1be5130, &[entity])? as usize
                } else {
                    0
                };
                if receiver != 0 {
                    vehicle_ours = s.ptr(receiver + 0x1c0) == Some(self.station);
                    vehicle_powered = vehicle_ours
                        && selected
                        && !retuning
                        && s.u8(receiver + 0x3d7) == Some(1)
                        && s.call(0x51235f0, &[entity])? & 255 != 0;
                }
            }
        }
        self.vehicle
            .apply(&mut out, seated, vehicle_ours, vehicle_powered);
        #[repr(C, align(16))]
        struct Camera([f32; 16]);
        let mut camera = Camera([0.; 16]);
        {
            let _lock = s.lock()?;
            s.call(0x520bd90, &[camera.0.as_mut_ptr() as u64])?;
        }
        out.camera = Vec3 {
            x: camera.0[12],
            y: camera.0[13],
            z: camera.0[14],
        };
        out.camera_right = Vec3 {
            x: camera.0[0],
            y: camera.0[1],
            z: camera.0[2],
        };
        if s.call(0x12ac20, &[])? & 255 != 0 {
            out.flags |= WHEEL
        }
        crate::metadata::set_receiver(on_foot, local_on);
        let hints = crate::metadata::hints();
        {
            let input = PersonalInput {
                now_ms: out.timestamp_ns / 1_000_000,
                flags: u32::from(on_foot)
                    | u32::from(on_foot) << 1
                    | u32::from(index == 255) << 2
                    | u32::from(selected) << 3
                    | u32::from(retuning) << 4
                    | u32::from(paused) << 5
                    | u32::from(power) << 6
                    | u32::from(index < (STOCK_COUNT + 1) as u32 && !selected) << 7
                    | u32::from(on_foot && index == 255 && !local_on) << 8,
                shortcut,
                station: hints.station,
                prompt: hints.prompt,
                volume: hints.volume,
                style_off: hints.style_off,
                label_at: hints.label_at,
                prompt_at: hints.prompt_at,
            };
            unsafe { backend::sr_personal_step(self.personal as *mut _, &input, &mut out) };
        }
        // A powered static/table radio (CObject) tuned to our station overrides
        // the on-foot headphones result so the mixer renders real 3D panning and
        // distance falloff from the prop's world position instead of flat stereo.
        if !seated
            && self.station != 0
            && let Some((entity, source, metres)) =
                self.nearest_static_radio(s, out.listener, probe_due)
        {
            out.source = source;
            let previous = self.table;
            out.receiver_volume =
                self.table
                    .level(entity, metres, out.timestamp_ns / 1_000_000, hints);
            out.flags = (out.flags & !(INTERIOR | HEADPHONES | PORTABLE))
                | SELECTED
                | POWERED
                | TABLE_RADIO;
            if probe_due && self.table != previous {
                s.host.log(&format!(
                    "Spotify Radio: table room distance={metres:.1}m receiver={:.2} game={:.2} prompt={}",
                    out.receiver_volume, out.radio_volume, self.table.has_prompt()
                ));
            }
        }
        Some(out)
    }
    /// Builds a single-receiver observation with bounded guarded reads only (no
    /// game calls). The audio entity carries receiver and sound fields on one
    /// base; handles at +0x338/+0x340/+0x348 are decoded and generation-verified,
    /// and the station descriptor's first entry is read only when its count>0.
    fn observe_receiver(
        &self,
        s: &Services,
        receiver: usize,
        station: Option<usize>,
    ) -> TableObservation {
        let descriptor = station
            .and_then(|st| s.ptr(st.checked_add(0x360)?))
            .filter(|d| d.checked_add(0x48).is_some());
        let sound_338 = s.read_handle(receiver + 0x338);
        let scalar = |offset| {
            s.u32(receiver + offset)
                .map(f32::from_bits)
                .filter(|v| v.is_finite())
        };
        // Record only code RVAs for the setup and mix callbacks. Never call them.
        let vtable = s.ptr(receiver);
        let setup_rvas = [0x98, 0x138, 0xa8, 0xb0].map(|offset| {
            let rva = s
                .ptr(vtable?.checked_add(offset)?)?
                .checked_sub(s.host.base)?;
            ((0x1000..0x5f40966).contains(&rva) && rva < s.host.image_size as usize).then_some(rva)
        });
        let station_key = descriptor.and_then(|data| s.u32(data + 8));
        let desc_count = descriptor.and_then(|d| s.u32(d + 0x3c));
        // Raw reads of the fields the emitter-fill 0x1834010 touches. No semantic
        // label: receiver+0x410 is of unknown purpose and 0x1834010 has a null
        // fallback, so these are reported as raw values (readable null stays
        // Some(0), unreadable stays None). All addresses use checked_add.
        let field_3e8 = receiver.checked_add(0x3e8).and_then(|a| s.u64(a));
        let field_410 = receiver.checked_add(0x410).and_then(|a| s.u64(a));
        let follow = |p: Option<u64>, off: usize| {
            p.filter(|v| *v != 0)
                .and_then(|v| (v as usize).checked_add(off))
                .and_then(|a| s.u64(a))
        };
        let field_410_e0 = follow(field_410, 0xe0);
        let field_410_100 = follow(field_410, 0x100);
        // Resolve the live +0x338 sound object and record its vtable/method RVAs.
        let sound_object = s.resolve_sound_object(receiver + 0x338, sound_338);
        // Only read the first 12-byte entry when the count says one exists.
        let (first_ref, first_flags) = match (descriptor, desc_count) {
            (Some(d), Some(c)) if c > 0 => (s.u32(d + 0x40), s.u8(d + 0x48)),
            _ => (None, None),
        };
        TableObservation {
            power: s.u8(receiver + 0x3d7),
            station_key,
            is_custom: station == Some(self.station),
            sound_338,
            exterior_input: scalar(0x3cc),
            interior_input: scalar(0x3d0),
            exterior_db: s.exterior_db(receiver + 0x338, sound_338),
            setup_rvas,
            field_3e8,
            field_410,
            field_410_e0,
            field_410_100,
            sound_object,
            sound_340: s.read_handle(receiver + 0x340),
            sound_348: s.read_handle(receiver + 0x348),
            volume_39c: scalar(0x39c),
            profile_1c8: s.ptr(receiver + 0x1c8),
            desc_count,
            first_ref,
            first_flags,
        }
    }
    /// Finds the closest powered CObject radio within range that is tuned to our
    /// station and returns its world position. Walks the verified 1.0.2.1 CObject
    /// pool directly (config joaat("Object")=0x39958261 at RVA 0xABBE2E8): pool+0x0
    /// base, pool+0x8 u32 stride, pool+0xc u32 capacity, pool+0x28 u32[] flags, and
    /// a slot is live when flags[idx] & 0x1ffff == 0x1ffff (verified against the
    /// game's own pool iterator at 0x142bf9330 and resolver at 0x1400037c8). Every
    /// read is guarded with s.ptr/s.u32/s.u8 and bounded, so a freed or partly torn
    /// slot can never fault. Returns None when no such radio is nearby.
    fn nearest_static_radio(
        &mut self,
        s: &Services,
        listener: Vec3,
        probe_due: bool,
    ) -> Option<(usize, Vec3, f32)> {
        use std::sync::atomic::{AtomicU64, Ordering};
        const RANGE: f32 = 35.0;
        const OBJECT_POOL_RVA: usize = 0xabbe2e8;
        if !listener.x.is_finite() || !listener.y.is_finite() || !listener.z.is_finite() {
            return None;
        }
        static LAST_LOG_NS: AtomicU64 = AtomicU64::new(0);

        // Resolve the pool and read its header with guarded reads only.
        let pool = s.ptr(s.host.base + OBJECT_POOL_RVA)?;
        let pool_base = s.ptr(pool)?;
        let stride = s.u32(pool + 0x8)? as usize;
        let capacity = s.u32(pool + 0xc)? as usize;
        let flags_ptr = s.ptr(pool + 0x28)?;
        // Sanity: a sane entity stride and capacity. Reject absurd values rather
        // than walk a torn/uninitialised pool.
        if stride == 0 || stride > 0x4000 || capacity == 0 {
            return None;
        }
        let capacity = capacity.min(65536);

        // Collect live CObject slots (entity type byte +0x30 == 4) without any
        // game call: pure guarded memory reads.
        let mut objects: Vec<usize> = Vec::new();
        let mut live = 0u32;
        for idx in 0..capacity {
            // u32 flag per slot; a live slot has the low 17 bits all set.
            let Some(flag) = s.u32(flags_ptr + idx * 4) else {
                continue;
            };
            if flag & 0x1ffff != 0x1ffff {
                continue;
            }
            live += 1;
            let entity = pool_base + idx * stride;
            if s.u8(entity + 0x30) != Some(4) {
                continue;
            }
            objects.push(entity);
        }

        // World coordinates and receiver queries are real game calls, so hold the
        // radio lock once around all of them, matching the vehicle path.
        let mut in_range: Vec<(f32, usize, Vec3)> = Vec::new();
        let mut receivers = 0u32;
        let mut station_hits = 0u32;
        let mut last_power: Option<u8> = None;
        let mut found = None;
        {
            let _lock = s.lock()?;
            // Entity-pointer -> decompressed world position (x,y,z,w). The helper
            // reads entity+0x70 and decompresses it (0x144dc3790), so it must not
            // be read as raw floats; this gives the same coords as GET_ENTITY_COORDS.
            #[repr(C, align(16))]
            struct Vec4([f32; 4]);
            for &entity in &objects {
                let mut world = Vec4([0.0; 4]);
                s.call(0x3501b0, &[entity as u64, world.0.as_mut_ptr() as u64, 0])?;
                let pos = Vec3 {
                    x: world.0[0],
                    y: world.0[1],
                    z: world.0[2],
                };
                if !pos.x.is_finite() || !pos.y.is_finite() || !pos.z.is_finite() {
                    continue;
                }
                let dx = pos.x - listener.x;
                let dy = pos.y - listener.y;
                let dz = pos.z - listener.z;
                let distance_sq = dx * dx + dy * dy + dz * dz;
                if !distance_sq.is_finite() || distance_sq >= RANGE * RANGE {
                    continue;
                }
                in_range.push((distance_sq, entity, pos));
            }
            in_range.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Observation is attributed to a SINGLE receiver, never mixed: the
            // matched one (tuned to our station and powered) takes precedence; a
            // nearest-receiver fallback is only recorded when no match is found.
            let mut observed = None;
            for (distance_sq, entity, pos) in &in_range {
                let receiver = s.call(0x1be5130, &[*entity as u64])? as usize;
                if receiver == 0 || receiver.checked_add(0x3d7).is_none() {
                    continue;
                }
                receivers += 1;
                let station = s.ptr(receiver + 0x1c0);
                observed.get_or_insert((receiver, station));
                if station == Some(self.station) {
                    station_hits += 1;
                    let pwr = s.u8(receiver + 0x3d7);
                    last_power = pwr;
                    if pwr == Some(1) {
                        observed = Some((receiver, station));
                        found = Some((*entity, *pos, distance_sq.sqrt()));
                        break;
                    }
                }
            }
            if probe_due && let Some((receiver, station)) = observed {
                self.last_table = Some(self.observe_receiver(s, receiver, station));
            }
        }
        let now = crate::backend::now();
        let prev = LAST_LOG_NS.load(Ordering::Relaxed);
        if probe_due
            && now.saturating_sub(prev) > 10_000_000_000
            && LAST_LOG_NS
                .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            s.host.log(&format!(
                "Spotify Radio: static scan objs={} in_range={} receivers={} station_hits={} power={:?} matched={}",
                live,
                in_range.len(),
                receivers,
                station_hits,
                last_power,
                found.is_some()
            ));
        }
        found
    }
}
