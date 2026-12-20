// SPDX-License-Identifier: GPL-3.0-or-later
//! Passive observations for title 1.0.2.1, sampled on the log tick only.
//! A lane can be reassigned during a log interval. Never use these samples
//! to decide whether to modify PCM.
use crate::Services;

const OWNER_VT: usize = 0x65f4e20;
const OPUS_VT: usize = 0x65f4730;
const ACTIVE: usize = 0x9aeb630;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Candidate {
    pub index: Option<u16>,
    pub status: &'static str,
    pub owner_vt: Option<usize>,
    pub decoder_vt: Option<usize>,
    pub lane: Option<u8>,
    pub channels: Option<u16>,
    // Include addresses in equality so recycling a decoder at the same
    // index and lane does not silently pass the second read.
    owner: usize,
    pub(crate) decoder: usize,
}

impl Candidate {
    fn new(index: Option<u16>) -> Self {
        Self {
            index,
            status: "unreadable",
            owner_vt: None,
            decoder_vt: None,
            lane: None,
            channels: None,
            owner: 0,
            decoder: 0,
        }
    }

    fn reject(mut self, status: &'static str) -> Self {
        self.status = status;
        self.lane = None;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pool {
    array: usize,
    count: usize,
    stride: usize,
    bits: usize,
}

impl Services {
    // Vtables are in .rdata. Only their function entries are in .text.
    pub fn table_rva(&self, address: usize) -> Option<usize> {
        let rva = address.checked_sub(self.host.base)?;
        ((0x5f41000..0x67e1c0c).contains(&rva) && rva < self.host.image_size as usize)
            .then_some(rva)
    }

    fn owner_pool(&self) -> Option<Pool> {
        let base = self.host.base;
        let count = self.u32(base.checked_add(0x9af2a00)?)? as usize;
        let stride = self.u32(base.checked_add(0x9af2a04)?)? as usize;
        if !(1..=2048).contains(&count) || !(0x119..=0x10000).contains(&stride) {
            return None;
        }
        Some(Pool {
            array: self.ptr(base.checked_add(0x9af29f8)?)?,
            count,
            stride,
            bits: base.checked_add(ACTIVE)?,
        })
    }

    fn inspect_owner(&self, pool: Pool, idx: u16) -> Option<Candidate> {
        let mut c = Candidate::new(Some(idx));
        let i = usize::from(idx);
        if i >= pool.count {
            return Some(c.reject("out-of-range"));
        }
        // 0x4da9630 tests the bit before 0x4da9610 resolves the entry.
        if self.u32(pool.bits.checked_add(4 * (i >> 5))?)? & (1 << (i & 31)) == 0 {
            return Some(c.reject("inactive"));
        }
        let base = self.host.base;
        c.owner = pool.array.checked_add(i.checked_mul(pool.stride)?)?;
        c.owner_vt = self.table_rva(self.ptr(c.owner)?);
        if c.owner_vt != Some(OWNER_VT) {
            return Some(c.reject("other-owner"));
        }
        // 0x7fc70 reads the factory inputs and stores the result at +0x60.
        // Bit 28 is set on teardown (0x4da9660).
        let flags = self.u32(c.owner.checked_add(0x114)?)?;
        if flags & (1 << 28) != 0 {
            return Some(c.reject("teardown"));
        }
        if flags & (1 << 25) == 0 || (flags >> 17) & 15 != 11 {
            return Some(c.reject("other-format"));
        }
        c.decoder = self.u64(c.owner.checked_add(0x60)?)? as usize;
        if c.decoder == 0 {
            return Some(c.reject("no-decoder"));
        }
        let vt = self.ptr(c.decoder)?;
        c.decoder_vt = self.table_rva(vt);
        if c.decoder_vt != Some(OPUS_VT)
            || self.ptr(vt.checked_add(0x28)?)? != base.checked_add(0x4e641f0)?
            || self.ptr(vt.checked_add(0xa0)?)? != base.checked_add(0x4e64b10)?
        {
            return Some(c.reject("other-decoder"));
        }
        let channels = self.u16(c.owner.checked_add(0x78)?)?;
        if !(1..=2).contains(&channels)
            || self.u32(c.decoder.checked_add(8)?)? != 11
            || self.u32(c.decoder.checked_add(0xdc)?)? != 48_000
            || self.u32(c.decoder.checked_add(0xe0)?)? != u32::from(channels)
        {
            return Some(c.reject("format-mismatch"));
        }
        c.channels = Some(channels);
        // 0x4ee9990 uses 0x100 as the end of the lane free list.
        let lane = self.u32(c.decoder.checked_add(0x5b58)?)?;
        c.lane = u8::try_from(lane).ok();
        c.status = match lane {
            0..=255 => "opus",
            u32::MAX => "idle",
            _ => "invalid-lane",
        };
        Some(c)
    }

    // A type-12 wave's +0x12e points directly into this pool.
    pub(crate) fn music_player(&self, idx: u16, wave_ref: u32) -> Option<Candidate> {
        let pool = self.owner_pool()?;
        // Identify the player by its live vtable and matching wave reference.
        if usize::from(idx) >= pool.count || idx >= 0x500 {
            return None;
        }
        let c = self.inspect_owner(pool, idx)?;
        // 0x4fff7f2 sends wave+0x118 via 0xb14f6259. 0x7ab80 stores it
        // verbatim on the player, guarding against an already-reused PCM id.
        (c.channels == Some(2)
            && c.lane.is_some()
            && self.u32(c.owner.checked_add(0x68)?)? == wave_ref)
            .then_some(c)
    }

    // 0x1481c74 reads this field for a sound slot. The table emitter might
    // be a different class. Keep even a valid result labelled as a candidate.
    pub fn sound_candidate(&self, object: usize, stride: usize) -> Candidate {
        let index = || {
            if stride < 0x21e {
                return None;
            }
            self.u16(object.checked_add(0x21c)?)
        };
        let idx = index();
        let missing = Candidate::new(idx);
        let Some(i) = idx else { return missing };
        if i == u16::MAX {
            return missing.reject("empty");
        }
        let Some(pool) = self.owner_pool() else {
            return missing.reject("pool-unavailable");
        };
        let Some(first) = self.inspect_owner(pool, i) else {
            return missing;
        };
        if self.inspect_owner(pool, i) != Some(first)
            || self.owner_pool() != Some(pool)
            || index() != idx
        {
            return missing.reject("changed");
        }
        first
    }

    // Independent control sample. Restrict log output to active stereo
    // decoders and never use this to infer which station owns a lane.
    pub fn stereo_owners(&self) -> Option<Vec<(u16, u8)>> {
        let pool = self.owner_pool()?;
        let mut result = Vec::new();
        for word in 0..pool.count.div_ceil(32) {
            let mut active = self.u32(pool.bits.checked_add(4 * word)?)?;
            while active != 0 {
                let idx = (word * 32 + active.trailing_zeros() as usize) as u16;
                active &= active - 1;
                if let Some(c) = self.inspect_owner(pool, idx)
                    && c.channels == Some(2)
                    && let Some(lane) = c.lane
                    && self.inspect_owner(pool, idx) == Some(c)
                {
                    result.push((idx, lane));
                }
            }
        }
        (self.owner_pool() == Some(pool)).then_some(result)
    }
}
