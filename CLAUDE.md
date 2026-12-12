# CLAUDE.md

Guidance for working in this repository. README.md is the user-facing front page. This file covers how the repo is
put together, how to build and test each app, the rules for touching the real hardware, and the protocol facts and
gotchas learned the hard way.

## What this is

**eufyx** ("eufy-fix") replaces the eufy app for one home's camera system: a HomeBase 3 with an eufyCam S4
(dual-lens PTZ), battery cameras and two smart locks. The main goal is **live view that starts fast and stays up**
(the eufy app buffers, freezes and retries); after that comes everything else the eufy app is used for day to day.
There are three apps, and features are expected in all three unless the user says otherwise:

| App | Where | Stack |
| --- | --- | --- |
| Web | `server.mjs`, `lib/`, `public/` | Node 24 server on `@mega-yfue/eufy-sdk` 0.6.0, plain-JS browser UI (no framework, no bundler) |
| Android | `android/` | Kotlin, Jetpack Compose, MediaCodec; its own protocol core (no server) |
| Windows | `windows/` | Rust, egui + winit on Direct3D 11, Media Foundation decoding; one `eufyx.exe` |
| macOS | `windows/` (same crates) | The Windows app built for the Mac: wgpu on Metal, VideoToolbox, Core Audio; `eufyX.app` |

All three talk to the HomeBase directly over eufy's P2P protocol (UDP). eufy's cloud handles sign-in, the device
list, keys and push. Android and Windows also connect away from home (lookup servers, hole punching, relay).

Branding: **eufyX** in the UI (capital X), `eufyx` for the repo and files. Android's applicationId and packages stay
`dev.eufyfix.*` so the installed app keeps its sign-in. The mark (since 0.5.0) is two crossed round-capped strokes, the
front one white and the back one `#c7dbff`, on a rounded square in the accent `#4f8cff`: strokes from 34% to 66% of the
tile, 9.4% thick, corner radius 23%. It is drawn in each app (`brandMark` in `public/util.js`, `BrandMark` in
`Wordmark.kt`, `brand_mark` in `widgets.rs`) and kept in `public/icon.svg`, Android's `ic_launcher_*` /
`ic_stat_eufy` and `windows/app/assets/eufyx.ico`: change them together.

## Layout

```
server.mjs              web server: HTTP API, WebSockets (live fMP4, 24/7 playback, events, under-way recordings)
lib/                    web server modules: playback.mjs (event clips → MP4 via ffmpeg), continuous.mjs (24/7),
                        underway.mjs (recordings still being written), geo.mjs (country from IP), mp4 helpers, lens.mjs,
                        zones.mjs (activity zones), station-table.mjs (the HomeBase's param table)
public/                 browser UI: app.js/router.js (hash routes), player.js (player, event rows, PTZ panel),
                        media.js (WebCodecs + MSE players), timeline.js (canvas), events.js, home.js, device.js,
                        settings.js, signin.js, state.js, zones.js (zone editor), util.js (h(), icons, toast), style.css
android/api             the backend contract (interfaces + models), shared by core and app
android/core            the native protocol core (cloud + P2P), pure Kotlin/JVM, runnable from the PC; PROTOCOL.md
android/app             Compose UI (ui/), media (decoder, pacer, recorder, MediaSaver, ClipDownloads), push/
windows/core            eufy-core: the protocol core, a Rust port of android/core; bin eufy-probe for the PC
windows/media           eufy-media: decoding (Media Foundation / D3D11), presentation, WASAPI sound, MP4 recorder
windows/app             eufyx: the app (one file per screen/feature: player_ui, grid, events, downloads, ptz_more, updates, zones, …)
                        app/src/mac/, media/src/mac/: the macOS system layer; app/macos/: bundle.sh, Info.plist, icon.swift
research/               measurements: eufy app features, HomeBase capabilities, probe results
tools/                  diagnostic scripts for the web server (tools/README.md)
reference/eufy-plugins/ eufy's device plugin scripts, local only and git-ignored (eufy's code: never commit)
docs/                   web.md (web app + wire details + API), screenshots/
```

Per-app docs: `docs/web.md`, `android/README.md`, `android/core/PROTOCOL.md`, `windows/README.md`. Keep them current
when behaviour changes.

## Build, run, test

**Web** (from the repo root):

```bash
npm install        # pulls a project-local Node 24 (the SDK needs >= 24.5)
npm start          # http://127.0.0.1:8080 ; logs: server.log / server.err.log when started detached
npm run check      # node --check on every server and browser module: add new modules to this script
```

Event clips need ffmpeg on PATH. The session is cached in `.eufy-session.json` (git-ignored). Routes are hash
routes (`/#/events`). The `/api/activity?date=` and day queries take `yyyyMMdd`. On Windows, `npm start` leaves its
`node` child running: kill the node whose command line has `server.mjs` before starting again (port 8080).

**Android** (from `android/`, Git Bash):

```bash
export JAVA_HOME="/c/Program Files/Eclipse Adoptium/jdk-21.0.13.10002-hotspot"
./gradlew :app:compileDebugKotlin           # quick check
./gradlew test                              # unit tests (core and app)
./gradlew :app:assembleRelease              # the user's phone runs the RELEASE build (android/keystore.properties)
./gradlew :core:run --args="…"              # the core against the real HomeBase from the PC
```

adb isn't on PATH: `%LOCALAPPDATA%\Android\Sdk\platform-tools\adb.exe` (use `ANDROID_SERIAL` when an emulator is
up too). The phone has run the release build since 2026-12-08: install over it with
`adb install -r app/build/outputs/apk/release/app-release.apk`. A debug build can't install over it (another key)
without an uninstall, which wipes the sign-in: don't do that without asking. The release build hides the core's log and
leaves out the app's debug and info logging (`app/proguard-release-logs.pro`); to read them on the phone, build the
release with `isDebuggable = true` for that run (same key, installs over it, keeps them), then put the normal release
back. The release app updates itself from GitHub releases (Settings → About), so a
phone left on an old build offers the newest release. Smoke-test on the emulator (AVD `eufyfix`) first. The phone
is a foldable with two displays: `screencap` needs `-d <display id>`.

**Windows** (from `windows/`):

```bash
cargo check -p eufyx
cargo test                                  # core, media, app
cargo build --release -p eufyx              # target/release/eufyx.exe
cargo run --release -p eufy-core --bin eufy-probe -- devices   # core against the real HomeBase (reads)
```

The user usually has `target/release/eufyx.exe` running, which locks it, and only one copy may run (a second
launch just shows the first). Build into a scratch target dir (`CARGO_TARGET_DIR=…`), then stop the running app,
copy the exe over, and start it again. Test hooks (env vars, see `windows/README.md`): `EUFYX_START` (open a
screen), `EUFYX_SELFTEST` (`capture`, `ptzmore`, `lens`, `presets`, `download`, `seek`, `update`, `zones`), `EUFYX_LOG=1`
(`%LOCALAPPDATA%\eufyX\log.txt`), `EUFYX_SAVE_DIR`, `EUFYX_IMPORT_SESSION`, `EUFYX_FPS_LOG` / `EUFYX_FPS_TEST`.
For a signed-out run, point `APPDATA` / `LOCALAPPDATA` at a throwaway folder for that process.

**macOS** (from `windows/`, on a Mac): `RUSTUP_TOOLCHAIN=stable cargo check -p eufyx` / `cargo test` (the pinned
toolchain is Windows' MSVC one); `app/macos/bundle.sh` builds the universal `target/macos/eufyX.app` and
`eufyx-<ver>-macos.zip` (ad-hoc signed, home folder remapped, debug map stripped). Code shared with Windows must
still check for `x86_64-pc-windows-msvc`; OS-specific code goes behind `cfg(windows)` / `cfg(target_os = "macos")`.
For a signed-out run point `HOME` at a throwaway folder. A notification needs the app run from its bundle.

**Releases**: GitHub Releases on the public repo `haidarn2/eufyx`. Assets: `eufyx-<ver>-android.apk`,
`eufyx-<ver>-windows-x64.zip` (exe + NOTICE), `eufyx-<ver>-windows-x64.exe` (the same exe, for the in-app updater), `eufyx-<ver>-macos.zip` (from `bundle.sh`),
`eufyx-<ver>-web.zip` (git archive of the web files), `SHA256SUMS.txt`. The apps update from the latest release
(`windows/app/src/updates.rs`, `android/.../Updates.kt`, `lib/updates.mjs`): they need those asset names and every
asset listed in `SHA256SUMS.txt`. A re-published same version reaches the native apps (a different file uploaded
later), not the web.
Bump the version together in `android/app/build.gradle.kts` (versionName/Code), `windows/Cargo.toml`,
`windows/app/assets/eufyx.rc` (VERSIONINFO) and `package.json`. Build the release exe with
`CFLAGS="-DNDEBUG" RUSTFLAGS="--remap-path-prefix=$(cygpath -w "$USERPROFILE")=~"` (Git Bash; a full rebuild):
otherwise it carries the builder's user folder in library paths, and the AAC decoder's C asserts carry it as UTF-16
(`-DNDEBUG`, not `/DNDEBUG`: Git Bash turns that into a path). Scan the assets for it as UTF-8 and UTF-16. Check every asset for personal strings before uploading.

## Working rules

**Hardware safety (the HomeBase and cameras are the user's real, live system):**

- Reads are fine. **Writes need the user's OK first**: settings, PTZ moves beyond what a test needs, power, locks.
- Never send: event/recording deletes (10069, 10001) unless the user triggers it in the app; firmware or update
  commands (1238, 9242, 9223, 9224, 6287, 9268); storage format/clear (11003, 11004, 11021); the debug commands
  15998/15999.
- **Never send preset `goto` to the S4: it overwrites the slot.** Move with `preview`. A save is applied seconds
  late, so don't move right after saving.
- Never do a password sign-in yourself. Use an existing session (`EUFYX_IMPORT_SESSION`, the web server's
  `.eufy-session.json`, or `adb run-as` into the app's files for Android).
- Mask serials and personal details in logs, commits, screenshots and docs (`T8172P1xxxxxxxxx`). Blur people, faces
  and licence plates in screenshots. Camera footage, snapshots and test clips stay local: delete test captures.

**Testing UI:** never drive the user's mouse or keyboard (no SendInput, SetCursorPos, synthetic clicks or wheel).
Build a self-test behind an env var (as `EUFYX_SELFTEST` does) or ask the user. Screenshots are fine: PrintWindow
for Windows (flag 3), `adb exec-out screencap -d <id>` for the phone, off-screen headed Chrome over DevTools for the
web (headless Chrome and Edge here can't decode H.265).

**Product decisions already made:**

- The Android app is direct-only: don't bring back a "server" mode.
- Android notifications go through the phone's Play services (a Firebase installation in eufy's project,
  `push/Alerts.kt`). Don't bring back the MCS foreground service or its pinned notification. Windows keeps its own
  MCS connection (`windows/core/src/push/`) and lives in the tray.
- Notification style: Windows defaults to "with picture", Android to "text only".
- 12-hour clocks throughout. Copy in the UI is plain and short.
- Fetching eufy's CDN plugin scripts into `reference/eufy-plugins/` is pre-approved. APKs must come from the user's
  own phone, not mirrors.

**Code and git:**

- Match the existing style: doc comments that say what a thing is for and why, in plain sentences; no dead code.
- Line endings are mixed in the working tree (`core.autocrlf=true`; some files CRLF, some LF). Scripted edits
  must keep each file's own endings.
- Keep the three apps in step: a feature or fix on one usually belongs on the others (say so when one is skipped).
- The repo is public. Commits use the GitHub no-reply address (set in this repo's git config); keep serials, P2P
  ids, user paths and people's names out of files and commit messages (tests use made-up ones).
- Commit and push only when the user asks. Never commit `.env`, sessions, `keystore.properties`, `*.jks` or the
  eufy plugin scripts. The Android release key is outside the repo (`%USERPROFILE%\.eufyx\`); losing it means release
  updates can't install over the old app.

## Hardware

- **HomeBase 3** (T8030), wired. It has an **expansion drive**, so recordings live under `/zx/hdd_data1/CameraNN/…`.
- **eufyCam S4** (T8172, channel 6), the user's focus and the only mains-powered camera. Dual lens: a fixed wide
  "bullet" and a PTZ, streamed stacked (wide on top). On mesh Wi-Fi (2.4 GHz, 20 MHz), which is the source of
  most live-view hiccups. Records 24/7 plus events. Four presets (0 = home).
- Battery cameras: T8160 ×5 and a T8600, on the HomeBase's own radio. Two T8506 locks.

## Protocol facts

| What | Command |
| --- | --- |
| Event list | CMD_DATABASE `history_record_info` inner **10011**, `start_date = end_date = yyyyMMdd` (one day at a time; a range answers only part) |
| Latest event per camera | inner 10013 (GET_EVENT_COUNT): each camera's latest event path |
| Event picture | CMD_DATABASE_IMAGE with `<folder of storage_path>/snapshort.jpg` |
| Event download | by `storage_path` over P2P (`p2p.startRecordingDownload`, `finishChannel:255`, `missingCode:-111`) |
| 24/7 ranges / play | 1700 / 6000 and 6001; pause `cmd:1`, resume `cmd:2` (open fields repeated); media on channel 101 |
| Go anywhere (aim) | 1350 sub 6475 `{func:1,id:0,x,y,w:0,h:0,camera_id:0}`, x/y 0–1 of the wide lens (corrected by a measured table) |
| Linkage / tracking | 1350 sub 6474 `{enable}`; 1700 6016 `{value}` (neither reported back) |
| Calibrate | 1350 sub 6251 `{res:0}`, done when the notify's `error_info` is -503 |
| Preset picture | 1700 / 6097 `{value}`, answered by a notify `{data: base64 JPEG, index}` (URL-safe alphabet: `_9j_4AAQ…`) |
| HomeBase storage | envelope 1307 `{cmd: 11001, version: 0, mChannel: 255}` (read) |
| Activity zones | S4: 1350 / 6476 (wide) and 6487 (PTZ, per preset slot), only in the station table's `db_bypass_str`; T8160 / T8600: bare JSON 1204 with its own `account` field. Points 0–1000 of the lens (research/activity-zones.md) |

- 24/7 is saved in ~5-minute files on the 5-minute marks. The open file can't be played, so the last 0–5 minutes
  ("still being saved") aren't playable; 6001 there is accepted but sends nothing. Ranges have real holes.
- `play_speed` is the feed rate: 1 ≈ 2× real time with audio; 2–4 every frame at ~300×, no audio; 8+ keyframes only.
- Recordings change resolution (day substream vs night full size); handle format changes mid-stream.
- The HomeBase lists an event only after it finishes recording. A notification's event is played while it's still
  being written (`lib/underway.mjs`, Android `EventPlayback.openUnderWay`; research/homebase-capabilities.md §13).
- Event rows are in the HomeBase's wall-clock time. The cloud record's `time_zone` is a POSIX TZ rule; use it (not
  the device's zone) for days and "today".
- eufy keeps one session per account + openudid (clients with the same id kick each other out) and caps sessions by
  client kind; each app signs in with its own id. eufy keeps one push token per sign-in.
- Older 24/7 footage takes 0.6–4.6 s to start (no-answer limit 8 s, 12 s for "no footage"). A seek cancels the
  search under way on the **same connection** (pause, then play elsewhere: the new place in 0.5–1.9 s, 8 of 8). A
  play on a **fresh connection** right after giving a search up never answers (0 of 3, even 3 s later), so a stuck
  24/7 stream waits ~8 s before it's reopened. At most one play every 1.5 s. (Probe: `research p2 pb`, 2026-12-08.)
- SDK writes (RTSP, live quality) change the camera but not eufy's cloud copy, so a reboot reverts them. The native
  cores upload confirmed settings changes to the cloud copy themselves.
- The PTZ can't tilt above about the wide lens's horizon line.
- LAN lookups from two of our sessions that reach the HomeBase together get the **same session port**; only one
  session can have it, and the other fell back seconds later. So sessions to a station take turns at the LAN lookup
  (`lan_turn.rs` / `LanTurnstile.kt`: live, then control, then spare). The ~0.5 s the HomeBase then ignores
  lookups is inferred from logs, not probed.
- Switching streams (handover, live ↔ recording) has broken more than once, as a flick or flicker to live: until the
  recording's picture is up the playhead shows the seek's target (not the picture's clock), and when the new stream
  takes over, the old stream's queued pictures are flushed (24/7 arrives ~2× real time, so seconds are queued).
  Check both on Android and Windows after touching `StreamPlayer` / `media/src/player.rs` or `headSec` / `head_sec`.
- Searching `reference/eufy-plugins/*.js`: ids are written like `6e3`. Don't match `[0-9]+` alone (6000 reads as 6).

## Still open

- Event favourites don't work yet. eufy's request (1350 / 1306 `{cmd: 10002, payload: [{data: [{field: has_lock, val}],
  id: record_id}]}`) gets a 132-byte all-zero reply, changes nothing, and stalls the HomeBase's event list for ~1 min.
  While they were being tried (2026-12-08, 10:19–10:40 PM) the S4's 24/7 recording stopped too: a 20-minute hole, the
  only one in days. Tried: level 1 and 2, channel 255 and 6, with and without `transaction`, id as number and text.
  So 0.2.0 hides favourites (`EventActions.FAVOURITES`, `event_edit::FAVOURITES`; the web never had them). Next idea:
  capture what eufy's own app sends. Probe: `:core:run --args="fav <sn> <record id> <1|0> <variant>"`. Don't retry
  without the user's OK.
- Untested on the hardware: settings writes (activity zones: only resending unchanged 6476 / 1204 checked, see
  research/activity-zones.md §9),
  event delete, cruise and default-angle PTZ commands, password sign-in in the native cores (see
  `android/core/PROTOCOL.md`). The 0.3.0 speed changes (LAN lookup turns,
  a stacked first S4 picture shown, one play for a held 24/7 open) are reasoned from logs and unit-tested only:
  check a grid open and a player open with `EUFYX_LOG=1` (no "looking again" or "no answer to P2P_RDY" lines).
- Other models: the native cores' property tables (`ParamTables.kt` / `param_tables.rs`, generated by
  `android/core/tools/gen-catalog.mjs` + `gen-kt.cjs`) cover ~60 eufy models beyond the five here, all untested; an
  unknown camera code still gets live view and events. Standalone cameras (their own station) use the SDK's
  own-session live start, untested. S4-only: dual lens, go-anywhere, tracking, linkage, calibration, cruise, default
  angle (`Device.dualLens` / `dual_lens()`).
- Known bugs not fixed yet (2026-12-09 review): daylight-saving change days are an hour off after 2 AM in all three
  apps (a day is taken as 86400 s; the web also takes "today" from the browser's zone, not the HomeBase's rule); on
  the web an event crossing midnight can't be hit on the timeline; a speed or mute change that gets no answer reopens
  24/7 at the last seek target, not the playhead, and isn't held to the 1.5 s rule; Android's `StreamPlayer` has a
  narrow race between `promote` and `handover`; a day with more than 250 events may lose rows (no paging).
- Ideas: thumbnails on the timeline while scrubbing; playing the not-yet-saved 24/7 stretch; a sturdier fix for the
  S4's live substream lock (RTSP state 1145/1146 reverted once).
- Speed ideas not done yet (from the 2026-12-09 review): a warm spare on Android at resume (only Windows opens one)
  and renewed after its 3 minutes in both; connecting from saved connect facts on a cold start instead of waiting
  ~1 s for the cloud list; event pictures several at a time (one at a time now); a clip cache and next-clip prefetch
  in the native apps (the web has both); preset pictures re-read only after a save or once a day; finished days'
  24/7 ranges cached; Android's decoder built before the first keyframe. Need a hardware test: sending the lens
  switch (6202) with the start; the far-seek stop gap (native waits 300 ms between pause and play, the web 0).
