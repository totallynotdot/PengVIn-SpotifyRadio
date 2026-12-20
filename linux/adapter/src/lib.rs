// SPDX-License-Identifier: GPL-3.0-or-later
mod apu_probe;
mod audio;
mod backend;
mod input;
mod metadata;
mod native;
mod receiver;
mod station_label;
mod table_probe;
mod title;
mod wheel;
use backend::*;
use pengvin_mod::{
    Host, Install,
    session::{
        ApuTap, AudioV25, HostExt, InputExt, Listeners, NativesExt, Session, Streams, WorldExt,
    },
};
use std::{
    ffi::{CStr, CString, c_char},
    mem::{offset_of, size_of},
    ptr,
    sync::{Arc, Condvar, Mutex, OnceLock, RwLock, atomic::Ordering},
    thread::JoinHandle,
};
// The launcher reads this ELF section without loading the mod.
const MOD_INFO: &[u8] = br#"{"name":"Spotify Radio","author":"Dot","version":"0.1.0","description":"Keep Spotify running in the background. Spotify Radio temporarily redirects its PipeWire audio into a private capture stream and plays it through the title's radio. With Spotify selected and the radio wheel open: J or X (Square) for the previous track; L or B (Circle) for the next track."}"#;
#[used]
#[unsafe(link_section = ".pengvin.mod")]
static MOD_METADATA: [u8; MOD_INFO.len()] = {
    let mut bytes = [0; MOD_INFO.len()];
    let mut i = 0;
    while i < bytes.len() {
        bytes[i] = MOD_INFO[i];
        i += 1;
    }
    bytes
};
// Only process-valid services are copied. Session/Install/Listeners and borrowed paths
// are never retained; no Rust ABI tables are duplicated in the C++ backend.
pub struct Services {
    host: Host,
    memory: HostExt,
    natives: NativesExt,
    input: InputExt,
    resolve: unsafe extern "C" fn(*const u8, usize) -> u64,
    invoke: unsafe extern "C" fn(u64, *const u64, usize, *mut u64) -> bool,
    streams: Streams,
    audio: AudioV25,
    world: WorldExt,
    apu: ApuTap,
    data: CString,
}
static SERVICES: OnceLock<Services> = OnceLock::new();
static CONTROLLER: Mutex<Option<Controller>> = Mutex::new(None);
static INPUT: Mutex<Option<input::Input>> = Mutex::new(None);
static INITIALIZING: Mutex<()> = Mutex::new(());
pub static LIFETIME: RwLock<()> = RwLock::new(());
struct Controller {
    title: title::Title,
    runtime: usize,
    stopped: bool,
    audio: Option<Box<audio::Audio>>,
    monitor: Option<Monitor>,
    probe: apu_probe::Probe,
    probe_log_ns: u64,
    startup: native::Startup,
}
impl Controller {
    fn idle(&self, s: &Services) {
        native::route(s, &State::new());
        metadata::set_receiver(false, false);
        metadata::publish(None, 0);
        wheel::publish(self.runtime as *mut _, None, 0);
        if self.runtime != 0 {
            unsafe {
                spotify_radio_publish(self.runtime as *mut _, &State::new());
            }
        }
        if let Some(i) = INPUT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            i.drain(now(), false);
        }
    }

    fn disable(&mut self, s: &Services, message: &str) {
        s.host.log(message);
        self.stopped = true;
        native::stop();
        title::HOOK_GATE.store(0, Ordering::Release);
        self.monitor.take();
        if self.runtime != 0 {
            unsafe { spotify_radio_destroy(self.runtime as *mut _) };
            self.runtime = 0;
        }
        self.audio.take();
        self.title.restore(s);
    }
}
struct Monitor {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}
unsafe extern "C" {
    fn spotify_radio_set_pause(runtime: *mut std::ffi::c_void, paused: i32);
}
impl Monitor {
    fn start(s: &'static Services, runtime: usize) -> std::io::Result<Self> {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let worker = stop.clone();
        let thread = std::thread::Builder::new()
            .name("radio-pause".into())
            .spawn(move || {
                let (lock, wake) = &*worker;
                loop {
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    drop(guard);
                    // No title calls on this thread: only guarded reads. Unavailable state mutes.
                    unsafe {
                        spotify_radio_set_pause(
                            runtime as *mut _,
                            i32::from(s.paused() != Some(false)),
                        )
                    };
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    let _ = wake.wait_timeout(guard, std::time::Duration::from_millis(20));
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        let (lock, wake) = &*self.stop;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
// Validate prefix sizes using raw pointers before forming references to extensions.
const SESSION_NEEDED: usize = offset_of!(Session, world_ext) + size_of::<WorldExt>();
const LISTENERS_NEEDED: usize =
    offset_of!(Listeners, overlay) + size_of::<Option<extern "C" fn(&pengvin_mod::hud::Overlay)>>();
unsafe fn tables(session: *const Session, listeners: *mut Listeners) -> bool {
    if session.is_null() || listeners.is_null() {
        return false;
    }
    unsafe {
        ptr::addr_of!((*session).size).read() as usize >= SESSION_NEEDED
            && ptr::addr_of!((*session).major).read() == 2
            && ptr::addr_of!((*session).minor).read() >= 5
            && ptr::addr_of!((*listeners).size).read() as usize >= LISTENERS_NEEDED
    }
}
unsafe fn initialize(
    session: *const Session,
    _ini: *const c_char,
    install: *mut Install,
    listeners: *mut Listeners,
) -> bool {
    if !unsafe { tables(session, listeners) } || install.is_null() {
        return false;
    }
    let Ok(_init) = INITIALIZING.try_lock() else {
        return false;
    };
    if SERVICES.get().is_some() {
        return false;
    }
    // Each copied field ends before SESSION_NEEDED. Do not read the entire Session.
    let s = unsafe {
        Services {
            host: ptr::addr_of!((*session).host).read(),
            memory: ptr::addr_of!((*session).host_ext).read(),
            natives: ptr::addr_of!((*session).natives_ext).read(),
            input: ptr::addr_of!((*session).input_ext).read(),
            resolve: ptr::addr_of!((*session).resolve).read(),
            invoke: ptr::addr_of!((*session).invoke).read(),
            data: {
                let data = ptr::addr_of!((*session).data_dir).read();
                if data.is_null() {
                    return false;
                }
                CStr::from_ptr(data).to_owned()
            },
            streams: ptr::addr_of!((*session).streams).read(),
            audio: ptr::addr_of!((*session).audio_v25).read(),
            world: ptr::addr_of!((*session).world_ext).read(),
            apu: ptr::addr_of!((*session).apu).read(),
        }
    };
    let Some(mut title) = title::Title::validate(&s) else {
        s.host.log(
            "Spotify Radio: unsupported title layout or missing native; initialization refused",
        );
        return false;
    };
    if !title.stage(&s, unsafe { &mut *install }) {
        s.host.log("Spotify Radio: layout hook staging failed");
        return false;
    }
    // After this point all operations are infallible publication. No audio is started in init.
    if SERVICES.set(s).is_err() {
        return false;
    }
    let services = SERVICES.get().unwrap();
    let probe = apu_probe::Probe::start(services);
    title.native_music = native::requested(services, probe.enabled());
    *CONTROLLER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Controller {
        title,
        runtime: 0,
        stopped: false,
        audio: None,
        monitor: None,
        probe,
        probe_log_ns: 0,
        startup: native::Startup::default(),
    });
    *INPUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(input::Input::default());
    unsafe {
        (*listeners).input.keys = Some(keys);
        (*listeners).input.pad = Some(pad);
        (*listeners).tick = Some(tick);
        (*listeners).shutdown = Some(shutdown);
        (*listeners).overlay = Some(wheel::draw);
    }
    true
}
/// PengVIn ABI 2.5 entry. Initialization stages changes and publishes callbacks only.
/// # Safety
/// Arguments must point to the loader's live tables and NUL-terminated paths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pengvin_mod_v2(
    session: *const Session,
    ini: *const c_char,
    install: *mut Install,
    listeners: *mut Listeners,
) -> bool {
    std::panic::catch_unwind(|| unsafe { initialize(session, ini, install, listeners) })
        .unwrap_or(false)
}
unsafe extern "C" fn keys(held: *const u8, len: usize) {
    let _ = std::panic::catch_unwind(|| {
        if len > 256 || (held.is_null() && len != 0) {
            return;
        }
        let Some(s) = SERVICES.get() else {
            return;
        };
        let held = if len == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(held, len) }
        };
        if let Some(input) = INPUT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            if !s.input.in_view() {
                input.drain(now(), false);
                input.keys(&[], now());
            } else {
                input.keys(held, now());
            }
        }
    });
}
extern "C" fn pad(buttons: u32, _left: f32, _right: f32) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let Some(s) = SERVICES.get() else {
            return;
        };
        if let Some(input) = INPUT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            if !s.input.in_view() {
                input.drain(now(), false);
                input.pad(0, now());
            } else {
                input.pad(buttons, now());
            }
        }
    });
    0
}
extern "C" fn tick(_frame: u32, _dt: f64, player: bool) {
    if std::panic::catch_unwind(|| run_tick(player)).is_err() {
        shutdown();
    }
}
fn run_tick(player: bool) {
    let Some(s) = SERVICES.get() else { return };
    let mut guard = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(c) = guard.as_mut() else { return };
    if c.stopped {
        return;
    }
    if !player || s.natives.script_thread() == 0 {
        c.idle(s);
        return;
    }
    match c.title.register(s) {
        Ok(false) => {
            c.idle(s);
            return;
        }
        Err(error) => {
            c.disable(s, &format!("Spotify Radio: {error}"));
            return;
        }
        Ok(true) => {}
    }
    let (commands, power) = {
        let mut input = INPUT.lock().unwrap_or_else(|e| e.into_inner());
        input
            .as_mut()
            .map(|i| {
                (
                    i.drain(now(), s.input.in_view() && s.paused() == Some(false)),
                    i.power,
                )
            })
            .unwrap_or_default()
    };
    let shortcut = commands
        .iter()
        .rev()
        .find(|v| **v == 6 || **v == 7)
        .map_or(0, |v| v - 5);
    let maintenance_due =
        c.probe.enabled() && backend::now().saturating_sub(c.probe_log_ns) >= 5_000_000_000;
    let probe_due = maintenance_due && c.probe.diagnostics();
    let state = c
        .title
        .sample(s, shortcut, power, probe_due)
        .unwrap_or_else(State::new);
    if c.runtime == 0 && state.flags & VALID != 0 {
        let Some(audio) = audio::Audio::open(s) else {
            c.disable(s, "Spotify Radio: PengVIn audio stream unavailable");
            return;
        };
        let output = audio.output();
        c.audio = Some(audio);
        let mut error = [0i8; 256];
        c.runtime =
            unsafe { spotify_radio_create(s.data.as_ptr(), &output, error.as_mut_ptr(), 256) }
                as usize;
        if c.runtime == 0 {
            c.disable(
                s,
                &format!(
                    "Spotify Radio: {}",
                    unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy()
                ),
            );
            return;
        }
        match Monitor::start(s, c.runtime) {
            Ok(m) => c.monitor = Some(m),
            Err(e) => {
                c.disable(s, &format!("Spotify Radio: pause monitor failed: {e}"));
                return;
            }
        }
    }
    if c.runtime == 0 {
        return;
    }
    unsafe {
        native::route(s, &state);
        spotify_radio_publish(c.runtime as *mut _, &state);
        if state.flags & (SELECTED | POWERED | FOCUSED | PAUSED) == SELECTED | POWERED | FOCUSED {
            for command in commands {
                if command <= 3 && (command > 2 || state.flags & WHEEL != 0) {
                    spotify_radio_command(c.runtime as *mut _, command);
                }
            }
        }
        let mut info = Info::default();
        let info = (spotify_radio_info(c.runtime as *mut _, &mut info) == 0).then_some(info);
        // PipeWire routing/render status for the diagnostic, captured before the
        // Info is moved into the publishers below.
        let render = info.as_ref().map(|i| {
            (
                i.routed,
                i.playing,
                i.captured,
                i.rendered,
                i.underruns,
                i.overruns,
            )
        });
        if c.probe.diagnostics() {
            c.startup.sample(s, &state, info.as_ref());
        }
        wheel::publish(c.runtime as *mut _, info.as_ref(), state.flags);
        metadata::publish(info, state.flags);
        if maintenance_due {
            c.probe_log_ns = backend::now();
            native::save_if_live(s);
        }
        if probe_due {
            native::report(s);
            apu_probe_log(c, s, &state, render);
        }
    }
}
/// Emits a compact periodic diagnostic correlating the APU PCM tap activity with
/// the native radio state (selected/custom station, powered, on-foot table radio
/// via spatial `source`) and the PipeWire routing/render status. Throttled to one
/// line every ~5 seconds; a no-op when the tap is unavailable.
fn apu_probe_log(
    c: &mut Controller,
    s: &Services,
    state: &State,
    render: Option<(u32, u32, u64, u64, u64, u64)>,
) {
    let snap = c.probe.snapshot();
    // Separate OUR custom-station identity from the native receiver state.
    let selected = state.flags & SELECTED != 0;
    let powered = state.flags & POWERED != 0;
    let table = state.flags & TABLE_RADIO != 0;
    let native = match c.title.last_table {
        Some(obs) => {
            let station = match obs.station_key {
                Some(k) if obs.is_custom => format!("custom(key={k:#x})"),
                Some(k) if k == title::STATION_KEY => format!("custom(key={k:#x})"),
                Some(k) => format!("stock(key={k:#x})"),
                None => "off/none".to_string(),
            };
            let power = match obs.power {
                Some(1) => "on",
                Some(0) => "off",
                Some(_) => "other",
                None => "unreadable",
            };
            // Report each decoded handle's status (pool/index/generation when
            // decodable). A "valid" handle means the slot resolves with a
            // matching generation; it is NOT asserted to be the music PCM voice.
            let handle = |h: &title::HandleStatus| -> String {
                use title::HandleStatus::*;
                match h {
                    Unreadable => "unreadable".into(),
                    Empty => "empty".into(),
                    Unverifiable {
                        pool,
                        index,
                        generation,
                    } => {
                        format!("unverifiable(p={pool} i={index} g={generation:#x})")
                    }
                    Stale {
                        pool,
                        index,
                        generation,
                    } => {
                        format!("stale(p={pool} i={index} g={generation:#x})")
                    }
                    Valid {
                        pool,
                        index,
                        generation,
                    } => {
                        format!("valid(p={pool} i={index} g={generation:#x})")
                    }
                }
            };
            let level = |v: Option<f32>| v.map_or_else(|| "?".into(), |x| format!("{x:.4}"));
            let vol = level(obs.volume_39c);
            let outside = level(obs.exterior_input);
            let inside = level(obs.interior_input);
            let db = level(obs.exterior_db);
            let [vt98, vt138, vta8, vtb0] = obs
                .setup_rvas
                .map(|r| r.map_or_else(|| "?".into(), |v| format!("{v:#x}")));
            let profile = obs
                .profile_1c8
                .map(|p| format!("{p:#x}"))
                .unwrap_or_else(|| "null".into());
            let desc = format!(
                "count={} first_ref={} first_flags={}",
                obs.desc_count.map_or("?".into(), |c| c.to_string()),
                obs.first_ref.map_or("none".into(), |r| format!("{r:#x}")),
                obs.first_flags.map_or("none".into(), |f| format!("{f:#x}")),
            );
            let ptr = |p: Option<usize>| p.map_or_else(|| "null".into(), |v| format!("{v:#x}"));
            // Raw fields 0x1834010 touches, reported without semantic labels.
            // Readable null prints 0x0; unreadable prints "unreadable".
            let raw = |v: Option<u64>| v.map_or_else(|| "unreadable".into(), |x| format!("{x:#x}"));
            let fields = format!(
                "f3e8={} f410={} f410_e0={} f410_100={}",
                raw(obs.field_3e8),
                raw(obs.field_410),
                raw(obs.field_410_e0),
                raw(obs.field_410_100),
            );
            // Live +0x338 sound object: its vtable RVA and method RVAs (+0x00,
            // +0x10, +0x18). No method is ever called.
            let sound_obj = match obs.sound_object {
                title::SoundObject::NoHandle => "no-handle".to_string(),
                title::SoundObject::Unreadable => "unreadable".to_string(),
                title::SoundObject::Recycled => "recycled".to_string(),
                title::SoundObject::Resolved {
                    object,
                    vtable_rva,
                    vm0_rva,
                    vm10_rva,
                    vm18_rva,
                    candidate: link,
                } => format!(
                    "obj={object:#x} vt={} vm0={} vm10={} vm18={} idx21c={} candidate={} ovt={} dvt={} lane={} channels={}",
                    ptr(vtable_rva),
                    ptr(vm0_rva),
                    ptr(vm10_rva),
                    ptr(vm18_rva),
                    link.index.map_or_else(|| "?".into(), |v| v.to_string()),
                    link.status,
                    ptr(link.owner_vt),
                    ptr(link.decoder_vt),
                    link.lane.map_or_else(|| "?".into(), |v| v.to_string()),
                    link.channels.map_or_else(|| "?".into(), |v| v.to_string()),
                ),
            };
            format!(
                "station={station} power={power} custom_ptr={} sound338={} sound340={} sound348={} vol39c={vol} profile1c8={profile} desc=[{desc}] fields=[{fields}] soundobj=[{sound_obj}] ext3cc={outside} int3d0={inside} ext_db={db} vt98={vt98} vt138={vt138} vta8={vta8} vtb0={vtb0} mod_gain={:.3} game_gain={:.3}",
                obs.is_custom,
                handle(&obs.sound_338),
                handle(&obs.sound_340),
                handle(&obs.sound_348),
                state.receiver_volume,
                state.radio_volume,
            )
        }
        None => "no-nearby-receiver".to_string(),
    };
    let render = match render {
        Some((routed, playing, captured, rendered, under, over)) => format!(
            "routed={routed} playing={playing} captured={captured} rendered={rendered} under={under} over={over}"
        ),
        None => "unavailable".to_string(),
    };
    // Count how many active ids carried stereo, sustained mono, or a mixed
    // mono+stereo window this interval, so a glance shows channel makeup.
    let stereo_ids = snap.active.iter().filter(|s| s.has_stereo()).count();
    let mono_ids = snap.active.iter().filter(|s| s.sustained_mono()).count();
    let mixed_ids = snap.active.iter().filter(|s| s.mixed()).count();
    // Header line: totals, true interval overflow, channel makeup, native and
    // custom identity, PipeWire render. One line regardless of id count.
    s.host.log(&format!(
        "Spotify Radio: apu-probe/v2 total_calls={} total_frames={} overflow={} active_ids={} (stereo={stereo_ids} mono={mono_ids} mixed={mixed_ids}) | custom: selected={} powered={} table={} station_ptr={:#x} | native_table: {} | pipewire: {}",
        snap.total_calls,
        snap.total_frames,
        snap.overflow_calls,
        snap.active_ids,
        selected,
        powered,
        table,
        c.title.station,
        native,
        render,
    ));
    // Per-id rows, chunked so no single line is large. Covers EVERY active id so
    // phases can be compared, capped at a generous bound to avoid runaway spam.
    const PER_ROW: usize = 6;
    const MAX_IDS: usize = 192;
    let shown = snap.active.len().min(MAX_IDS);
    for (chunk_no, chunk) in snap.active[..shown].chunks(PER_ROW).enumerate() {
        let mut row = String::new();
        for st in chunk {
            if !row.is_empty() {
                row.push(' ');
            }
            let kind = if st.mixed() {
                "mix"
            } else if st.has_stereo() {
                "st"
            } else {
                "mo"
            };
            row.push_str(&format!(
                "[id={} {kind} c={}/{} f={}/{} meanE={} peak={}]",
                st.stream_id,
                st.mono_calls,
                st.stereo_calls,
                st.mono_frames,
                st.stereo_frames,
                st.mean_energy_u,
                st.peak_milli,
            ));
        }
        s.host.log(&format!(
            "Spotify Radio: apu-probe/v2 ids[{chunk_no}]: {row}"
        ));
    }
    if snap.active.len() > MAX_IDS {
        s.host.log(&format!(
            "Spotify Radio: apu-probe/v2 ids truncated: {} more active",
            snap.active.len() - MAX_IDS
        ));
    }
    if c.title.last_table.is_some() {
        let owners = s.stereo_owners().map_or_else(
            || "unavailable".into(),
            |pairs| {
                let sample = pairs
                    .iter()
                    .take(32)
                    .map(|(index, lane)| format!("{index}:{lane}"))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("count={} index:lane=[{sample}]", pairs.len())
            },
        );
        s.host.log(&format!(
            "Spotify Radio: apu-probe/v2 stereo-owners {owners}"
        ));
    }
}
extern "C" fn shutdown() {
    let _ = std::panic::catch_unwind(|| {
        title::HOOK_GATE.store(0, Ordering::Release);
        let _hooks = LIFETIME.write().unwrap_or_else(|e| e.into_inner());
        let controller = CONTROLLER.lock().unwrap_or_else(|e| e.into_inner()).take();
        // A tick already holding CONTROLLER may have enabled the gate while
        // shutdown waited. With the controller removed no tick can re-enable it.
        title::HOOK_GATE.store(0, Ordering::Release);
        *INPUT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        native::stop();
        if let Some(mut c) = controller {
            c.monitor.take();
            if c.runtime != 0 {
                unsafe { spotify_radio_destroy(c.runtime as *mut _) };
                c.runtime = 0;
            }
            if let Some(s) = SERVICES.get() {
                c.title.restore(s);
            }
        }
    });
}
#[cfg(test)]
mod tests;
