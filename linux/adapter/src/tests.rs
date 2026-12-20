use super::*;
use pengvin_mod::hud::Panel;
use std::{cell::RefCell, collections::BTreeMap, mem::MaybeUninit};
thread_local! {
    static MEMORY: RefCell<BTreeMap<usize,u8>> = RefCell::default();
    pub(super) static CHANGE_AFTER_READ: RefCell<Option<(usize, u32)>> = const { RefCell::new(None) };
}
pub(super) static TEST_LOCK: Mutex<()> = Mutex::new(());
const BASE: usize = 0x140000000;
unsafe extern "C" fn read(address: usize, out: *mut u8, len: usize) -> bool {
    MEMORY.with(|m| {
        let mut m = m.borrow_mut();
        for i in 0..len {
            let Some(v) = m.get(&(address + i)) else {
                return false;
            };
            unsafe { *out.add(i) = *v };
        }
        CHANGE_AFTER_READ.with(|change| {
            let mut change = change.borrow_mut();
            if let Some((at, value)) = *change
                && address == at
            {
                for (i, byte) in value.to_le_bytes().iter().enumerate() {
                    m.insert(at + i, *byte);
                }
                *change = None;
            }
        });
        true
    })
}
unsafe extern "C" fn log(_: usize, _: *const u8, _: usize) {}
unsafe extern "C" fn show(_: usize, _: *const Panel) {}
unsafe extern "C" fn resolve(_: *const u8, _: usize) -> u64 {
    1
}
unsafe extern "C" fn invoke(_: u64, _: *const u64, _: usize, _: *mut u64) -> bool {
    panic!("native outside valid title tick")
}
unsafe extern "C" fn invoke16(_: u64, _: *const u64, _: usize, _: *mut u64) -> bool {
    false
}
extern "C" fn exists(_: u64) -> bool {
    true
}
extern "C" fn script_thread() -> usize {
    0
}
unsafe extern "C" fn write(_: usize, _: *const u8, _: usize) -> bool {
    panic!("write during init")
}
extern "C" fn readable(_: usize, _: usize) -> bool {
    false
}
unsafe extern "C" fn win64(_: usize, _: *const u64, _: usize, _: *mut u64, _: *mut u32) -> bool {
    panic!("Win64 call during init")
}
unsafe extern "C" fn scan(_: usize, _: usize, _: *const u8, _: usize) -> usize {
    0
}
extern "C" fn tid() -> u32 {
    0
}
extern "C" fn block(_: u32) {}
unsafe extern "C" fn pad_state(_: *mut pengvin_mod::session::Pad) -> bool {
    false
}
extern "C" fn in_view() -> bool {
    true
}
unsafe extern "C" fn subscribe(_: usize, _: pengvin_mod::session::KeyEdgeFn, _: usize) -> u64 {
    0
}
unsafe extern "C" fn unsubscribe(_: usize, _: u64) -> bool {
    true
}
unsafe extern "C" fn stage(
    context: *mut std::ffi::c_void,
    _: usize,
    _: *const u8,
    _: usize,
    _: *const u8,
    _: *const pengvin_mod::Hook,
) -> bool {
    unsafe { *(context as *const bool) }
}
pub(super) fn put(at: usize, bytes: &[u8]) {
    MEMORY.with(|m| {
        let mut m = m.borrow_mut();
        for (i, v) in bytes.iter().enumerate() {
            m.insert(at + i, *v);
        }
    });
}
unsafe extern "C" fn stage_ex(
    context: *mut std::ffi::c_void,
    _: usize,
    _: *const u8,
    _: usize,
    _: *const pengvin_mod::hooks::HookEx,
) -> bool {
    unsafe { *(context as *const bool) }
}
unsafe extern "C" fn stream_open(_: usize, _: u32, _: u16, _: f32) -> u32 {
    0
}
unsafe extern "C" fn stream_write(_: usize, _: u32, _: *const f32, _: usize) -> usize {
    0
}
unsafe extern "C" fn stream_queued(_: usize, _: u32) -> usize {
    0
}
unsafe extern "C" fn stream_volume(_: usize, _: u32, _: f32) {}
unsafe extern "C" fn stream_close(_: usize, _: u32) {}
unsafe extern "C" fn stream_pause(_: usize, _: u32, _: bool) -> bool {
    true
}
unsafe extern "C" fn stream_flush(_: usize, _: u32) -> bool {
    true
}
unsafe extern "C" fn clip_file(_: usize, _: u32, _: *const c_char, _: f32) -> bool {
    false
}
unsafe extern "C" fn clip_pcm(
    _: usize,
    _: u32,
    _: u32,
    _: u16,
    _: *const f32,
    _: usize,
    _: f32,
) -> bool {
    false
}
unsafe extern "C" fn listener(_: usize, _: f32, _: f32, _: f32, _: f32) {}
unsafe extern "C" fn spatial_play(
    _: usize,
    _: *const f32,
    _: usize,
    _: u32,
    _: u16,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) -> u32 {
    0
}
unsafe extern "C" fn spatial_move(_: usize, _: u32, _: f32, _: f32, _: f32) -> bool {
    false
}
unsafe extern "C" fn spatial_volume(_: usize, _: u32, _: f32) -> bool {
    false
}
fn audio_api() -> AudioV25 {
    AudioV25 {
        ctx: 0,
        stream_pause,
        stream_flush,
        clip_play_file_slot: clip_file,
        clip_play_pcm_slot: clip_pcm,
        clip_volume_slot: stream_volume,
        clip_stop_slot: stream_close,
        clip_is_playing_slot: stream_flush,
        spatial_set_listener: listener,
        spatial_play_at: spatial_play,
        spatial_move_voice: spatial_move,
        spatial_set_volume: spatial_volume,
        spatial_set_filter: spatial_volume,
        spatial_stop_voice: stream_flush,
        spatial_is_playing: stream_flush,
    }
}
fn streams_api() -> Streams {
    unsafe {
        Streams::new(
            0,
            stream_open,
            stream_write,
            stream_queued,
            stream_volume,
            stream_close,
        )
    }
}
// World extension doubles for tests. `world_get_all` reports no entities so the
// on-foot table-radio scan finds nothing and the existing expectations hold.
extern "C" fn world_filter_register(_: pengvin_mod::session::ScriptStartFilterFn, _: usize) -> u64 {
    0
}
extern "C" fn world_unregister(_: u64) -> bool {
    false
}
extern "C" fn world_set_bare(_: usize, _: bool) {}
unsafe extern "C" fn world_command_register(
    _: *const u8,
    _: usize,
    _: pengvin_mod::session::CommandFn,
    _: usize,
) -> u64 {
    0
}
extern "C" fn world_farewell_register(_: pengvin_mod::session::FarewellFn, _: usize) -> u64 {
    0
}
unsafe extern "C" fn world_get_all_none(_: u32, _: *mut [u64; 2], _: usize) -> usize {
    0
}
extern "C" fn world_entity_ptr(_: u64, _: u64) -> usize {
    0
}
unsafe extern "C" fn world_vfs_register(
    _: *const u8,
    _: usize,
    _: u64,
    _: *const u8,
    _: usize,
) -> u64 {
    0
}
extern "C" fn world_pre_upscale_register(
    _: pengvin_mod::session::PreUpscaleHookFn,
    _: usize,
) -> u64 {
    0
}
fn world_api() -> WorldExt {
    WorldExt {
        ctx: 0,
        register_script_start_filter: world_filter_register,
        unregister_script_start_filter: world_unregister,
        set_bare_content: world_set_bare,
        register_command: world_command_register,
        unregister_command: world_unregister,
        register_farewell: world_farewell_register,
        unregister_farewell: world_unregister,
        world_get_all: world_get_all_none,
        entity_ptr: world_entity_ptr,
        vfs_register_override: world_vfs_register,
        vfs_unregister_override: world_unregister,
        register_pre_upscale: world_pre_upscale_register,
        unregister_pre_upscale: world_unregister,
    }
}
// APU PCM tap doubles. register returns a fixed non-zero handle so the probe
// reports enabled; the callback is never invoked in unit tests.
unsafe extern "C" fn apu_register(_: usize, _: pengvin_mod::session::PcmTapFn, _: usize) -> u64 {
    1
}
unsafe extern "C" fn apu_unregister(_: usize, _: u64) -> bool {
    true
}
fn apu_api() -> ApuTap {
    unsafe { ApuTap::new(0, apu_register, apu_unregister) }
}
fn layout() {
    put(
        BASE + 0x4ffe10,
        &[
            0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xc8, 0xf7, 0xd0, 0xa9, 0xff, 0xff, 0x3f, 0,
        ],
    );
    for (r, b) in title::SIGNATURES {
        put(BASE + r, b)
    }
    for (r, b) in [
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
            0xb853b0,
            &[
                0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0xb9, 0x90, 1, 0, 0,
            ][..],
        ),
        (
            0xb84d20,
            &[
                0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0xe8, 0x23, 0x03, 0, 0,
            ][..],
        ),
    ] {
        put(BASE + r, b)
    }
    put(
        BASE + 0x61a2c90 + 0x168,
        &((BASE + 0x22b8850) as u64).to_le_bytes(),
    );
}
#[test]
fn entry_rejects_short_tables_and_unknown_layouts_and_retains_only_owned_callbacks() {
    let _guard = TEST_LOCK.lock().unwrap();
    let path = std::env::temp_dir().join(format!("radio-adapter-{}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(path.clone());
    let ini = CString::new(path.join("libspotify-radio.ini").to_str().unwrap()).unwrap();
    let data = CString::new(path.to_str().unwrap()).unwrap();
    let mut table = MaybeUninit::<Session>::uninit();
    let session = table.as_mut_ptr();
    let mut listeners = Listeners {
        size: size_of::<Listeners>() as u32,
        ..Listeners::default()
    };
    let mut accept = false;
    let mut install =
        unsafe { Install::with_ex((&mut accept as *mut bool).cast(), stage, stage_ex) };
    unsafe {
        ptr::addr_of_mut!((*session).size).write(SESSION_NEEDED as u32);
        ptr::addr_of_mut!((*session).major).write(2);
        ptr::addr_of_mut!((*session).minor).write(5);
        ptr::addr_of_mut!((*session).host)
            .write(Host::new(BASE, 0x0b06d000, 1794606036, 0, read, log, show));
        ptr::addr_of_mut!((*session).host_ext).write(HostExt {
            write,
            is_readable: readable,
            call_win64: win64,
            find_pattern: scan,
            title_tls_block: script_thread,
            win32_tid: tid,
        });
        ptr::addr_of_mut!((*session).natives_ext).write(NativesExt::new(
            exists,
            invoke16,
            script_thread,
        ));
        ptr::addr_of_mut!((*session).input_ext).write(InputExt::new(
            0,
            block,
            pad_state,
            in_view,
            subscribe,
            unsubscribe,
        ));
        ptr::addr_of_mut!((*session).resolve).write(resolve);
        ptr::addr_of_mut!((*session).invoke).write(invoke);
        ptr::addr_of_mut!((*session).data_dir).write(data.as_ptr());
        ptr::addr_of_mut!((*session).streams).write(streams_api());
        ptr::addr_of_mut!((*session).audio_v25).write(audio_api());
        ptr::addr_of_mut!((*session).world_ext).write(world_api());
        ptr::addr_of_mut!((*session).apu).write(apu_api());
        for (size, major, minor, lsize) in [
            (0, 2, 5, LISTENERS_NEEDED),
            (SESSION_NEEDED - 1, 2, 5, LISTENERS_NEEDED),
            (SESSION_NEEDED, 1, 5, LISTENERS_NEEDED),
            (SESSION_NEEDED, 2, 4, LISTENERS_NEEDED),
            (SESSION_NEEDED, 2, 5, LISTENERS_NEEDED - 1),
        ] {
            (*session).size = size as u32;
            (*session).major = major;
            (*session).minor = minor;
            listeners.size = lsize as u32;
            assert!(!pengvin_mod_v2(
                session,
                ini.as_ptr(),
                &mut install,
                &mut listeners
            ));
            assert!(listeners.tick.is_none() && listeners.shutdown.is_none());
        }
        (*session).size = SESSION_NEEDED as u32;
        (*session).major = 2;
        (*session).minor = 5;
        listeners.size = LISTENERS_NEEDED as u32;
        // Correct image identifiers without matching code must not activate.
        assert!(!pengvin_mod_v2(
            session,
            ini.as_ptr(),
            &mut install,
            &mut listeners
        ));
        layout();
        assert!(!pengvin_mod_v2(
            session,
            ini.as_ptr(),
            &mut install,
            &mut listeners
        )); // staged hook refused
        assert!(SERVICES.get().is_none() && listeners.tick.is_none());
        accept = true;
        std::hint::black_box(accept);
        assert!(pengvin_mod_v2(
            session,
            ini.as_ptr(),
            &mut install,
            &mut listeners
        ));
        // Destroy init-only source contents. Ticks/input/shutdown must use copied services.
        ptr::write_bytes(session.cast::<u8>(), 0, size_of::<Session>());
        drop(ini);
        drop(data);
        let tick = listeners.tick.unwrap();
        let stop = listeners.shutdown.unwrap();
        let keys = listeners.input.keys.unwrap();
        {
            let transient = [76u8];
            keys(transient.as_ptr(), transient.len());
        }
        assert_eq!(
            INPUT.lock().unwrap().as_mut().unwrap().drain(now(), true),
            vec![1]
        );
        tick(1, 0.016, false);
        tick(2, 0.016, true); // no script thread; must not start audio
        assert_eq!(CONTROLLER.lock().unwrap().as_ref().unwrap().runtime, 0);
        stop();
        stop();
        tick(3, 0.016, true);
        keys(ptr::null(), 0);
        assert!(CONTROLLER.lock().unwrap().is_none());
        assert_eq!(title::HOOK_GATE.load(Ordering::Acquire), 0);
    }
}

thread_local! { static FAIL_WRITE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
const MANAGER: usize = BASE + 0x20000;
thread_local! { static EXPECTED_ORDER: std::cell::Cell<u32> = const { std::cell::Cell::new(24000) }; }
thread_local! { static REORDER_ON_LOCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
const NEW_STATION: usize = BASE + 0x30000;
unsafe extern "C" fn registry_write(at: usize, data: *const u8, len: usize) -> bool {
    if FAIL_WRITE.with(|failure| {
        if failure.get() == at {
            failure.set(0);
            true
        } else {
            false
        }
    }) {
        return false;
    }
    put(at, unsafe { std::slice::from_raw_parts(data, len) });
    true
}
unsafe extern "C" fn registry_resolve(name: *const u8, len: usize) -> u64 {
    match unsafe { std::slice::from_raw_parts(name, len) } {
        b"AUDIO::GET_NUM_UNLOCKED_RADIO_STATIONS" => 1,
        b"AUDIO::GET_PLAYER_RADIO_STATION_INDEX" => 2,
        _ => 3,
    }
}
unsafe extern "C" fn registry_invoke(hash: u64, _: *const u64, _: usize, out: *mut u64) -> bool {
    // Registration must work even with a stock station playing.
    unsafe {
        *out = if hash == 1 { 22 } else { 20 };
    }
    true
}
unsafe extern "C" fn registry_call(
    at: usize,
    args: *const u64,
    len: usize,
    out: *mut u64,
    _: *mut u32,
) -> bool {
    let args = unsafe { std::slice::from_raw_parts(args, len) };
    unsafe {
        *out = 0;
    }
    match at - BASE {
        0x4b40 => {
            if REORDER_ON_LOCK.with(|v| v.replace(false)) {
                unlock(&registry_services(), 23, 0);
            }
        }
        0x4d9dab0 => {}
        0x4f97130 => {
            assert_eq!(args, &[0x660]);
            unsafe {
                *out = NEW_STATION as u64;
            }
        }
        0x1984410 => {
            assert_eq!(args[0], NEW_STATION as u64);
            let descriptor = unsafe { std::slice::from_raw_parts(args[1] as *const u8, 80) };
            assert_eq!(
                u32::from_le_bytes(descriptor[8..12].try_into().unwrap()),
                title::STATION_KEY
            );
            assert_eq!(
                u32::from_le_bytes(descriptor[1..5].try_into().unwrap()) & 0x3c,
                0
            );
            assert_eq!(
                u32::from_le_bytes(descriptor[12..16].try_into().unwrap()),
                EXPECTED_ORDER.with(|v| v.get())
            );
            if EXPECTED_ORDER.with(|v| v.get()) == 24001 {
                assert_eq!(&descriptor[0x3c..0x40], &1u32.to_le_bytes());
                put(NEW_STATION + 0x360, &args[1].to_le_bytes());
                put(NEW_STATION + 0x651, &[0]);
            } else {
                assert_eq!(&descriptor[0x3c..0x40], &[0; 4]);
            }
        }
        0x242ecb0 => assert_eq!(args, &[NEW_STATION as u64]),
        _ => panic!("unexpected title call {at:x}"),
    }
    true
}
pub(super) fn registry_services() -> Services {
    Services {
        host: unsafe { Host::new(BASE, 0x0b06d000, 1794606036, 0, read, log, show) },
        memory: HostExt {
            write: registry_write,
            is_readable: readable,
            call_win64: registry_call,
            find_pattern: scan,
            title_tls_block: script_thread,
            win32_tid: tid,
        },
        natives: unsafe { NativesExt::new(exists, invoke16, script_thread) },
        input: unsafe { InputExt::new(0, block, pad_state, in_view, subscribe, unsubscribe) },
        streams: streams_api(),
        audio: audio_api(),
        world: world_api(),
        apu: apu_api(),
        resolve: registry_resolve,
        invoke: registry_invoke,
        data: CString::new("unused").unwrap(),
    }
}
fn registry_fixture() -> Vec<u8> {
    layout();
    put(BASE + 0xab5cdf8, &(MANAGER as u64).to_le_bytes());
    put(MANAGER + 0x840, &141u32.to_le_bytes());
    put(MANAGER + 0x964, &22u32.to_le_bytes());
    let mut table = Vec::new();
    for i in 0..141 {
        let station = BASE + 0x40000 + i * 0x1000;
        let data = station + 0x800;
        table.extend_from_slice(&(station as u64).to_le_bytes());
        put(station + 0x360, &(data as u64).to_le_bytes());
        let mut descriptor = [0u8; 80];
        descriptor[0] = 0x10;
        descriptor[1] = if i < 22 { 0 } else { 0x10 };
        let key = match i {
            20 => title::WKTT_KEY,
            140 => 0xc774fde1,
            _ => i as u32 + 1,
        };
        descriptor[8..12].copy_from_slice(&key.to_le_bytes());
        descriptor[12..16].copy_from_slice(&((i as u32 + 2) * 1000).to_le_bytes());
        put(data, &descriptor);
    }
    table.extend_from_slice(&0u64.to_le_bytes());
    put(MANAGER + 0x40, &table);
    table
}
#[test]
fn station_adds_broadcast_preserves_wktt_and_restores_registry() {
    let _guard = TEST_LOCK.lock().unwrap();
    let original = registry_fixture();
    let s = registry_services();
    let mut title = title::Title::validate(&s).unwrap();
    assert_eq!(title.register(&s), Ok(true));
    assert_eq!(s.u32(MANAGER + 0x840), Some(142));
    assert_eq!(s.u32(MANAGER + 0x964), Some(23));
    let mut actual = vec![0; original.len()];
    s.bytes(MANAGER + 0x40, &mut actual).unwrap();
    assert_eq!(&actual[..22 * 8], &original[..22 * 8]);
    assert_eq!(&actual[23 * 8..], &original[22 * 8..141 * 8]);
    assert_eq!(s.ptr(MANAGER + 0x40 + 22 * 8), Some(NEW_STATION));
    assert_eq!(title.register(&s), Ok(true)); // no duplicate station
    title.restore(&s);
    s.bytes(MANAGER + 0x40, &mut actual).unwrap();
    assert_eq!(actual, original);
    assert_eq!(s.u32(MANAGER + 0x840), Some(141));
    assert_eq!(s.u32(MANAGER + 0x964), Some(22));
}
#[test]
fn failed_station_publication_rolls_back_each_write() {
    let _guard = TEST_LOCK.lock().unwrap();
    for at in [MANAGER + 0x40, MANAGER + 0x840, MANAGER + 0x964] {
        let original = registry_fixture();
        let s = registry_services();
        let mut title = title::Title::validate(&s).unwrap();
        FAIL_WRITE.with(|failure| failure.set(at));
        assert!(title.register(&s).is_err());
        let mut actual = vec![0; original.len()];
        s.bytes(MANAGER + 0x40, &mut actual).unwrap();
        assert_eq!(actual, original);
        assert_eq!(s.u32(MANAGER + 0x840), Some(141));
        assert_eq!(s.u32(MANAGER + 0x964), Some(22));
    }
}
#[test]
fn station_shutdown_does_not_overwrite_another_mods_registry() {
    let _guard = TEST_LOCK.lock().unwrap();
    registry_fixture();
    let s = registry_services();
    let mut title = title::Title::validate(&s).unwrap();
    title.register(&s).unwrap();
    put(MANAGER + 0x40 + 22 * 8, &1234u64.to_le_bytes());
    title.restore(&s);
    assert_eq!(s.ptr(MANAGER + 0x40 + 22 * 8), Some(1234));
    assert_eq!(s.u32(MANAGER + 0x840), Some(142));
}

#[test]
fn native_radio_volume_tracks_radio_and_master_sliders_and_rejects_invalid_reads() {
    let s = registry_services();
    MEMORY.with(|m| m.borrow_mut().clear());
    assert_eq!(s.radio_volume(), None);
    for radio in 0u32..=10 {
        for master in 0u32..=10 {
            put(BASE + 0x9f15e98, &radio.to_le_bytes());
            put(BASE + 0x9f15eac, &master.to_le_bytes());
            let gain = s.radio_volume().unwrap();
            assert!((gain - (radio * master) as f32 / 100.).abs() < 0.000001);
        }
    }
    put(BASE + 0x9f15e98, &11u32.to_le_bytes());
    assert_eq!(s.radio_volume(), None);
    put(BASE + 0x9f15e98, &10u32.to_le_bytes());
    put(BASE + 0x9f15eac, &u32::MAX.to_le_bytes());
    assert_eq!(s.radio_volume(), None);
    MEMORY.with(|m| {
        m.borrow_mut().remove(&(BASE + 0x9f15eac));
    });
    assert_eq!(s.radio_volume(), None);
}

fn table(s: &Services, manager: usize) -> Vec<u8> {
    let mut bytes = vec![0; 142 * 8];
    s.bytes(manager + 0x40, &mut bytes).unwrap();
    bytes
}
fn unlock(s: &Services, slot: usize, destination: usize) {
    let mut bytes = table(s, MANAGER);
    let station: [u8; 8] = bytes[slot * 8..(slot + 1) * 8].try_into().unwrap();
    bytes.copy_within(destination * 8..slot * 8, (destination + 1) * 8);
    bytes[destination * 8..(destination + 1) * 8].copy_from_slice(&station);
    put(MANAGER + 0x40, &bytes);
    put(
        MANAGER + 0x964,
        &(s.u32(MANAGER + 0x964).unwrap() + 1).to_le_bytes(),
    );
}
#[test]
fn native_music_uses_worldwide_even_after_a_higher_order_unlock() {
    let _guard = TEST_LOCK.lock().unwrap();
    registry_fixture();
    let s = registry_services();
    let station = s.ptr(MANAGER + 0x40 + 21 * 8).unwrap();
    let data = s.ptr(station + 0x360).unwrap();
    put(data + 8, &0xacbc6409u32.to_le_bytes());
    put(data + 0x3c, &1u32.to_le_bytes());
    put(data + 80, &[0; 4]);
    unlock(&s, 22, 0);
    EXPECTED_ORDER.with(|v| v.set(24001));
    let mut title = title::Title::validate(&s).unwrap();
    title.native_music = true;
    assert_eq!(title.register(&s), Ok(true));
    assert!(title.native_music && crate::native::is_active());
    assert_eq!(s.u32(data + 8), Some(0xacbc6409));
    assert_eq!(s.u32(data + 12), Some(23000));
    crate::native::stop();
    title.restore(&s);
    EXPECTED_ORDER.with(|v| v.set(24000));
}

#[test]
fn secret_unlocks_preserve_registration_and_live_cleanup() {
    let _guard = TEST_LOCK.lock().unwrap();
    for secrets in [1, 3] {
        registry_fixture();
        let s = registry_services();
        for i in 0..secrets {
            unlock(&s, 22 + i, 0);
        }
        EXPECTED_ORDER.with(|v| v.set((24 + secrets as u32) * 1000));
        let mut title = title::Title::validate(&s).unwrap();
        assert_eq!(title.register(&s), Ok(true));
        assert_eq!(s.u32(MANAGER + 0x964), Some(23 + secrets as u32));
        // A later unlock sorts before Spotify, moving both Spotify and WKTT.
        unlock(&s, 23 + secrets, 0);
        let mut expected = table(&s, MANAGER);
        let spotify = 23 + secrets;
        assert_eq!(s.ptr(MANAGER + 0x40 + spotify * 8), Some(title.station));
        assert_eq!(title.register(&s), Ok(true));
        expected.copy_within((spotify + 1) * 8..142 * 8, spotify * 8);
        expected[141 * 8..].fill(0);
        title.restore(&s);
        assert_eq!(table(&s, MANAGER), expected);
        assert_eq!(s.u32(MANAGER + 0x964), Some(23 + secrets as u32));
    }
    EXPECTED_ORDER.with(|v| v.set(24000));
}
#[test]
fn unlocked_silent_template_and_save_rebuilds_are_supported_with_bounded_allocations() {
    let _guard = TEST_LOCK.lock().unwrap();
    registry_fixture();
    let s = registry_services();
    let mut title = title::Title::validate(&s).unwrap();
    for attempt in 0..8 {
        registry_fixture();
        unlock(&s, 140, 0);
        // Unlocked template may either retain its hidden flag or clear it.
        if attempt % 2 == 0 {
            let station = s.ptr(MANAGER + 0x40).unwrap();
            let data = s.ptr(station + 0x360).unwrap();
            put(data + 1, &0u32.to_le_bytes());
        }
        EXPECTED_ORDER.with(|v| v.set(143000));
        assert_eq!(title.register(&s), Ok(true));
        assert_eq!(title.register(&s), Ok(true));
    }
    registry_fixture();
    assert_eq!(
        title.register(&s),
        Err("station allocation limit reached (8 per session)")
    );
    assert_eq!(s.u32(MANAGER + 0x840), Some(141));
    assert_eq!(title::HOOK_GATE.load(Ordering::Acquire), 0);
    EXPECTED_ORDER.with(|v| v.set(24000));
}
#[test]
fn replacement_manager_and_incomplete_load_recover() {
    let _guard = TEST_LOCK.lock().unwrap();
    registry_fixture();
    let s = registry_services();
    let mut title = title::Title::validate(&s).unwrap();
    title.register(&s).unwrap();
    put(BASE + 0xab5cdf8, &0u64.to_le_bytes());
    assert_eq!(title.register(&s), Ok(false));
    assert_eq!(title::HOOK_GATE.load(Ordering::Acquire), 0);
    registry_fixture();
    let replacement = MANAGER + 0x2000;
    put(replacement + 0x40, &table(&s, MANAGER));
    put(replacement + 0x840, &141u32.to_le_bytes());
    put(replacement + 0x964, &0u32.to_le_bytes());
    put(BASE + 0xab5cdf8, &(replacement as u64).to_le_bytes());
    assert_eq!(title.register(&s), Ok(false));
    put(replacement + 0x964, &22u32.to_le_bytes());
    assert_eq!(title.register(&s), Ok(true));
    assert_eq!(title.manager, replacement);
    title.restore(&s);
    assert_eq!(s.u32(replacement + 0x964), Some(22));
}
#[test]
fn removal_failures_restore_live_registry() {
    let _guard = TEST_LOCK.lock().unwrap();
    for at in [MANAGER + 0x40, MANAGER + 0x840, MANAGER + 0x964] {
        registry_fixture();
        let s = registry_services();
        let mut title = title::Title::validate(&s).unwrap();
        title.register(&s).unwrap();
        unlock(&s, 23, 0);
        let before = table(&s, MANAGER);
        FAIL_WRITE.with(|failure| failure.set(at));
        title.restore(&s);
        assert_eq!(table(&s, MANAGER), before);
        assert_eq!(s.u32(MANAGER + 0x840), Some(142));
        assert_eq!(s.u32(MANAGER + 0x964), Some(24));
    }
}
#[test]
fn invalid_counts_and_conflicting_station_identity_are_rejected() {
    let _guard = TEST_LOCK.lock().unwrap();
    for (total, unlocked) in [(141, 142), (143, 23), (140, 22), (142, 23)] {
        registry_fixture();
        let s = registry_services();
        let mut title = title::Title::validate(&s).unwrap();
        put(MANAGER + 0x840, &(total as u32).to_le_bytes());
        put(MANAGER + 0x964, &(unlocked as u32).to_le_bytes());
        assert!(title.register(&s).is_err());
    }
    registry_fixture();
    let s = registry_services();
    let station = s.ptr(MANAGER + 0x40).unwrap();
    let data = s.ptr(station + 0x360).unwrap();
    put(data + 8, &title::STATION_KEY.to_le_bytes());
    assert!(title::Title::validate(&s).unwrap().register(&s).is_err());
}

#[test]
fn registration_observes_sort_completed_under_radio_lock() {
    let _guard = TEST_LOCK.lock().unwrap();
    registry_fixture();
    let s = registry_services();
    let mut title = title::Title::validate(&s).unwrap();
    title.register(&s).unwrap();
    REORDER_ON_LOCK.with(|v| v.set(true));
    assert_eq!(title.register(&s), Ok(true));
    assert!(!REORDER_ON_LOCK.with(|v| v.get()));
    assert_eq!(s.ptr(MANAGER + 0x40 + 23 * 8), Some(title.station));
    assert_eq!(s.u32(MANAGER + 0x964), Some(24));
}
// ---- Audio-source handle decode (probe) ----
// Handle layout per resolver 0x144da31b0: [+0] u32 generation, [+4] u16 index
// (& 0x7ff), [+6] byte pool (& 0xf), bit 0x10 selects the alt generation table.
mod handle {
    use crate::title::{HandleStatus, decode_handle};

    fn raw(generation: u32, index: u16, pool_byte: u8) -> [u8; 8] {
        let g = generation.to_le_bytes();
        let i = index.to_le_bytes();
        [g[0], g[1], g[2], g[3], i[0], i[1], pool_byte, 0]
    }

    #[test]
    fn exterior_level_uses_selected_bank_and_rejects_recycled_handles() {
        use super::{BASE, put, registry_services};
        let s = registry_services();
        let receiver = BASE + 0x210000;
        let pools = BASE + 0x300000;
        let slots = BASE + 0x400000;
        let params = BASE + 0x500000;
        let address = receiver + 0x338;
        put(address, &raw(123, 2, 0x11));
        put(BASE + 0xab73aa0, &pools.to_le_bytes());
        put(BASE + 0xab73a88, &0x200u32.to_le_bytes());
        put(BASE + 0xab73a8c, &0x600u32.to_le_bytes());
        let generation = pools + 0x8ad0 + 0x7608 + 8;
        put(generation, &123u32.to_le_bytes());
        put(pools + 0x8ad0 + 0x8ab8, &slots.to_le_bytes());
        put(slots + 0x400 + 0x7e, &[3]);
        put(slots + 0x400 + 0xd4, &5u16.to_le_bytes());
        put(pools + 3 * 0x8ad0 + 0x8ac0, &params.to_le_bytes());
        let selector = BASE + 0x764e82c;
        let levels = params + 5 * 0x600 + 0x3aa;
        put(levels, &0x4800u16.to_le_bytes());
        put(levels + 3 * 0xa0, &0xc600u16.to_le_bytes());
        let h = s.read_handle(address);
        assert!(matches!(h, HandleStatus::Valid { .. }));
        put(selector, &0u32.to_le_bytes());
        assert_eq!(s.exterior_db(address, h), Some(8.0));
        put(selector, &3u32.to_le_bytes());
        assert_eq!(s.exterior_db(address, h), Some(-6.0));
        put(selector, &4u32.to_le_bytes());
        assert_eq!(s.exterior_db(address, h), None);
        put(selector, &0u32.to_le_bytes());
        for v in [0x7c00u16, 0x7e00, 0x5000] {
            put(levels, &v.to_le_bytes());
            assert_eq!(s.exterior_db(address, h), None);
        }
        put(levels, &0x4800u16.to_le_bytes());
        put(generation, &124u32.to_le_bytes());
        assert_eq!(s.exterior_db(address, h), None);
        assert_eq!(s.exterior_db(address, s.read_handle(address)), None);
    }

    #[test]
    fn oversized_slot_cannot_validate_against_the_other_table() {
        use super::{BASE, put, registry_services};
        let s = registry_services();
        let pools = BASE + 0x600000;
        put(BASE + 0xab73aa0, &pools.to_le_bytes());
        put(pools + 0x7608, &123u32.to_le_bytes());
        put(BASE + 0x210338, &raw(123, 0x500, 0));
        assert!(matches!(
            s.read_handle(BASE + 0x210338),
            HandleStatus::Unverifiable { .. }
        ));
    }

    #[test]
    fn unreadable_when_bytes_missing() {
        assert_eq!(
            decode_handle(None, |_, _, _| Some(1)),
            HandleStatus::Unreadable
        );
    }

    #[test]
    fn sentinels_are_empty() {
        // generation == 0
        assert_eq!(
            decode_handle(Some(raw(0, 3, 2)), |_, _, _| Some(0)),
            HandleStatus::Empty
        );
        // index == 0x7ff
        assert_eq!(
            decode_handle(Some(raw(5, 0x7ff, 2)), |_, _, _| Some(5)),
            HandleStatus::Empty
        );
        // pool == 0xf
        assert_eq!(
            decode_handle(Some(raw(5, 3, 0x0f)), |_, _, _| Some(5)),
            HandleStatus::Empty
        );
    }

    #[test]
    fn index_and_generation_are_distinct_fields() {
        // generation 0xdeadbeef, index 0x123 (within 0x7ff), pool 2.
        let r = raw(0xdead_beef, 0x123, 2);
        let got = decode_handle(Some(r), |pool, index, alt| {
            assert_eq!((pool, index, alt), (2, 0x123, false));
            Some(0xdead_beef)
        });
        assert_eq!(
            got,
            HandleStatus::Valid {
                pool: 2,
                index: 0x123,
                generation: 0xdead_beef
            }
        );
    }

    #[test]
    fn index_is_masked_to_11_bits() {
        // High bits above 0x7ff must be dropped from the index.
        let r = raw(7, 0xf123, 1);
        let got = decode_handle(Some(r), |_, index, _| {
            assert_eq!(index, 0x123);
            Some(7)
        });
        assert!(matches!(got, HandleStatus::Valid { index: 0x123, .. }));
    }

    #[test]
    fn pool_flag_0x10_selects_alt_generation_table() {
        // Pool nibble 3 with the 0x10 bit set -> alt table requested.
        let r = raw(9, 4, 0x13);
        let got = decode_handle(Some(r), |pool, _, alt| {
            assert_eq!((pool, alt), (3, true));
            Some(9)
        });
        assert!(matches!(got, HandleStatus::Valid { pool: 3, .. }));
        // Without the bit, alt is false.
        let r2 = raw(9, 4, 0x03);
        let got2 = decode_handle(Some(r2), |_, _, alt| {
            assert!(!alt);
            Some(9)
        });
        assert!(matches!(got2, HandleStatus::Valid { .. }));
    }

    #[test]
    fn stale_when_stored_generation_differs() {
        let r = raw(0x1000, 10, 2);
        assert_eq!(
            decode_handle(Some(r), |_, _, _| Some(0x2000)),
            HandleStatus::Stale {
                pool: 2,
                index: 10,
                generation: 0x1000
            }
        );
    }

    #[test]
    fn unverifiable_when_generation_table_unreadable() {
        let r = raw(0x1000, 10, 2);
        assert_eq!(
            decode_handle(Some(r), |_, _, _| None),
            HandleStatus::Unverifiable {
                pool: 2,
                index: 10,
                generation: 0x1000
            }
        );
    }
}

// ---- resolve_sound_object against mock memory ----
// Lay out the audio pool so a Valid handle resolves to an object with a vtable,
// then assert read_handle + resolve_sound_object agree and that a generation
// mismatch (recycle) and out-of-bounds are handled without any game call.
mod sound_object {
    use super::*;
    use crate::title::{HandleStatus, SoundObject};

    const POOLS: usize = BASE + 0x0b00_0000; // pool-base array target
    const OBJ_ARRAY: usize = BASE + 0x0b10_0000;
    const VTABLE: usize = BASE + 0x0600_0000; // inside the image so RVAs resolve
    const POOL: u8 = 4;
    const INDEX: u16 = 122;
    const GEN: u32 = 0xac32;
    const STRIDE: u32 = 0x100;

    fn layout_pool(generation: u32) {
        // *(BASE+0xab73aa0) = POOLS ; stride *(BASE+0xab73a88) = STRIDE.
        put(BASE + 0xab73aa0, &(POOLS as u64).to_le_bytes());
        put(BASE + 0xab73a88, &STRIDE.to_le_bytes());
        // Generation table at POOLS + pool*0x8ad0 + 0x6208 + idx*4 = gen.
        let header = POOLS + usize::from(POOL) * 0x8ad0;
        put(
            header + 0x6208 + usize::from(INDEX) * 4,
            &generation.to_le_bytes(),
        );
        // Object array pointer at header + 0x8ab8.
        put(header + 0x8ab8, &(OBJ_ARRAY as u64).to_le_bytes());
        // Object at OBJ_ARRAY + idx*STRIDE ; its vtable at object+0.
        let object = OBJ_ARRAY + usize::from(INDEX) * STRIDE as usize;
        put(object, &(VTABLE as u64).to_le_bytes());
        // Vtable entries +0x00/+0x10/+0x18 -> code addresses inside the image.
        put(VTABLE, &((BASE + 0x1834010) as u64).to_le_bytes());
        put(VTABLE + 0x10, &((BASE + 0x526a090) as u64).to_le_bytes());
        put(VTABLE + 0x18, &((BASE + 0x1f739d0) as u64).to_le_bytes());
    }

    fn put_handle(address: usize, generation: u32, index: u16, pool_byte: u8) {
        let g = generation.to_le_bytes();
        let i = index.to_le_bytes();
        put(address, &[g[0], g[1], g[2], g[3], i[0], i[1], pool_byte, 0]);
    }

    #[test]
    fn valid_handle_resolves_object_and_method_rvas() {
        let s = registry_services();
        let addr = BASE + 0x0b30_0000;
        layout_pool(GEN);
        put_handle(addr, GEN, INDEX, POOL);
        assert_eq!(
            s.read_handle(addr),
            HandleStatus::Valid {
                pool: POOL,
                index: INDEX,
                generation: GEN
            }
        );
        let object = OBJ_ARRAY + usize::from(INDEX) * STRIDE as usize;
        match s.resolve_sound_object(addr, s.read_handle(addr)) {
            SoundObject::Resolved {
                object: o,
                vtable_rva,
                vm0_rva,
                vm10_rva,
                vm18_rva,
                ..
            } => {
                assert_eq!(o, object);
                assert_eq!(vtable_rva, Some(0x6000000));
                assert_eq!(vm0_rva, Some(0x1834010));
                assert_eq!(vm10_rva, Some(0x526a090));
                assert_eq!(vm18_rva, Some(0x1f739d0));
            }
            other => panic!("expected Resolved, got {other:?}"),
        }
    }

    #[test]
    fn no_handle_when_input_not_valid() {
        let s = registry_services();
        assert_eq!(
            s.resolve_sound_object(BASE + 0x0b30_0100, HandleStatus::Empty),
            SoundObject::NoHandle
        );
    }

    #[test]
    fn recycled_when_generation_changes_before_recheck() {
        let s = registry_services();
        let addr = BASE + 0x0b30_0200;
        layout_pool(GEN);
        put_handle(addr, GEN, INDEX, POOL);
        let handle = s.read_handle(addr);
        assert!(matches!(handle, HandleStatus::Valid { .. }));
        // Simulate a recycle: the slot's stored generation advances, so the
        // handle word no longer matches on re-check.
        let header = POOLS + usize::from(POOL) * 0x8ad0;
        put(
            header + 0x6208 + usize::from(INDEX) * 4,
            &(GEN + 1).to_le_bytes(),
        );
        assert_eq!(s.resolve_sound_object(addr, handle), SoundObject::Recycled);
    }

    #[test]
    fn unreadable_when_object_pointer_missing() {
        let s = registry_services();
        let addr = BASE + 0x0b30_0300;
        layout_pool(GEN);
        put_handle(addr, GEN, INDEX, POOL);
        let handle = s.read_handle(addr);
        // Remove the object-array pointer so the object cannot be located.
        let header = POOLS + usize::from(POOL) * 0x8ad0;
        MEMORY.with(|m| {
            let mut m = m.borrow_mut();
            for b in 0..8 {
                m.remove(&(header + 0x8ab8 + b));
            }
        });
        assert_eq!(
            s.resolve_sound_object(addr, handle),
            SoundObject::Unreadable
        );
    }

    #[test]
    fn out_of_bounds_index_rejected() {
        // resolve_sound_object rejects idx >= 0x500 regardless of pool layout.
        let s = registry_services();
        let addr = BASE + 0x0b30_0400;
        layout_pool(GEN);
        let handle = HandleStatus::Valid {
            pool: POOL,
            index: 0x600,
            generation: GEN,
        };
        assert_eq!(
            s.resolve_sound_object(addr, handle),
            SoundObject::Unreadable
        );
    }
}

pub(super) mod decoder_owner {
    use super::*;
    const ARRAY: usize = BASE + 0xc000000;
    const BITS: usize = BASE + 0x9aeb630;
    const IDX: usize = 293;
    const OWNER: usize = ARRAY + IDX * 0x300;
    const SOUND: usize = BASE + 0xc100000;
    const DEC: usize = BASE + 0xc200000;
    const VT: usize = BASE + 0x65f4730;
    const ACTIVE: usize = BITS + (IDX / 32) * 4;

    pub(crate) fn fixture() -> Services {
        MEMORY.with(|m| m.borrow_mut().clear());
        put(SOUND + 0x21c, &(IDX as u16).to_le_bytes());
        put(BASE + 0x9af29f8, &ARRAY.to_le_bytes());
        put(BASE + 0x9af2a04, &0x300u32.to_le_bytes());
        put(BASE + 0x9af2a00, &320u32.to_le_bytes());
        put(BITS, &[0; 40]);
        put(ACTIVE, &(1u32 << (IDX % 32)).to_le_bytes());
        put(OWNER, &(BASE + 0x65f4e20).to_le_bytes());
        put(OWNER + 0x114, &((1u32 << 25) | (11 << 17)).to_le_bytes());
        put(OWNER + 0x60, &DEC.to_le_bytes());
        put(OWNER + 0x78, &2u16.to_le_bytes());
        put(DEC, &VT.to_le_bytes());
        put(VT + 0x28, &(BASE + 0x4e641f0).to_le_bytes());
        put(VT + 0xa0, &(BASE + 0x4e64b10).to_le_bytes());
        put(DEC + 8, &11u32.to_le_bytes());
        put(DEC + 0xdc, &48000u32.to_le_bytes());
        put(DEC + 0xe0, &2u32.to_le_bytes());
        put(DEC + 0x5b58, &98u32.to_le_bytes());
        registry_services()
    }

    #[test]
    fn candidate_and_stereo_control_use_real_rdata_and_an_index_above_255() {
        let s = fixture();
        let c = s.sound_candidate(SOUND, 0x300);
        assert_eq!((c.status, c.lane, c.channels), ("opus", Some(98), Some(2)));
        assert_eq!(s.stereo_owners(), Some(vec![(IDX as u16, 98)]));
        put(DEC + 0xe0, &1u32.to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).status, "format-mismatch");
        put(OWNER + 0x78, &1u16.to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).channels, Some(1));
        assert_eq!(s.stereo_owners(), Some(vec![]));
    }

    #[test]
    fn rejects_inactive_and_unrelated_owners() {
        let s = fixture();
        put(OWNER, &(BASE + 0x65f4e28).to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).status, "other-owner");
        put(ACTIVE, &0u32.to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).status, "inactive");
        assert_eq!(s.stereo_owners(), Some(vec![]));
    }

    #[test]
    fn shared_tick_method_is_insufficient() {
        let s = fixture();
        put(VT + 0xa0, &(BASE + 0x5f40510).to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).status, "other-decoder");
        assert_eq!(s.stereo_owners(), Some(vec![]));
    }

    #[test]
    fn out_of_bounds_and_sentinel_are_distinct() {
        let s = fixture();
        assert_eq!(s.sound_candidate(SOUND, 0x21d).status, "unreadable");
        put(SOUND + 0x21c, &320u16.to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).status, "out-of-range");
        put(SOUND + 0x21c, &u16::MAX.to_le_bytes());
        assert_eq!(s.sound_candidate(SOUND, 0x300).status, "empty");
        put(BASE + 0x9af2a04, &0u32.to_le_bytes());
        assert_eq!(s.stereo_owners(), None);
    }

    #[test]
    fn lane_must_be_allocated_and_fit_the_title_limit() {
        let s = fixture();
        for lane in [u32::MAX, 256, 2000] {
            put(DEC + 0x5b58, &lane.to_le_bytes());
            assert_eq!(s.sound_candidate(SOUND, 0x300).lane, None);
            assert_eq!(s.stereo_owners(), Some(vec![]));
        }
    }

    #[test]
    fn mid_read_lane_and_active_bit_changes_drop_the_candidate() {
        for (addr, new_value) in [(DEC + 0x5b58, 12), (ACTIVE, 0), (SOUND + 0x21c, 2)] {
            let s = fixture();
            CHANGE_AFTER_READ.with(|v| *v.borrow_mut() = Some((addr, new_value)));
            let c = s.sound_candidate(SOUND, 0x300);
            assert_eq!((c.status, c.lane), ("changed", None));
        }
    }
}
