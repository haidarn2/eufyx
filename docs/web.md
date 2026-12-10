# eufyx web app

A self-hosted web app for eufy cameras: a Node server (`server.mjs` + `lib/`) built on
[`@mega-yfue/eufy-sdk`](https://github.com/mega-yfue/eufy-sdk) 0.6.0, and a browser UI in `public/` (plain ES
modules, no build step).

| Home | Player |
| --- | --- |
| ![Home](screenshots/web-home.png) | ![Player](screenshots/web-player.png) |

## Run it

```powershell
npm install      # also pulls a project-local Node 24 (the SDK needs >= 24.5; system Node is untouched)
npm start        # http://127.0.0.1:8080
```

- **ffmpeg** must be on `PATH`: event clips are wrapped in MP4 with it (`lib/playback.mjs`, stream copy, no
  re-encoding). Live view and 24/7 playback don't need it.
- Sign in on the page. eufy may ask for a captcha or an emailed code the first time; after that the session is
  cached in `.eufy-session.json` and restarts skip login.
- To log in automatically on start, copy `.env.example` to `.env` and fill it in (`EUFY_EMAIL`, `EUFY_PASSWORD`,
  `EUFY_COUNTRY`). `.env` can also set `HOST`, `PORT` (default 8080) and `EUFY_LOG` (`debug` | `info` | `warn` |
  `error`).
- `npm run check` syntax-checks the server and every page module.
- Updates: the header shows the server's version; when a newer release is out, an "Update to …" button beside it
  leads to Settings → About, which links to it. Replace the server's
  files with the release's web zip, run `npm install`, and restart.
- Restarting on Windows: `npm start` leaves its `node` child running. Stop the node process whose command line
  contains `server.mjs` before starting again (otherwise port 8080 is in use).

The server listens on `127.0.0.1` only, checks the `Host` header and refuses cross-origin requests. It has no login
of its own, so don't expose it (`HOST=0.0.0.0`) without adding auth. `ALLOWED_HOSTS` (comma-separated) adds host
names it answers to.

## What the page does

- **Sign-in**: email, password and Country / Region. The country is guessed from this connection: the server asks
  Cloudflare's trace, country.is and ipinfo.io at once (`GET /api/geo`, first answer wins, kept for the run; started
  as soon as the page finds it's signed out), else the browser's language; the last one used skips it. Flags are a
  sprite (`public/img/flags.png`, from flag-icons, MIT): Windows has no flag emoji.
- **Cameras**: a card per camera (latest event picture, on/off switch, Live · Playback · Events, signal and power),
  then the other devices (HomeBases first). Both groups can be rearranged by dragging; the order is saved in this
  browser.
- **Events**: every camera's events, newest first, as one feed across days; filter by camera and by what was
  detected; click one to play it. Each event has a download button beside Watch: the browser saves the clip as
  "<camera> event <date time>.mp4" (from `/api/devices/:sn/events/:id/video`, the same MP4 the player plays).
  The player's menu also offers "Download this event's clip".
- **Player**: live and the recordings in one view (below).
- **Camera page** and **HomeBase page**: everything the cloud and the HomeBase report, read-only except a camera's
  name, its few settings (live view resolution, timed snapshots, motion detection) and its activity zones (below).
- **Settings**: notifications, player, account, about. While a page is open, each eufy push that comes in over
  `/ws/events` becomes a browser notification, per these settings. Clicking one opens the event, even while the
  HomeBase is still recording it (`/ws/underway`).

## How it works

```
browser ──HTTP/WS──► server.mjs (EufyMega) ──P2P──► HomeBase 3 ──► cameras
                                      └─push/cloud──► eufy cloud (login, device list, events)
```

- The server holds **one** long-lived eufy session. Wired stations (the HomeBase) keep a warm P2P
  connection, so opening a live view skips the cold handshake the phone app pays every time. The device and its
  cloud record are served from memory too (refreshed in the background once a minute old), so no cloud round trip
  comes before a start.
- **Live view, low-latency mode (default):** `cam.live()` → every access unit forwarded as it arrives
  (`/ws/live?mode=frames&sn=…`, 16-byte header + Annex-B) → WebCodecs `VideoDecoder` → canvas. Frames are
  paced by the camera's own millisecond clock through an adaptive jitter buffer (95th-percentile lateness,
  60–1500 ms). Audio (AAC-LC via `AudioDecoder`, G.711 A-law by table) is decoded only after Unmute.
- **Live view, compatible mode (fallback):** `cam.recordFragments()` → fMP4 fragments → WebSocket
  `/ws/live?sn=…` → Media Source Extensions in the browser. `lib/mp4-codecs.mjs` reads the exact codec string from
  the init segment.
- **Compatible mode strips audio** (`lib/fmp4-video-only.mjs`). eufy audio is timestamped by network arrival with
  50–300 ms gaps; Chrome syncs video to that clock and drops to ~4–7 fps. Video-only plays at the full ~14–15 fps.
  `?audio=1` on the WebSocket keeps it (for experiments).
- The cameras switch resolution mid-stream (e.g. 4K ↔ 2304×1296). The init segment is re-tagged
  `hvc1`→`hev1` so the browser expects in-band parameter-set changes.
- Live view reconnects by itself (up to 5 times a minute) when the camera drops the stream.

### Measured (Chrome 158, RTX 5070 Ti, HomeBase 3, Dec 2026)

| Camera / mode | First frame | fps | Behind the HomeBase |
| --- | --- | --- | --- |
| S4 (T8172, MultiBridge Wi-Fi), compatible | 4.5 s | 14.3 | ~2–3 s |
| S4, low latency | 3.8 s (0.9 s warm) | 14.6 | 150–300 ms calm, buffer up to ~1.4 s in Wi-Fi hiccups |
| T8160 (HomeBase radio), low latency | 3.5 s | 15.0 | 80–115 ms |

The S4's hiccups come from its own 2.4 GHz link (pings to it: median 5 ms but p99 150–270 ms, up to 1.2 s
video gaps). The HomeBase↔PC leg is wired and clean (<1 ms). A camera's page (`GET /api/devices/:sn/details`)
shows its cloud record and params, including its network fields (Wi-Fi signal, IP).

### S4 lenses

The S4 has a fixed wide ("bullet") lens and a PTZ lens. The lens is asked of the camera when the stream starts
(`lib/lens.mjs`, `/ws/live?…&lens=`): `wide`, `ptz`, `pip` (wide main, PTZ inset), `pipptz` (PTZ main, wide inset)
or `both` (stacked, wide on top). The camera's lens choice is sticky across starts, so every S4 start names one. The
SDK shares one live stream per camera across viewers, so the last choice wins for everyone.

### Pan/tilt/zoom (S4 and other `ptz` cameras)

On a camera with the `ptz` capability the player has a joystick button inside the picture's bottom-right
corner (folded by default). It opens a see-through pad:

- **Pan/tilt pad**: one step per click (hold to repeat; the arrow keys work while the pad is open). Shift makes
  a ⅓-size step, and steps shrink as you zoom in (the camera divides its turn by the `zoom` value sent with
  the move). ⌂ / `H` goes to the home preset.
- **Zoom rail**: + / level / − above the joystick, always in view on the S4 (`+` / `-` keys).
- **Presets 1–4**: click to move there (`preview`), press and hold to save the current view into that slot
  (a check shows once the camera has it). A preset goes back to the zoom it was saved with.
- **More**: turn speed Slow/Mid/Fast, the tracking switches, calibration, and the saved views as pictures (make
  home, delete).
- **Aim crosshair (go anywhere)**: on dual-lens cameras a crosshair (Ring / Brackets / Cross / Scope / Off, in
  the player menu and Settings) sits on the wide (bullet) lens. Drag it onto something and let go (or press and
  hold on the wide view), and the PTZ turns to that spot. Controls it passes over fade out. This is the eufy app's
  bullet→PTZ bullseye: SET_PAYLOAD (1350) sub-command 6475 `{func:1, id:0, x, y, w:0, h:0, camera_id:0}`,
  with x/y 0–1 of the wide image (from eufy's T8172 plugin; `func` 1 = go, found on hardware). It works
  without the app's bullet/PTZ linkage switch. The camera's own mapping misses: at 1× the target lands
  ~4% right of and 6–21% above centre, and zoom multiplies the miss. So the server shifts each point by
  the measured miss (`correctAim`, a per-height table measured on this S4); afterwards it lands within
  ~2% at 1× and stays centred at 4×. Targets at the horizon (top ~third of the wide view) are above the
  PTZ's tilt limit and can't be centred; they sit in the upper part of the PTZ view.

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

### Activity zones

The parts of a camera's picture where motion starts a recording; with none, the whole picture is watched. The camera
page's Detection group has an "Activity zones" row (on the S4, T8160 and T8600 on a HomeBase) that opens the editor
at `#/camera/<sn>/zones` (`public/zones.js`):

- The zones are drawn over the latest event picture; the S4's is both lenses stacked, so the editor shows its top
  (wide) half. On the S4 a switch picks the wide or the PTZ lens, and on the PTZ lens a strip picks the preset
  position: each position has its own zones, drawn over that preset's picture (stacked too: its bottom half). Zones
  are fractions 0–1 of the lens's picture, never pixels.
- Click a zone to select it, drag a corner to move it, drag inside it to move the whole zone (kept inside the
  picture). Add zone makes a hexagon in the middle (at most 4 per list on the S4, 2 on the others; all the zones in
  a list have the same number of corners), Delete zone, Undo changes (back to what the camera holds), Save (only
  when something changed). Unsaved edits are kept per lens and position while switching (marked with a dot); Save
  saves the list on screen.

How it works (`lib/zones.mjs`, a port of the Android core's `ZoneSpecs.kt`; research/activity-zones.md):
- Points are 0–1000 of the lens's picture on the wire. eufy rounds `round(f × 1000 + 0.5)`, which moves every point
  by one on each save; the server rounds plainly, kept to 0–1000 (the T8600's list has corners at x = 0), so an
  untouched zone goes back unchanged.
- **S4 (T8172)**: the wide lens in **6476**, the PTZ lens in **6487** with a list per preset position. A write is a
  1350 envelope `{account_id, cmd, mChannel, mValue3: 0, payload}` on the camera's channel: 6476
  `{list:[{sensor_id:0, activezone:{polygens:[{points:[{x,y}…]}]}}]}`, 6487
  `{list:[{sensor_id:1, posZoneList:[{index:<position>, activezone:{polygens}}]}]}` (only the edited position). The
  cloud copy then gets both values whole (base64 JSON), the PTZ one with that position replaced or added.
- **T8160, T8600**: **1204**, the bare JSON under outer command 1204 on the camera's channel, with its own
  `account` field (no `account_id`): `{account, DetSensitivity:0, MoveDetStatus, Normalized:0, zonecount,
  polygens, points:[rectangles of the four-cornered zones]}`; the cloud copy gets base64 of the same. The HomeBase
  keeps only `{Normalized, polygens}`; both forms are read.
- **Reading**: the S4's two values are only in the HomeBase's own param table (the `1103` frame on channel 255),
  in its `db_bypass_str` part (base64, twice), which the SDK drops: it keeps only `params`. So the server keeps
  every 1103 table its station sessions carry (`lib/station-table.mjs`, from the SDK's `p2p` event; the SDK asks
  for one at every session start), and `?fresh=1` asks again with the SDK's own read-only query
  (`ff00000087030000` under outer command 1103 on channel 0), answered in ~70 ms on the LAN. 1204 is also a plain
  param (in the table and the cloud copy). The table's values win over the cloud copy.
- **Writing** waits for the HomeBase's answer (code 0). With no answer, the write counts only when a fresh table
  shows the new zones (a battery camera may be asleep). The held table then gets the new value, and the answer is
  the zones as held now.
- On the hardware so far only through the Android core (2026-12-10): 6476 and 1204 sent back unchanged, both answered
  and confirmed (research/activity-zones.md §9). A real edit, and 6487 per position, are untried.

### Playback (24/7 and event recordings on the HomeBase)

Live and the recordings are **one view** (`public/player.js`, a port of the Android app's player):
- **Timeline** (`public/timeline.js`, canvas): the playhead is fixed in the middle and the day moves under it.
  Its right end today is **live** (a red line with a dot); the stretch the HomeBase hasn't saved yet (24/7 is
  saved in ~5-minute files) is striped and labelled "Still being saved", and coming to rest there goes live.
  Drag to move through time (it stops where it's let go: no fling), wheel or pinch to zoom (1 min to 24 h)
  around the playhead, click to jump. One seek goes out when it comes to rest (or when a drag holds still). The days either side
  scroll in, with a divider and the day's name at midnight; resting there switches day. Events are coloured by
  type (person blue, vehicle violet, pet green, motion grey).
- **LIVE** pill when live; behind it, "N min behind · Go live". Playback that catches up with what's saved
  carries on into a newly saved file, else goes live. Switching keeps the old picture until the new one has one.
- **Transport** (while behind live): previous event · play/pause · next event, speed 1–16× for 24/7. Double-click
  (or double-tap) either side of the picture skips 10 s, more clicks add up; ← / → do the same (Shift: 1 min),
  Space plays/pauses, L goes live, M mutes, F fullscreen, E shows or hides the side list, [ / ] speed, 0 resets
  the picture zoom.
- **Cameras without 24/7** play events as clips: while live the timeline isn't scrubbable (click an event); while
  a clip plays, scrubbing snaps to the clip under the playhead or the next one; when one ends: Next / Loop / Stop
  (player menu). Their clips list beside the picture (or under it on narrow screens); a 24/7 camera's events list
  beside it on wide screens.
- The header has the camera's name, a Local/Remote badge (opens the stream numbers: data rate, buffer, fps,
  stalls, sound), Events (this camera's events), sound, full screen (just the picture: everything else hides, and moving the pointer shows the way out) and a menu (lens, speed, crosshair, night
  vision, live mode low latency / compatible, sound, clip end).
- Opening a camera that's off shows its recordings; with nothing recorded today it opens the most recent day
  with recordings. Scroll over the picture to zoom into it (drag to pan).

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
- **Event pictures**: each event's folder holds a `snapshort.jpg` (eufy's spelling), fetched over P2P with
  CMD_DATABASE_IMAGE (`/api/devices/:sn/events/:id/thumb`).

**Latest event picture** (`Playback.latestThumb`): a `history_record_info` read with inner cmd **10013**
(GET_EVENT_COUNT, from eufy's "device_thumbnail_path" handler) answers one row per camera,
`{device_sn, payload:{crop_hb3_path, event_count}}`. The path is the event folder's `snapshort.jpg`,
fetched with CMD_DATABASE_IMAGE (`session.requestImage`, plain JPEG; 640×360, 640×720 stacked for the S4). The
cloud's `cover_path` is empty on a HomeBase 3. The picture is only refreshed on some events, so it can be days
older than the newest recording.

**Recordings still being written** (`lib/underway.mjs`, `WS /ws/underway`): the HomeBase lists an event only once
it has finished, but its file exists from the first second. The server finds the file (the push's `file_path`,
else a sweep of the seconds around the event's time), downloads it in rounds while it grows, and passes on only
frames newer than the last one sent, paced like 24/7 playback. Details in
[research/homebase-capabilities.md](../research/homebase-capabilities.md) §13.

**24/7 (continuous) recording** (`lib/continuous.mjs`, `WS /ws/playback`):
- **Ranges**: 1700 wrapper, `commandType` **6000** `{begin_time, end_time, device_sn, sensor_id:0}` (unix
  seconds). The answer is a 1351 notify `{cmd:6000, payload:{videos:[{start_time, stop_time}]}}`. The player
  polls ranges only near the live edge.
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
  release time, so the page paces it like live whatever the speed, pause or seek. If the page falls more than
  4 MB behind, frames are held back until it catches up.
- **Pause and resume**: 6001 `cmd:1` pauses the feed (nothing more ~25 ms later); `cmd:2` with the open fields
  repeated (`begin_time` unchanged) resumes it from the exact paused place ~30 ms later, P-frames first. The server
  throttles the feed this way: it pauses it when the queue gets far ahead of the playhead and resumes it when the
  queue runs low. If a resume gets no answer within 3 s, the feed is restarted with `cmd:0`. `cmd:5` (seek) is
  answered but ignored on 24/7 and never sent.
- **Seeking happens in one socket** (`{type:"seek", t, hold}`). Inside the buffer or the last 45 s of
  played footage it's instant: ~20–75 ms to a picture. Otherwise the feed is stopped and restarted at the new
  time. Frames still in flight from the old feed are filtered out. `hold` shows one frame and stays paused;
  that's how scrub previews work. The HomeBase serves one 24/7 playback at a time, so a new one replaces the old.
  A new play goes out at most every 1.5 s (a seek waits its turn and the latest place wins), and a seek to where the
  play under way already goes (within 2 s after its start, like the hold-seek the page sends right after opening)
  takes that play's answer (holding on its first frame) instead of asking again; the pause and new play
  cancel a search still under way (the new place answers in 0.5–1.9 s), while older footage can take up to ~4.6 s
  to start.
- The stretch not saved yet can't be played (a 6001 there is accepted but sends nothing). Resting on an event
  inside it plays that event; elsewhere in it, live.
- Measured with `tools/pb247-controls.cjs`: speeds hold 4.00×, 7.96× and 16.06×, and the audio feed starts
  within ~2 s of unmuting.

Events (motion, doorbell, …) stream to the page over `/ws/events`; a motion push refreshes that camera's
thumbnail.

## API

| Endpoint | |
| --- | --- |
| `GET /api/auth` | login state (`logged-out`, `captcha`, `2fa`, `ok`, `error`) |
| `GET /api/geo` | `{country}`: this connection's country (ISO code, or null), for the sign-in page's guess |
| `GET /api/update[?fresh=1]` | `{version, latest, available, url}`: this server's version and the latest GitHub release (asked at most twice a day; `fresh` asks again) |
| `POST /api/auth/login` `{email,password,country}` | start login |
| `POST /api/auth/captcha` `{answer}` · `POST /api/auth/2fa` `{code}` | continue login |
| `POST /api/auth/logout` | sign out |
| `GET /api/devices[?fresh=1]` | devices with capabilities + properties |
| `GET /api/devices/:sn/describe` | the SDK's description of a device and its properties |
| `GET /api/devices/:sn/details` | the cloud record (secrets left out) and params, for the device pages |
| `POST /api/devices/:sn/control` `{property,value}` | set a property; only `nightVision` is allowed |
| `POST /api/devices/:sn/power` `{on}` | switch a camera on or off |
| `GET /api/devices/:sn/settings` · `POST` `{key,value}` | the camera's settings (live view resolution, timed snapshots, motion detection); a POST answers once the HomeBase accepted it |
| `GET /api/devices/:sn/zones[?fresh=1]` | the camera's activity zones: `{lists:[{lens, position, zones:[{points:[{x,y}]}]}], maxZones, sides, perPosition, fromStation}`, x/y 0–1 of the lens's picture; lens 0 = wide (or only), 1 = the S4's PTZ with its preset position (0-based). `fresh` asks the HomeBase for its param table again. 404 for a camera without zones here |
| `PUT /api/devices/:sn/zones` `{lens, position, zones}` | replace one list (`[]` = the whole picture); answers the zones as held once the HomeBase confirmed it |
| `POST /api/devices/:sn/name` `{name}` | rename a camera (1–127 bytes) |
| `GET /api/devices/:sn/snapshot[?live=1]` | last push JPEG, or a fresh capture |
| `GET /api/devices/:sn/thumb` | the camera's latest event picture from the HomeBase (what the eufy app's device list shows); `x-event-time` header = when |
| `GET /api/devices/:sn/ptz` | PTZ features + stored presets |
| `POST /api/devices/:sn/ptz` | `{op:"aim",x,y}` (0–1 on the wide lens) · `{op:"tracking"\|"linkage",value}` · `{op:"calibrate"}` · `{op:"move",dir,zoom?}` · `{op:"sweep"}` (360°) · `{op:"zoom",value,region?}` · `{op:"speed",value}` (1–5) · `{op:"preset",verb:"preview"\|"save"\|"delete"\|"setDefault",id}` |
| `GET /api/devices/:sn/ptz/preset/:id/image` | preset thumbnail (JPEG) |
| `GET /api/devices/:sn/events?date=yyyyMMdd` | that day's finished recordings (station local time) |
| `GET /api/devices/:sn/events/:id/thumb` | one event's picture (JPEG) |
| `GET /api/devices/:sn/events/:id/video` | one recording as MP4 (fetched from the HomeBase on first use, Range-capable) |
| `GET /api/activity?date=yyyyMMdd` | every camera's recordings that day, newest first (the Events feed) |
| `GET /api/activity/last-day?before=YYYY-MM-DD[&sn=][&type=]` | the newest earlier day with events |
| `GET /api/devices/:sn/continuous?from=&to=` | 24/7 footage ranges between two unix-second times (≤ 7 days) |
| `WS /ws/live?sn=…[&lens=]` | JSON `init` (codecs) then binary fMP4 |
| `WS /ws/live?sn=…&mode=frames[&lens=]` | low-latency live: JSON `config` then binary frames (16-byte header + access unit) |
| `WS /ws/playback?sn=…&t=<unix s>[&speed=1\|2\|4\|8\|16][&audio=1]` | 24/7 recording from `t`, same frame format (bytes 8–15 = recorded time). Send `{type:"seek",t:<epoch ms>,hold}`, `{type:"speed",value}`, `{type:"audio",on}`, `{type:"pause"}` / `{type:"resume"}`; receives `config`, `flush` (before a seek's first frame), `ended`, `error` |
| `WS /ws/underway?sn=…&at=<unix s>[&path=]` | a recording still being written, from its start, same frame format; `{type:"pause"\|"resume"}` |
| `WS /ws/events` | auth / push / device events |

## Diagnostic scripts

`tools/` holds Node scripts that measure the stream, PTZ latency, aim accuracy and 24/7 playback against a
running server. See [tools/README.md](../tools/README.md).
