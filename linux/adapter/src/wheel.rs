// SPDX-License-Identifier: GPL-3.0-or-later
// The title owns layout and text. The host paints artwork into the empty radio
// sprite's measured rectangle, clipped to the title's scrolling viewport.
use crate::{
    LIFETIME, SERVICES, Services,
    backend::{Info, PAUSED, VALID, WHEEL, radio_on, spotify_radio_artwork},
    title::HOOK_GATE,
};
use pengvin_mod::hud::Overlay;
use std::{
    cell::RefCell,
    ffi::c_void,
    sync::{Arc, Mutex, atomic::Ordering},
};
const SCREEN: u32 = 0x2c790e9c;
const TEXT: usize = 0x61a2c90;
const IMAGE: usize = 0x619dba0;
const LIST: usize = 0x631b060;
const NAMES: [u32; 3] = [0xf73ec61a, 0x9809dd82, 0x9cd9cb41];
const LOGO: &[u8] = include_bytes!("../../package/spotify.png");
const LOGO_KEY: u64 = 0x53504f544c4f474f;
const COVER_KEY: u64 = 0x53504f54434f5645;
#[derive(Clone, Copy, Default)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
impl Rect {
    fn read(s: &Services, widget: usize) -> Option<Self> {
        let mut bytes = [0; 16];
        s.bytes(widget + 0x118, &mut bytes)?;
        let f: [f32; 4] = std::array::from_fn(|i| {
            f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        });
        f.iter()
            .all(|v| v.is_finite() && v.abs() < 100000.)
            .then_some(Self {
                x: f[2],
                y: f[3],
                w: f[0],
                h: f[1],
            })
    }
    fn normalized(self, root: Self) -> Option<Self> {
        (root.w > 0. && root.h > 0. && self.w > 0. && self.h > 0.).then_some(Self {
            x: self.x / root.w,
            y: self.y / root.h,
            w: self.w / root.w,
            h: self.h / root.h,
        })
    }
}
struct Registry {
    context: usize,
    slots: usize,
    count: usize,
    fields: [Option<usize>; 3],
    list: usize,
    images: Vec<usize>,
    motion: Mutex<Motion>,
}
thread_local! { static REGISTRY:RefCell<Option<Arc<Registry>>>=const {RefCell::new(None)}; }
fn widget(s: &Services, r: &Registry, index: usize, class: usize, name: u32) -> Option<usize> {
    if index >= r.count {
        return None;
    }
    let w = s.ptr(r.slots + index * 8)?;
    (s.ptr(w)? == s.host.base + class
        && s.u32(w + 0x80)? == SCREEN
        && s.u32(w + 0x130)? == index as u32
        && s.u32(w + 0x134)? == name)
        .then_some(w)
}
pub fn fields(
    s: &Services,
    context: usize,
    slots: usize,
    count: usize,
) -> Option<[Option<usize>; 3]> {
    // Ignore other screens before scanning. The active radio registry grows as
    // the vehicle carousel is created (over 2,200 entries on this title build).
    if s.u32(s.ptr(slots)? + 0x80)? != SCREEN {
        return None;
    }
    REGISTRY.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(r) = cache.as_ref()
            && (r.context, r.slots, r.count) == (context, slots, count)
            && NAMES.iter().enumerate().all(|(i, n)| {
                r.fields[i].is_some_and(|index| widget(s, r, index, TEXT, *n).is_some())
            })
        {
            return Some(r.fields);
        }
        let mut r = Registry {
            context,
            slots,
            count,
            fields: [None; 3],
            list: 0,
            images: Vec::new(),
            motion: Mutex::default(),
        };
        for i in 0..count {
            let Some(w) = s.ptr(slots + i * 8) else {
                continue;
            };
            if s.u32(w + 0x80) != Some(SCREEN) || s.u32(w + 0x130) != Some(i as u32) {
                continue;
            }
            let class = s.ptr(w)?;
            let name = s.u32(w + 0x134)?;
            if class == s.host.base + TEXT {
                if let Some(f) = NAMES.iter().position(|n| *n == name)
                    && r.fields[f].replace(i).is_some()
                {
                    return None;
                }
            } else if class == s.host.base + LIST && name == 0x01d5b133 {
                r.list = i;
            } else if class == s.host.base + IMAGE && name == 0xfdfa48e7 {
                r.images.push(i);
            }
        }
        r.fields[0]?;
        let fields = r.fields;
        *cache = Some(Arc::new(r));
        Some(fields)
    })
}
#[derive(Clone, Copy, Default)]
struct Tile {
    rect: Rect,
    clip: Rect,
    pitch: f32,
    selected: bool,
    visible: bool,
}
fn visible(s: &Services, mut w: usize, root: usize) -> bool {
    // The native UI forwards +0x155 to its render object's visibility setter
    // (0x591980 / 0x5915b0). Layout and app activation alone do not imply
    // visibility: the radio carousel remains allocated behind the weapon menu.
    for _ in 0..64 {
        if s.u8(w + 0x155) != Some(1) {
            return false;
        }
        if w == root {
            return true;
        }
        let Some(parent) = s.ptr(w + 0x70) else {
            return false;
        };
        w = parent;
    }
    false
}
fn tile(s: &Services, r: &Registry) -> Option<Tile> {
    let list = widget(s, r, r.list, LIST, 0x01d5b133)?;
    // The live unlocked stations plus two wraparound cells.
    if s.u32(list + 0x1c4)? != crate::title::unlocked_count(s)? + 2 {
        return None;
    }
    let viewport = s.ptr(list + 0x70)?;
    if s.ptr(viewport)? != s.host.base + 0x6311690 {
        return None;
    }
    let clip = Rect::read(s, viewport)?;
    let scroll = Rect::read(s, list)?;
    let root = Rect::read(s, r.context + 0x18)?;
    let mut empty = None;
    for index in &r.images {
        let w = widget(s, r, *index, IMAGE, 0xfdfa48e7)?;
        // This private station is the only broadcast icon with no texture
        // binding. An absent/ambiguous binding fails closed.
        if s.u64(w + 0x178)? != 0 {
            continue;
        }
        let content = s.ptr(w + 0x70)?;
        let cell = s.ptr(content + 0x70)?;
        if s.ptr(cell + 0x70) != Some(list) {
            continue;
        }
        // A wraparound copy outside the viewport is not a second visible
        // station. Never choose between two empty cells inside the viewport.
        let mut rect = Rect::read(s, content)?;
        rect.x += scroll.x - clip.x;
        rect.y += scroll.y - clip.y;
        if rect.x >= clip.x + clip.w || rect.x + rect.w <= clip.x {
            continue;
        }
        if empty.replace((w, rect)).is_some() {
            return None;
        }
    }
    let (image, rect) = empty?;
    let selected = (rect.x + rect.w * 0.5 - (clip.x + clip.w * 0.5)).abs() < 2.;
    Some(Tile {
        rect: rect.normalized(root)?,
        clip: clip.normalized(root)?,
        pitch: (clip.w - clip.h) / (4. * root.w),
        selected,
        visible: visible(s, image, r.context + 0x18),
    })
}
pub fn selected(s: &Services, context: usize) -> Option<bool> {
    REGISTRY.with(|r| {
        let r = r.borrow();
        let r = r.as_ref()?;
        (r.context == context).then_some(())?;
        Some(tile(s, r)?.selected)
    })
}
// The game may leave the menu idle for seconds. Share only the registry
// identity and indices, and resolve the current visible rect at draw time.
static MENU: Mutex<Option<Arc<Registry>>> = Mutex::new(None);
// A five-cell viewport has four steps between its outer cell centers.
// Track the unique empty cell, not a station index that wraps at the ends.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Direction {
    #[default]
    Still,
    Enter,
    Leave,
}
#[derive(Default)]
struct Motion {
    offset: Option<f32>,
    direction: Direction,
}
impl Motion {
    fn observe(&mut self, t: Option<Tile>) -> Direction {
        let Some(t) = t else {
            *self = Self::default();
            return Direction::Still;
        };
        let pitch = t.pitch;
        if pitch <= 0. {
            *self = Self::default();
            return Direction::Still;
        }
        let offset = ((t.rect.x + t.rect.w * 0.5) - (t.clip.x + t.clip.w * 0.5)) / pitch;
        let distance = offset.abs();
        let old = self.offset.replace(offset);
        self.direction = match old {
            _ if t.selected || distance >= 0.995 => Direction::Still,
            // Rapid scrolling may cross the center without sampling selection.
            Some(d) if d * offset < 0. => Direction::Leave,
            Some(d) if distance < d.abs() - 0.0001 => Direction::Enter,
            Some(d) if distance > d.abs() + 0.0001 => Direction::Leave,
            _ => self.direction,
        };
        self.direction
    }
}

fn movement(s: &Services, r: &Registry) -> Direction {
    let t = live_tile(s, r);
    r.motion
        .lock()
        .map(|mut m| m.observe(t))
        .unwrap_or_default()
}

pub fn transition(s: &Services, context: usize) -> Direction {
    REGISTRY.with(|cache| {
        let r = cache.borrow();
        r.as_ref()
            .filter(|r| r.context == context)
            .map(|r| movement(s, r))
            .unwrap_or_default()
    })
}

// A station change can clear the title before the first scroll step.
pub fn title_position(s: &Services, context: usize) -> Option<(bool, bool)> {
    REGISTRY.with(|cache| {
        let cached = cache.borrow();
        let r = cached.as_ref().filter(|r| r.context == context)?;
        let t = live_tile(s, r)?;
        let dx = t.rect.x + t.rect.w * 0.5 - (t.clip.x + t.clip.w * 0.5);
        Some((
            t.selected,
            t.pitch > 0. && (dx.abs() / t.pitch - 1.).abs() < 0.005,
        ))
    })
}

// Observed empty name is 10x30, normal Spotify is 187x88 in UI units.
pub fn collapsed_title(s: &Services, w: usize) -> bool {
    Rect::read(s, w).is_some_and(|b| (1.0..=14.).contains(&b.w) && (24.0..=36.).contains(&b.h))
}

// Only the two neighboring full-size name boxes seen in the carousel
// trace (310 and 330 UI units) need an extra measure on rapid entry.
pub fn neighbor_width(s: &Services, w: usize) -> bool {
    Rect::read(s, w).is_some_and(|b| {
        (b.h - 88.).abs() <= 1. && ((b.w - 310.).abs() <= 1. || (b.w - 330.).abs() <= 1.)
    })
}

// Cached format/copy calls can run on a different thread from layout.
pub fn current_song(s: &Services, w: usize) -> bool {
    let Some(r) = MENU.lock().ok().and_then(|m| m.clone()) else {
        return false;
    };
    s.ptr(r.context + 0x12e8) == Some(r.slots)
        && s.u32(r.context + 0x12e4) == Some(r.count as u32)
        && r.fields[1].and_then(|i| widget(s, &r, i, TEXT, NAMES[1])) == Some(w)
}

pub fn centered_row(s: &Services, w: usize) -> Option<usize> {
    let r = MENU.lock().ok()?.clone()?;
    let row =
        (1..=2).find(|&i| r.fields[i].and_then(|j| widget(s, &r, j, TEXT, NAMES[i])) == Some(w))?;
    live_tile(s, &r)?.selected.then_some(row - 1)
}

pub fn adjacent_row(s: &Services, w: usize, label: usize) -> Option<usize> {
    let r = MENU.lock().ok()?.clone()?;
    if widget(s, &r, r.fields[0]?, TEXT, NAMES[0])? != label {
        return None;
    }
    let t = live_tile(s, &r)?;
    let dx = t.rect.x + t.rect.w * 0.5 - (t.clip.x + t.clip.w * 0.5);
    if t.pitch <= 0. || (dx.abs() / t.pitch - 1.).abs() >= 0.005 {
        return None;
    }
    (1..=2)
        .find(|&i| r.fields[i].and_then(|j| widget(s, &r, j, TEXT, NAMES[i])) == Some(w))
        .map(|i| i - 1)
}

pub fn moving_field(s: &Services, w: usize) -> Option<(usize, Direction, bool)> {
    let r = MENU.lock().ok()?.clone()?;
    let field = r.fields.iter().enumerate().position(|(i, index)| {
        index.is_some_and(|j| widget(s, &r, j, TEXT, NAMES[i]) == Some(w))
    })?;
    let direction = movement(s, &r);
    (direction != Direction::Still).then(|| (field, direction, off_style(s, &r)))
}

pub fn update(context: usize) {
    REGISTRY.with(|cache| {
        let mut local = cache.borrow_mut();
        let Some(r) = local.as_mut().filter(|r| r.context == context) else {
            return;
        };
        if let Ok(mut menu) = MENU.lock() {
            // Layout workers alternate between frames. Reuse the same motion
            // history only when both scans identify the same carousel.
            if let Some(shared) = menu.as_ref()
                && shared.context == r.context
                && shared.slots == r.slots
                && shared.count == r.count
                && shared.fields == r.fields
                && shared.list == r.list
                && shared.images == r.images
            {
                if !Arc::ptr_eq(shared, r) {
                    *r = Arc::clone(shared);
                }
            } else {
                *menu = Some(Arc::clone(r));
            }
        }
    });
}

fn live_tile(s: &Services, r: &Registry) -> Option<Tile> {
    if s.ptr(r.context.checked_add(0x12e8)?)? != r.slots
        || s.u32(r.context.checked_add(0x12e4)?)? as usize != r.count
    {
        return None;
    }
    let t = tile(s, r)?;
    t.visible.then_some(t)
}

pub fn preview(s: &Services, context: usize) -> bool {
    REGISTRY.with(|cache| {
        let cache = cache.borrow();
        let Some(r) = cache.as_ref().filter(|r| r.context == context) else {
            return false;
        };
        live_tile(s, r).is_some_and(|t| t.selected) && !off_style(s, r)
    })
}

fn off_style(s: &Services, r: &Registry) -> bool {
    let style = r.fields[1]
        .and_then(|i| widget(s, r, i, TEXT, NAMES[1]))
        .and_then(|w| s.u32(w + 0x12c));
    matches!(style, None | Some(0x44fe7615))
}

struct Art {
    revision: u64,
    bytes: Vec<u8>,
    uploaded: Option<u64>,
    cover: bool,
    logo: bool,
    flags: u32,
}
impl Art {
    fn image_key(&self, off: bool) -> u64 {
        if !off && self.cover {
            COVER_KEY
        } else {
            LOGO_KEY
        }
    }
}
static ART: Mutex<Art> = Mutex::new(Art {
    revision: 0,
    bytes: Vec::new(),
    uploaded: None,
    cover: false,
    logo: false,
    flags: 0,
});
pub fn publish(runtime: *mut c_void, info: Option<&Info>, flags: u32) {
    // Only the tick thread publishes revisions. Do not hold the renderer's
    // lock across a backend call or allocation.
    let revision = {
        let Ok(mut art) = ART.try_lock() else { return };
        art.flags = flags;
        if !radio_on(flags) && flags & (WHEEL | VALID) != WHEEL | VALID {
            return;
        }
        let Some(info) = info else { return };
        if art.revision == info.artwork_revision {
            return;
        }
        info.artwork_revision
    };
    let n = unsafe { spotify_radio_artwork(runtime, revision, std::ptr::null_mut(), 0) };
    let mut bytes = Vec::new();
    if (1..=4 * 1024 * 1024).contains(&n) {
        bytes.resize(n, 0);
        if unsafe { spotify_radio_artwork(runtime, revision, bytes.as_mut_ptr(), n) } != n {
            return;
        }
    }
    if let Ok(mut art) = ART.try_lock() {
        std::mem::swap(&mut art.bytes, &mut bytes);
        art.revision = revision;
    }
}
pub extern "C" fn draw(o: &Overlay) {
    let _ = std::panic::catch_unwind(|| {
        let Ok(_life) = LIFETIME.try_read() else {
            return;
        };
        if HOOK_GATE.load(Ordering::Acquire) == 0 {
            return;
        }
        let Some(s) = SERVICES.get() else { return };
        let Some(registry) = MENU.lock().ok().and_then(|r| r.clone()) else {
            return;
        };
        let Ok(mut art) = ART.lock() else { return };
        if art.flags & (VALID | WHEEL | PAUSED) != VALID | WHEEL {
            return;
        }
        let Some(tile) = live_tile(s, &registry) else {
            return;
        };
        let off = off_style(s, &registry);
        let mut w = 0;
        let mut h = 0;
        unsafe {
            if !art.logo {
                art.logo = (o.image_load_memory)(
                    o.ctx,
                    LOGO_KEY,
                    LOGO.as_ptr(),
                    LOGO.len(),
                    &mut w,
                    &mut h,
                ) != 0;
            }
            if art.uploaded != Some(art.revision) {
                (o.image_release_memory)(o.ctx, COVER_KEY);
                art.cover = !art.bytes.is_empty()
                    && (o.image_load_memory)(
                        o.ctx,
                        COVER_KEY,
                        art.bytes.as_ptr(),
                        art.bytes.len(),
                        &mut w,
                        &mut h,
                    ) != 0;
                art.uploaded = Some(art.revision);
            }
            let r = tile.rect;
            let c = tile.clip;
            (o.push_clip)(
                o.ctx,
                c.x * o.width,
                c.y * o.height,
                c.w * o.width,
                c.h * o.height,
            );
            (o.image_draw_memory)(
                o.ctx,
                art.image_key(off),
                r.x * o.width,
                r.y * o.height,
                r.w * o.width,
                r.h * o.height,
                1.,
                1.,
                1.,
                1.,
                0,
            );
            (o.pop_clip)(o.ctx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{put, registry_services};
    #[test]
    fn radio_off_uses_logo_even_with_cached_album_art() {
        use crate::backend::{POWERED, SELECTED, VALID};
        let on = VALID | SELECTED | POWERED | WHEEL;
        let mut art = Art {
            revision: 42,
            bytes: vec![1],
            uploaded: Some(42),
            cover: true,
            logo: true,
            flags: on,
        };
        assert_eq!(art.image_key(false), COVER_KEY);
        for flags in [on & !POWERED, on & !SELECTED, VALID | WHEEL] {
            art.flags = flags;
            assert_eq!(art.image_key(true), LOGO_KEY);
            assert_eq!(art.image_key(false), COVER_KEY);
        }
        art.cover = false;
        assert_eq!(art.image_key(false), LOGO_KEY);
    }
    fn word(at: usize, v: usize) {
        put(at, &(v as u64).to_le_bytes());
    }
    fn number(at: usize, v: u32) {
        put(at, &v.to_le_bytes());
    }
    fn rect(at: usize, x: f32, y: f32, w: f32, h: f32) {
        put(
            at + 0x118,
            &[w, h, x, y]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        );
    }
    #[test]
    fn large_radio_registry_tracks_scrolling_and_refuses_ambiguous_or_recycled_tiles() {
        let _lock = crate::tests::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let s = registry_services();
        let context = 0x900000000;
        let slots = context + 0x10000;
        let count = 2223;
        put(slots, &vec![0; count * 8]);
        word(context + 0x12e8, slots);
        number(context + 0x12e4, count as u32);
        let make = |index: usize, class: usize, name: u32| {
            let w = context + 0x20000 + index * 0x400;
            put(w, &[0; 0x220]);
            word(slots + index * 8, w);
            word(w, s.host.base + class);
            number(w + 0x80, SCREEN);
            number(w + 0x130, index as u32);
            number(w + 0x134, name);
            w
        };
        make(0, 0x619f590, 0xd07eca29);
        for (i, n) in NAMES.iter().enumerate() {
            make(2100 + i, TEXT, *n);
        }
        let list = make(2200, LIST, 0x01d5b133);
        let viewport = make(2201, 0x6311690, 0x36f95c45);
        let cell = make(2202, 0x6310470, 1);
        let content = make(2203, 0x6310470, 0x9b7884f6);
        let image = make(2204, IMAGE, 0xfdfa48e7);
        word(image + 0x70, content);
        word(content + 0x70, cell);
        word(cell + 0x70, list);
        word(list + 0x70, viewport);
        word(viewport + 0x70, context + 0x18);
        let ancestors = [image, content, cell, list, viewport, context + 0x18];
        for w in ancestors {
            put(w + 0x155, &[1]);
        }
        let manager = context + 0x400000;
        word(s.host.base + 0xab5cdf8, manager);
        number(manager + 0x840, 142);
        number(manager + 0x964, 23);
        number(list + 0x1c4, 25);
        rect(context + 0x18, 0., 0., 3840., 2160.);
        rect(viewport, 1308., 64., 1224., 232.);
        rect(list, 1060., 64., 6184., 232.);
        rect(content, 2060., 72., 216., 216.);
        assert_eq!(
            fields(&s, context, slots, count),
            Some([Some(2100), Some(2101), Some(2102)])
        );
        assert_eq!(selected(&s, context), Some(true));
        number(manager + 0x964, 26);
        assert_eq!(selected(&s, context), None);
        number(list + 0x1c4, 28);
        assert_eq!(selected(&s, context), Some(true));
        number(manager + 0x964, 23);
        number(list + 0x1c4, 25);
        REGISTRY.with(|r| {
            let r = r.borrow();
            let t = tile(&s, r.as_ref().unwrap()).unwrap();
            assert!((t.rect.x * 1280. - 604.).abs() < 0.01);
            assert!((t.rect.y * 720. - 24.).abs() < 0.01);
            assert!(t.visible);
            // Tab can hide a carousel ancestor while retaining its geometry,
            // station selection and active radio app. Never paint through it.
            for w in ancestors {
                put(w + 0x155, &[0]);
                let hidden = tile(&s, r.as_ref().unwrap()).unwrap();
                assert!(hidden.selected);
                assert!(!hidden.visible, "hidden ancestor {w:x}");
                put(w + 0x155, &[1]);
            }
            assert!(tile(&s, r.as_ref().unwrap()).unwrap().visible);
            // Unreadable parents and malformed cycles fail closed.
            word(viewport + 0x70, context + 0x800000);
            assert!(!tile(&s, r.as_ref().unwrap()).unwrap().visible);
            word(viewport + 0x70, list);
            assert!(!tile(&s, r.as_ref().unwrap()).unwrap().visible);
            word(viewport + 0x70, context + 0x18);
        });
        // The same layout snapshot remains valid when idle or scrolling.
        // Simulate another worker's first scan using a fresh local cache.
        update(context);
        let snapshot = REGISTRY.with(|r| r.borrow().clone().unwrap());
        rect(list, 1060. + 248., 64., 6184., 232.);
        assert_eq!(movement(&s, &snapshot), Direction::Still);
        REGISTRY.with(|r| r.replace(None));
        fields(&s, context, slots, count).unwrap();
        update(context);
        assert!(REGISTRY.with(|r| Arc::ptr_eq(r.borrow().as_ref().unwrap(), &snapshot)));
        rect(list, 1060. + 201., 64., 6184., 232.);
        assert_eq!(transition(&s, context), Direction::Enter);
        rect(list, 1060. + 221., 64., 6184., 232.);
        assert_eq!(movement(&s, &snapshot), Direction::Leave);
        let check_motion = |x: f32, expected| {
            rect(list, x, 64., 6184., 232.);
            assert_eq!(movement(&s, &snapshot), expected);
            assert_eq!(movement(&s, &snapshot), expected);
        };
        use Direction::*;
        for sign in [-1., 1.] {
            for (offset, direction) in [
                (496., Still),
                (370., Still),
                (248., Still),
                (240., Enter),
                (112., Enter),
                (0., Still),
                (8., Leave),
                (160., Leave),
                (140., Enter),
                (178., Leave),
                (248., Still),
            ] {
                check_motion(1060. + offset * sign, direction);
            }
        }
        check_motion(1060. + 370., Still);
        check_motion(1060. + 120., Enter);
        check_motion(1060. - 60., Leave);
        check_motion(1060. - 30., Enter);
        for (x, expected) in [(564., 1316. / 3.), (812., 1564. / 3.), (1060., 604.)] {
            rect(list, x, 64., 6184., 232.);
            let t = live_tile(&s, &snapshot).unwrap();
            assert!((t.rect.x * 1280. - expected).abs() < 0.01);
            assert_eq!(t.selected, x == 1060.);
        }
        assert!(preview(&s, context));
        number(s.ptr(slots + 2101 * 8).unwrap() + 0x12c, 0x44fe7615);
        assert!(!preview(&s, context));
        word(context + 0x12e8, slots + 8);
        assert!(live_tile(&s, &snapshot).is_none());
        word(context + 0x12e8, slots);
        rect(list, 812., 64., 6184., 232.);
        assert_eq!(selected(&s, context), Some(false));
        word(image + 0x178, 42);
        assert_eq!(selected(&s, context), None); // stock artwork
        word(image + 0x178, 0);
        let duplicate = make(2205, IMAGE, 0xfdfa48e7);
        word(duplicate + 0x70, content);
        REGISTRY.with(|r| *r.borrow_mut() = None);
        assert!(fields(&s, context, slots, count).is_some());
        assert_eq!(selected(&s, context), None);
        // An offscreen wraparound sprite must not blank the visible one.
        let wrap = context + 0x800000;
        word(duplicate + 0x70, wrap);
        word(wrap + 0x70, cell);
        rect(wrap, 5200., 72., 216., 216.);
        let current = REGISTRY.with(|r| r.borrow().clone().unwrap());
        assert!(live_tile(&s, &current).is_some());
        word(duplicate + 0x178, 42);
        number(image + 0x130, 77);
        assert_eq!(selected(&s, context), None);
        number(image + 0x130, 2204);
        make(2206, TEXT, NAMES[0]);
        REGISTRY.with(|r| *r.borrow_mut() = None);
        assert_eq!(fields(&s, context, slots, count), None);
    }
}
