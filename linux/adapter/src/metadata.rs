// SPDX-License-Identifier: GPL-3.0-or-later
// Layout-refresh contracts from MetadataPreview.h / MetadataUiPass.h.
use crate::{
    LIFETIME, SERVICES, Services,
    backend::{Info, now, radio_on},
    station_label::DISPLAY_NAME,
    title::HOOK_GATE,
    wheel::Direction,
};
use pengvin_mod::{Install, Regs, hooks::RegsEx};
use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};
// Only the identified radio widgets need a live carousel check. Validate
// registry membership again before substituting anything on the draw thread.
type TrackLines = Arc<[Vec<u8>; 2]>;
// Prepared by the publisher. Reading during a transition never waits on the
// UI state or allocates strings, even if the current receiver is changing.
static PRELOADED: Mutex<Option<TrackLines>> = Mutex::new(None);
static LOCAL_ON: AtomicBool = AtomicBool::new(false);
static PLAYING_RADIO: AtomicBool = AtomicBool::new(false);
static POWER_PROMPT: AtomicUsize = AtomicUsize::new(0);
static OPEN_ID: AtomicUsize = AtomicUsize::new(0);
static WHEEL_OPEN: AtomicBool = AtomicBool::new(false);
static RADIO_WIDGETS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
const RESOLVE: usize = 0xb853b0;
const RESOLVE_SIGNATURE: &[u8] = &[
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0xb9, 0x90, 1, 0, 0,
];
const MEDIA: u32 = 0xf73ec61a;
const SONG: u32 = 0x9809dd82;
const ARTIST: u32 = 0x9cd9cb41;
const TEXT: u32 = 0xb5a7cd47;
const RAW: u32 = 0x6844ca32;
#[derive(Default, Clone, Copy)]
pub struct Hints {
    pub station: u32,
    pub prompt: u32,
    pub volume: u32,
    pub volume_at: u64,
    pub style_off: u32,
    pub label_at: u64,
    pub prompt_at: u64,
}
#[derive(Default)]
struct Ui {
    on_foot: bool,
    powered: bool,
    info: Info,
    lines: [Option<Arc<[Vec<u8>; 2]>>; 3],
    menu: bool,
    hints: Hints,
}
static UI: Mutex<Ui> = Mutex::new(Ui {
    on_foot: false,
    powered: false,
    lines: [None, None, None],
    menu: false,
    info: Info {
        size: 0,
        abi: 0,
        title: [0; 512],
        artist: [0; 512],
        status: [0; 256],
        captured: 0,
        rendered: 0,
        underruns: 0,
        overruns: 0,
        routed: 0,
        playing: 0,
        artwork_revision: 0,
    },
    hints: Hints {
        station: 0,
        prompt: 0,
        volume: 0,
        volume_at: 0,
        style_off: 0,
        label_at: 0,
        prompt_at: 0,
    },
});
// These transitions span multiple layout workers. Store identity only,
// and never hold a lock across a guest call.
type LabelId = (usize, usize, usize);
static PREFILLED: Mutex<Option<(LabelId, u64)>> = Mutex::new(None);
static HANDOFF: Mutex<Option<LabelId>> = Mutex::new(None);
static ADJACENT: Mutex<Option<LabelId>> = Mutex::new(None);
fn swap_marker<T>(slot: &Mutex<Option<T>>, next: Option<T>) -> Option<T> {
    std::mem::replace(&mut *slot.lock().unwrap_or_else(|e| e.into_inner()), next)
}
thread_local! {
    static DISPLAY_OFF: Cell<Option<(usize,usize,usize,bool,usize)>> = const { Cell::new(None) };
    static SHARED_OFF: Cell<Option<(usize,usize,usize,bool)>> = const { Cell::new(None) };
    static SLIDE_OFF: Cell<Option<bool>> = const { Cell::new(None) };
    static ENTERING: Cell<Option<(usize, usize, [Option<usize>;3])>> = const { Cell::new(None) };
    static COPY_SOURCE: Cell<*const u8> = const { Cell::new(std::ptr::null()) };
    static ROWS: Cell<Option<Rows>> = const { Cell::new(None) };
    static REQUESTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    // Each caller consumes the returned C string synchronously. Keep the two
    // rows separate from each other and from the setter's temporary storage.
    static RESOLVED: RefCell<[[u8;192];2]> = const { RefCell::new([[0;192];2]) };
    static SETTING: Cell<bool> = const { Cell::new(false) };
    static PREVIEW_OWNED: Cell<bool> = const { Cell::new(false) };
    static LAST_SONG: Cell<usize> = const { Cell::new(0) };
    static LAST_ARTIST: Cell<usize> = const { Cell::new(0) };
    static PENDING: RefCell<Vec<Option<(usize, u32)>>> = const { RefCell::new(Vec::new()) };
    static OVERRIDE_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}
struct WrittenText {
    context: usize,
    slots: usize,
    index: usize,
    widget: usize,
    original: Vec<u8>,
    value: Vec<u8>,
}
thread_local! {
    static WRITTEN: RefCell<[Option<WrittenText>; 3]> = const { RefCell::new([None, None, None]) };
}
unsafe extern "C" {
    fn sr_portable_prompt(text: *const u8) -> u32;
}
pub fn set_receiver(on_foot: bool, local_on: bool) {
    LOCAL_ON.store(local_on, Relaxed);
    let mut ui = UI.lock().unwrap_or_else(|e| e.into_inner());
    ui.on_foot = on_foot;
    if !on_foot {
        ui.hints = Hints::default();
    }
}
pub fn hints() -> Hints {
    UI.lock().unwrap_or_else(|e| e.into_inner()).hints
}
pub fn publish(info: Option<Info>, flags: u32) {
    let mut ui = UI.lock().unwrap_or_else(|e| e.into_inner());
    let powered = radio_on(flags);
    use crate::backend::{PAUSED, VALID, WHEEL};
    let was_open = ui.menu;
    ui.menu = flags & (VALID | WHEEL | PAUSED) == VALID | WHEEL;
    let changed = info
        .as_ref()
        .is_some_and(|i| i.title != ui.info.title || i.artist != ui.info.artist);
    if changed || ui.powered != powered {
        ui.lines = [None, None, None];
        ui.powered = powered;
        if let Some(info) = info {
            ui.info = info;
        }
    }
    if ui.menu && !was_open {
        OPEN_ID.fetch_add(1, Relaxed);
    }
    if ui.menu && (!was_open || changed) {
        let snapshot = Arc::new([
            song_text(&ui.info, true, true),
            artist_text(&ui.info, true, true),
        ]);
        *PRELOADED.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
    }
    PLAYING_RADIO.store(powered, Relaxed);
    if !ui.menu {
        POWER_PROMPT.store(0, Relaxed);
    }
    WHEEL_OPEN.store(ui.menu, Relaxed);
}

// Hold an immutable snapshot across game calls, never the UI mutex.
fn lines(native: bool) -> Option<Arc<[Vec<u8>; 2]>> {
    cached_lines(native, false)
}

// Preview only at the native getter. Never write preview metadata into the
// shared widgets, modify receiver state, or treat an open menu as power-on.
fn cached_lines(native: bool, preview: bool) -> Option<Arc<[Vec<u8>; 2]>> {
    let mut ui = UI.try_lock().ok()?;
    let preview = preview && ui.menu && !ui.powered;
    let index = if preview { 2 } else { native as usize };
    let powered = ui.powered || preview;
    if ui.lines[index].is_none() {
        ui.lines[index] = Some(Arc::new([
            song_text(&ui.info, powered, native),
            artist_text(&ui.info, powered, native),
        ]));
    }
    ui.lines[index].clone()
}

#[derive(Clone, Copy)]
struct Rows {
    context: usize,
    slots: usize,
    label: usize,
    fields: [Option<(usize, usize)>; 2],
}

// OFF is the native song field. A menu being open or cached metadata
// being available does not imply a powered receiver.
fn off_value(s: &Services, ptr: usize) -> bool {
    let mut bytes = [0; 4];
    ptr != 0 && s.bytes(ptr, &mut bytes).is_some() && bytes.eq_ignore_ascii_case(b"OFF\0")
}

fn menu_off(s: &Services) -> bool {
    if !WHEEL_OPEN.load(Relaxed) {
        return false;
    }
    let song = RADIO_WIDGETS[1].load(Relaxed);
    if song == 0
        || name(s, song) != Some(SONG)
        || matches!(s.u32(song + 0x12c), None | Some(0x44fe7615))
        || s.ptr(song + 0x190).is_some_and(|p| off_value(s, p))
    {
        return true;
    }
    // The title can reuse a powered song style for a frame after hiding
    // the artist. Only trust this layout signal with a visible song row.
    let artist = RADIO_WIDGETS[2].load(Relaxed);
    if s.u8(song + 0x155) == Some(1)
        && artist != 0
        && name(s, artist) == Some(ARTIST)
        && s.u8(artist + 0x155) == Some(0)
        && POWER_PROMPT.load(Relaxed) != 2
    {
        return true;
    }
    match POWER_PROMPT.load(Relaxed) {
        1 => true,  // TURN ON
        2 => false, // TURN OFF
        _ => !LOCAL_ON.load(Relaxed) && !PLAYING_RADIO.load(Relaxed),
    }
}
// Never write a synthetic OFF into a powered menu while the tuner is
// still acquiring the station. Otherwise the next read sees our own OFF.
fn live_lines(s: &Services) -> Option<TrackLines> {
    if menu_off(s) {
        return None;
    }
    if WHEEL_OPEN.load(Relaxed) && crate::native::is_active() {
        cached_lines(true, true)
    } else {
        lines(crate::native::is_active())
    }
}

fn off_row(row: usize) -> *const u8 {
    if row == 0 {
        c"OFF".as_ptr().cast()
    } else {
        c" ".as_ptr().cast()
    }
}

fn resolve_row(s: &Services, widget: usize) -> Option<*const u8> {
    let rows = ROWS.with(Cell::get)?;
    let row = rows
        .fields
        .iter()
        .position(|f| f.is_some_and(|(_, w)| w == widget))?;
    let (index, _) = rows.fields[row]?;
    if registry(s, rows.context)?.0 != rows.slots
        || live(s, rows.context, index, [SONG, ARTIST][row])? != widget
        || !owned(s, rows.context, rows.label)
    {
        return None;
    }
    if menu_off(s) {
        return Some(off_row(row));
    }
    let cached = cached_lines(true, crate::wheel::preview(s, rows.context))?;
    row_pointer(&cached, row)
}
fn row_pointer(cached: &[Vec<u8>; 2], row: usize) -> Option<*const u8> {
    let value = &cached[row];
    RESOLVED.with(|buf| {
        let mut buf = buf.try_borrow_mut().ok()?;
        buf[row].get_mut(..value.len())?.copy_from_slice(value);
        Some(buf[row].as_ptr())
    })
}

fn moving_text(field: usize, direction: Direction, off: bool) -> Option<*const u8> {
    if direction != Direction::Enter {
        return None;
    }
    match field {
        0 => Some(DISPLAY_NAME.as_ptr()),
        1 if off => Some(c"OFF".as_ptr().cast()),
        2 if off => Some(c" ".as_ptr().cast()),
        1 | 2 => {
            let pair = PRELOADED.lock().ok()?.clone()?;
            row_pointer(&pair, field - 1)
        }
        _ => None,
    }
}

fn radio_widget(widget: usize) -> bool {
    widget != 0
        && WHEEL_OPEN.load(Relaxed)
        && RADIO_WIDGETS.iter().any(|w| w.load(Relaxed) == widget)
}

// Both callers use the widget's cached +0x1b0 text if present, bypassing
// RESOLVE. Replace only the argument for this call, never the game's cache.
fn transition_source(widget: usize) -> Option<*const u8> {
    if !radio_widget(widget) || !crate::native::is_active() {
        return None;
    }
    let _guard = LIFETIME.try_read().ok()?;
    entering_value(SERVICES.get()?, widget)
}

fn display_row(s: &Services, w: usize) -> Option<usize> {
    if let Some(row) = crate::wheel::centered_row(s, w) {
        return Some(row);
    }
    let label = RADIO_WIDGETS[0].load(Relaxed);
    if name(s, label) != Some(MEDIA) || !ours(&text(s, label)?) {
        return None;
    }
    crate::wheel::adjacent_row(s, w, label)
}

// The native OFF status belongs to the menu, even when the Spotify
// tile has scrolled out of view. Never infer this from backend playback.
fn shared_off(s: &Services, song: usize) -> bool {
    if !WHEEL_OPEN.load(Relaxed) || song == 0 || name(s, song) != Some(SONG) {
        return false;
    }
    if s.u32(song + 0x12c) == Some(0x44fe7615) {
        return true;
    }
    let artist = RADIO_WIDGETS[2].load(Relaxed);
    POWER_PROMPT.load(Relaxed) == 1
        && s.u8(song + 0x155) == Some(1)
        && artist != 0
        && name(s, artist) == Some(ARTIST)
        && s.u8(artist + 0x155) == Some(0)
}

fn shared_status(s: &Services, widget: usize) -> bool {
    let song = RADIO_WIDGETS[1].load(Relaxed);
    if widget != song || !shared_off(s, song) {
        return false;
    }
    crate::wheel::current_song(s, widget)
}

// The renderer can retain its formatted output across a station change.
// Request a fresh pass when control passes back to the stock stations.
fn sync_shared_status(
    s: &Services,
    context: usize,
    slots: usize,
    song: usize,
    stock: bool,
) -> Option<()> {
    let old = SHARED_OFF.with(Cell::get);
    let next = shared_status(s, song).then(|| (slots, song, OPEN_ID.load(Relaxed), stock));
    if old == next {
        return Some(());
    }
    if (next.is_some() || old.is_some_and(|p| p.0 == slots && p.1 == song))
        && registry(s, context)?.0 == slots
        && crate::wheel::current_song(s, song)
    {
        s.call(0x22b8850, &[song as u64, &RAW as *const _ as u64])?;
    }
    SHARED_OFF.with(|v| v.set(next));
    Some(())
}

fn named_station(raw: &[u8]) -> bool {
    raw != [0] && raw != b"OFF\0" && !ours(raw)
}
fn entering_value(s: &Services, widget: usize) -> Option<*const u8> {
    if shared_status(s, widget) {
        return Some(off_row(0));
    }
    if menu_off(s)
        && let Some(row) = display_row(s, widget)
    {
        return Some(off_row(row));
    }
    let (field, direction, off) = crate::wheel::moving_field(s, widget)?;
    if field == 0 && named_station(&text(s, widget)?) {
        return None;
    }
    // Until the next title replaces ours the outgoing row is still
    // Spotify's. A reversal can skip the centered frame altogether.
    if direction == Direction::Leave && field != 0 && (off || menu_off(s)) {
        let label = RADIO_WIDGETS[0].load(Relaxed);
        if name(s, label) == Some(MEDIA) && ours(&text(s, label)?) {
            return Some(off_row(field - 1));
        }
    }
    moving_text(field, direction, off || (field != 0 && menu_off(s)))
}

unsafe extern "win64" fn format_text(regs: *mut RegsEx) {
    let _ = std::panic::catch_unwind(|| {
        let regs = unsafe { &mut *regs };
        if let Some(value) = transition_source(regs.rsi as usize) {
            regs.rdx = value as u64;
        }
    });
}
unsafe extern "win64" fn copy_text(regs: *mut RegsEx) {
    let _ = std::panic::catch_unwind(|| {
        let regs = unsafe { &mut *regs };
        if regs.r8 as u32 == 0x400
            && let Some(value) = transition_source(regs.rdi as usize)
        {
            // The synchronous copy routine accepts a pointer to a string pointer.
            COPY_SOURCE.with(|slot| {
                slot.set(value);
                regs.rdx = slot.as_ptr() as u64;
            });
        }
    });
}

unsafe extern "win64" fn before_resolve(regs: *mut RegsEx) {
    let widget = unsafe { (*regs).rcx as usize };
    REQUESTS.with(|stack| stack.borrow_mut().push(widget));
}

unsafe extern "win64" fn after_resolve(regs: *mut RegsEx) {
    let Some(widget) = REQUESTS.with(|stack| stack.borrow_mut().pop()) else {
        return;
    };
    if !crate::native::is_active() {
        return;
    }
    // A null native result skips both the layout formatter and copy calls.
    // Supply the preview before the caller tests RAX, including on threads
    // without layout TLS. The game's own text/cache is left untouched.
    if radio_widget(widget) {
        let early = std::panic::catch_unwind(|| transition_source(widget))
            .ok()
            .flatten();
        if let Some(ptr) = early {
            unsafe { (*regs).rax = ptr as u64 };
            return;
        }
    }
    if SETTING.with(Cell::get) || ROWS.with(Cell::get).is_none() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let Ok(_guard) = LIFETIME.try_read() else {
            return;
        };
        if let Some(s) = SERVICES.get()
            && let Some(ptr) = resolve_row(s, widget)
        {
            unsafe { (*regs).rax = ptr as u64 };
        }
    });
}

pub fn validate(s: &Services) -> bool {
    [
        (RESOLVE, RESOLVE_SIGNATURE),
        (
            0x1561cc2,
            &[
                0x48, 0x89, 0xda, 0x49, 0x89, 0xf8, 0x88, 0x44, 0x24, 0x20, 0xe8, 0xdf, 2, 0, 0,
            ][..],
        ),
        (
            0x22b7620,
            &[
                0x48, 0x8d, 0x54, 0x24, 0x30, 0x41, 0xb8, 0, 4, 0, 0, 0x48, 0x89, 0xf1, 0xe8, 0xbd,
                0x52, 0xaf, 2,
            ][..],
        ),
        (
            0x530d5e0,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b][..],
        ),
        (
            0x530d3ad,
            &[0x48, 0x89, 0xf9, 0xe8, 0x7b, 0x38, 0x28, 0xfb][..],
        ),
        (
            0x530d3ea,
            &[0x48, 0x89, 0xf9, 0xe8, 0x3e, 0x38, 0x28, 0xfb][..],
        ),
        (
            0x530d3f2,
            &[0x48, 0x89, 0xf1, 0xe8, 0xe6, 0x01, 0x00, 0x00][..],
        ),
        (
            0x530d61d,
            &[
                0x48, 0x8b, 0x86, 0xe8, 0x12, 0x00, 0x00, 0x48, 0x8b, 0x0c, 0xf8,
            ][..],
        ),
        (
            0x22b8850,
            &[
                0x56, 0x48, 0x83, 0xec, 0x30, 0x8b, 0x02, 0x3d, 0x31, 0xca, 0x44, 0x68,
            ][..],
        ),
        (
            0xb84d20,
            &[
                0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0xe8, 0x23, 0x03, 0, 0,
            ][..],
        ),
    ]
    .iter()
    .all(|(r, b)| s.matches(*r, b))
        && s.ptr(s.host.base + 0x61a2c90 + 0x168) == Some(s.host.base + 0x22b8850)
}
pub fn stage(s: &Services, install: &mut Install) -> bool {
    // Seven bytes are whole, position-independent instructions: push rsi/rdi/rbx; sub rsp,32.
    unsafe {
        install.call_ex(
            s.host.base + 0x530d3b0,
            s.host.base + 0x590c30,
            Some(before_measure),
            None,
            Some(&HOOK_GATE),
            false,
        ) && install.call_ex(
            s.host.base + 0x530d3ed,
            s.host.base + 0x590c30,
            Some(before_measure),
            None,
            Some(&HOOK_GATE),
            false,
        ) && install.call_ex(
            s.host.base + 0x1561ccc,
            s.host.base + 0x1561fb0,
            Some(format_text),
            None,
            Some(&HOOK_GATE),
            false,
        ) && install.call_ex(
            s.host.base + 0x22b762e,
            s.host.base + 0x4dac8f0,
            Some(copy_text),
            None,
            Some(&HOOK_GATE),
            false,
        ) && install.entry_ex(
            s.host.base + RESOLVE,
            &RESOLVE_SIGNATURE[..6],
            Some(before_resolve),
            Some(after_resolve),
            Some(&HOOK_GATE),
        ) && install.entry(
            s.host.base + 0x530d5e0,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20],
            layout,
            Some(&HOOK_GATE),
        ) && install.entry_ex(
            s.host.base + 0x22b8850,
            &[0x56, 0x48, 0x83, 0xec, 0x30],
            Some(observe_update),
            Some(after_update),
            Some(&HOOK_GATE),
        ) && install.entry(
            s.host.base + 0xb84d20,
            &[0x56, 0x48, 0x83, 0xec, 0x20],
            intercept_set_text,
            Some(&HOOK_GATE),
        )
    }
}
fn text(s: &Services, widget: usize) -> Option<Vec<u8>> {
    let p = s.u64(widget + 0x190)? as usize;
    if p == 0 {
        return Some(vec![0]);
    }
    let mut out = Vec::new();
    for i in 0..512 {
        let b = s.u8(p + i)?;
        out.push(b);
        if b == 0 {
            return Some(out);
        }
    }
    None
}
fn name(s: &Services, widget: usize) -> Option<u32> {
    if s.ptr(widget)? != s.host.base + 0x61a2c90 || s.u32(widget + 0x80)? != 0x2c790e9c {
        return None;
    }
    s.u32(widget + 0x134)
}
fn ours(text: &[u8]) -> bool {
    text.strip_suffix(&[0]).is_some_and(|t| {
        t.eq_ignore_ascii_case(b"Spotify") || t.eq_ignore_ascii_case(b"Spotify Radio")
    })
}
fn registry(s: &Services, context: usize) -> Option<(usize, usize)> {
    let count = s.u32(context + 0x12e4)? as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    Some((s.ptr(context + 0x12e8)?, count))
}
fn live(s: &Services, context: usize, index: usize, expected: u32) -> Option<usize> {
    let (slots, count) = registry(s, context)?;
    if index >= count {
        return None;
    }
    let widget = s.ptr(slots + index * 8)?;
    (name(s, widget)? == expected && s.u32(widget + 0x130)? as usize == index).then_some(widget)
}
fn bounded(value: &[u8]) -> Vec<u8> {
    let end = value.iter().position(|b| *b == 0).unwrap_or(value.len());
    // Both the native and already-formatted paths consume these rows.
    // Uppercase before truncating because some characters expand.
    let upper = String::from_utf8_lossy(&value[..end]).to_uppercase();
    let mut end = upper.len().min(191);
    while !upper.is_char_boundary(end) {
        end -= 1;
    }
    let mut v = upper.into_bytes();
    v.truncate(end);
    v.push(0);
    v
}
fn song_text(info: &Info, powered: bool, native: bool) -> Vec<u8> {
    let mut title = if powered {
        bounded(&info.title)
    } else {
        b"OFF\0".to_vec()
    };
    // The silent station template collapses its separate artist row.
    // Native music mode has both rows visible, so keep them separate there.
    if powered && !native && info.artist[0] != 0 {
        title.pop();
        if !title.is_empty() {
            title.extend_from_slice(b" - ");
        }
        title.extend_from_slice(&bounded(&info.artist));
        title = bounded(&title);
    }
    if title == [0] { b" \0".to_vec() } else { title }
}
fn artist_text(info: &Info, powered: bool, native: bool) -> Vec<u8> {
    if powered && native && info.artist[0] != 0 {
        let artist = bounded(&info.artist);
        if artist != [0] {
            return artist;
        }
    }
    b" \0".to_vec()
}
fn owned(s: &Services, context: usize, label: usize) -> bool {
    crate::wheel::selected(s, context).unwrap_or_else(|| {
        live(s, context, label, MEDIA)
            .and_then(|w| text(s, w))
            .is_some_and(|v| ours(&v))
    })
}
fn bind(
    s: &Services,
    context: usize,
    label: usize,
    index: usize,
    expected: u32,
    value: &[u8],
) -> Option<()> {
    write_field(s, context, index, expected, value, || {
        owned(s, context, label)
    })
}

fn write_field(
    s: &Services,
    context: usize,
    index: usize,
    expected: u32,
    value: &[u8],
    allowed: impl Fn() -> bool,
) -> Option<()> {
    if !allowed() {
        return None;
    }
    let widget = live(s, context, index, expected)?;
    let original = text(s, widget)?;
    if original.as_slice() == value {
        return Some(());
    }
    s.call(0x22b8850, &[widget as u64, &TEXT as *const _ as u64])?;
    if live(s, context, index, expected)? != widget || !allowed() {
        return None;
    }
    s.call(0xb84d20, &[widget as u64, value.as_ptr() as u64])?;
    if live(s, context, index, expected)? != widget {
        return None;
    }
    if let Some(field) = [MEDIA, SONG, ARTIST].iter().position(|n| *n == expected) {
        let (slots, _) = registry(s, context)?;
        WRITTEN.with(|written| {
            let mut written = written.borrow_mut();
            let original = match written[field].take() {
                Some(previous)
                    if previous.context == context
                        && previous.slots == slots
                        && previous.index == index
                        && previous.widget == widget
                        && (previous.value == original
                            || (expected == MEDIA
                                && (previous.value.eq_ignore_ascii_case(&original)
                                // A collapsed entry can temporarily blank the same
                                // powered-off label. Keep its known restore value.
                                || (original == [0] && previous.original == b"OFF\0")))) =>
                {
                    previous.original
                }
                _ => original,
            };
            written[field] = Some(WrittenText {
                context,
                slots,
                index,
                widget,
                original,
                value: value.to_vec(),
            });
        });
    }
    s.call(0x22b8850, &[widget as u64, &RAW as *const _ as u64])?;
    Some(())
}
fn clear_written(s: &Services, context: usize, label: usize) {
    let written = WRITTEN.with(|w| std::mem::take(&mut *w.borrow_mut()));
    for (entry, expected) in written.into_iter().zip([MEDIA, SONG, ARTIST]) {
        let Some(entry) = entry else { continue };
        // The title can leave track fields untouched while its radio is off.
        // Remove only our last value in the same live field, never newer native
        // metadata or a replacement widget. Restore the native station label
        // (usually "OFF"); discard Spotify's track data rather than restoring
        // an old song belonging to another station. OFF is shared native state,
        // not track data: the title may reuse it without rewriting the field.
        if entry.context != context
            || registry(s, context).map(|r| r.0) != Some(entry.slots)
            || live(s, context, entry.index, expected) != Some(entry.widget)
            || text(s, entry.widget).as_deref() != Some(entry.value.as_slice())
            || owned(s, context, label)
            || (expected == SONG && entry.value == b"OFF\0")
        {
            continue;
        }
        let value = if expected == MEDIA {
            entry.original.as_slice()
        } else {
            b" \0"
        };
        if s.call(0xb84d20, &[entry.widget as u64, value.as_ptr() as u64])
            .is_some()
            && live(s, context, entry.index, expected) == Some(entry.widget)
        {
            let _ = s.call(0x22b8850, &[entry.widget as u64, &RAW as *const _ as u64]);
        }
    }
}
fn redraw_reversal(
    s: &Services,
    context: usize,
    slots: usize,
    fields: [Option<usize>; 3],
) -> Option<()> {
    let w = live(s, context, fields[1]?, SONG)?;
    if registry(s, context)?.0 == slots
        && crate::wheel::transition(s, context) == Direction::Leave
        && entering_value(s, w) == Some(off_row(0))
    {
        s.call(0x22b8850, &[w as u64, &RAW as *const _ as u64])?;
    }
    Some(())
}
fn invalidate_entry(s: &Services, context: usize, slots: usize, fields: [Option<usize>; 3]) {
    for (index, expected) in fields.into_iter().zip([MEDIA, SONG, ARTIST]) {
        let Some(index) = index else { continue };
        if registry(s, context).map(|r| r.0) != Some(slots)
            || crate::wheel::transition(s, context) != Direction::Enter
        {
            return;
        }
        if let Some(w) = live(s, context, index, expected) {
            // A late label redraw can expose the parked station widget.
            if expected == MEDIA {
                continue;
            }
            let _ = s.call(0x22b8850, &[w as u64, &RAW as *const _ as u64]);
        }
    }
}

// Redraw the presentation on a power edge, even if raw storage still
// contains the last song. Never feed a synthetic OFF into power detection.
fn sync_power(
    s: &Services,
    context: usize,
    slots: usize,
    fields: [Option<usize>; 3],
) -> Option<()> {
    let song = live(s, context, fields[1]?, SONG)?;
    let artist = fields[2]
        .and_then(|i| live(s, context, i, ARTIST))
        .unwrap_or(0);
    let off = menu_off(s);
    let state = (slots, song, artist, off, OPEN_ID.load(Relaxed));
    let last = DISPLAY_OFF.with(Cell::get);
    if last == Some(state) || (!off && !last.is_some_and(|p| p.3)) {
        return Some(());
    }
    for (i, w) in [(1, song), (2, artist)] {
        if w == 0 {
            continue;
        }
        if registry(s, context)?.0 != slots || display_row(s, w) != Some(i - 1) {
            return None;
        }
        s.call(0x22b8850, &[w as u64, &RAW as *const _ as u64])?;
    }
    DISPLAY_OFF.with(|v| v.set(Some(state)));
    Some(())
}

// Use both native measure passes. The first can see an empty string
// while the previous station's full height is still in the layout cache.
fn prefill_adjacent(
    s: &Services,
    context: usize,
    slots: usize,
    label: usize,
    w: usize,
    at_ms: u64,
) -> Option<()> {
    write_field(s, context, label, MEDIA, DISPLAY_NAME, || {
        registry(s, context).map(|p| p.0) == Some(slots)
            && live(s, context, label, MEDIA) == Some(w)
            && crate::wheel::title_position(s, context) == Some((false, true))
            && text(s, w).as_deref() == Some(&[0])
    })?;
    swap_marker(
        &PREFILLED,
        Some(((context, slots, w), at_ms.saturating_add(65))),
    );
    Some(())
}

fn repair_edges(
    s: &Services,
    context: usize,
    slots: usize,
    label: usize,
    direction: Direction,
    at_ms: u64,
) -> Option<bool> {
    let w = live(s, context, label, MEDIA)?;
    let pos = crate::wheel::title_position(s, context);
    let id = (context, slots, w);
    // A second layout can arrive before the first scroll step. Keep only
    // our own prefill alive briefly, without extending its deadline.
    if let Some((saved, until)) = swap_marker(&PREFILLED, None)
        && saved == id
        && at_ms < until
        && direction == Direction::Still
        && pos == Some((false, true))
        && text(s, w)?.as_slice() == DISPLAY_NAME
    {
        swap_marker(&PREFILLED, Some((saved, until)));
        return Some(true);
    }
    let collapsed = crate::wheel::collapsed_title(s, w);
    // A rapid scroll may skip the resting frame one pitch away. Remember
    // the last full label while Spotify approaches from farther out. The
    // actual write still requires an empty, immediately adjacent title.
    let armed = swap_marker(
        &ADJACENT,
        (direction == Direction::Still && matches!(pos, Some((false, _))) && !collapsed)
            .then_some(id),
    ) == Some(id);
    if direction == Direction::Still && collapsed {
        if pos == Some((true, false)) {
            let _ = remeasure_title(s, context);
        } else if armed && pos == Some((false, true)) && text(s, w)? == [0] {
            prefill_adjacent(s, context, slots, label, w, at_ms)?;
            s.call(0x590c30, &[context.checked_add(0x18)? as u64])?;
            return Some(true);
        }
    }
    Some(false)
}

// A formatted Spotify string may outlive its source when the slide
// reverses. Ask the game to format the current native label once on exit.
fn handoff(
    s: &Services,
    context: usize,
    slots: usize,
    label: usize,
    direction: Direction,
) -> Option<()> {
    let w = live(s, context, label, MEDIA)?;
    let id = (context, slots, w);
    if direction != Direction::Still || crate::wheel::selected(s, context)? {
        swap_marker(&HANDOFF, Some(id));
    } else if swap_marker(&HANDOFF, None) == Some(id)
        && named_station(&text(s, w)?)
        && registry(s, context)?.0 == slots
        && live(s, context, label, MEDIA) == Some(w)
    {
        s.call(0x22b8850, &[w as u64, &RAW as *const _ as u64])?;
    }
    Some(())
}

fn refresh(s: &Services, context: usize) -> Option<()> {
    let (slots, count) = registry(s, context)?;
    let Some(fields) = crate::wheel::fields(s, context, slots, count) else {
        return Some(());
    };
    let mut hint = Hints::default();
    let now = now() / 1_000_000;
    // Only prompt widgets need a scan; radio text indices are cached and revalidated.
    if UI.try_lock().ok()?.on_foot {
        for index in 0..count {
            let Some(widget) = s.ptr(slots + index * 8) else {
                continue;
            };
            if name(s, widget).is_none() {
                continue;
            }
            if let Some(value) = text(s, widget) {
                let p = unsafe { sr_portable_prompt(value.as_ptr()) };
                if p & 255 != 0 {
                    hint.prompt = p & 255;
                    hint.prompt_at = now;
                }
                if p >> 8 != 0 {
                    hint.volume = p >> 8;
                    hint.volume_at = now;
                }
            }
        }
    }
    if WHEEL_OPEN.load(Relaxed) {
        POWER_PROMPT.store(hint.prompt as usize, Relaxed);
    }
    crate::wheel::update(context);
    let label = fields[0]?;
    let mut tracked = [None; 2];
    for (row, expected) in [SONG, ARTIST].into_iter().enumerate() {
        tracked[row] = fields[row + 1].and_then(|i| Some((i, live(s, context, i, expected)?)));
    }
    ROWS.with(|rows| {
        rows.set(Some(Rows {
            context,
            slots,
            label,
            fields: tracked,
        }))
    });
    for (field, addr) in RADIO_WIDGETS.iter().enumerate() {
        let widget = fields[field].and_then(|i| live(s, context, i, [MEDIA, SONG, ARTIST][field]));
        addr.store(widget.unwrap_or(0), Relaxed);
    }
    let direction = if WHEEL_OPEN.load(Relaxed) {
        crate::wheel::transition(s, context)
    } else {
        Direction::Still
    };
    // Ask for one new text pass on entry, even when the game already
    // formatted donor text before the list started to move. RAW only marks
    // layout dirty. The track rows stay read-only during the slide.
    let entry = (direction == Direction::Enter).then_some((context, slots, fields));
    let previous = ENTERING.with(|state| state.replace(entry));
    let power = entry.map(|_| menu_off(s));
    let power_changed = SLIDE_OFF.with(|last| last.replace(power)) != power;
    if direction != Direction::Still
        || !WHEEL_OPEN.load(Relaxed)
        || crate::wheel::selected(s, context) != Some(true)
    {
        DISPLAY_OFF.with(|v| v.set(None));
    }
    if WHEEL_OPEN.load(Relaxed) && crate::native::is_active() {
        if let Some(song) = fields[1].and_then(|i| live(s, context, i, SONG)) {
            let stock =
                direction != Direction::Enter && crate::wheel::selected(s, context) != Some(true);
            let _ = sync_shared_status(s, context, slots, song, stock);
        }
        let _ = handoff(s, context, slots, label, direction);
        if repair_edges(s, context, slots, label, direction, now)? {
            PREVIEW_OWNED.with(|v| v.set(false));
            if menu_off(s) {
                let _ = sync_power(s, context, slots, fields);
            }
            return Some(());
        }
    } else {
        swap_marker(&HANDOFF, None);
        swap_marker(&ADJACENT, None);
        swap_marker(&PREFILLED, None);
    }
    if direction != Direction::Still {
        PREVIEW_OWNED.with(|v| v.set(false));
        if direction == Direction::Leave
            && previous == Some((context, slots, fields))
            && crate::native::is_active()
        {
            let _ = redraw_reversal(s, context, slots, fields);
        }
        if entry.is_some() && crate::native::is_active() {
            let _ = remeasure_title(s, context);
            if entry != previous || power_changed {
                invalidate_entry(s, context, slots, fields);
            }
        }
        return Some(());
    }
    let preview = owned(s, context, label);
    if preview && WHEEL_OPEN.load(Relaxed) && crate::native::is_active() {
        let _ = sync_power(s, context, slots, fields);
    }
    PREVIEW_OWNED.with(|v| v.set(preview));
    hint.station = if preview { 1 } else { 2 };
    hint.label_at = if hint.station == 1 { now } else { 0 };
    if let Some(song) = fields[1] {
        hint.style_off = u32::from(s.u32(live(s, context, song, SONG)? + 0x12c)? == 0x44fe7615)
    }
    {
        let mut ui = UI.try_lock().ok()?;
        if ui.hints.station == hint.station {
            if hint.volume == 0 {
                hint.volume = ui.hints.volume;
                hint.volume_at = ui.hints.volume_at;
            }
            if hint.prompt == 0 {
                hint.prompt = ui.hints.prompt;
                hint.prompt_at = ui.hints.prompt_at
            }
        }
        if ui.on_foot {
            ui.hints = hint;
        }
    }
    if !preview {
        clear_written(s, context, label);
        return Some(());
    }
    // The powered-off wheel uses a generic native label even over Spotify.
    // Its original value is restored along with the track fields on detune.
    // A named station can arrive one layout before scrolling starts.
    // Leave its native metrics and label untouched.
    if WHEEL_OPEN.load(Relaxed) {
        let current = text(s, live(s, context, label, MEDIA)?)?;
        if !ours(&current) && current != b"OFF\0" && current != [0] {
            PREVIEW_OWNED.with(|v| v.set(false));
            return Some(());
        }
    }
    bind(s, context, label, label, MEDIA, DISPLAY_NAME)?;
    let Some(cached) = live_lines(s) else {
        return Some(());
    };
    let song = fields[1]?;
    if let Some(w) = live(s, context, song, SONG) {
        LAST_SONG.with(|v| v.set(w));
    }
    bind(s, context, label, song, SONG, &cached[0])?;
    if let Some(artist) = fields[2] {
        if let Some(w) = live(s, context, artist, ARTIST) {
            LAST_ARTIST.with(|v| v.set(w));
        }
        bind(s, context, label, artist, ARTIST, &cached[1])?;
    }
    Some(())
}
fn overwrite_field(s: &Services, widget: usize, expected: u32) {
    if name(s, widget) != Some(expected) {
        return;
    }
    let Some(cached) = live_lines(s) else {
        return;
    };
    let desired = &cached[(expected == ARTIST) as usize];
    if text(s, widget).as_deref() != Some(desired.as_slice()) {
        if s.call(0x22b8850, &[widget as u64, &TEXT as *const _ as u64])
            .is_none()
            || name(s, widget) != Some(expected)
        {
            return;
        }
        if s.call(0xb84d20, &[widget as u64, desired.as_ptr() as u64])
            .is_none()
            || name(s, widget) != Some(expected)
        {
            return;
        }
        if let Some(field) = [MEDIA, SONG, ARTIST].iter().position(|n| *n == expected) {
            WRITTEN.with(|written| {
                let mut written = written.borrow_mut();
                if let Some(prev) = written[field].as_mut()
                    && prev.widget == widget
                {
                    prev.value.clone_from(desired);
                }
            });
        }
    }
    // Always re-assert RAW even when +0x190 already holds our string: GTA's
    // view-model flips the widget back to bound TEXT (donor song) without
    // modifying +0x190.
    let _ = s.call(0x22b8850, &[widget as u64, &RAW as *const _ as u64]);
}
// Incoming action labels can be transient and disappear in the original updater.
// Observe before it runs, using the same widget contracts as the layout pass.
// In native music mode, also intercept donor-track SONG/ARTIST updates so they
// never flicker over Spotify's metadata.
unsafe extern "win64" fn observe_update(regs: *mut RegsEx) {
    let mut pending = None;
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Ok(_lifetime) = LIFETIME.try_read() else {
            return;
        };
        if HOOK_GATE.load(std::sync::atomic::Ordering::Acquire) == 0 || SETTING.with(|v| v.get()) {
            return;
        }
        let Some(s) = SERVICES.get() else { return };
        let widget = unsafe { (*regs).rcx as usize };
        let property = unsafe { (*regs).rdx as usize };
        let Some(n) = name(s, widget) else { return };
        if radio_widget(widget) && crate::wheel::moving_field(s, widget).is_some() {
            return;
        }
        if n == SONG {
            LAST_SONG.with(|v| v.set(widget));
            if PREVIEW_OWNED.with(|v| v.get()) {
                pending = Some((widget, SONG));
            }
            return;
        }
        if n == ARTIST {
            LAST_ARTIST.with(|v| v.set(widget));
            if PREVIEW_OWNED.with(|v| v.get()) {
                pending = Some((widget, ARTIST));
            }
            return;
        }
        if !matches!(s.u32(property), Some(TEXT | RAW)) {
            return;
        }
        let Some(value) = text(s, widget) else { return };
        if n == MEDIA {
            PREVIEW_OWNED.with(|v| v.set(ours(&value)));
            pending = Some((widget, MEDIA));
        }
        let Ok(mut ui) = UI.try_lock() else { return };
        if !ui.on_foot {
            return;
        }
        let now = now() / 1_000_000;
        if n == MEDIA {
            let station = if ours(&value) { 1 } else { 2 };
            if ui.hints.station != station {
                ui.hints = Hints::default();
            }
            ui.hints.station = station;
            ui.hints.label_at = if station == 1 { now } else { 0 };
        } else if n != SONG && n != ARTIST && ui.hints.station == 1 {
            let p = unsafe { sr_portable_prompt(value.as_ptr()) };
            if p & 255 != 0 {
                ui.hints.prompt = p & 255;
                ui.hints.prompt_at = now;
            }
            if p >> 8 != 0 {
                ui.hints.volume = p >> 8;
                ui.hints.volume_at = now;
            }
        }
    }));
    PENDING.with(|p| p.borrow_mut().push(pending));
}
unsafe extern "win64" fn after_update(_regs: *mut RegsEx) {
    let pending = PENDING.with(|p| p.borrow_mut().pop().flatten());
    let Some((widget, expected)) = pending else {
        return;
    };
    let _ = std::panic::catch_unwind(|| {
        let Ok(_lifetime) = LIFETIME.try_read() else {
            return;
        };
        if HOOK_GATE.load(std::sync::atomic::Ordering::Acquire) == 0 {
            return;
        }
        let Some(s) = SERVICES.get() else { return };
        if expected == MEDIA {
            if name(s, widget) == Some(MEDIA)
                && let Some(value) = text(s, widget)
            {
                let is_ours = ours(&value);
                PREVIEW_OWNED.with(|v| v.set(is_ours));
                if is_ours && !SETTING.with(|v| v.replace(true)) {
                    struct Reset;
                    impl Drop for Reset {
                        fn drop(&mut self) {
                            SETTING.with(|v| v.set(false));
                        }
                    }
                    let _reset = Reset;
                    let sw = LAST_SONG.with(|v| v.get());
                    if sw != 0 {
                        overwrite_field(s, sw, SONG);
                    }
                    let aw = LAST_ARTIST.with(|v| v.get());
                    if aw != 0 {
                        overwrite_field(s, aw, ARTIST);
                    }
                }
            }
            return;
        }
        if !PREVIEW_OWNED.with(|v| v.get()) || SETTING.with(|v| v.replace(true)) {
            return;
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                SETTING.with(|v| v.set(false));
            }
        }
        let _reset = Reset;
        overwrite_field(s, widget, expected);
    });
}
unsafe extern "win64" fn intercept_set_text(regs: *mut Regs) {
    let _ = std::panic::catch_unwind(|| {
        let Ok(_lifetime) = LIFETIME.try_read() else {
            return;
        };
        if HOOK_GATE.load(std::sync::atomic::Ordering::Acquire) == 0 || SETTING.with(|v| v.get()) {
            return;
        }
        let Some(s) = SERVICES.get() else { return };
        let widget = unsafe { (*regs).rcx as usize };
        let value_ptr = unsafe { (*regs).rdx as usize };
        let Some(n) = name(s, widget) else { return };
        // Provide the station name to the original setter before it sizes
        // the text. Do not clear or set the station widget from layout.
        if radio_widget(widget)
            && let Some((field, direction, _)) = crate::wheel::moving_field(s, widget)
        {
            if field == 0
                && direction == Direction::Enter
                && crate::native::is_active()
                && (value_ptr == 0 || s.u8(value_ptr) == Some(0))
            {
                unsafe { (*regs).rdx = DISPLAY_NAME.as_ptr() as u64 };
            }
            return;
        }
        if (n == SONG || n == ARTIST) && (menu_off(s) || (n == SONG && off_value(s, value_ptr))) {
            return;
        }
        if n == MEDIA {
            if value_ptr != 0 {
                let mut buf = Vec::new();
                for i in 0..64 {
                    let Some(b) = s.u8(value_ptr + i) else {
                        break;
                    };
                    buf.push(b);
                    if b == 0 {
                        PREVIEW_OWNED.with(|v| v.set(ours(&buf)));
                        break;
                    }
                }
            }
            return;
        }
        if (n == SONG || n == ARTIST) && PREVIEW_OWNED.with(|v| v.get()) {
            let Some(cached) = live_lines(s) else {
                return;
            };
            let desired = &cached[(n == ARTIST) as usize];
            if let Some(field) = [MEDIA, SONG, ARTIST].iter().position(|f| *f == n) {
                WRITTEN.with(|written| {
                    let mut written = written.borrow_mut();
                    if let Some(prev) = written[field].as_mut()
                        && prev.widget == widget
                    {
                        prev.value.clone_from(desired);
                    }
                });
            }
            OVERRIDE_BUF.with(|slot| {
                let mut slot = slot.borrow_mut();
                slot.clone_from(desired);
                unsafe { (*regs).rdx = slot.as_ptr() as u64 };
            });
        }
    });
}
// The previous layout callback runs after measurement. At this earlier
// call the game can still size the native title and position both siblings.
fn title_target(s: &Services, context: usize) -> bool {
    match crate::wheel::transition(s, context) {
        Direction::Enter => true,
        Direction::Still => crate::wheel::title_position(s, context) == Some((true, false)),
        Direction::Leave => false,
    }
}
fn prepare_title(s: &Services, context: usize) -> Option<()> {
    let rows = ROWS.with(Cell::get)?;
    if rows.context != context || registry(s, context)?.0 != rows.slots {
        return None;
    }
    let w = live(s, context, rows.label, MEDIA)?;
    // On rapid entry the raw name can clear before the measured rectangle
    // shrinks. Supply the name while the previous full height still exists.
    let collapsed = crate::wheel::collapsed_title(s, w);
    if !collapsed
        && !s
            .u64(w + 0x190)
            .is_some_and(|p| p == 0 || s.u8(p as usize) == Some(0))
    {
        // The resolver already supplies SPOTIFY during entry. Invalidate
        // stale metrics before rendering, without replacing the raw name.
        if crate::wheel::neighbor_width(s, w)
            && crate::wheel::transition(s, context) == Direction::Enter
        {
            s.call(0x22b8850, &[w as u64, &RAW as *const _ as u64])?;
            return Some(());
        }
        return None;
    }
    if !title_target(s, context) {
        if *ADJACENT.lock().unwrap_or_else(|e| e.into_inner()) == Some((context, rows.slots, w))
            && text(s, w)? == [0]
            && crate::wheel::transition(s, context) == Direction::Still
        {
            return prefill_adjacent(s, context, rows.slots, rows.label, w, now() / 1_000_000);
        }
        return None;
    }
    let raw = text(s, w)?;
    if !collapsed && raw != [0] {
        return None;
    }
    if named_station(&raw) {
        return None;
    }
    if raw.as_slice() == DISPLAY_NAME {
        // Raw storage may survive a change back to an empty bound value.
        s.call(0x22b8850, &[w as u64, &RAW as *const _ as u64])?;
    } else {
        write_field(s, context, rows.label, MEDIA, DISPLAY_NAME, || {
            registry(s, context).map(|p| p.0) == Some(rows.slots)
                && live(s, context, rows.label, MEDIA) == Some(w)
                && title_target(s, context)
        })?;
    }
    Some(())
}
// Scroll coordinates may first change during measurement itself. If
// that pass produced the empty row, run the same root layout once more
// before the renderer consumes the dirty widgets. This calls the layout
// target directly, bypassing our call-site hook.
fn remeasure_title(s: &Services, context: usize) -> Option<()> {
    prepare_title(s, context)?;
    let rows = ROWS.with(Cell::get)?;
    if rows.context != context || registry(s, context)?.0 != rows.slots || !title_target(s, context)
    {
        return None;
    }
    s.call(0x590c30, &[context.checked_add(0x18)? as u64])?;
    Some(())
}
unsafe extern "win64" fn before_measure(regs: *mut RegsEx) {
    let _ = std::panic::catch_unwind(|| {
        if !WHEEL_OPEN.load(Relaxed) || !crate::native::is_active() {
            return;
        }
        let Some(context) = (unsafe { (*regs).rcx as usize }).checked_sub(0x18) else {
            return;
        };
        if !ROWS.with(Cell::get).is_some_and(|r| r.context == context) {
            return;
        }
        with_layout_guard(|s| {
            let _ = prepare_title(s, context);
        });
    });
}

unsafe extern "win64" fn layout(regs: *mut Regs) {
    with_layout_guard(|s| {
        let context = unsafe { (*regs).rcx as usize };
        let _ = refresh(s, context);
    });
}
fn with_layout_guard(f: impl FnOnce(&Services) + std::panic::UnwindSafe) {
    let _ = std::panic::catch_unwind(|| {
        let Ok(_lifetime) = LIFETIME.try_read() else {
            return;
        };
        if HOOK_GATE.load(std::sync::atomic::Ordering::Acquire) == 0
            || SETTING.with(|v| v.replace(true))
        {
            return;
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                SETTING.with(|v| v.set(false));
            }
        }
        let _reset = Reset;
        if let Some(s) = SERVICES.get() {
            f(s);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{put, registry_services};
    use std::{cell::RefCell, ffi::CStr};

    thread_local! { static REDRAWS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }
    thread_local! { static WRITES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }
    fn raw(widget: usize, value: &[u8]) {
        put(widget + 0x190, &((widget + 0x300) as u64).to_le_bytes());
        put(widget + 0x300, value);
    }
    unsafe extern "C" fn call(
        at: usize,
        args: *const u64,
        len: usize,
        out: *mut u64,
        _: *mut u32,
    ) -> bool {
        let args = unsafe { std::slice::from_raw_parts(args, len) };
        unsafe { *out = 0 };
        match at - 0x140000000 {
            0x590c30 => {
                REDRAWS.with(|r| r.borrow_mut().push(args[0] as usize));
            }
            0xb84d20 => {
                let value = unsafe { CStr::from_ptr(args[1] as *const _) }.to_bytes_with_nul();
                raw(args[0] as usize, value);
                WRITES.with(|w| w.borrow_mut().push(args[0] as usize));
            }
            // While powered off the native track binding stays unchanged.
            0x22b8850 => {
                let key = unsafe { *(args[1] as *const u32) };
                assert!(matches!(key, TEXT | RAW));
                if key == RAW {
                    REDRAWS.with(|r| r.borrow_mut().push(args[0] as usize));
                }
            }
            _ => panic!("unexpected title call {at:x}"),
        }
        true
    }
    #[test]
    fn first_detune_clears_spotify_text_without_overwriting_native_or_recycled_fields() {
        let _lock = crate::tests::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = registry_services();
        s.memory.call_win64 = call;
        let context = 0xa00000000;
        let slots = context + 0x10000;
        put(context + 0x12e4, &8u32.to_le_bytes());
        put(context + 0x12e8, &(slots as u64).to_le_bytes());
        let fields: [usize; 3] = std::array::from_fn(|i| context + 0x20000 + i * 0x1000);
        for (i, (&widget, name)) in fields.iter().zip([MEDIA, SONG, ARTIST]).enumerate() {
            put(widget, &[0; 0x400]);
            put(widget, &((s.host.base + 0x61a2c90) as u64).to_le_bytes());
            put(widget + 0x80, &0x2c790e9cu32.to_le_bytes());
            put(widget + 0x130, &(i as u32).to_le_bytes());
            put(widget + 0x134, &name.to_le_bytes());
            put(slots + i * 8, &(widget as u64).to_le_bytes());
        }
        let nodes: [usize; 5] = std::array::from_fn(|i| context + 0x30000 + i * 0x1000);
        for (i, (&widget, (class, name))) in nodes
            .iter()
            .zip([
                (0x631b060usize, 0x01d5b133u32),
                (0x6311690, 0x36f95c45),
                (0x6310470, 1),
                (0x6310470, 0x9b7884f6),
                (0x619dba0, 0xfdfa48e7),
            ])
            .enumerate()
        {
            put(widget, &[0; 0x220]);
            put(widget, &((s.host.base + class) as u64).to_le_bytes());
            put(widget + 0x80, &0x2c790e9cu32.to_le_bytes());
            put(widget + 0x130, &((i + 3) as u32).to_le_bytes());
            put(widget + 0x134, &name.to_le_bytes());
            put(slots + (i + 3) * 8, &(widget as u64).to_le_bytes());
        }
        let [list, viewport, cell, content, image] = nodes;
        for (child, parent) in [
            (image, content),
            (content, cell),
            (cell, list),
            (list, viewport),
        ] {
            put(child + 0x70, &(parent as u64).to_le_bytes());
        }
        let manager = context + 0x400000;
        put(s.host.base + 0xab5cdf8, &(manager as u64).to_le_bytes());
        put(manager + 0x840, &142u32.to_le_bytes());
        put(manager + 0x964, &23u32.to_le_bytes());
        put(list + 0x1c4, &25u32.to_le_bytes());
        for (widget, rect) in [
            (context + 0x18, [3840f32, 2160., 0., 0.]),
            (viewport, [1224., 232., 1308., 64.]),
            (list, [6184., 232., 1060., 64.]),
            (content, [216., 216., 2060., 72.]),
        ] {
            put(
                widget + 0x118,
                &rect
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>(),
            );
        }
        let select = |spotify| {
            put(
                list + 0x120,
                &(if spotify { 1060f32 } else { 812f32 }).to_le_bytes(),
            )
        };
        let [label, song, artist] = fields;
        let mut info = Info::default();
        info.title[..6].copy_from_slice(b"Track\0");
        info.artist[..7].copy_from_slice(b"Artist\0");
        let on = crate::backend::VALID | crate::backend::SELECTED | crate::backend::POWERED;
        let off = on & !crate::backend::POWERED;
        publish(Some(info.clone()), off);
        raw(label, b"OFF\0");
        raw(song, b"\0");
        raw(artist, b"\0");
        refresh(&s, context).unwrap();
        assert_eq!(crate::wheel::selected(&s, context), Some(true));
        assert_eq!(text(&s, label).unwrap(), b"SPOTIFY\0");
        assert_eq!(text(&s, song).unwrap(), b"OFF\0");
        assert_eq!(text(&s, artist).unwrap(), b" \0");
        publish(Some(info.clone()), on);
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, song).unwrap(), b"TRACK - ARTIST\0");
        let snapshot = lines(true).unwrap();
        info.captured += 1;
        publish(Some(info.clone()), on);
        assert!(Arc::ptr_eq(&snapshot, &lines(true).unwrap()));
        let menu = crate::backend::VALID | crate::backend::WHEEL;
        set_receiver(false, true);
        publish(None, menu);
        let ready = PRELOADED.lock().unwrap().clone().unwrap();
        assert_eq!(ready[0], b"TRACK\0");
        assert_eq!(ready[1], b"ARTIST\0");
        publish(None, menu | crate::backend::SELECTED);
        assert!(Arc::ptr_eq(
            &ready,
            PRELOADED.lock().unwrap().as_ref().unwrap()
        ));
        assert_eq!(cached_lines(true, true).unwrap()[0], b"TRACK\0");
        assert_eq!(lines(true).unwrap()[0], b"OFF\0");
        for (i, expected) in ["SPOTIFY", "TRACK", "ARTIST"].iter().enumerate() {
            let ptr = moving_text(i, Direction::Enter, false).unwrap();
            assert_eq!(
                unsafe { CStr::from_ptr(ptr.cast()) }.to_bytes(),
                expected.as_bytes()
            );
            assert!(moving_text(i, Direction::Leave, false).is_none());
            assert!(moving_text(i, Direction::Still, false).is_none());
        }
        // A slide can briefly show the template label while the carousel
        // is moving. Layout must never rewrite the station name.
        put(viewport + 0x70, &((context + 0x18) as u64).to_le_bytes());
        for w in [image, content, cell, list, viewport, context + 0x18] {
            put(w + 0x155, &[1]);
        }
        let slide = |x: f32| {
            put(list + 0x120, &x.to_le_bytes());
            refresh(&s, context).unwrap();
        };
        slide(1060.);
        WRITES.with(|w| w.borrow_mut().clear());
        raw(label, b"Worldwide FM\0");
        slide(1010.);
        assert_eq!(
            crate::wheel::moving_field(&s, label).unwrap().1,
            Direction::Leave
        );
        assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");
        assert!(entering_value(&s, label).is_none());
        assert!(entering_value(&s, song).is_none());
        raw(label, b"\0");
        raw(song, b"Donor\0");
        raw(artist, b"Donor artist\0");
        let fields = [Some(0), Some(1), Some(2)];
        REDRAWS.with(|r| r.borrow_mut().clear());
        slide(880.);
        invalidate_entry(&s, context, slots, fields);
        REDRAWS.with(|r| assert!(r.borrow().is_empty()));
        slide(940.);
        REDRAWS.with(|r| r.borrow_mut().clear());
        invalidate_entry(&s, context, slots, fields);
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, artist]));
        let _busy = UI.lock().unwrap();
        for (w, expected) in [(label, "SPOTIFY"), (song, "TRACK"), (artist, "ARTIST")] {
            let ptr = entering_value(&s, w).unwrap();
            assert_eq!(
                unsafe { CStr::from_ptr(ptr.cast()) }.to_bytes(),
                expected.as_bytes()
            );
        }
        drop(_busy);
        raw(song, b"OFF\0");
        REDRAWS.with(|r| r.borrow_mut().clear());
        invalidate_entry(&s, context, slots, fields);
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, artist]));
        assert_eq!(entering_value(&s, label), Some(DISPLAY_NAME.as_ptr()));
        assert_eq!(
            unsafe { CStr::from_ptr(entering_value(&s, song).unwrap().cast()) }.to_bytes(),
            b"OFF"
        );
        assert_eq!(
            unsafe { CStr::from_ptr(entering_value(&s, artist).unwrap().cast()) }.to_bytes(),
            b" "
        );
        overwrite_field(&s, song, SONG);
        assert_eq!(text(&s, song).unwrap(), b"OFF\0");
        raw(song, b"Donor\0");
        set_receiver(false, false);
        assert!(menu_off(&s));
        set_receiver(false, true);
        assert!(!menu_off(&s));
        POWER_PROMPT.store(1, Relaxed);
        assert!(menu_off(&s));
        POWER_PROMPT.store(0, Relaxed);
        assert_eq!(text(&s, label).unwrap(), b"\0");
        assert_eq!(text(&s, song).unwrap(), b"Donor\0");
        for (i, w) in [label, song, artist].into_iter().enumerate() {
            assert_eq!(
                crate::wheel::moving_field(&s, w),
                Some((i, Direction::Enter, false))
            );
        }
        invalidate_entry(&s, context, slots, [Some(0), Some(1), Some(2)]);
        WRITES.with(|w| assert!(w.borrow().is_empty()));
        raw(label, b"Worldwide FM\0");
        invalidate_entry(&s, context, slots, [Some(0), Some(1), Some(2)]);
        assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");
        WRITES.with(|w| assert!(w.borrow().is_empty()));
        assert!(prepare_title(&s, context).is_none());
        assert!(entering_value(&s, label).is_none());
        put(label + 0x118, &10f32.to_le_bytes());
        put(label + 0x11c, &30f32.to_le_bytes());
        assert!(prepare_title(&s, context).is_none());
        assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");
        handoff(&s, context, slots, 0, Direction::Leave).unwrap();
        select(false);
        REDRAWS.with(|r| r.borrow_mut().clear());
        for _ in 0..2 {
            handoff(&s, context, slots, 0, Direction::Still).unwrap();
        }
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[label]));
        assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");
        put(list + 0x120, &940f32.to_le_bytes());
        for width in [310f32, 330.] {
            put(label + 0x118, &width.to_le_bytes());
            put(label + 0x11c, &88f32.to_le_bytes());
            REDRAWS.with(|r| r.borrow_mut().clear());
            remeasure_title(&s, context).unwrap();
            REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[label, context + 0x18]));
            assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");
            WRITES.with(|r| assert!(r.borrow().is_empty()));
        }
        put(label + 0x118, &187f32.to_le_bytes());
        assert!(remeasure_title(&s, context).is_none());
        raw(label, b"\0");
        put(label + 0x118, &330f32.to_le_bytes());
        put(label + 0x11c, &88f32.to_le_bytes());
        prepare_title(&s, context).unwrap();
        assert_eq!(text(&s, label).unwrap(), DISPLAY_NAME);
        put(song + 0x155, &[1]);
        put(artist + 0x155, &[0]);
        assert!(menu_off(&s));
        assert_eq!(entering_value(&s, song), Some(off_row(0)));
        slide(910.);
        assert_eq!(entering_value(&s, song), Some(off_row(0)));
        REDRAWS.with(|r| r.borrow_mut().clear());
        redraw_reversal(&s, context, slots, fields).unwrap();
        raw(label, b"Worldwide FM\0");
        redraw_reversal(&s, context, slots, fields).unwrap();
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song]));
        assert!(entering_value(&s, song).is_none());
        slide(940.);
        put(artist + 0x155, &[1]);
        assert!(!menu_off(&s));
        WRITES.with(|w| w.borrow_mut().clear());
        put(label + 0x118, &10f32.to_le_bytes());
        put(label + 0x11c, &30f32.to_le_bytes());
        for track in [b"OFF\0".as_slice(), b"Donor\0"] {
            raw(label, b"\0");
            raw(song, track);
            REDRAWS.with(|r| r.borrow_mut().clear());
            remeasure_title(&s, context).unwrap();
            REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[label, context + 0x18]));
            put(label + 0x118, &187f32.to_le_bytes());
            put(label + 0x11c, &88f32.to_le_bytes());
            assert!(remeasure_title(&s, context).is_none());
            put(label + 0x118, &10f32.to_le_bytes());
            put(label + 0x11c, &30f32.to_le_bytes());
            assert_eq!(text(&s, label).unwrap(), DISPLAY_NAME);
            assert_eq!(text(&s, song).unwrap(), track);
        }
        WRITES.with(|w| assert_eq!(&*w.borrow(), &[label, label]));
        slide(900.);
        assert!(remeasure_title(&s, context).is_none());
        let edge = || repair_edges(&s, context, slots, 0, Direction::Still, 100).unwrap();
        // A blank can arrive at either adjacent station before movement.
        // Fill it once, leave the second measure pass and both rows alone.
        for x in [812f32, 1308.] {
            put(list + 0x120, &x.to_le_bytes());
            put(label + 0x118, &330f32.to_le_bytes());
            put(label + 0x11c, &88f32.to_le_bytes());
            raw(label, b"Worldwide FM\0");
            assert!(!edge());
            assert!(prepare_title(&s, context).is_none());
            raw(label, b"\0");
            WRITES.with(|v| v.borrow_mut().clear());
            prepare_title(&s, context).unwrap();
            assert!(prepare_title(&s, context).is_none());
            WRITES.with(|v| assert_eq!(&*v.borrow(), &[label]));
            assert_eq!(text(&s, label).unwrap(), DISPLAY_NAME);
            swap_marker(&ADJACENT, None);
            swap_marker(&PREFILLED, None);
        }
        put(label + 0x118, &10f32.to_le_bytes());
        put(label + 0x11c, &30f32.to_le_bytes());
        for x in [812f32, 1308.] {
            put(list + 0x120, &x.to_le_bytes());
            raw(label, b"\0");
            assert!(!edge());
            put(label + 0x118, &330f32.to_le_bytes());
            put(label + 0x11c, &88f32.to_le_bytes());
            raw(label, b"Worldwide FM\0");
            assert!(!edge());
            put(label + 0x118, &10f32.to_le_bytes());
            put(label + 0x11c, &30f32.to_le_bytes());
            assert!(!edge());
            assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");
            put(label + 0x118, &330f32.to_le_bytes());
            put(label + 0x11c, &88f32.to_le_bytes());
            assert!(!edge());
            put(label + 0x118, &10f32.to_le_bytes());
            put(label + 0x11c, &30f32.to_le_bytes());
            raw(label, b"\0");
            assert!(edge());
            assert_eq!(text(&s, label).unwrap(), DISPLAY_NAME);
            put(label + 0x118, &187f32.to_le_bytes());
            put(label + 0x11c, &88f32.to_le_bytes());
            let repeat = |ms| repair_edges(&s, context, slots, 0, Direction::Still, ms).unwrap();
            assert!(repeat(116));
            assert!(repeat(148));
            if x == 812. {
                raw(label, b"Worldwide FM\0");
                assert!(!repeat(149));
            } else {
                assert!(!repeat(165));
            }
            swap_marker(&ADJACENT, None);
            put(label + 0x118, &10f32.to_le_bytes());
            put(label + 0x11c, &30f32.to_le_bytes());
        }
        raw(label, b"Spotify\0");
        slide(1060.);
        raw(label, b"Worldwide FM\0");
        assert!(remeasure_title(&s, context).is_none());
        raw(label, b"\0");
        remeasure_title(&s, context).unwrap();
        assert_eq!(text(&s, label).unwrap(), DISPLAY_NAME);
        assert!(crate::wheel::moving_field(&s, song).is_none());
        raw(song, b"OFF\0");
        publish(None, on | menu);
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, song).unwrap(), b"OFF\0");
        assert_eq!(resolve_row(&s, song), Some(off_row(0)));
        assert_eq!(resolve_row(&s, artist), Some(off_row(1)));
        raw(song, b"Native track\0");
        assert!(!menu_off(&s));
        refresh(&s, context).unwrap();
        assert_eq!(
            unsafe { CStr::from_ptr(resolve_row(&s, song).unwrap().cast()) }.to_bytes(),
            b"TRACK"
        );
        put(song + 0x12c, &0x44fe7615u32.to_le_bytes());
        assert!(live_lines(&s).is_none());
        assert_eq!(resolve_row(&s, song), Some(off_row(0)));
        raw(song, b"Stale song\0");
        REDRAWS.with(|r| r.borrow_mut().clear());
        sync_power(&s, context, slots, fields).unwrap();
        sync_power(&s, context, slots, fields).unwrap();
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, artist]));
        assert_eq!(entering_value(&s, song), Some(off_row(0)));
        assert_eq!(entering_value(&s, artist), Some(off_row(1)));
        assert_eq!(text(&s, song).unwrap(), b"Stale song\0");
        publish(None, on);
        publish(None, on | menu);
        REDRAWS.with(|r| r.borrow_mut().clear());
        sync_power(&s, context, slots, fields).unwrap();
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, artist]));
        select(false);
        raw(label, DISPLAY_NAME);
        assert_eq!(entering_value(&s, song), Some(off_row(0)));
        raw(label, b"Worldwide FM\0");
        assert_eq!(entering_value(&s, song), Some(off_row(0)));
        put(list + 0x120, &68f32.to_le_bytes());
        raw(label, b"Back Country Radio\0");
        assert_eq!(entering_value(&s, song), Some(off_row(0)));
        assert!(entering_value(&s, label).is_none());
        REDRAWS.with(|r| r.borrow_mut().clear());
        for stock in [false, true, true] {
            sync_shared_status(&s, context, slots, song, stock).unwrap();
        }
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, song]));
        put(song + 0x12c, &0u32.to_le_bytes());
        assert!(entering_value(&s, song).is_none());
        sync_shared_status(&s, context, slots, song, true).unwrap();
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, song, song]));
        REDRAWS.with(|r| r.borrow_mut().clear());
        raw(label, DISPLAY_NAME);
        select(true);
        put(song + 0x12c, &0u32.to_le_bytes());
        sync_power(&s, context, slots, fields).unwrap();
        REDRAWS.with(|r| assert_eq!(&*r.borrow(), &[song, artist]));
        assert!(entering_value(&s, song).is_none());
        publish(None, on);
        // A transient donor value must not escape through the getter.
        raw(song, b"Donor\0");
        let resolved = resolve_row(&s, song).unwrap();
        let performer = resolve_row(&s, artist).unwrap();
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(performer.cast()) }.to_bytes(),
            b"ARTIST"
        );
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(resolved.cast()) }.to_bytes(),
            b"TRACK"
        );
        assert!(resolve_row(&s, label).is_none());
        select(false);
        assert!(resolve_row(&s, song).is_none());
        select(true);
        raw(song, b"TRACK - ARTIST\0");
        // Power changes must take effect even if the backend snapshot is busy.
        publish(None, off);
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, label).unwrap(), b"SPOTIFY\0");
        assert_eq!(text(&s, song).unwrap(), b"OFF\0");
        publish(None, on);
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, song).unwrap(), b"TRACK - ARTIST\0");
        publish(None, off);
        refresh(&s, context).unwrap();
        // While powered off the native model stays "OFF" across the switch,
        // so it does not rewrite any of the shared text fields itself.
        select(false);
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, song).unwrap(), b"OFF\0");
        assert_eq!(text(&s, label).unwrap(), b"OFF\0");
        WRITES.with(|w| w.borrow_mut().clear());
        refresh(&s, context).unwrap();
        WRITES.with(|w| assert!(w.borrow().is_empty(), "cleanup runs only once"));

        // A new title published while Spotify remains selected must also clear.
        select(true);
        refresh(&s, context).unwrap();
        info.title[..6].copy_from_slice(b"Other\0");
        publish(Some(info), on);
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, song).unwrap(), b"OTHER - ARTIST\0");
        // A native station label can arrive before the tile finishes moving.
        // The latest native value, not the first visit's "OFF", must survive.
        raw(label, b"Worldwide FM\0");
        refresh(&s, context).unwrap();
        select(false);
        raw(artist, b"Native artist\0");
        refresh(&s, context).unwrap();
        assert!(
            text(&s, song)
                .unwrap()
                .iter()
                .all(|c| *c == 0 || *c == b' ')
        );
        assert_eq!(text(&s, artist).unwrap(), b"Native artist\0");
        assert_eq!(text(&s, label).unwrap(), b"Worldwide FM\0");

        select(true);
        raw(label, b"Spotify\0");
        refresh(&s, context).unwrap();
        select(false);
        raw(label, b"WKTT\0");
        raw(song, b"Native track\0");
        refresh(&s, context).unwrap();
        assert_eq!(text(&s, song).unwrap(), b"Native track\0");

        select(true);
        raw(label, b"Spotify\0");
        refresh(&s, context).unwrap();
        let recycled = song + 0x5000;
        let mut bytes = [0; 0x400];
        s.bytes(song, &mut bytes).unwrap();
        put(recycled, &bytes);
        raw(recycled, b"OTHER - ARTIST\0");
        put(slots + 8, &(recycled as u64).to_le_bytes());
        assert!(resolve_row(&s, song).is_none());
        assert!(resolve_row(&s, recycled).is_none());
        select(false);
        raw(label, b"WKTT\0");
        refresh(&s, context).unwrap();
        assert_eq!(
            text(&s, recycled).unwrap(),
            b"OTHER - ARTIST\0",
            "recycled field is not ours even with identical text"
        );

        // Native donor track overwrite on SONG/ARTIST is immediately replaced.
        raw(song, b"McDonald's Drug Money\0");
        raw(artist, b"Roy Ayers\0");
        overwrite_field(&s, song, SONG);
        overwrite_field(&s, artist, ARTIST);
        assert_eq!(text(&s, song).unwrap(), b"OTHER - ARTIST\0");
        assert_eq!(text(&s, artist).unwrap(), b" \0");
    }

    #[test]
    fn display_caps_preserve_unicode_and_the_c_string_bound() {
        assert_eq!(
            bounded("Ștefan – Straße".as_bytes()),
            "ȘTEFAN – STRASSE\0".as_bytes()
        );
        let row = bounded(format!("{}é", "a".repeat(190)).as_bytes());
        assert_eq!(row.len(), 191);
        assert!(CStr::from_bytes_with_nul(&row).unwrap().to_str().is_ok());
    }

    #[test]
    fn only_spotify_labels_receive_track_metadata() {
        assert!(super::ours(b"Spotify Radio\0"));
        for text in [
            b"WKTT\0".as_slice(),
            b"NSLV\0",
            b"Spotify Radio",
            b"Another station\0",
        ] {
            assert!(!super::ours(text));
        }
    }
}
