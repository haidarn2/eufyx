# Probes, round 2: lenses, stills, playback verbs, pushes, SEI, settings (measured 2026-12-06)

HomeBase 3 (T8030, firmware 3.8.9.4, database version 1.2.0.1), S4 (T8172, channel 6, firmware 1.1.1.6), T8160
"South Gate" (channel 1), Garage T8600 (channel 4, offline today), two T8506 locks. Measured from the PC (wired) at
night (05:45–06:30 local, IR picture), so bitrates are night figures; daytime ones will be higher.

Tool: `android/core/src/main/kotlin/dev/eufyfix/core/tools/Probes2.kt`, run as
`./gradlew :core:run --args="research p2 <what> …"` (or `:core:installDist` and `core/build/install/core/bin/core
research p2 …`). It lives in the Kotlin core because the Rust core keeps its P2P session types private to the
library (exposing them would mean changing `windows/core/src/lib.rs`). `EUFY_PROBE_OUT=<scratch dir>` receives the
first/middle/last keyframe of each live run and SEI dumps; nothing is written into the repo. Subcommands:

| Subcommand | What |
| --- | --- |
| `params <sn…> [ids=a,b]` | device-list params (cloud `get_device_param_list`), base64/JSON opened, free text masked |
| `cloudparams <sn>` | `v3/app/get_devs_params` (read) |
| `stparams <sn> [ids]` | the station's own param table (1103 frame pushed on every session) |
| `lens <sn> <variants file> [ms]` | one live start per JSON line (`_name`, `_switch:[afterMs, cameraId]`, `_drop:[keys]`) |
| `liveok <sn> [runs] [ms]` | plain starts vs starts followed by `1350/1427` |
| `sei <sn> [ms]` | NAL-type census and SEI dump |
| `snap <sn> <cond.json…>` | `1306` database query (`EUFY_INNER`, `EUFY_TABLE`, `EUFY_SHOW`) |
| `pb <sn> <beginSec> <script>` | 24/7 `1700/6001` verbs: `w<ms>`, `seek<+s>` (cmd 5), `seekr`, `seekms`, `restart<+s>`, `pause`, `resume`, `stop` |
| `listen <sn> [min]` | idle control session, logs every non-media frame |
| `ask <sn> <1194|1195|1405|1433> [cam|hb|ch] [set|set3|setnull|void|int]` | read-only notify queries; faces print field names and counts only |

Rules kept: nothing written to any device, station or cloud; no PTZ move/zoom/preset; no alarms, lights, power, locks,
deletes; no Wi-Fi scan (3012); one stream at a time; every session closed. Media dumps lived only in the session
scratch folder and were deleted at the end.

**One side effect needs the user — see the warning in section 1.**

---

## 1. S4 single lens / picture-in-picture (1350/1003 start payload, 1350/6202)

**It works: the S4 honours a one-entry `chn_list` and `stitch_mode:7`.** The lens was identified by decoding the
keyframes (wide = driveway, PTZ = porch).

Start = today's payload `{ClientOS, accountId, camera_type, entrytype:0, key, streamtype:2}` plus:

| View | Extra start fields | Picture | First frame | Steady bitrate | Keyframes |
| --- | --- | --- | --- | --- | --- |
| today (both, stacked) | none (`camera_type:0`) | 1280×1440 wide over PTZ, → 1920×2160 after ~5 s | 269 ms | 1044 kbit/s | 48–255 KiB (131 typical) |
| **wide only** | `camera_type:0, stitch_mode:1, chn_list:[{sensor:0, cameraType:0}]` | 1280×720 wide lens | 176–263 ms | 713–762 kbit/s | 81–101 KiB |
| **PTZ only** | `camera_type:1, stitch_mode:1, chn_list:[{sensor:1, cameraType:1}]` | 1280×720 PTZ lens | 175–297 ms | 366–408 kbit/s | 35–76 KiB |
| **PiP, wide main** | `stitch_mode:7, station_video_type:2, chn_list:[], pip_cord:{x1:650,y1:650,x2:1000,y2:1000}` | 1280×720 wide, PTZ inset exactly in that box (thousandths) | 944 ms | 940 kbit/s | 70–105 KiB |
| **PiP, PTZ main** | `stitch_mode:7, station_video_type:0, chn_list:[]` | 1280×720 PTZ, wide inset top-left | 245 ms | 448 kbit/s | 35–78 KiB |

All at 15 fps, H.265, keyframe every 2.0 s, no gap over 500 ms in any run. `sensor:2`/`camera_type:2` also gave the PTZ
lens. Single-lens streams are 1280×720 instead of 1280×1440: roughly 30 % fewer bits for the wide lens and 60 % fewer
for the PTZ lens at night, keyframes 1.5–3× smaller, and a 720p decode instead of 1280×1440.

Ignored by this firmware (the camera keeps its current lens): `camera_type` without `chn_list`; any two-entry
`chn_list` (`[{sensor:0,cameraType:0},{sensor:1,cameraType:1}]`) with `stitch_mode` 0–6, 8, 9 or 12, with or without
`camera_type`; `view_mode:-1`; `station_video_type:1`.

**Mid-stream switch** `1350/6202 {camera_id, channel_id:<camera channel>, msgType:16}` (mValue3 0): answered with result 0
and echoed to every session as a 1351 notify `{cmd:6202, mChannel, mValue3, payload:{camera_id, channel_id, msgType}}`.
- `camera_id:0` (and `2`) → both lenses: first new keyframe after 0.33–0.38 s (2.2 s once), but it starts at **2688×3040
  with 380–447 KiB keyframes for ~2 s** before settling at 1280×1440 (1.3–1.7 Mbit/s over the first seconds).
- `camera_id:1` → no visible change (tried from wide and from PiP).
- The switch lasts for that stream only (see below).

> **Warning — the lens choice is sticky, and the S4 is now left on the wide lens.** A start with a one-entry
> `chn_list` or `stitch_mode:7` changes what later starts *without* lens fields get, including today's default start
> used by all our apps and the Node server. After the last lens test today's default start returns **wide only,
> 1280×720**, not the stacked 1280×1440 the apps crop. It was still so after 15 minutes with no S4 stream at all
> (last check 06:31), and after every reset attempt that stays within "start a stream" (two-entry lists, stitch modes
> 0–12, `view_mode:-1`, `6202 camera_id:0` followed by a new start). Nothing in the station's param table changed (6205/6243 = 12, 2730 `cur_mode:9` before and
> after; only `db_bypass_str` gained the last 6202 and 1427 payloads). Ways back, all needing the user: open the S4's
> live view in the eufy app and pick the dual view there (the app sends its own start), or restart the S4 (not done:
> power commands are off limits). Until then the apps show the wide lens where they expect the stacked picture.
>
> **Since then (branch r2-stream):** every S4 live start in the three apps names its lens, and "both" is the plain
> start followed by `6202 camera_id:0`, so the apps no longer depend on what the camera remembers. Older builds (and
> the eufy app's own default) still get the remembered lens: the hardware tests ended on a wide-only start, as the
> probe had left it.

**Use this in the apps**
- Always send the lens fields explicitly; never rely on the default start for the S4 again:
  wide = `chn_list:[{sensor:0,cameraType:0}], camera_type:0, stitch_mode:1`; PTZ = `chn_list:[{sensor:1,cameraType:1}],
  camera_type:1, stitch_mode:1`; PiP = `stitch_mode:7` + `station_video_type` (0 = PTZ main, 2 + `pip_cord` = wide main).
- "Both lenses": start (any payload) then `1350/6202 {camera_id:0, channel_id, msgType:16}`; budget a 2 s 4K burst. If the
  user mostly looks at one lens, start that lens alone: it is the cheapest picture over the S4's Wi-Fi.
- Lens switch from the menu: restart the stream with the new `chn_list` on the same session (first frame 0.18–0.30 s)
  rather than 6202 (which only reaches "both").
- Size the decoder and crop logic from the SPS of each keyframe, not from the requested view: a start can open with a
  2688×3040 keyframe (the recording stream's) before the requested layout arrives.

## 2. Snapshot timeline stills (param 6453, table `snapshot_pic_info`)

- **The setting is already on.** 6453 is not in the cloud params (device list or `get_devs_params`), but the station
  table carries it for channel 6: `db_bypass_str` entry `param_type 6453 = base64 {"enable":1,"interval":600}`
  (the plugin's default interval is 30; 600 is presumably seconds = every 10 min). No approval needed for the setting.
- **The list query is not supported on this firmware.** `1306 {cmd:10066, table:"snapshot_pic_info", payload:<cond>,
  transaction}` answers `{"mIntRet":-6006,"msg":"ERROR_NO_SUPPORT","version":"1.2.0.1"}` within 10–20 ms for `{}`,
  `{device_sn}`, `{device_sn, start_time, end_time}` and `{device_sn, sensor_id, offset, count, start_time, end_time}`,
  and equally for `daily_security_report_info`: inner 10066 itself is missing from the HomeBase's database (same code
  as `event_record_info`/10072). Inner 10011 with `table:"snapshot_pic_info"` ignores the table and returns
  `history_record_info`. So no row shape, no paging and no still could be fetched (`1308` needs a file name; guessing
  names was not tried).
- **Use this in the apps:** nothing to build yet. Re-test `snap` after a HomeBase firmware update (eufy's new player
  gates on newer HomeBase versions). Until then the timeline can use what exists: event thumbnails (`thumb_path`) and
  our own cached frames.

## 3. 24/7 playback verbs (1700/6001, `play_type:0`)

Session per test, S4, footage from ~1 h earlier, `play_speed:1`. Open = `{play_type:0, cmd:0, begin_time, device_sn,
file_path:"", play_speed, session_id:125, index:0, sensor_id:0, key:null}`.

| Verb | Result |
| --- | --- |
| open (`cmd:0`) | first frame 1.46–1.95 s |
| **`cmd:5` + `begin_time`** (absolute s, relative s, or ms) | result 0, **ignored**: the feed carries on from where it was |
| restart: `cmd:1` then `cmd:0` at the new time | first frame at the target 1.23–1.41 s (keyframe first) |
| **`cmd:1`** (short form `{cmd:1, play_type, device_sn, play_speed, session_id, sensor_id}` or all open fields repeated) | **pause**: no frame after ~25 ms |
| **`cmd:2`** with the open fields repeated | **resume** from the exact paused position, first frame 24–42 ms later (after a 3 s and a 20 s pause; after the short-form `cmd:1` too). The first frames are P-frames (keep the decoder), keyframe within ~1 s |

**Use this in the apps:** real pause/resume: `cmd:1` to pause and `cmd:2` (open fields repeated, `begin_time` unchanged)
to resume, instead of throttling by stop + restart (saves the 1.2–1.9 s restart and keeps the decoder warm). Far seeks
still need `cmd:1` + `cmd:0` (~1.3 s); `cmd:5` does nothing on 24/7. Since `cmd:1` is a pause, closing a playback =
`cmd:1` then end/reuse the session (a later `cmd:0` replaces the feed, as before).

## 4. Pushed range updates (`notify_sync_playback_data`)

Control session held 13 minutes with one `1700/6000` range query at the start (S4, last hour) and one at the end.
**No 6000 notify arrived unasked.** The range tail moved by 904 s in that time (two queries), so files closed but were
not announced. The tail lags "now" by 34–158 s and is not on 5-minute boundaries. (`notify_sync_playback_data` in the
plugin is just the parser of the 6000 answer.)

Unsolicited frames that did arrive, worth knowing: `1351 {cmd:6246, payload:{num}}` (live viewers of the camera,
sent to every session when a viewer joins/leaves — it showed the user's own viewing too), `{cmd:6203,
payload:{dstZoom}}` (current PTZ zoom), `{cmd:6455, payload:{illumination, is_low}}`, the 6202 lens switches, `1032`
(8 bytes, channel of a streaming camera, every 2–8 s while it streams) and `1400` on channel 0/1 (4-byte result 0,
when a battery camera wakes).

**Use this in the apps:** keep polling 6000 (it costs ~300 ms); every 30–60 s while the timeline shows the live edge
is enough. 6246 is a free "someone else is watching" indicator.

## 5. SEI in the video

- **S4: an H.265 prefix SEI (NAL 39) in every unit**, live and recorded. `user_data_unregistered` (payload type 5) with
  UUID `"Hello,Axera!!!!!"` (the camera's Axera SoC), then `51 51 01 00 01 00` + a 3-byte counter, 16 × `ff`, then TLVs.
  - Live: the TLV part is a constant `09 01 00` / `80 00` in all 146 units of a 10 s run (and every lens test).
  - Recorded (a pet event clip, 85 units): TLV 5 (10 bytes: `1000, 0, 0, 1000|999, 994|993` as u16 LE), TLV 10
    (13 bytes: a small count 1→3, two slowly rising u16s 128→144 and 108→123, a per-frame u16 counter, a constant u32),
    TLV 17 (8 bytes, rising like a clock), TLV 18 on a few frames, TLV 26 = 0. That reads as ISP/encoder statistics and
    counters; nothing has the shape of boxes (4 coordinates per object with a label), even in a clip with a detected
    pet. Also one SEI type 129 (active parameter sets) per keyframe.
- **T8160: no SEI at all** (NAL types 1, 19, 32–34 only).
- **Use this in the apps:** no tracking-box overlay from SEI on this hardware. The SEI is harmless to decoders; leave it.

## 6. `1350/1427` ("live view OK") after the first frame

Sent once (`sendControlLevel2(1427, ch, {}, mValue3 0)`) right after the first unit, 3 runs each way, 12 s, alternating:

| | first frame | keyframe cadence | gaps > 500 ms | answer |
| --- | --- | --- | --- | --- |
| plain | 306 / 157 / 229 ms | 2.0 s | 0 | — |
| with 1427 | 243 / 786 / 174 ms | 2.0 s | 0 | 1350 result 0 within ~230 ms; the HomeBase caches it (shows up in `db_bypass_str`) |

No measurable effect on start, stalls or keyframes on the LAN. **Use this in the apps:** harmless and cheap; send it once
after the first frame to match eufy (it may matter for the HomeBase's own bookkeeping or the relay path), but expect no
speed-up.

## 7. Faces (1350/1194, 1350/1195)

- `1350/1194` and `/1195` (empty payload, mValue3 0 or = cmd): on channel 255 → result **−106** at once; on channel 0 →
  result **−108** after ~11.7 s; no notify either way. Not usable on this HomeBase.
- The face data is in the event database already (`1306` inner 10011 with `need_ai:1`, as today's `people()` reads it):
  - `person_basic_info`: 50 rows (2 named, 48 strangers); fields `age, gender, group_id, house, ignore_flag,
    location_flag, name, notice_flag, person_id, relation, table_version, update_time`.
  - `face_feature_info`: 300 rows; `bad_cnt, create_time, face_feature_file_path, face_id, face_name,
    face_picture_content (a file path), face_tag, feature_lib_type, feature_ver, good_cnt, hit_bad_cnt, int_reserve,
    person_id, recognize_cnt, similarity, str_reserve, table_version, update_time`.
  - `reid_feature_info`: 365 rows; same pattern with `reid_*` fields.
- **Use this in the apps:** build the faces list from these tables (names from `person_basic_info`, a picture per person
  from `face_picture_content` via `1308`), read once and cache. Not tried here: fetching face pictures (personal data).

## 8. S4 Wi-Fi tools (read-only)

- **Signal test `1405`**: a bare command on the camera channel (`sendCommand(1405, 6)`, the plugin's "v1") →
  `1351 {cmd:1405, payload:{value:-43}}` at +278 ms, then a `1405` frame at +10.1 s and the same notify again at +11.1 s
  (the measured result). `value` is dBm (the cloud's 1142 said −42…−46 at the time).
- **Channel busy-ness `1350/1433`**: result **−103** for payload `{}` / null and mValue3 0 or 1433: not supported through
  the HomeBase on this firmware.
- (`1350/3012` Wi-Fi scan not sent, as instructed.)
- **Use this in the apps:** a "test signal" button = `1405`, show `value` dBm after ~11 s (the first answer comes at once
  and may be cached). Skip channel busy-ness.

## 9. Settings read-back

Three sources, all read-only:
1. Device list (`get_device_param_list`) = `v3/app/get_devs_params {device_sn, station_sn}` (identical 114 entries for
   the S4: `{device_sn, param_id, param_type, param_value, status, create_time, update_time}`).
2. **The station table**, a `1103` frame on channel 255 that the HomeBase sends on every P2P session right after the
   level-2 key (our `STATION_TABLE_QUERY`): `{db_bypass_str:[{channel, device_sn, param_type, param_value (base64)}],
   params:[{dev_type (= channel; 255 = HomeBase), param_type, param_value}], main_sw_version, sec_sw_version,
   hb_bind_type, app_cloud_encrypt}` — 824 params plus ~100 bypass entries. It is free (already received) and holds
   values the cloud lacks.
3. Nothing extra was needed from the camera.

| Setting | Param | S4 | T8160 (South Gate) | T8600 (Garage) | Where |
| --- | --- | --- | --- | --- | --- |
| Motion detection on/off | 6040 | 1 | 1 | 1 | cloud + station |
| Sensitivity | 6041 (indoor-style), 1276, 1210 (PIR) | 0 / 0 / 4 | 4 / 4 / 4 | 4 / 4 / 4 | cloud + station |
| S4 multi-zone (radar/PIR) sensitivity | 6275, 6073 | `[{sensor_type:1,id:1..4,sensitivity},{sensor_type:2,id:1,sensitivity}]`; `{cur_mode, test_mode, mode0..2:[{id,sst}]}` | — | — | station bypass only |
| Detection types | 1298 | 196623 (0x3000F) | 196611 (0x30003) | 196623 | cloud + station |
| Per-sensor AI types / notify | 9269 | `{ai_detect_type:3, ai_switch:1, ai_use_global:0, ai_notification:0, channel, list:[{sensor_id:0,…},{sensor_id:1,…}]}` | absent | absent | station bypass only |
| Clip length | 1249 | 60 | 60 | 60 | cloud + station |
| Retrigger interval | 1250 | 5 | 5 | 0 | cloud + station |
| End clip early | 1251 | 0 | 0 | 0 | cloud + station |
| Pre-record | 6257 | "1" | absent | absent | station bypass only |
| Status LED | 6014 (and 1045) | 0 (0) | 0 (0) | 0 (0) | cloud + station |
| Audio recording | 6012 | 1 | 1 | 1 | cloud + station |
| 24/7 switch / mode / schedule | 6010 / 6011 / 6013 | 1 / 0 / `{schedules:{loop:[]}}` | 0 / 0 / same | 0 / 0 / same | cloud + station |
| Notification switches | 6027 / 6028 | 518 / 15 | 2147483647 / 3 | 519 / 3 | cloud + station |
| Notification style | 6020, 1214, 1289 | 1, 1, 1 | 1, 2, 1 | 1, 1, 1 | cloud + station |
| Snooze | 1271 | "" (none) | "" | "" | cloud + station |
| Periodic snapshot | 6453 | `{enable:1, interval:600}` | — | — | station bypass only |
| View mode / live quality / recording quality | 6205 + 6243, 2730, 2731 | 12, `{mode_0:{quality:0}, mode_1:{quality:0}, cur_mode:9}`, `{cur_mode:12, mode_0:{quality:4}, mode_1:{quality:4}}` | — | 2730 only | station bypass only |

Also in the S4's bypass entries: 9240 sensor list `[{id:0,type:0},{id:1,type:1}]`, 9207 encoder config per
sensor/stream (`{sensor_id, stream_id, width, height, fps:15, gop:30, brate, bctrl, min/max_qp, codec}`: sensor 0
3840×2160 + 2688×1520, sensor 1 2688×1520 …), zones 6476/6477/6487/6478, light schedules 1421/1422, MultiBridge state
60012. The bypass list also caches the last payload of commands sent through the HomeBase (6030, 6034, 6203, 6475,
6202, 1427 …), so it doubles as "what was last sent".

**Locks (T8506, each its own station, battery):** device list params only, 10 each: battery 1101 and 6001 (90 / 87),
lock state **6000 = "4" → locked** (both; the SDK's rule is `"4"` = locked), 1919 push mode (7 / 1), 6507 Wi-Fi switch
1, 6508 0, 6607 1, 6609 calibrate status 1, 1134 0, 1140 hub status 1. **Auto-lock is not in any cloud param**: the
plugin reads `isAutoLock`/`autoLockTime` only from the lock's own parameter block through the encrypted `1940`
transfer on a P2P session to the lock, which was not opened (battery device, out of scope).

**Use this in the apps:** fill the camera settings page from the station table on the control session (already
received on connect; parse `params` by `dev_type == channel` and `db_bypass_str` by `channel`, base64-decoding
`param_value`, twice for 2730/2731/9269/6476…), falling back to the cloud list. Locks: show locked/unlocked from 6000 and
battery from 1101; auto-lock needs the 1940 path.

---

## Also learnt

- A live start often opens with one 2688×3040 (~445 KiB) or 3840×2160 keyframe before the requested layout: that is the
  recording stream's last keyframe. It is the slow part of many starts.
- The S4 raised its live stream from 1280×720 to 1920×1080 (or 1280×1440 to 1920×2160) 5–10 s into many runs (auto
  quality), and back down when a second viewer joined.
- T8160 live: first frame 2.5 s (wake), 3840×2160 keyframe then 2304×1296, 265 kbit/s steady at night.
- Rebuilding the probe's jar under a running probe JVM breaks the running one (classes load lazily); copy the install
  before long runs.
