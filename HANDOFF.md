# Handoff: eufy-fix (2026-12-05, updated after 24/7 playback)

A self-hosted web app for the user's eufy cameras, built on `@mega-yfue/eufy-sdk` 0.6.0. The goal is
reliable live view (the eufy app buffers and retries) and, longer term, a replacement for the app. README.md
covers how to run it, the architecture and the API. This file is the state of play and what to do next.

## Hardware (as measured)

- **HomeBase 3** `T8030P132251257B` ("Mentino"), wired, LAN 192.168.1.250, firmware ≥ 4.2. It has an
  **expansion drive**, so recordings live under `/zx/hdd_data1/CameraNN/…`.
- **eufyCam S4** `T8172P1xxxxxxxxx` (channel 6) is the user's focus. It is the only mains-powered camera.
  Dual lens: a fixed wide "bullet" plus a PTZ, streamed **stacked in one frame** (bullet on top). It's on
  MultiBridge Wi-Fi (mesh SSID, 2.4 GHz ch 11, 20 MHz), IP 192.168.1.197. **24/7 recording is on**
  (param 3103 = 1), plus event recordings.
- Battery cameras: T8160 ×5 and T8600 Garage, on the HomeBase's own radio. Two T8506 locks.

## Done and working

- Login (captcha/2FA, cached session), device grid, events WebSocket, snapshots.
- **Live view**: low-latency WebCodecs mode (~100–300 ms behind the HomeBase) plus an MSE fallback.
  S4 Wi-Fi tuning (Full HD tier, 20 MHz) cut stalls about 4×.
- **S4 PTZ bar**: step pad (Shift = fine step, steps shrink with zoom), zoom 1–8×, turn speed, presets
  (thumbnails, save, set home, delete), lens view (both / wide / PTZ).
- **Bullseye "go anywhere"**: drag or click on the wide lens to aim the PTZ (1350/6475), with a measured
  aim correction (`correctAim` in server.mjs).
- **Auto-tracking and bullet → PTZ linkage switches** (6016 / 1350·6474) and **Calibrate** (1350/6251).
- **Event playback**: Playback tab, 24 h zoomable timeline, auto-play next. Clips are downloaded from the
  expansion drive by their `storage_path` and wrapped in MP4 with ffmpeg (`lib/playback.mjs`).
- PTZ clicks answer in ~40 ms. The server reuses its held `Device` instead of `getDevice` (~700 ms cloud
  round trip).

## 24/7 (continuous) playback: done (2026-12-05)

Built in `lib/continuous.mjs`, with `/api/devices/:sn/continuous` and `WS /ws/playback`. README's
Playback section covers the wire details and pacing. Facts worth keeping:
- 6000 gives the ranges; 6001 `cmd:0` streams from `begin_time` (it starts at the first keyframe at or
  after it). Media arrives on **channel 101**, clear H.264 + ADTS, and the stamp @14 (6 bytes) is epoch ms.
- 6001 `cmd:1` stops and `cmd:3` pauses, but **nothing resumes** (tried 0/2/3/4/5/6). The server throttles
  the ~2× feed by stopping and restarting at a keyframe (seamless).
- Recordings change resolution (960×1080 substream in daytime on Dec 4, 2688×3040 at night).
- Dec 3 has partial coverage (2.3 h), so ranges really have holes; the release clock skips gaps > 3 s.
- `play_speed` is the feed rate: 1 is about 2× real time with audio; 2–4 send every frame at ~300× with no
  audio; 8+ send keyframes only. The server picks the feed: fast by default, audio when unmuted at 1×,
  keyframes for 16×.
- Speed (1–16×), in-socket seek, scrub previews (`hold`) and a 45 s back-buffer are built. The timeline is a
  canvas (`public/timeline.js`) and uses 12-hour times.
- Untested: how the stream behaves right at "now" on today's footage (it should end and say so).
- `tools/pb247.cjs` is the soak/seam test; `tools/pb247-controls.cjs` exercises every control.

The TEMP explore endpoint has been removed.

## Wire facts (from eufy's plugins + hardware)

| What | Command |
| --- | --- |
| Go anywhere (aim) | 1350 sub 6475 `{func:1,id:0,x,y,w:0,h:0,camera_id:0}`, x/y 0–1 of the wide lens |
| Linkage switch | 1350 sub 6474 `{enable}` (not reported back) |
| Auto-tracking | 1700 6016 `{value}` (not reported back) |
| Calibrate | 1350 sub 6251 `{res:0}`, done notify `error_info === -503` |
| Event list | CMD_DATABASE `history_record_info` inner **10011**, `start_date=end_date=yyyyMMdd`, `start_id:0`, `count` ≥ day size |
| Event download | SDK `p2p.startRecordingDownload(sn, {path:()=>storage_path, sealed:false, finishChannel:255, chunkBytes:4e5, missingCode:-111}, …)` |
| 24/7 ranges / play | 1700 6000 / 6001, stop `cmd:1`, pause `cmd:3` (no resume); media on channel 101 |

Search tip for `reference/eufy-plugins/*.js` (eufy's scripts, kept locally and git-ignored): ids are
written like `6e3`. **Don't match `[0-9]+` alone** (that bug cost an hour: 6000 was read as 6).

## Gotchas

- **Never send preset `goto` to the S4**: it overwrites the slot. Move with `preview`. A save is applied
  seconds late, so don't move right after saving.
- SDK writes (RTSP, quality, the switches above) don't reach eufy's cloud copy; a camera reboot reverts to
  the cloud values. Persistent settings must be changed in the eufy app.
- The PTZ can't tilt above about the wide view's horizon line.
- Restarting the server on Windows: `npm start` leaves its `node` child running. Kill the node process
  whose command line contains `server.mjs` before starting again (port 8080 in use otherwise).
- Recordings and snapshots are camera footage: delete test captures. `.playback-cache/` is git-ignored.
- The user pre-approved fetching eufy CDN plugin scripts. Not APK mirrors: the APK should come from their
  own phone if ever needed (Java 25 is installed for jadx).

## Next ideas (not started)

- Thumbnails on the timeline while scrubbing (the fast feed could grab keyframes along the day).
- Event thumbnails: rows name `…/snapshort.jpg` on the drive, but the SDK reads station images only on a
  T9000. Try `APP_CMD_RECORD_VIEW`/GET_IMAGE-style commands from the T8030 plugin.
- Turn off the S4's live substream lock more robustly; the RTSP state (1145/1146) reverted once.
- Possibly a custom HomeBase-side service later (the user's long-term idea).
