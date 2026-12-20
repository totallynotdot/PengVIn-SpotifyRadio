# Spotify Radio for PengVIn — validation build

Native Linux x86-64 mod for PengVIn ABI 2.5 and later. This package is implemented and has
isolated automated coverage and headless title verification of the radio wheel. See
`package/VALIDATION.md` in the source checkout.

## Compatibility

- The PengVIn `feat/spotify` integration uses its legacy ABI compatibility layer
  with this mod's pinned ABI 2.5 SDK. The launcher supports standalone libraries
  and built-in mods, with switches persisted in the mods folder.
- Cached WebP covers require the `webp` image feature in `pengvin-vk`; this is
  enabled in the accompanying main-checkout change. Older PNG/JPEG-only builds
  retain the logo for WebP covers.
- Title 1.0.2.1, timestamp 1794606036, image size 0x0B06D000. Code signatures,
  registry identities, native availability and UI widget identities are checked.
  An unsupported layout is refused before audio takeover.
- Spotify desktop with MPRIS, PipeWire and WirePlumber default metadata.
  PipeWire captures Spotify into a private silent sink. By default, PCM is sent
  through PengVIn's streaming audio API and follows PengVIn's output device.
  During screen sharing, direct captures targeting Spotify are disconnected
  while the mod owns its route, so music reaches the share through the game
  with the game's volume and pause controls. Surviving capture links are
  restored when ownership ends; manual routing changes are respected.
  The backend also recognizes ytm-rs over MPRIS. Run one supported player at a time.

The Rust adapter uses the pinned `pengvin-mod` SDK in `vendor/pengvin-mod`;
provenance and source checksums are in `vendor/pengvin-mod/PROVENANCE.md` and
`SHA256SUMS` in the source checkout.
Only the SDK is vendored. There is no custom loader or C++ copy of its ABI tables.
The C++ backend is statically linked into the single `spotify-radio.so`.
System PipeWire, D-Bus and C++ runtime libraries remain dynamically linked.

## Build, test and package

Requires Rust 1.100+, a C++20 compiler, CMake, pkg-config, PipeWire and D-Bus
and libcurl and OpenSSL headers. OpenSSL supplies the hashes used by Spotify's
Chromium image cache. The SDK dependency builds offline. Tests additionally use Python,
`dbus-run-session`, PipeWire and WirePlumber.

```sh
cmake -S linux -B build/linux -DCMAKE_BUILD_TYPE=RelWithDebInfo
cmake --build build/linux --parallel
ctest --test-dir build/linux --output-on-failure
cmake --install build/linux --prefix "$PWD/build/linux/package"
```

The distributable is the single `build/linux/package/spotify-radio/spotify-radio.so`
file. Copy it into PengVIn's mods folder and enable **Spotify Radio** on the Mods
page. Restart the title after changing the switch. No manifest, artwork file,
helper executable or Markdown file is needed beside the library.

The PengVIn `feat/spotify` checkout also includes the Linux sources as the
`spotify-radio` Cargo package. Its installer builds the mod when its native
dependencies are available and installs `spotify-radio.so` as a built-in mod.
It starts disabled and preserves the user's choice on updates.

When replacing the older directory package manually, stop the title and replace
its `libspotify-radio.so` and `mod.toml` with `spotify-radio.so` inside the same
`spotify-radio` directory. Keep the existing mod state and runtime data. The
package ID stays `spotify-radio`; do not also install a loose second copy.

With the radio off, the wheel shows **Spotify**, **OFF**, and the Spotify logo.
Track metadata and album art appear only while the Spotify receiver is on.
Missing metadata or artwork keeps the Spotify label or logo. PengVIn isolates the title from the internet, so the mod first reads
Spotify's local Chromium image cache (native or Flatpak), including smaller
WebP thumbnails of the same album. Cache reads retry briefly while Spotify
loads the cover. Missing, invalid or uncached covers retain the logo. Covers load
on a separate worker with size and time limits; track changes discard stale
artwork immediately. Local file URIs and Spotify HTTPS hosts remain supported
where accessible. No network-isolation change or background helper is required.

Tests require Unix sockets; a socket-restricted sandbox cannot run the private
D-Bus/PipeWire tests. The audio test starts policy-only WirePlumber in isolated
runtime/config/state directories and does not use your desktop's audio server
or Spotify. It tests routing isolation, DSP, manual-route ownership, process
crash/restart recovery, metadata, pause ownership, native volume, Spotify
owner changes, repeated application sharing and PipeWire/WirePlumber restart. Adapter tests exercise ABI bounds,
refused initialization, callback lifetimes and input serialization.

## Controls and volume

No INI is read, imported, created or shipped. Old `libspotify-radio.ini` files
and saved `.data/<package-id>/volume` overrides are ignored and can be removed.
Spotify follows the game's radio and master volume sliders; there is no separate
mod volume control. The launcher toggle enables or disables the mod.
While captured, Spotify's own volume slider does not affect game audio, even at
zero. Its stored value is preserved and takes effect again on desktop playback
after the mod releases the stream. Captured music is normalized to the measured
stock-station level before the game's volume and spatial effects are applied.

J/L and X/B (Square/Circle) change tracks while the radio wheel is open:
X goes to the previous track and B goes to the next track. Ctrl+Alt+K toggles
playback. Ctrl+Shift+H/P selects headphones/portable radio on foot as a fallback.
Focus loss and stale commands cancel queued actions.

Current PengVIn uses `.pengvin/data/spotify-radio/` inside the mods folder for
route recovery (`routes` and an exclusive `routes.lock`). Two instances cannot
own the same recovery journal.

## Optional native radio audio

To try native injection on title 1.0.2.1, create an empty file named
`native-radio.enabled` in the mod's data directory and restart the game.
The packaged library uses `.pengvin/data/spotify-radio/` under the mods
folder. A standalone library named `libspotify_radio.so` may instead use
`.pengvin/data/libspotify_radio/`. Use the directory containing `routes.lock`.
Remove the marker and restart to return to host streaming.

PipeWire captures 48 kHz float stereo. The adapter copies the Worldwide FM
music descriptor into a private station and replaces decoded packets only
after checking the station, player, lane and output buffer. The game's
radio mixer then handles the audio. The original station remains available.
If the native tap, signatures or music template are unavailable at startup,
the adapter keeps host streaming on otherwise supported builds. A failed
packet ownership check leaves that packet unchanged, so template audio can
be audible if the game changes its decoder layout.

The native path saves its level estimate in `norm-power`. The radio menu
shows title and artist separately and preserves the game's OFF indicator.
For diagnostic counters and startup timing, create `apu-probe.enabled` in
the same directory and restart. Remove it after testing to disable the
extra per-stream measurements and logs.

## Ownership and shutdown

Initialization only validates and stages hooks. A valid script tick registers a
separate Spotify Radio station after the currently unlocked broadcast stations (at least 22), then
starts the backend. WKTT remains available with its original audio and label.
Registration can proceed while a stock station is playing.
Selecting Spotify Radio in a vehicle starts a paused Spotify track. Leaving the vehicle or switching to another station
pauses Spotify and silences its game audio; reentry or returning to Spotify
resumes playback. Starting on a stock station leaves desktop transport alone.
A manual pause during the same activation is
respected, including across the title's pause menu. Headphones
and portable speakers remain separate on-foot receivers. Input callbacks enqueue
commands; only the script tick publishes title snapshots.
A joined pause-monitor thread uses guarded reads and can mute audio independently
of stopped script ticks. Hooks only consume copied metadata and verify live UI
identities before rebinding text; they never call desktop services.

Shutdown disables publication, waits for active UI callbacks, joins the
pause/audio workers, restores owned routes, closes the PengVIn stream, and removes
only its own station from the live registry, preserving later unlocks and sorting.
Save loads that rebuild the registry automatically re-register Spotify. Allocation
attempts are limited to eight per mod session, including initial registration.
Title-owned station allocations and descriptors
remain valid until process exit because the title can retain references to them.

Manual mixer moves suspend capture until restart and are not overwritten at
shutdown. Before takeover, the original route is journaled. Following a process
crash, non-lingering PipeWire capture nodes disappear and WirePlumber handles fallback;
the next start restores an explicit previous target only if the server cookie,
stream serial and current target still match the journal. A crash cannot execute
in-process restoration immediately; fallback may use the desktop default until
restart. No external recovery helper is installed.

Remove the package while the title is stopped. Keep the loader-supplied data directory until
any outstanding crash journal has been recovered. To diagnose rejected startup,
read `.pengvin/logs/spotify-radio.log` inside the mods folder on current PengVIn.
Older hosts may place the log beside the library.
