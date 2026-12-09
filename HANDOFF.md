# Handoff: eufy-fix (updated 2026-12-08)

Replacement apps for the user's eufy cameras: a web app (Node server on `@mega-yfue/eufy-sdk` 0.6.0 + browser UI),
a native Android app (`android/`) and a native Windows app (`windows/`, Rust). The goal is reliable live view (the
eufy app buffers and retries) and, longer term, a replacement for the eufy app. README.md is the front page;
`docs/web.md`, `android/README.md` and `windows/README.md` cover each app. This file is the state of play and what
to do next.

## Hardware (as measured)

- **HomeBase 3** `T8030P1xxxxxxxxx` ("the HomeBase"), wired, LAN `192.168.1.x`, firmware 3.8.9.4. It has an
  **expansion drive**, so recordings live under `/zx/hdd_data1/CameraNN/…`.
- **eufyCam S4** `T8172P1xxxxxxxxx` (channel 6) is the user's focus. It is the only mains-powered camera.
  Dual lens: a fixed wide "bullet" plus a PTZ. It's on MultiBridge Wi-Fi (mesh network, 2.4 GHz ch 11, 20 MHz),
  IP `192.168.1.x`. **24/7 recording is on** (param 3103 = 1), plus event recordings.
- Battery cameras: T8160 ×5 and T8600 Garage, on the HomeBase's own radio. Two T8506 locks.

## State of play (2026-12-08)

- **v0.1.0** of all three apps is packaged for GitHub Releases (Android APK, Windows zip, web zip). Release APKs
  are signed with the key in `android/keystore.properties` (gitignored).
- **All three apps**: home cards, one player for live + 24/7 + event clips, S4 lens chosen at the stream (wide,
  PTZ, both, picture-in-picture), 24/7 pause/resume (6001 `cmd:1` / `cmd:2`), ranges polled only near the live
  edge, PTZ presets return to their saved zoom, events feed across days.
- **Android and Windows**: protocol cores of their own (Kotlin, and a Rust port of it), remote access (lookup
  servers + relay), live grid of up to 8 cameras with a best-fit layout (PTZ cameras in their own block), camera
  settings, snooze and the S4 signal test, locks, People, event favourites/delete, snapshot / record live / save
  clip, firmware update rows on the camera and HomeBase pages, eufy's product pictures and model names.
- **Notifications**: Android now uses the phone's Play services (a Firebase installation in eufy's project,
  `EufyFirebase.kt` + `push/Alerts.kt`); the old foreground service and MCS client are gone. Windows keeps its own
  MCS connection (`windows/core/src/push/`) and shows toasts; it lives in the tray (closing hides it and stops
  streams at once; minimising stops them after 3 s). The web page turns pushes into browser notifications while
  it's open.
- **Recordings still being written** (a notification's event before the HomeBase lists it): found by file and
  followed in download rounds (`lib/underway.mjs`, Android `EventPlayback.openUnderWay`).
  `research/homebase-capabilities.md` §13 has the measurements.
- Still untested on the hardware (see `android/core/PROTOCOL.md`): settings writes, event favourite/delete, cruise
  and default-angle PTZ commands, password sign-in in the native cores.

## Web app: done and working

- Login (captcha/2FA, cached session), device cards, events WebSocket, snapshots.
- **Live view**: low-latency WebCodecs mode (~100–300 ms behind the HomeBase) plus an MSE fallback.
  S4 Wi-Fi tuning (Full HD tier, 20 MHz) cut stalls about 4×.
- **S4 PTZ**: step pad (Shift = fine step, steps shrink with zoom), zoom rail, turn speed, presets
  (thumbnails, save, set home, delete), lens choice.
- **Bullseye "go anywhere"**: drag or click on the wide lens to aim the PTZ (1350/6475), with a measured
  aim correction (`correctAim` in server.mjs).
- **Auto-tracking and bullet → PTZ linkage switches** (6016 / 1350·6474) and **Calibrate** (1350/6251).
- **Event playback**: clips are downloaded from the expansion drive by their `storage_path` and wrapped in MP4 with
  ffmpeg (`lib/playback.mjs`). Event pictures come from each event folder's `snapshort.jpg`.
- **24/7 playback** (`lib/continuous.mjs`, `WS /ws/playback`): speed 1–16×, in-socket seek, scrub previews
  (`hold`), a 45 s back-buffer, pause/resume. `docs/web.md` has the wire details.
- PTZ clicks answer in ~40 ms. The server reuses its held `Device` instead of `getDevice` (~700 ms cloud
  round trip).

## 24/7 facts worth keeping

- 6000 gives the ranges; 6001 `cmd:0` streams from `begin_time` (it starts at the first keyframe at or
  after it). Media arrives on **channel 101**, clear H.264/H.265 + ADTS, and the stamp @14 (6 bytes) is epoch ms.
- 6001 `cmd:1` pauses and `cmd:2` (open fields repeated) resumes from the exact place (research/probes-2.md §3).
  `cmd:5` is answered but ignored on 24/7. The feed is throttled by pausing it far ahead of the playhead.
- Recordings change resolution (960×1080 substream in daytime, 2688×3040 at night).
- Ranges really have holes; the release clock skips gaps > 3 s.
- `play_speed` is the feed rate: 1 is about 2× real time with audio; 2–4 send every frame at ~300× with no
  audio; 8+ send keyframes only. The server picks the feed: fast by default, audio when unmuted at 1×,
  keyframes for 16×.
- The stretch not saved yet (the last few minutes) can't be played: 6001 there is accepted but sends nothing.
- `tools/pb247.cjs` is the soak/seam test; `tools/pb247-controls.cjs` exercises every control.

## Wire facts (from eufy's plugins + hardware)

| What | Command |
| --- | --- |
| Go anywhere (aim) | 1350 sub 6475 `{func:1,id:0,x,y,w:0,h:0,camera_id:0}`, x/y 0–1 of the wide lens |
| Linkage switch | 1350 sub 6474 `{enable}` (not reported back) |
| Auto-tracking | 1700 6016 `{value}` (not reported back) |
| Calibrate | 1350 sub 6251 `{res:0}`, done notify `error_info === -503` |
| Event list | CMD_DATABASE `history_record_info` inner **10011**, `start_date=end_date=yyyyMMdd`, `start_id:0`, `count` ≥ day size |
| Event download | SDK `p2p.startRecordingDownload(sn, {path:()=>storage_path, sealed:false, finishChannel:255, chunkBytes:4e5, missingCode:-111}, …)` |
| 24/7 ranges / play | 1700 6000 / 6001; pause `cmd:1`, resume `cmd:2`; media on channel 101 |

Search tip for `reference/eufy-plugins/*.js` (eufy's scripts, kept locally and git-ignored): ids are
written like `6e3`. **Don't match `[0-9]+` alone** (that bug cost an hour: 6000 was read as 6).

## Gotchas

- **Never send preset `goto` to the S4**: it overwrites the slot. Move with `preview`. A save is applied
  seconds late, so don't move right after saving.
- SDK writes (RTSP, quality, the switches above) don't reach eufy's cloud copy; a camera reboot reverts to
  the cloud values. The native cores upload confirmed settings changes to the cloud copy themselves.
- The PTZ can't tilt above about the wide view's horizon line.
- Restarting the server on Windows: `npm start` leaves its `node` child running. Kill the node process
  whose command line contains `server.mjs` before starting again (port 8080 in use otherwise).
- Recordings and snapshots are camera footage: delete test captures. `.playback-cache/` is git-ignored.
- A release-signed APK can't install over a debug-signed one: uninstall first (that clears the sign-in).
- The user pre-approved fetching eufy CDN plugin scripts. Not APK mirrors: the APK should come from their
  own phone if ever needed (Java 25 is installed for jadx).

## Next ideas (not started)

- Thumbnails on the timeline while scrubbing (the fast feed could grab keyframes along the day).
- Play the 24/7 stretch not saved yet: its files aren't at the event layout; the plugin's `file_record_info`
  table may name them (a read gave no complete answer in 20 s).
- Turn off the S4's live substream lock more robustly; the RTSP state (1145/1146) reverted once.
- Possibly a custom HomeBase-side service later (the user's long-term idea).
