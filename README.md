# eufyx

**eufyx** (a play on "eufy-fix") is a self-hosted web app for eufy cameras, built on [`@mega-yfue/eufy-sdk`](https://github.com/mega-yfue/eufy-sdk).

## Run it

```powershell
npm install      # also pulls a project-local Node 24 (the SDK needs >= 24.5; system Node is untouched)
npm start        # http://127.0.0.1:8080
```

Sign in on the page. eufy may ask for a captcha or an emailed 2FA code the first time; after that the
session is cached in `.eufy-session.json` and restarts skip login. To log in automatically on start, copy
`.env.example` to `.env` and fill it in.

## Android app

`android/` is a native Android port (Kotlin, Jetpack Compose, hardware video decoding). It can run on its
own (signing in to eufy and talking to the HomeBase over the LAN) or use this server. See
[android/README.md](android/README.md).

## How it works

```
browser ──HTTP/WS──► server.mjs (EufyMega) ──P2P──► HomeBase 3 ──► cameras
                                      └─push/cloud──► eufy cloud (login, device list, events)
```

- The server holds **one** long-lived eufy session. Wired stations (the HomeBase) keep a warm P2P
  connection, so opening a live view skips the cold handshake the phone app pays every time.
- **Live view, low-latency mode (default):** `cam.live()` → every access unit forwarded as it arrives
  (`/ws/live?mode=frames&sn=…`, 16-byte header + Annex-B) → WebCodecs `VideoDecoder` → canvas. Frames are
  paced by the camera's own millisecond clock through an adaptive jitter buffer (95th-percentile lateness,
  60–1500 ms). Audio (AAC-LC via `AudioDecoder`, G.711 A-law by table) is decoded only after Unmute.
- **Live view, compatible mode (fallback):** `cam.recordFragments()` → fMP4 fragments → WebSocket
  `/ws/live?sn=…` → Media Source Extensions in the browser. `lib/mp4-codecs.mjs` reads the exact codec string from the init segment.
- **Audio is stripped from live view for now** (`lib/fmp4-video-only.mjs`). eufy audio is timestamped by
  network arrival with 50–300 ms gaps; Chrome syncs video to that clock and drops to ~4–7 fps. Video-only
  plays at the full ~14–15 fps. `?audio=1` on the WebSocket keeps it (for experiments).
- The cameras switch resolution mid-stream (e.g. 4K ↔ 2304×1296). The init segment is re-tagged
  `hvc1`→`hev1` so the browser expects in-band parameter-set changes.
- The player runs ~1 GOP (≈2 s) + 0.8 s behind live as a jitter buffer, nudging speed ±10% to hold it.

### Measured (Chrome 158, RTX 5070 Ti, HomeBase 3, Dec 2026)

| Camera / mode | First frame | fps | Behind the HomeBase |
| --- | --- | --- | --- |
| S4 (T8172, MultiBridge Wi-Fi), compatible | 4.5 s | 14.3 | ~2–3 s |
| S4, low latency | 3.8 s (0.9 s warm) | 14.6 | 150–300 ms calm, buffer up to ~1.4 s in Wi-Fi hiccups |
| South Gate (T8160, HomeBase radio), low latency | 3.5 s | 15.0 | 80–115 ms |

The S4's hiccups come from its own 2.4 GHz link (pings to it: median 5 ms but p99 150–270 ms, up to 1.2 s
video gaps). The HomeBase↔PC leg is wired and clean (<1 ms). `GET /api/devices/:sn/inspect` shows a
device's raw params plus its network fields (SSID, IP, Wi-Fi RSSI).
### Pan/tilt/zoom (S4 and other `ptz` cameras)

The player shows a PTZ bar under the video for cameras with the `ptz` capability:

- **Pan/tilt pad**: one step per click (hold to repeat). The arrow keys work too. Shift makes a ⅓-size step,
  and steps shrink as you zoom in (the camera divides its turn by the `zoom` value sent with the move).
  ⌂ / `H` returns to the home preset.
- **Zoom** 1–8× (`+`/`-`), **turn speed** Slow/Mid/Fast (param 6015).
- **Presets**: thumbnails of the saved slots (the PTZ half of the stacked image). Click one to move there,
  save the current view into the next free slot, set home, or delete (two clicks).
- **Bullseye (go anywhere)**: on dual-lens cameras, with **both lenses** shown, a target sits on the wide (bullet) lens. Drag it onto
  something, or just click the wide view, and the PTZ turns to that spot. This is the eufy app's
  bullet→PTZ bullseye: SET_PAYLOAD (1350) sub-command 6475 `{func:1, id:0, x, y, w:0, h:0, camera_id:0}`,
  with x/y 0–1 of the wide image (from eufy's T8172 plugin; `func` 1 = go, found on hardware). It works
  without the app's bullet/PTZ linkage switch. The camera's own mapping misses: at 1× the target lands
  ~4% right of and 6–21% above centre, and zoom multiplies the miss. So the server shifts each point by
  the measured miss (`correctAim`, a per-height table measured on this S4); afterwards it lands within
  ~2% at 1× and stays centred at 4×. Targets at the horizon (top ~third of the wide view) are above the
  PTZ's tilt limit and can't be centred; they sit in the upper part of the PTZ view.
- **Lens view**: the S4 streams both sensors stacked in one frame (bullet on top, PTZ below). The header
  picker shows both, the wide lens only or the PTZ only, remembered per camera.

S4 gotchas, found on hardware:
- **Never send preset `goto`.** Its frame is byte-identical to save, and the S4 *overwrites* the slot with
  wherever the camera is pointing. Use `preview` to move to a preset (the server refuses `goto`).
- **A save is stored a few seconds late.** Moving straight after a save stores the new position, so the UI
  blocks moves for 10 s after saving.
- Zoom with a region (`x/y/w/h`) does not aim the PTZ; it zooms around the centre. Aiming is the
  bullseye command above.
- PTZ commands get an answer in ~30–40 ms. Motion reaches the PC ~0.4–0.8 s after a click (motor plus
  the video's trip from the camera through the HomeBase). The server reuses its held `Device`, because
  `getDevice` re-reads the cloud param list (~700 ms) when the last read is a few seconds old.

Tracking switches and calibration (from eufy's T8172 plugin):
- **Auto-tracking** (`ai_tracking_status`): 1700 wrapper, command 6016 `{value}`. This is the SDK's
  `motionTracking`, hidden on the S4 because it lacks `motion_track_status` evidence. eufy's default is on.
- **Bullet → PTZ linkage** (`camera_gun_ball_linkage_switch`): 1350/6474 `{enable}`. eufy's default is off.
- The camera accepts both (answer code 0) but never reports them back, and these writes don't reach
  eufy's cloud copy. So the switch shows the camera's report if one arrives, else the last value set
  here (saved in `.eufy-ptz-state.json`), else eufy's default. The eufy app may show a different value.
- **Calibrate pan/tilt** (`ptz_calibrate`, plugin parser v2): 1350/6251 `{res:0}` via `p2pQuery`. It
  waits up to 70 s for the camera's 1351 notify; `error_info === -503` is the plugin's "done". Moves are
  blocked while it runs.

### Playback (24/7 and event recordings on the HomeBase)

The player's **Playback** tab is a transport bar, a day timeline and the day's events:
- **Timeline** (`public/timeline.js`, canvas). The tinted band with a line along its foot is 24/7 footage,
  blue marks are events, and later today is hatched. Scroll or pinch to zoom (it glides). Swipe or drag to
  pan, and a fling keeps moving. Click anywhere to play from that moment; an event plays from 2 s before
  it. **Drag the playhead to scrub**: the picture follows the drag and playback resumes where you let go.
  Zoom presets are 24h / 6h / 1h / 10m. All times use a 12-hour clock.
- **Transport**: play/pause (Space), back/forward 10 s (← / →, Shift for 1 min), speed 1× 2× 4× 8× 16×
  ([ / ]), sound (M). The clock shows the recorded time of the frame on screen.
- Each camera card has **Live** and **Playback** buttons on hover.
- Sound is on by default. One header button (or M) mutes Live and Playback alike.
- Entering Playback opens **today and starts playing from 12 AM** (the first 24/7 footage after midnight; cameras without 24/7 play the first event). Clicking anything first takes over.
- **Days**: ‹ › and the date button. Each day's data is cached, so going back to one is instant. Today
  refreshes every minute.
- **Event types**: each event is tagged person (blue), vehicle (violet), pet (green) or plain motion (grey).
  The tags come from the HomeBase's AI crops (`record_crop_picture_info.detection_type`, a bit flag:
  1 = face, 2 = person, 4 = vehicle, 8 = pet). Timeline marks take the colour and show the icon once you
  zoom in. The footer legend shows per-type counts, and clicking a type hides or shows it. Chips show
  each event's type icons.
- **Event chips** jump to each event. The chip of the event under the playhead lights up.
- **Cameras that are off** (`enabled: false`, e.g. Garage and Side) get an "Off" badge, and clicking them
  opens Playback directly. If Live reports the camera is disabled, the player switches to Playback. With
  nothing recorded today, autoplay opens the most recent day with recordings (up to two weeks back) at its
  latest event.
- Cameras without 24/7 play events as clips, and **Auto-play next** runs through the day.
- **Zoom into the picture** (live and playback): scroll over the video to zoom around the pointer (up to 8×),
  drag to pan, double-click or press 0 to reset. On the S4 the bullseye still aims correctly while zoomed,
  and a pan never aims the PTZ.
- The player always fits the window. Fullscreen covers the whole player, and the header and controls float
  over the picture while the pointer is near them.
- Live view reconnects by itself (up to 5 times a minute) when the camera drops the stream.
- The lens-view picker applies to recordings too. The live stream stops while you're in Playback, so the
  two don't compete for the camera's Wi-Fi.

How it works (`lib/playback.mjs`):
- **List**: the station's event album query, which is what the eufy app's event list uses: a
  `CMD_DATABASE` read of `history_record_info` with inner cmd **10011** and `start_date = end_date =
  yyyyMMdd`, with `count` large enough for a whole day. It answers every camera's rows; the server keeps
  this camera's finished ones. The SDK's `queryRecordPage` (inner 10017) and `event_record_info` (10072)
  are refused here (-6006). A full-table read only holds rows since the station's last restart, and
  `start_time` cursors don't page.
- **Download**: the row's `storage_path`. This HomeBase keeps recordings on its expansion drive
  (`/zx/hdd_data1/CameraNN/…`), which the SDK's HomeBase 3 download (`/zx/emmcdata/…` only) can't
  reach. The server calls the SDK's internal `p2p.startRecordingDownload` with a station description
  whose `path` answers the real path, so the SDK's transfer and decoding are reused. A 10 s clip takes
  ~2.4 s, a 48 s clip ~3 s.
- **MP4**: ffmpeg wraps the Annex-B video and ADTS audio without re-encoding (`-c copy`, faststart). Clips
  are cached in `.playback-cache/` (gitignored; up to 1.5 GB / 7 days, oldest first) and served with
  Range support for seeking.

**Latest event picture** (`Playback.latestThumb`): a `history_record_info` read with inner cmd **10013**
(GET_EVENT_COUNT, from eufy's "device_thumbnail_path" handler) answers one row per camera,
`{device_sn, payload:{crop_hb3_path, event_count}}`. The path is the event folder's `snapshort.jpg`
(eufy's spelling), fetched over P2P with CMD_DATABASE_IMAGE (`session.requestImage`, plain JPEG; 640×360,
640×720 stacked for the S4). The cloud's `cover_path` is empty on a HomeBase 3. Note the picture is only
refreshed on some events, so it can be days older than the newest recording.

**24/7 (continuous) recording** (`lib/continuous.mjs`, `WS /ws/playback`):
- **Ranges**: 1700 wrapper, `commandType` **6000** `{begin_time, end_time, device_sn, sensor_id:0}` (unix
  seconds). The answer is a 1351 notify `{cmd:6000, payload:{videos:[{start_time, stop_time}]}}`.
- **Stream**: 1700 / **6001** `{play_type:0, cmd:0, begin_time, device_sn, file_path:"", play_speed,
  session_id:125, index:0, sensor_id:0, key:null}`. It starts at the first keyframe at or after
  `begin_time`. Frames arrive on **channel 101**: 1300 video with the 22-byte header and clear Annex-B, and
  1301 audio with a 16-byte header plus ADTS. The 6-byte stamp at byte 14 is epoch ms, so the page shows the
  real recorded time. Resolution follows the recording (960×1080 substream or 2688×3040 full).
- **`play_speed` is the feed rate, not the playback speed**:

  | `play_speed` | What the HomeBase sends |
  | --- | --- |
  | 1 | about 2× real time, with audio |
  | 2–4 | every frame, no audio, about 300× real time (45 s of footage in ~150 ms) |
  | 8 or more | keyframes only (one per ~3.4 s of footage), about 300× real time |

  The server uses the fast feed by default, which gives a first frame ~0.3–0.6 s after a click. It switches
  to the audio feed when you unmute at 1×, and uses the keyframe feed for 16×. A feed change continues from
  a keyframe just ahead, so it's seamless.
- **Pacing**: the server queues frames and releases them on the recording's clock × speed, into the
  frames-mode format of low-latency live, so the page reuses `FramePlayer`. Each frame is stamped with its
  release time, so the page paces it like live whatever the speed, pause or seek.
- **Throttling**: 6001 `cmd:3` pauses the feed, but nothing resumes it (tried 0, 2, 3, 4, 5, 6). So when the
  queue gets far ahead, the server cuts it at its last keyframe and stops the feed (`cmd:1`). When the queue
  runs low it restarts 2 s early and skips to that keyframe. The 150 s soak showed no visible join.
- **Seeking happens in one socket** (`{type:"seek", t, hold}`). Inside the buffer or the last 45 s of
  played footage it's instant: ~20–75 ms to a picture. Otherwise the feed restarts (~0.4–0.7 s). Frames
  still in flight from the old feed are filtered out. `hold` shows one frame and stays paused; that's how
  scrub previews work. The HomeBase serves one 24/7 playback at a time, so a new one replaces the old.
- Measured with `tools/pb247-controls.cjs`: speeds hold 4.00×, 7.96× and 16.06×, and the audio feed starts
  within ~2 s of unmuting.
- Not done yet: event thumbnails (rows name a `snapshort.jpg` on the drive, but the SDK only reads station
  images on a T9000).

`GET /api/devices/:sn/raw-changes` lists raw param changes seen for a device (live pushes and full
reads), for identifying settings the SDK doesn't name.

- Events (motion, doorbell, …) stream to the page over `/ws/events`; a motion push refreshes that
  camera's thumbnail.
- The server listens on `127.0.0.1` only and refuses cross-origin requests. It has no login of its own,
  so don't expose it (HOST=0.0.0.0) without adding auth.

## API

| Endpoint | |
| --- | --- |
| `GET /api/auth` | login state (`logged-out`, `captcha`, `2fa`, `ok`, `error`) |
| `POST /api/auth/login` `{email,password,country}` | start login |
| `POST /api/auth/captcha` `{answer}` · `POST /api/auth/2fa` `{code}` | continue login |
| `GET /api/devices` | devices with capabilities + properties |
| `GET /api/devices/:sn/snapshot[?live=1]` | last push JPEG, or a fresh capture |
| `GET /api/devices/:sn/thumb` | the camera's latest event picture from the HomeBase (what the eufy app's device list shows); `x-event-time` header = when |
| `GET /api/devices/:sn/ptz` | PTZ features + stored presets |
| `POST /api/devices/:sn/ptz` | `{op:"aim",x,y}` (0–1 on the wide lens) · `{op:"tracking"\|"linkage",value}` · `{op:"calibrate"}` · `{op:"move",dir,zoom?}` · `{op:"zoom",value}` · `{op:"speed",value}` · `{op:"preset",verb:"preview"\|"save"\|"delete"\|"setDefault",id}` |
| `GET /api/devices/:sn/ptz/preset/:id/image` | preset thumbnail (JPEG) |
| `GET /api/devices/:sn/events?date=yyyyMMdd` | that day's finished recordings (station local time) |
| `GET /api/activity?date=yyyyMMdd` | every camera's recordings that day, newest first (the home "Today" feed) |
| `GET /api/devices/:sn/events/:id/video` | one recording as MP4 (fetched from the HomeBase on first use, Range-capable) |
| `GET /api/devices/:sn/continuous?from=&to=` | 24/7 footage ranges between two unix-second times (≤ 7 days) |
| `GET /api/devices/:sn/raw-changes` | raw param change log |
| `WS /ws/live?sn=…` | JSON `init` (codecs) then binary fMP4 |
| `WS /ws/live?sn=…&mode=frames` | low-latency live: JSON `config` then binary frames (16-byte header + access unit) |
| `WS /ws/playback?sn=…&t=<unix s>[&speed=1\|2\|4\|8\|16][&audio=1]` | 24/7 recording from `t`, same frame format (bytes 8–15 = recorded time). Send `{type:"seek",t:<epoch ms>,hold}`, `{type:"speed",value}`, `{type:"audio",on}`, `{type:"pause"}` / `{type:"resume"}`; receives `config`, `flush` (before a seek's first frame), `ended`, `error` |
| `WS /ws/events` | auth / push / device events |
