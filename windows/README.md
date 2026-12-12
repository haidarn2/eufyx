# eufyx for Windows (and macOS)

A native Windows app for eufy cameras on a HomeBase 3. One `eufyx.exe`, no runtime and no installer. It signs in
to eufy and talks to the HomeBase itself over P2P, on the LAN or from anywhere, the same way the Android app does.

The same code builds a native macOS app, `eufyX.app` (see [macOS](#macos) below): everything but the system layer
(drawing, decoding, sound, tray, notifications, the session's encryption) is shared, so the two stay in step.

Written in Rust: egui 0.38 for the UI and winit 0.30 for the window, all drawn with Direct3D 11. Video is decoded on
the GPU (Media Foundation, or the GPU's own HEVC decoder through D3D11 video) into textures on the same device the UI
draws with, so a frame never leaves the GPU. When nothing changes on screen, the app does no work.

| Home | Player | Live grid |
| --- | --- | --- |
| ![Home](../docs/screenshots/windows-home.png) | ![Player](../docs/screenshots/windows-player.png) | ![Grid](../docs/screenshots/windows-grid.png) |

## Features

**Sign-in.** Email, password and Country / Region. The country is guessed from this connection: three public
services (Cloudflare's trace, country.is, ipinfo.io) are asked at once when the app opens and the first answer wins
(~100 ms), else Windows' region setting; the last country used skips the lookup. Flags come from a sprite built into
the exe (`assets/flags.png`, from flag-icons, MIT), because Windows' emoji font has no flags.

**Window.** The title bar and border are coloured like the app (DWM caption, border and text colours) with
Windows 11's rounded corners, so the frame and the app read as one surface.

**Cameras tab (home).** A card per camera: the latest event picture, state, signal, battery, a power switch, a
motion-detection switch, a snooze bell for its notifications, and Live · Playback · Events. Drag a card to reorder
(the order is saved). Locks, HomeBases and other devices are listed below the cameras. The home screen as last seen
is cached, so it appears at once on launch.

**Player.** Live and the recordings are one view. The timeline keeps the playhead fixed in the middle and the day
moves under it. Its right end today is live; everything left of it is the recordings.
- The timeline is taller where that covers none of the picture (in the panel under or beside it, or in the empty
  band under a letterboxed picture).
- Drag the timeline to move through time, use the wheel to zoom (1 minute to 3 days), click to jump. One seek goes
  out when the timeline comes to rest. The stretch the HomeBase hasn't saved yet is hatched; resting there goes live.
- 24/7 cameras: continuous playback with pause/resume, speeds 1–16×, and the day's events in a column beside the
  picture. Cameras without 24/7 play their event clips from a list (beside or under the picture).
- Switching between live and a recording keeps the old picture until the new stream has one. Live reconnects by
  itself.
- LIVE pill, or "N min behind · Go live". A Local / Remote / Relay badge opens the stream numbers (data rate,
  buffer, fps, stalls, sound).
- Mouse-wheel zoom into the picture (up to 8×, around the cursor) and drag to pan.
- Full screen (the header's button or F): the window fills the screen and only the picture shows. Moving the mouse
  shows a button to leave for a moment; F or Esc leaves too.
- Snapshot (JPEG in `Pictures\eufyX`), record live (MP4 in `Videos\eufyX`, no re-encoding), save an event clip as
  MP4.
- Delete events from the player's list (deletes ask first; 24/7 footage is never deleted).

**S4 and other PTZ cameras.**
- Pan/tilt pad (the arrow keys work while it's open), zoom rail, presets (click to go, hold to save).
- "More" panel: turn speed, auto-tracking, bullet → PTZ linkage, calibration, cruise (auto-cruise, play the route
  once, a 360° look), return to the default angle, and saved views with pictures (go, make home, delete).
- Aim crosshair on the wide lens: drag it onto something and the PTZ turns there.
- Lens choice, asked of the camera at the stream: Both, Wide, PTZ, or picture-in-picture (wide main or PTZ main).

**Live grid.** Up to 8 cameras live at once, sound off. Tiles are placed by a best-fit layout
(`app/src/grid_layout.rs`, a port of the Android app's): each tile keeps its picture shape, PTZ cameras get their own
block, and the arrangement that shows the most picture wins. The S4 is always two tiles, Fixed and PTZ, from its one
stream. Drag a tile onto another to swap them: held there, the tiles slide to the layout the swap would give and an
empty slot shows where it would land; tiles slide to new places (but jump while the window is resized). "Save layout"
keeps the order.
Pick which cameras to show; a tile's right-click menu opens its player. The tiles start together; the core gives their
handshakes to the HomeBase one at a time, live views before the control session and the spare (lookups that arrive
together get the same session port, which only one session can have; see `android/core/PROTOCOL.md`).

**Events tab.** Every camera's events, newest first, as one feed across days. Filter by camera and by what was
detected. Click one to play it. Each event has a download button (the one playing also has delete), and "Choose
events" picks several to download or delete (deletes ask first, at most 50 at a time; 24/7 footage is never
deleted). Each clip is read from the HomeBase again and saved as an MP4 in `Videos\eufyX` ("<camera> event <date
time>.mp4"), one at a time, carrying on in the background; a note says when they're saved
(click it to show the file), and a saved event's button turns into a green check until you leave the Events tab.
Favourites are hidden until the HomeBase takes eufy's favourite command (`event_edit::FAVOURITES`): it answers,
changes nothing and stalls the HomeBase's event list.

**Camera page.** State, connection, hardware and firmware (with a "Firmware update" row when one is pending), every
reading the cloud reports, rename, and the camera's settings grouped as Detection · Recording · Video · Indicators ·
Notifications. A change is sent to the HomeBase and waits for its confirmation. Also the notification snooze and,
on the S4, a Wi-Fi signal test.

**Activity zones.** From the camera page's Detection group (`app/src/zones.rs`): the parts of the picture where
motion counts, drawn over the latest event picture (the S4's wide lens: the top half of its stacked picture) or, for
the S4's PTZ lens, over each preset position's picture (its bottom half); each position has its own zones. Click a
zone to select it, drag a corner or the whole zone, add (a hexagon in the middle) or delete; at most 4 zones a list
on the S4, 2 on the other cameras. Unsaved edits are kept per lens and position (marked with a dot) until Save or
Undo changes. Save sends only the list on screen, waits for the HomeBase, then redraws from what it holds. On the
hardware only resending unchanged lists has been tried (through the Android core; research/activity-zones.md §9).

**HomeBase page.** Read-only: the cloud record and params, storage (asked over P2P), the live link (polled each
second) and the devices on it.

**Lock page** (T8506). Locked or unlocked, battery, Lock (asks first), Unlock (asks first; the confirm button must
be pressed and held), and the auto-lock setting (read from the lock on request).

**People page.** The HomeBase's face roster, read-only: named people first, then unnamed faces, each with its newest
picture. Click one to see their events. Names and face pictures are kept in memory only.

**Notifications.** Each eufy event becomes a Windows toast with the camera's name, what happened and the event's
picture. Clicking it brings the window back and opens the event in the player. Choose which kinds (people, doorbell
and alarms, vehicles, pets, packages, motion, sound) and which cameras, and the style: with the event's picture (the
default) or text only; send a test notification from Settings.
Notifications arrive while the app is running, including when it is hidden in the tray.

**Tray and startup.** A notification-area icon (Open eufyX / Quit). Only one copy runs: a second launch brings the
first one's window forward. "Start with Windows" starts the app hidden in the tray.

**Settings.** Start with sound; notifications (on/off, a test notification, style, which kinds, which cameras);
"Keep running in the tray when closed" and "Start with Windows"; sign out; the keyboard shortcuts; and About (the
version and the update check, see Updates).

**Keyboard.** Space play/pause · ← → back or forward 10 s · Shift + ← → previous or next event · arrows pan and tilt
while the PTZ pad is open · M sound · L go live · Esc back · F5 refresh · F11 full screen. Middle-click scrolling and
the mouse wheel behave as they do in Windows browsers.

## Closing, minimising and the tray

| Action | What happens |
| --- | --- |
| Close the window (with "Keep running in the tray when closed" on, the default) | The window hides to the tray. Streams and HomeBase sessions stop at once. Notifications keep coming. The first time, a toast explains where the app went. |
| Close the window (that setting off) | The app quits. |
| Minimise | Streams stop after 3 seconds minimised, and resume when the window comes back. |
| Tray icon → Quit | The app quits. |

## Updates

The app looks for a new release on GitHub 20 seconds after it starts and then twice a day (Settings → About →
"Check for updates" turns that off; "Check now" asks at once). The version shows at the top of the Cameras page; when there is
one, an **Update to …** button appears beside it (and in Settings → About). It downloads the release's `eufyx-<ver>-windows-x64.exe`, checks it against the release's `SHA256SUMS.txt`, renames
the running exe to `eufyx.exe.old` (removed at the next start), puts the new one in its place and restarts. The new
copy waits up to 10 s for the old one to quit. A folder the app can't write to (Program Files) fails with a
message; download the release by hand there. The same version re-published counts as new when its exe differs and
was uploaded after this one was written, so a build made here is never "updated" back to an older release.

## Install and run

Download `eufyx-0.5.0-windows-x64.zip` from the
[v0.5.0 release](https://github.com/haidarn2/eufyx/releases/tag/v0.5.0), unzip it anywhere and run `eufyx.exe`.
Sign in with your eufy account (email, password, country; then a captcha or an emailed code if eufy asks). If
SmartScreen warns about an unrecognised app, choose More info → Run anyway.

Requirements: Windows 10 or 11, 64-bit, and a GPU with Direct3D 11. H.265 cameras (the S4, eufyCam 3) need a GPU
that decodes HEVC Main in hardware; without one, the app falls back to an HEVC decoder from the HEVC Video
Extensions if installed.

## Build

The toolchain is pinned in `rust-toolchain.toml` (stable, `x86_64-pc-windows-msvc`); rustup picks it up
automatically. You also need the Visual Studio Build Tools with the MSVC compiler and a Windows 10/11 SDK: the
linker, a C compiler for the bundled FDK AAC decoder, and `rc.exe` for the app icon (without `rc.exe` the exe builds
without its icon).

```powershell
cd windows
cargo build --release -p eufyx     # target\release\eufyx.exe
cargo test                         # unit tests (core, media, app)
```

| Crate | What it is |
| --- | --- |
| `core` (`eufy-core`) | The eufy cloud and HomeBase P2P protocol, ported from `android/core` (itself ported from `@mega-yfue/eufy-sdk`, Apache-2.0). Live, 24/7 and event playback, PTZ, settings, locks, faces, event edits, and push notifications over Google's MCS. |
| `media` (`eufy-media`) | Hardware video decoding (D3D11 video for HEVC, Media Foundation for H.264), NV12 drawing, sound (FDK AAC and G.711 through WASAPI), the jitter-buffer pacer, and an MP4 writer. |
| `app` (`eufyx`) | The window and screens. |

Developer tools:
- `cargo run --release -p eufy-core --bin eufy-probe -- devices` runs the core against the real HomeBase. It only
  sends read-only commands (device list, live, 24/7, events, pictures, storage, faces, PTZ lists and settings as
  reported). It resumes the session file named by `EUFY_SESSION` (the web server's `.eufy-session.json` format)
  read-only. Run it without arguments for the full command list.
- `cargo run --release -p eufy-media --example demo -- <dir>` plays synthetic streams through the player (test files
  made with ffmpeg).

## Where it keeps things

| Where | What |
| --- | --- |
| `%APPDATA%\eufyX\settings.json` | Settings (one JSON object). |
| `%APPDATA%\eufyX\session.bin` | The eufy session, encrypted with DPAPI (bound to this Windows user). |
| `%APPDATA%\eufyX\remote-keys.bin` | Each HomeBase's remote-access key and the cloud cipher keys (DPAPI). |
| `%APPDATA%\eufyX\push.bin` | The notification registration (DPAPI). |
| `%LOCALAPPDATA%\eufyX\cache\` | The home screen as last seen, event pictures, preset pictures. Safe to delete. |
| `%LOCALAPPDATA%\eufyX\log.txt` | The log, only with `EUFYX_LOG=1`. |
| `Pictures\eufyX`, `Videos\eufyX` | Snapshots, live recordings and saved clips. |
| `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\eufyX` | "Start with Windows" (runs `eufyx.exe --tray`). |
| `HKCU\Software\Classes\AppUserModelId\eufyX` | The app's identity for toasts. |

The password is never saved or logged; only the country is remembered. Signing out clears the session, the keys,
the cache and the notification registration.

## Test hooks

Environment variables for testing without touching the desktop. None of them is needed for normal use.

| Variable | Effect |
| --- | --- |
| `EUFYX_START` | Opens a screen once the cameras are known: `grid`, `live:<serial>`, `camera:<serial>`, `lock:<serial>`, `people` or `events`. |
| `EUFYX_SELFTEST` | Player self-tests once live plays: `capture` (a snapshot, then a 6 s recording; local files only), `ptzmore` (opens the PTZ pad and its "more" panel; reads only), `lens` (the S4's lenses in turn, 8 s each), `presets` (opens the PTZ pad at once; the log times its pictures), `download` (downloads the newest event's clip once the events are listed), `seek` (16 jumps around today's 24/7, some 0.6 s after another; reads only), `update` (checks for a new release at once and installs it: this exe is replaced and restarted). `zones` opens the S4's (else the first camera's) activity zone editor once the cameras are known, selects a zone, adds a draft zone in memory 5 s later, then shows the PTZ lens's first position; it never saves. |
| `EUFYX_LOG=1` | Writes the log to `%LOCALAPPDATA%\eufyX\log.txt`. |
| `EUFYX_SAVE_DIR=<dir>` | Saves snapshots and videos into that one folder instead of Pictures / Videos. |
| `EUFYX_IMPORT_SESSION=<path>` | When no session is stored, takes in a plain session file (the web server's `.eufy-session.json`) once. The file is only read. |
| `EUFYX_SILENT=1` | Plays streams at volume 0. |
| `EUFYX_FPS_LOG=<file>` | Logs frame timing once a second (frames drawn, slowest gap, slowest part of a frame). |
| `EUFYX_FPS_TEST=<seconds>` | With `EUFYX_FPS_LOG`: draws frames back to back for that long, from 3 s after start, with no input. |
| `EUFYX_REORDER_CAP=<n>` | The P2P video reorder window's cap (default 128). |

Command line: `--tray` starts hidden in the tray (what "Start with Windows" uses).

## Notes

- Models: the HomeBase 3, eufyCam S4, eufyCam 3, eufyCam Professional Solo and the Smart Lock C220 are tested. About 60
  more eufy cameras, doorbells and HomeBases are supported from the SDK's tables but untested (the list and what
  each gets are in [`android/README.md`](../android/README.md), Status), and a camera model in no table still gets
  live view and events. Pan/tilt cameras other than the S4 get the pad, zoom, turn speed and presets; aiming,
  tracking, linkage, calibration, cruise, the default angle and the lens picker are the S4's. Cameras without a
  HomeBase stream with the SDK's own-session start (untested).

- The protocol notes live in [`android/core/PROTOCOL.md`](../android/core/PROTOCOL.md) and
  [`research/`](../research/); module docs in each `.rs` file say which Kotlin file it ports.

- eufy keeps one push registration per sign-in, so the Windows app registers under its own sign-in. Sign in to
  each app separately.

## macOS

`eufyX.app` is this app built for macOS 11 or later, one universal binary (Apple silicon and Intel). The screens,
the protocol core, the player and its pacing are the same code; what differs is the system layer:

| | Windows | macOS |
| --- | --- | --- |
| Drawing | Direct3D 11, our own egui painter (`painter.rs`, `gfx.rs`) | wgpu on Metal through egui-wgpu (`mac/gfx.rs`) |
| Video decoding | D3D11 video / Media Foundation, into the UI's textures | VideoToolbox (hardware, then its software decoder) into Core Video buffers (`media/src/mac/vt.rs`); each view uploads a new picture's planes once and draws them with the same NV12 shader (`media/src/mac/renderer.rs`) |
| Sound | WASAPI (`media/src/audio_out.rs`) | Core Audio's default output unit (`media/src/mac/audio_out.rs`); FDK and the queue policy are shared |
| Tray | Notification-area icon | Menu-bar icon (Open eufyX / Quit); clicking the Dock icon brings a hidden window back |
| Notifications | Toasts | UserNotifications, with the event's picture and a Live button (`mac/toast.rs`); macOS asks for permission once |
| Start at sign-in | HKCU Run entry | "Open at login": a launch agent, `~/Library/LaunchAgents/dev.eufyfix.eufyx.plist` |
| Session encryption | DPAPI | AES-256-GCM with a key in the login Keychain (`mac/keychain.rs`), written and read through `/usr/bin/security`, so updates read it without a prompt |
| Pictures | WIC | ImageIO (`mac/image.rs`) |
| Fonts | Segoe UI, Consolas | San Francisco (regular and semibold from the variable font), SF Mono |
| Updates | `eufyx-<ver>-windows-x64.exe` | `eufyx-<ver>-macos.zip`: unpacked beside the app, the old bundle moved to `eufyX.app.old` (removed at the next start), the new one started. Only a higher version counts as new (a bundle can't be compared with a zip). |

**Install.** Download `eufyx-<ver>-macos.zip`, unzip it and move `eufyX.app` to Applications. The app is signed ad
hoc, not by an Apple Developer ID, so the first time macOS says it can't check it: right-click the app → Open (or
System Settings → Privacy & Security → Open Anyway). Updates from inside the app don't ask again. On macOS 15 and
later, allow eufyX on the local network when asked (System Settings → Privacy & Security → Local Network): live view
at home talks to the HomeBase directly.

**Keyboard.** As on Windows, plus ⌘R refresh, ⌃⌘F full screen, ⌘W close the window (to the menu bar, like the close
button) and ⌘Q quit.

**Where it keeps things.** `~/Library/Application Support/eufyX` (settings.json, session.bin, remote-keys.bin,
push.bin, log.txt with `EUFYX_LOG=1`, notifications' pictures), `~/Library/Caches/eufyX` (the cache),
`~/Pictures/eufyX` and `~/Movies/eufyX` (snapshots, recordings, clips), the Keychain item "eufyX" (the session's key).
The test hooks above work the same; for a signed-out run, point `HOME` at a throwaway folder.

**Build** (on a Mac with the Xcode command line tools and rustup):

```sh
cd windows
RUSTUP_TOOLCHAIN=stable cargo build --release -p eufyx   # target/release/eufyx (runs outside a bundle: no notifications)
RUSTUP_TOOLCHAIN=stable cargo test                       # unit tests (core, media, app)
app/macos/bundle.sh                                      # target/macos/eufyX.app and eufyx-<ver>-macos.zip (universal)
app/macos/bundle.sh --icon                               # draws assets/eufyx.icns again (icon.swift)
```

`RUSTUP_TOOLCHAIN=stable` overrides `rust-toolchain.toml`, which names Windows' MSVC toolchain. The media crate's
`decode_check` and `audio_check` examples run on macOS too (VideoToolbox against an ffmpeg reference; sound at
volume 0). The `demo`, `probe_aac` and `record_check` examples are Windows only.

**Not on macOS yet.** The window's own title bar colours are macOS's (transparent over the app's background); the
app isn't notarised (see Install).
