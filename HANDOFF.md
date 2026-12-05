# Handoff: eufy-fix (2026-12-05)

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

## In progress: 24/7 (continuous) playback

The user confirmed 24/7 is on and the eufy app previews it. Everything below was **verified on the
hardware**; only the build is left.

1. **Which time ranges have footage**: 1700 wrapper, `commandType` **6000** (`APP_CMD_PLAYBACK_SYNC_DATA`)
   on the camera's channel, with data `{begin_time, end_time, device_sn: <camera sn>, sensor_id: 0}`, times
   in unix **seconds**. The answer is a 1351 notify `{cmd:6000, payload:{begin_time, end_time, account,
   videos:[{start_time, stop_time}, …]}}`. Dec 4 answered one block, 00:00–24:00.
   `client.p2p.p2pControlQuery(sn, 6000, data)` should work for this; it matches on `json.cmd === param`.
2. **Stream from a time**: 1700, `commandType` **6001** (`COMMAND_INDOOR_RECORD_PLAY`), data
   `{play_type:0, cmd:0, begin_time:<unix s>, device_sn, file_path:"", play_speed:1, session_id:125, index:0,
   sensor_id:0, key:null}`. `device_sn` can be the camera or the HomeBase serial.
   - The station replies with code 0, then about 1.2 s later media arrives as session `"data"` frames:
     `CMD_VIDEO_FRAME` 1300 and `CMD_AUDIO_FRAME` 1301, **dataType 1, channel 101**.
   - Video: a 22-byte header (`u32LE len @0 · u8 flags @4 (bit0 keyframe) · u16 seq @6 · i16 width @10 ·
     i16 height @12 · u32LE ms timestamp @14`), then **clear Annex-B H.264** (here 960×1080, stacked).
     Large keyframes may split at 400000 bytes (see the SDK's `AccessUnitAssembler`).
   - Audio: a 16-byte header, then ADTS AAC.
   - About 20 fps arrived in the first 4 s, a bit faster than real time at the start.
3. **Control**: same 6001 with `cmd` **1 = stop**, **3 = pause** (and resume?, untested). Speed goes through
   `APP_CMD_RECORD_PLAY_CTRL` 1026 `{type, frame}`. Stop was sent after each test; check playback ends.
4. **Event streaming the app's way** (alternative to whole-file download): 6001 `{cmd:0, play_type:1,
   play_speed, device_sn:<HomeBase sn>, record_id, key, file_path}`.

**Plan:** add `WS /ws/playback?sn=&t=<unix s>`. The server sends the 6001 start, forwards channel-101
1300/1301 frames to the browser in the existing frames-mode format (16-byte header, see `streamFrames` and
`FramePlayer` in public/app.js), and sends stop on socket close. Reuse `FramePlayer` for 24/7 playback.
Pacing: the HomeBase sends slightly faster than real time, so watch the decoded-frame queue (consider
pause/resume or dropping when far ahead). Draw 24/7 coverage (from 6000) as a background band on the
timeline, with events on top; clicking anywhere on the band plays from that time.

Exploration helper: `POST /api/devices/:sn/explore` in server.mjs (**marked TEMP**). It takes
`{kind:"table", table, inner?, query?}` for station DB reads, and `{kind:"sniff", param:6000|6001, data,
channel?, waitMs?, stop?}`, which sends a 1700 command and summarises every frame the station returns.
Remove it once 24/7 playback is built.

## Wire facts (from eufy's plugins + hardware)

| What | Command |
| --- | --- |
| Go anywhere (aim) | 1350 sub 6475 `{func:1,id:0,x,y,w:0,h:0,camera_id:0}`, x/y 0–1 of the wide lens |
| Linkage switch | 1350 sub 6474 `{enable}` (not reported back) |
| Auto-tracking | 1700 6016 `{value}` (not reported back) |
| Calibrate | 1350 sub 6251 `{res:0}`, done notify `error_info === -503` |
| Event list | CMD_DATABASE `history_record_info` inner **10011**, `start_date=end_date=yyyyMMdd`, `start_id:0`, `count` ≥ day size |
| Event download | SDK `p2p.startRecordingDownload(sn, {path:()=>storage_path, sealed:false, finishChannel:255, chunkBytes:4e5, missingCode:-111}, …)` |
| 24/7 ranges / play | 1700 6000 / 6001 (above) |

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

- 24/7 playback (above), then speed control and scrubbing.
- Event thumbnails: rows name `…/snapshort.jpg` on the drive, but the SDK reads station images only on a
  T9000. Try `APP_CMD_RECORD_VIEW`/GET_IMAGE-style commands from the T8030 plugin.
- Turn off the S4's live substream lock more robustly; the RTSP state (1145/1146) reverted once.
- Possibly a custom HomeBase-side service later (the user's long-term idea).
