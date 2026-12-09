# What the eufy Security app can do, and what to port

Status columns updated 2026-12-09.

Research date: 2026-12-06. Offline reading only: nothing here was sent to the eufy cloud, the HomeBase or the
phone, and none of eufy's code was run.

## 1. Sources and how far each one got

| Source | What it gave | Limits |
| --- | --- | --- |
| eufy's device plugin scripts (`reference/eufy-plugins/*.js`: T8030, T8172, T8160, T8600, T8506) | Every action the app can send to each model: command id, sub-command, payload, whether an answer comes back as a notify, and whether the app also writes the value to the cloud. Extracted as text into tables (see section 7). | Minified. The version of a parser a model registers was resolved by script; where a parser picks its command at run time (connection type, firmware) I say so. |
| `@mega-yfue/eufy-sdk` 0.6.0 types | Named params, push event codes, talkback contract, cloud endpoints the SDK uses. | Only what the SDK implements. |
| eufy app APK from the phone (`com.oceanwing.battery.cam` 6.1.40_33274, five split APKs) | Manifest (264 activities), resources, the React Native bundles (9 Hermes bytecode files: string tables dumped), native libraries (strings only). | **The Java/Kotlin code is packed** (ijiami: `assets/ijiami.dat`, 54 MB, loaded by `libexec.so`). jadx decompiled 6,922 classes, all third-party or shell code; eufy's own classes (live view screen, P2P glue, push handling) are not readable without running the app, which the rules forbid. So the APK part is **done as far as static reading goes**: UI/feature inventory and pipeline architecture came out of it, exact Java logic did not. |

Confidence tags used below:
- **HW**: already verified on this hardware (from README/CLAUDE.md/PROTOCOL.md).
- **plugin**: read from eufy's plugin script for that model; not yet tried on the hardware.
- **apk**: seen in the app's bundles or native libraries (names, strings); the wire details are inferred.

Device short names: **HB3** = HomeBase 3 (T8030), **S4** = eufyCam S4 (T8172), **8160** = battery cameras
(T8160), **8600** = the Garage camera (T8600), **lock** = T8506 (a video smart lock: it has a camera,
microphone and quick voice responses as well as the lock).

Envelopes, as PROTOCOL.md already describes them: `1350/N {…}` = SET_PAYLOAD with inner `cmd:N`;
`1700/N {…}` = DOOR_BELL_PAYLOAD with `commandType:N`; `1306 inner N on <table>` = CMD_DATABASE query;
`1307 inner N` = disk manager. A bare number (e.g. `1035`) is a direct command frame.

---

## 2. Feature inventory

Status: **have** / **partial** / **missing**, for web (W), Android (A) and Windows (Win) where they differ.
"Untested" = built, but not yet tried on the hardware.

### 2.1 Live view

| Feature in the eufy app | Devices | Ours | Notes |
| --- | --- | --- | --- |
| Live video | all cameras | have | Ours starts faster (warm session) and uses an adaptive jitter buffer. |
| Listen to audio | all cameras | have | |
| Two-way talk (hold to talk / hands-free) | S4, 8160, 8600, lock | **missing** | SDK has a talkback implementation; see 3.1. |
| Quick voice responses (play a recorded phrase) | lock, doorbell-type; S4 lists them | missing | 1350/6237 list, 1706 play. Low value here. |
| Manual siren / light alarm from the live screen | S4, 8160, 8600, HB3 | **missing** | See 3.2. |
| Spotlight on/off and brightness from live | S4, 8160, 8600 | missing | 1400 / 1401 / 15026; see 3.6. |
| Snapshot to phone, record live to phone | all cameras | have (A, Win); missing (W) | Built locally from the frames we hold: a JPEG snapshot and an MP4 of live (A: share sheet too; Win: Pictures\eufyX, Videos\eufyX). |
| Stream quality picker (Auto / HD / Full HD …) | all cameras | have; writes untested | "Live view resolution" on the camera page: S4 `1350/2730`, 8160 `1705`, then the cloud upload (3.0) so it persists. See 3.4. |
| Lens choice on dual cameras: both, wide, PTZ, picture-in-picture | S4 | have | Live now asks the camera for the lens or stitch mode (3.3, probes-2.md §1), as eufy does; recordings are still both lenses stacked and cropped on the client. |
| PTZ: pad, zoom, presets (save / go / delete / set home / pictures) | S4 | have | "Go" moves with `preview`, never `goto` (it overwrites the slot). |
| PTZ: go to a point on the wide lens (bullseye) | S4 | have | HW, with our aim correction. |
| PTZ: auto-tracking, bullet→PTZ linkage, calibrate | S4 | have | Commands HW-verified on web. |
| PTZ: turn speed | S4 | have | 1700/6015. |
| PTZ: auto-cruise through presets, cruise schedule, "play route", 360° look-around | S4 | partial (A, Win: auto-cruise, play the route, 360° look; untested); missing (W) | No cruise schedule. The web server has a 360° call but no button. 3.5. |
| PTZ: return to default angle after idle | S4 | have (A, Win; untested); missing (W) | 1700/6093 switch, 6094 idle time. |
| PTZ: panorama picture and tap-to-turn on it | S4 | missing | 1350/6103 make, 6104 control. |
| PTZ: privacy mode (turn the lens away), block PTZ turning | S4 | missing | 1350/6091, 1350/6248. |
| Night vision mode picker | all cameras | have | |
| AI boxes drawn over live video | S4, 8160 (via HB3) | missing | The native player reads SEI NAL units for tracking boxes (apk). Checked: the S4's SEI holds no boxes and the 8160 sends none (probes-2.md §5); see 4.6. |
| Cross-camera tracking ("follow a person across cameras") | HB3 | missing | 1350/1065 switch, 1072 list, 1073 groups. |
| Multi-camera live grid | all | have (A, Win: up to 8 cameras); missing (W) | The bundles name a "multi view" home and a split-screen mode (apk; built for eufy's NVR line, unclear whether HB3 gets it). Ours is one live session per camera. |
| Android picture-in-picture | all | have (A) | Local feature: live and playback. |
| Remote viewing away from home | all | have (A, Win); missing (W) | Lookup servers, hole punching, else a eufy relay. eufy also has a WebRTC path (4.5). |
| Connection details / stream statistics | — | **better than eufy** | Route, RTT graph, gaps, sessions. |

### 2.2 Playback

| Feature | Devices | Ours | Notes |
| --- | --- | --- | --- |
| 24/7 timeline with scrub, speeds | S4 (24/7 on) | have | Ours has in-buffer seek, 16× and a real pause/resume (`cmd:1` / `cmd:2`, probes-2.md §3). |
| Event clips, auto-play next | all cameras | have | |
| Day picker / calendar | all | have | |
| Event list with pictures, type and camera filters, recognised names | all | have | |
| **Still pictures on the timeline while scrubbing** ("snapshot timeline") | S4 and other 24/7 cameras on HB3 | **missing** | New in eufy's player: periodic snapshots kept on the HomeBase and shown under the playhead where a seek would be slow or there is no video. See 3.8. This is our own "next idea" done with stills. The list query is refused on this HomeBase firmware (probes-2.md §2). |
| Delete an event / delete a stretch of 24/7 footage | HB3 | partial (A, Win: delete events after a confirm, untested); missing (W) | 3.9. Deleting 24/7 footage is not built. |
| Favourite (collect) an event | HB3 | built but hidden (A, Win); missing (W) | 3.9. The HomeBase doesn't take the command: a zero reply, nothing changes, its event list stalls (CLAUDE.md "Still open"). Hidden behind `EventActions.FAVOURITES` / `event_edit::FAVOURITES` = false. |
| Download a clip to the phone, share it | all | have | W: an MP4 from the server (ffmpeg); A: MP4 in Movies/eufyX, then the share sheet; Win: MP4 in Videos\eufyX, several at a time. |
| Export footage to a USB drive on the HomeBase | HB3 | missing | 1350/8002. Niche. |
| Event levels / grouped events ("event_record_info") | HB3 | missing | inner 10072; refused here (-6006), per README. |
| Daily security report, highlights, "smart search" | HB3 with AI features / NVR | missing | 1306 inner 10066 on `daily_security_report_info`; most of this needs the AI add-on. Skip. |
| Cross-camera event playback | HB3 | missing | 1700/6001 with `cmd:4`. |
| "False alarm" feedback, donate clips to eufy | — | skip | Not wanted. |

### 2.3 Events and notifications

| Feature | Devices | Ours | Notes |
| --- | --- | --- | --- |
| Push notifications without Play Services | all | have, built differently | A: through the phone's Play services after all (a Firebase installation in eufy's project; no connection of our own). Win: its own push connection, in the tray. W: browser notifications while a page is open (events over WebSocket). |
| Types: motion, person, stranger, named person, pet, vehicle, sound, crying, package, doorbell ring, alarm | all | have | Codes 3101–3112, 3301–3308 in the SDK; eufy's bundles add dog-specific and "AI core" types (child near danger zone, stranger near vehicle/package, loitering) that need the AI add-on. |
| Picture in the notification | all | have (A, Win); missing (W: text only) | A and Win: a setting, text only or with the picture (Win defaults to the picture, A to text). |
| Per-type and per-camera muting | all | have (local filter); A, Win also on the device | eufy does it on the device (3.7), which also saves battery and data. A and Win now write it too: the S4's per-type switches (6027 bits) and the Garage camera's one switch, on the camera page (untested). |
| Snooze notifications for N minutes | all cameras, HB3 | have (A, Win; untested); missing (W) | 1271; 3.7. 15 min to 12 h, for S4, 8160 and 8600, on the camera page and the home card. |
| Notification style: text / with thumbnail / text first then thumbnail | cameras | missing on the device | 1700/6020 (8600), param 1289. Built differently: A and Win pick text or picture in the app (row above). |
| Notification interval (don't repeat within N s) | cameras | partial (A, Win; untested); missing (W) | 1250 + 9270. Only the retrigger interval (1250) is on the camera page; 9270 is not sent. |
| Do-not-disturb schedule | HB3 chime, lock | missing | 1350/6495. |
| Lock events (who unlocked, how), low battery, tamper | lock | partial | Push parsed. A and Win have a lock page; on A a lock push shows on it at once. W lists the lock only. |
| Alarm events and cancel from the notification | HB3 | missing | 1350/61212. |

### 2.4 Per-device settings

We show most of these read-only on the camera page ("Readings and settings", "All info"). Android and Windows
now also have a settings section on the camera page (Detection, Recording, Video, Indicators, Notifications) for
the S4, 8160 and 8600: each change waits for the HomeBase's answer, then goes into eufy's cloud copy (3.0). These
writes are untested on the hardware. The web page changes live resolution and timed snapshots, and motion
detection from the home card. Writing is missing unless noted. Commands are in 3.6.

| Setting group | S4 | 8160 | 8600 | lock | Ours |
| --- | --- | --- | --- | --- | --- |
| Camera on/off | yes | yes (1035, HW) | yes | — | have for 8160-type; S4 untested (A, Win send `1350/6250`) |
| Rename | yes | yes | yes | yes | have |
| Motion detection on/off, sensitivity, test mode | yes | yes | yes | yes | A, Win: on/off and sensitivity; W: on/off only; test mode missing |
| Detection types (person / vehicle / pet / all motion) | yes | yes | yes | yes | have (A, Win); missing (W) |
| Activity zones, privacy zones | yes (per lens) | yes | yes | — | missing (plan in activity-zones.md) |
| Sound detection (on/off, type, sensitivity, turn towards sound) | yes | — | — | — | missing |
| Recording: clip length, retrigger interval, end clip early, pre-record, event timing | yes | yes | yes | partial | A, Win: all but event timing (pre-record on S4 and 8160); missing (W) |
| Recording quality | yes | yes | yes | — | read-only (param 1286 known) |
| 24/7 recording: on/off, mode, schedule | yes | (plugin lists it) | (plugin lists it) | — | A, Win: on/off (S4); mode and schedule read-only (3103); W: read-only |
| Audio: microphone, speaker, volume, audio recording | yes | yes | yes | yes | A, Win: audio recording only; missing (W) |
| Picture: HDR, WDR, mirror/rotate, flicker, image effect, AI image enhancement, watermark | yes | part | part | part | missing |
| Night vision extras: colour night vision, fill-light mode, track light, optimisation | yes | part | part | yes | mode picker only |
| Lights: spotlight, brightness, colour temperature, schedules, motion-activated light, ambient light | yes | spotlight | spotlight | — | missing |
| Status LED | yes | — | yes | — | have (A, Win); missing (W) |
| Power: working mode, power source, charge mode, solar panel history | yes | yes | yes | saving mode | read-only |
| Anti-theft detection | yes | — | — | — | missing |
| Wi-Fi: scan, change network, MultiBridge on/off and mode, band mode, signal test | yes | MultiBridge | — | — | read-only (SSID, RSSI, IP); A, Win: signal test on the S4 (1405) |
| Periodic snapshot (timeline stills), time-lapse | yes | — | — | — | "Timed snapshots" on/off and interval (S4, all three); time-lapse missing |
| Restart, factory reset, firmware update, silent OTA | yes | yes | yes | yes | missing; a read-only "Firmware update" row (all three) |
| Lock: lock/unlock, users, passcodes, fingerprints, face, palm vein, NFC, auto-lock, sounds, rain mode, calibrate | — | — | — | yes | A, Win: lock/unlock with state, auto-lock; the rest missing; W: lock only listed |

### 2.5 HomeBase and storage

| Feature | Ours | Notes |
| --- | --- | --- |
| Storage sizes and health | have (A, Win: read-only, 1307/11001); missing (W) | On the HomeBase page. |
| Connection, sessions, hardware and cloud facts | have | Beyond what eufy shows. |
| Format / clear / repair storage, RAID, hot spare, disk work mode | missing, **keep it that way** | 11003/11004/11021… are destructive; memory note already forbids them. |
| Where recordings live (album storage path) | missing | 1307/11024, read-only; useful for our playback path logic. |
| Recording to NAS / RTSP (enable, record type, test, credentials) | missing | 1350/1310 family, 1145/1146. RTSP hurt the S4 before; leave. |
| Familiar faces: list, add, rename, merge, delete; strangers list; face recognition on/off | partial (A, Win: People page; W: names on events) | 3.10. Built differently: 1194/1195 aren't answered here (probes-2.md §7), so the People page reads the face tables in the event database. Read-only: named people and unnamed faces with pictures, and an event filter per person. No edits. |
| Alarm tone, volume, duration; alarm sound test | missing | 1281, 1235, 1280, 1350/1878 play, 1877 stop. |
| Paired device list, add/remove a camera, move a camera to another HomeBase | missing | Pairing flows: skip. |
| Time zone, time format | read-only | 1215, 1253. The zone is shown on the HomeBase page and used for days. |
| Restart HomeBase, firmware update | missing | 1034; 1350/9264 result. A read-only "Firmware update" row on the HomeBase page (all three). |
| HomeKit, Alexa snapshot switches | missing | Skip unless wanted. |
| AI add-on ("AI card") features, keypad codes, migration | missing | No such hardware here. Skip. |

### 2.6 Security modes (arming)

| Feature | Ours | Notes |
| --- | --- | --- |
| Current mode (Home / Away / Disarmed / Schedule / Geofence / custom 1–3) | read-only on the HomeBase page (all three) | param 1224. |
| Switch mode | **missing** | SDK `arming.mode` write (param 1224); plugin `arming_selected_mode` = 1350/15200. |
| Per-mode actions for each camera (record / notify / camera alarm / HomeBase alarm) | missing | 1255 (all actions), 1256 (custom mode). |
| Schedule | missing | 1254 (JSON schedule). |
| Geofencing | missing | 1258–1262; needs background location. Skip. |
| Entry/exit delays | missing | params 1166/1167/1171/1172, SDK `setAlarmDelayConfig`. |
| Trigger / stop the HomeBase alarm | missing | 3.2. |

### 2.7 Account, sharing, other

| Feature | Ours | Notes |
| --- | --- | --- |
| Sign in (captcha, 2FA), sign out, session kept | have | Password sign-in in the native cores (A, Win) is untested on the hardware. |
| Share devices with family (invite, accept, guest/admin roles, remove) | missing | Cloud only: `app/devicerelation/device_invite`, `get_invites`, `confirm_invite`, `ignore_invite`, `update_share`, `clear_share`, `promote_guest`. |
| Homes / rooms | missing | `app/house/list`, `info`. |
| Login history | missing | `passport/get_login_records`. |
| Cloud-side push preferences | missing | `app/push/get_push_params`, `set_push_param`. |
| Automations (device links) | missing | `app/automation/*`. |
| Home-screen widget, Wear/Watch control | missing | Local Android work. |
| Subscriptions, shop, professional monitoring, clip donation, surveys | skip | |

---

## 3. Protocol details for the missing features

**R** = read-only (safe to probe). **W** = changes device or cloud state (ask before testing; never test
destructive ones). Payload field names are eufy's.

### 3.0 Why our setting writes don't stick: the cloud half of every write  (W, cloud)

Many plugin actions carry an `update:{needUpdate:true, cmd:<param id>, paramValue:<value>}` block. After the
P2P command succeeds, the app uploads that param to the cloud; the bundles call this `uploadDevsParams`,
endpoint **`v3/app/upload_devs_params`**. That is the step our SDK writes skip, and it is why the S4 came
back with the old RTSP/quality values after a reboot (CLAUDE.md "Protocol facts"). The upload is a list of
`{param_type, param_value}` for a device/station pair (field names from the plugin's param records; the
exact body should be confirmed from the SDK's signed-POST conventions before first use). Some values are
base64 JSON (e.g. 2730 quality, zones). Read counterpart: `v3/app/get_devs_params` (R).

Rule of thumb for any setting we port: send the P2P command, then upload the same param, as the app does.

### 3.1 Two-way talk  (W: plays sound at the camera)

- Start/stop: S4 uses `1700/1001 {value:0}` and `1700/1002`; 8160 and 8600 use `1005 {value:0}` / `1006`
  (plugin).
- Audio goes up the open live session (the SDK notes the camera only plays it while a media session is
  open). Format per the SDK's `talkback.d.ts`: AAC-LC ADTS at 16 kHz (64 ms per frame) or raw AAC-ELD units
  (32 ms), paced on the wall clock. eufy's native library encodes with FDK-AAC and has a G.711 A-law encoder
  too (apk: `AudioFDKEncode`, `AudioEncodeG711A`).
- Android: `AudioRecord` → `MediaCodec` AAC encoder → frames into the live session; needs `RECORD_AUDIO`.
  Echo: mute or duck the speaker while the button is held (eufy does half-duplex by default).

### 3.2 Siren and alarm  (W: loud)

- Camera alarm on/off: `{channel, type, time_out, user_name}`; `time_out` 30 when turning on, 0 when off;
  `type` from the UI choice through the map `{0→10, 1→22, 2→23, 3→0}` (sound / light / both variants).
  Sent as `1350/1202` for a camera behind a HomeBase (`1350/1201` when `type` is 3, bare `1202` to turn
  off) in the version the S4 registers. Newer parser versions use `1350/15023` (remote deterrence) with the
  UI payload. Which branch this firmware takes needs one supervised test.
- HomeBase alarm: `1350/1201 {time_out:60, user_name, alarm_data:{alarm_type, enable_alarm, user_sn,
  user_name}}` (`hb_trigger_alarm`).
- Stop: `1350/61212 {alarm_id, alarm_type, alarm_status}`; mute sound/light: `1201 {channel, type:202,
  time_out:0}`.
- Alarm state query: `1350/61213` → notify (R).
- Alarm sound preview: `1350/1878 <index>`, stop `1350/1877`. Tone 1281, volume 1235, duration `1350/1280
  {value}`.

### 3.3 Asking the S4 for one lens (or picture-in-picture) instead of cropping  (W: only starts a stream)

For a HomeBase 3 newer than 4.2.0.0 the plugin starts live with `1350/1003` and this inner payload:

```
{accountId, streamtype (default 2), camera_type, entrytype (default 0),
 stitch_mode (default 1), chn_list:[…], …}
```

- `chn_list` entries carry `sensor` / `cameraType`; with one entry the plugin copies that sensor into
  `camera_type` (special-cased for T8172). So the app can open the bullet lens or the PTZ lens alone.
- `stitch_mode:7` is picture-in-picture: adds `station_video_type` and `pip_cord:{x1,y1,x2,y2}` (thousandths
  of the frame).
- Mid-stream lens switch: `1350/6202 {camera_id, channel_id, msgType:16}` (`live_stream_switch_camera`).
- View mode as a stored setting: `video_watch_view_mode` → `1350/2730`, read back from params 6243 / 2730.

We send `camera_type:0` and no `chn_list`, get both lenses stacked, and crop. If single-lens works on this
firmware, the wide-only or PTZ-only views would need roughly half the bits over the S4's weak Wi-Fi link.

### 3.4 Stream and recording quality on the S4  (W)

- Live quality: the S4 registers the version that sends **`1350/2730 {quality, mode:-1, primary_view:-1}`**
  (and stores a base64 JSON `{mode_0:{quality}, mode_1:{quality}}` in param 2730). The SDK's
  `streamingQuality` writes 1020, which is the path for other models (8600: `1700/1020`; 8160: `1705`).
- Recording quality: `1350/2731 {quality, mode:-1, primary_view:-1}`; read from 2731 / 1023 / 1286.
- Encode format (H.264/H.265): `video_quality_encode_format`, mapped per HomeBase generation.
- High-frame-rate recording: `1350/6307 {value}`.
- Plus the cloud upload in 3.0 to make it stick.

### 3.5 PTZ extras on the S4

| Action | Command | R/W |
| --- | --- | --- |
| Auto-cruise on/off | `1700/6031 {value}` | W |
| Cruise schedule | `1700/6037 {account_id, schedules}` | W |
| Play the cruise route once | `1700/6038 {curise_type:9}` (eufy's spelling) | W (moves) |
| 360° look-around | `1700/6038 {curise_type:10}` | W (moves) |
| Default angle: on/off, idle time, set | `1700/6093 {value}`, 6094, `default_angle_set` | W |
| Auto-calibration on/off | `1700/6099 {onoff}` | W |
| Preset picture | `1700/6097 {value:index}` → notify | R |
| Set default preset | `1350/6242 {index, settingstate}` | W |
| Go to a saved privacy/preset zone | `1350/6479 {index}` | W (moves) |
| Block PTZ turning | `1350/6248 {PrivacyZoneSwitch}` | W |
| Privacy angle | `1350/6091 {value:0}` | W (moves) |
| Panorama: make / control | `1350/6103 {func, id}` → notify; `1350/6104 {id, rotateX, rotateY, angleX, angleY, debugEnable}` | W (moves) |
| Turn towards sound | `1350/6208 {onoff}` | W |
| Aim the light at a point | `1350/6454 {x, y}` | W |
| Move (for reference) | `1700/6030 {cmd_type, rotate_type, zoom, ivalue:-1}` | HW |

The `goto` warning in the README still applies: never send preset "go" in a form that can save.

### 3.6 Camera settings (all W; each also needs 3.0 to persist)

| Setting | Command and payload | Models |
| --- | --- | --- |
| Motion detection on/off | `1700/6040 {status}` | S4, 8600 |
| Sensitivity | `1700/6041 {value, index, channel}`; multi-zone radar/PIR `1350/6275` | S4 |
| Detection types | `1350/1298 {ai_detect_type, channel}` (bits: 1 person-recognition, 2 person, 4 vehicle, 8 pet, 32768 all motion on HB3) | all |
| Activity zones | S4: `1350/6476` (bullet) / `6487` (PTZ) `{list:[…]}`; 8160: `1204`; 8600: `1700/6042` | per model |
| Privacy zones | S4: `1350/6477` / `6478 {list:[…]}`; 8160, 8600: `1350/1295` | per model |
| Sound detection | `1700/6043 {status}`, type `6046 {type}`, sensitivity `6044 {index}` | S4 |
| Clip length | `1249 {duration, value}` | S4, 8600 |
| Retrigger interval | `1250 {interval, value}` | S4, 8600 |
| End clip early when motion stops | `1251 {enable}` | S4, 8600 |
| Pre-record | `1350/6257 {value}` | S4, 8160 |
| Event timing | `1350/9202 {trigger_detect_secs, before_event_secs, after_event_secs}` | S4 |
| 24/7 recording | switch `1700/6010 {enable}`, mode `6011 {type}`, schedule `6013`; station storage type `1350/3103 {type}` | S4 (others list it) |
| Audio recording | `1700/6012 {enable}` | S4, 8600 |
| Microphone / speaker | `1240 {enable}` / `1241 {enable}`; volume `1230 {volume}` | 8600 (S4 lists them) |
| Status LED | `1700/6014 {value}` | S4, 8600 |
| Mirror / rotate 180° | `1207 {enable}` | S4, 8600 |
| HDR | `1350/9208 {hdr}` | S4 |
| Anti-flicker | `1350/8000 {channel, value}` | S4 |
| Image effect | `1350/9209` | S4 |
| AI image enhancement | `1350/6426 {aiisp}` | S4 |
| Watermark | `1350/15201 {value}` | all |
| Night vision mode | `1350/1277 {night_sion, channel}` (eufy's spelling) | all (we have this) |
| Night fill-light mode | `1350/6484 {mode}`; track light `1350/903 {enable}`; optimisation `1350/6244` | S4 |
| Spotlight | switch `1400 {value, open, type:2}` (8600 wraps it in 1700), master `1403 {value, switch}`, brightness `1401 {brightness}`, colour temperature `1410` / `6100`, temporary brightness `1350/6460 {value}`, floodlight `1350/15026`, motion-activated `1350/1422`, ambient `1350/1421`, schedule `1404 {schedules}` | S4, 8160, 8600 |
| Power working mode | `1246 {mode}` | S4, 8600 |
| Power source | `1350/6445 {source}` | all |
| Charge mode | `1350/1293 {charge_mode}` | 8600 |
| Solar panel: 24 h history / status | `1350/6482` → notify (R) / `1350/6483 {status_value}` | S4 |
| Anti-theft | `1350/2735 {value}` | S4 |
| Periodic snapshot | `1350/6453 {enable, interval}` (default 30) | S4 |
| Time-lapse | `1350/6270 {…}` | S4 |
| Camera on/off | `1035 {switch}` (inverted) | 8160 HW, 8600 |
| Wi-Fi scan | `1350/3012` → notify; sub-device list `1350/60010` → notify | S4 (R) |
| Wi-Fi signal test | `1405` → notify; channel busy-ness `1350/1433` → notify | S4 (R) |
| Change Wi-Fi | `1350/60001 {ssid, pwd, security, channel}`; `1406 {msgType:6, mValueStr:{ssid,password,auth_type}}` | S4 (W, can strand the camera) |
| MultiBridge | on/off `1350/60011 {value}`, mode `1350/60013 {value}`, band mode `1350/1095 {mode}` | S4, 8160 |
| Restart | `1034` on the device's channel | all |
| Factory reset | `1037` | all (never test) |
| Silent OTA | `1350/6287 {enable}` | all |
| Send device log to eufy | `11124 {msgType:6}` | all |

Lock (T8506): lock/unlock, door status, users, passcodes, fingerprints, face, palm vein, NFC and its own
settings all travel inside `1940` (TRANSFER_PAYLOAD, an encrypted pass-through the SDK implements as
`lock()/unlock()/setAutoLock()/setRainMode()`); notifications `1919`; lock time zone `1931`. The lock's camera
side uses the same camera commands as above (night vision 1277, detection 1298, quick responses 6236–6238,
1706).

### 3.7 Notification controls on the device  (W)

- Snooze: `1271 {account_id, snooze_time, startTime, chime_onoff, homebase_onoff, motion_notify_onoff}`.
- All-notifications switch per camera: `1350/6027 {onoff}`; per-type switches (person, pet, vehicle, motion,
  sound, crying) live in `notification_ai_*_switch` → params 6027 / 6028 / 9269 with 1298.
- Interval: `1250` + `9270 {interval}`. Style: `1700/6020 {value}` or param 1289.
- Station master switch: `1350/9216 {message_enable}`; mode-dependent push: `1350/1283 {arm_push_mode}`.

### 3.8 Snapshot timeline  (R, plus one W to enable)

From the player bundle (apk): the new playback screen keeps a list of periodic stills per camera and shows
the nearest one before the playhead while dragging, where video is not loaded yet, or where there is none.
It pages the list, preloads pictures while idle (paused while video plays), caches them on the phone with a
size cap, and auto-advances through stills when there is no video.

- Enable/interval on the camera: `1350/6453 {enable, interval}` (W), param 6453 (default interval in minutes;
  the bundle has a minimum and a default constant).
- List: a database query, `1306 inner 10066` (QUERY_DB_DATA_FROM_DEVICE_BY_CONDITION) on table
  **`snapshot_pic_info`** (apk; row fields seen: `pic_path`, `sensor_id`, plus paging `offset` and order).
  The same inner command reads `daily_security_report_info` in the HB3 plugin as `{cmd:10066, table,
  payload:{…}}`. The exact condition fields need one read-only probe.
- Files: `<camera folder>/event/yyyyMM/yyyyMMdd/yyyyMMddHHmmss_snapshot.jpg` on the drive, fetched with
  CMD_DATABASE_IMAGE (1308), which we already use for event pictures.

### 3.9 Event management  (W)

- Delete events: `1350/10001 {payload:[…], table:"history_record_info"}`.
- Favourite: `1306 inner 10002` (PLAYBACK_COLLECTION) with the row fields.
- Delete 24/7 footage: `1306 inner 10069 on file_record_info {sensor_id, start_utc (ms), end_utc (ms),
  device_sn}`.
- Export to USB: `1350/8002 {backupPath (default "/media/u_disk0"), date:{start, limit, end}}` → notify.
- Latest-picture summary (we use it): inner 10013; an alternative path exists as `1350/6249`.
- Range updates pushed by the HomeBase: `notify_sync_playback_data` (a 6000 notify without asking), so new
  5-minute files could be picked up without polling (R).

### 3.10 Faces  (list R, edits W)

- Familiar faces: `1350/1194` → notify `{famaliar_faces:[…]}` (eufy's spelling); strangers: `1350/1195` →
  notify. Cloud copies: `v3/aiassis/get_faces`, `get_faces_by_ids` (SDK).
- Add / rename / new picture: `1350/1231 {face_id, face_point, group_id, image_buf, image_size, nick_name,
  user_id}`; delete: `1350/1231 {face_id, cmd:10001, face_point}`; delete a stranger: `1350/1199 {face_url}`.
- Recognition switches: `1350/1062 {recognition}`; familiar-face detection switch per camera.

### 3.11 Arming  (W)

- Switch mode: param 1224 through the SDK's `arming.mode` (verified in the SDK), or the plugin's
  `1350/15200` with the UI payload.
- Per-mode device actions `1255`, custom mode `1256`, schedule `1254`, geofence `1258`–`1262`.

### 3.12 Event clips as a stream, and playback verbs  (R)

For a HomeBase 3 at 4.2.0.0 or newer the plugin does not download event clips; it plays them through the
same 6001 command as 24/7:

| Verb | `1700/6001` payload |
| --- | --- |
| Open a clip | `{cmd:0, play_type:1, play_speed:1, device_sn:<HomeBase sn>, record_id, key, file_path}` |
| Pause | `{cmd:1, play_type, play_speed, record_id, device_sn, file_path:"", key}` |
| Resume | `{cmd:2, …same}` |
| Seek inside | `{cmd:5, …same, begin_time}` |
| Cross-camera clip | `{cmd:4, begin_time, device_sn, play_type, session_id:125, index, …}` |
| Speed | same as open with `play_speed` |

Notes against our findings: in 24/7 mode we found `cmd:1` stops and nothing resumes. In eufy's event mode
`1` is pause and `2` is resume, with `play_type`, `record_id` and `key` repeated. Worth one read-only
experiment: (a) does `cmd:5` with `begin_time` seek a running 24/7 feed in place (it would replace the
0.6–4.6 s restart on far seeks); (b) does pause/resume work when the original fields are repeated.

---

## 4. eufy's streaming and playback approach: what could make ours faster

What the app does (apk: native library source paths and log strings; plugin):

1. **One native media library** does transport, decrypt, decode and render. Decode is `MediaCodec` through
   the NDK with a retry ladder and an FFmpeg software fallback ("all MediaCodec decoders failed … falling
   back to FFmpeg"). Recorded files play through an ijkplayer build. Pacing is frame-rate based ("play sleep
   control", warning when a sleep exceeds 100 ms), with a "quick play strategy" switch to catch up when the
   queue grows, selectable A/V sync levels, and silent-audio filling when audio stamps jump. This is simpler
   than our percentile jitter buffer on vsync; there is nothing to copy in the pacer itself. That frame-rate
   pacing with a late catch-up is consistent with the buffering/"retry" behaviour the project set out to fix.
2. **Two transports.** Besides the PPCS P2P we ported, the app has a WebRTC path: its own signalling client,
   ICE with STUN and TURN, and data channels over KCP or QUIC. The plugin picks it per firmware
   (`rtcSendRoute`: HomeBase 3 from 3.7.4.3, S4 standalone from 1.0.2.2) and playback checks
   `connected_channel === "webrtc"`. It also has "quick login", wake-up types and work modes for battery
   cameras.
3. **It asks the camera for less.** See 3.3: lens/stitch mode is negotiated at stream start.
4. **Event clips are streamed, not downloaded** (3.12).
5. **Stills instead of video while scrubbing** (3.8).
6. **Metadata in the video.** The player extracts SEI NAL units (H.264 and H.265) and feeds a tracking-box
   overlay.
7. **After the first picture** it sends `1350/1427` ("live view OK", no payload). Purpose unknown; possibly
   it stops the station's start-retry or feeds its statistics.

Ideas for us, most promising first:

| # | Idea | Why it could help | Risk / unknown |
| --- | --- | --- | --- |
| 4.1 | **Single-lens live for the S4** (`chn_list` / `camera_type` / `stitch_mode`, or `6202` mid-stream) | The S4's Wi-Fi is the bottleneck; one lens is about half the bits and half the keyframe size, so fewer and shorter stalls, and faster first frame. Also lets the phone decode 1080p instead of 1920×2160. | Field values for this firmware need a short experiment; the camera may still send both. |
| 4.2 | **Persist quality properly** (2730 + cloud upload) | Ends the "reboot brings back the substream" loop without the eufy app. | Cloud write; confirm body first. |
| 4.3 | **Snapshot stills on the timeline** | Scrubbing shows a picture at once on any day, with no feed restart and no HomeBase playback slot; hides the 0.6–4.6 s start on old footage. | Needs the snapshot setting on (uses some storage; on battery cameras it costs power, so S4 only). |
| 4.4 | **In-place seek (`cmd:5`) and true pause/resume on 6001** | Could replace stop-and-restart throttling and far-seek restarts. | May not apply to `play_type:0`. Read-only test. |
| 4.5 | **WebRTC route for remote viewing** | On the IPv6-only mobile carrier our only path is the eufy relay (~3.5 s to connect). ICE with TURN/STUN may connect faster or directly. | Large: signalling lives in packed code and a 4 MB native library. Research item only. |
| 4.6 | **Read SEI for detection boxes** | A free overlay (who/what is being tracked) with no extra traffic. | Unknown whether the S4 emits SEI over this path; check by scanning our existing frames for NAL type 6 (H.264) / 39–40 (H.265). Read-only. |
| 4.7 | **Send `1350/1427` after the first frame** | Matches the app; may stop the HomeBase re-sending or re-keying at start. | Unknown effect; harmless to try once. |
| 4.8 | **Listen for pushed range updates** (`notify_sync_playback_data`) | The "still being saved" edge could advance the moment a 5-minute file closes, without polling 6000. | Need to see whether this firmware sends it unasked. |
| 4.9 | **Stream event clips with 6001** | Start a long clip at once and seek inside it. | Our download already takes ~2.4 s for 10 s and Android plays frames as they arrive, so the gain is small; needs `record_id` + `key` semantics. Low priority. |

Things we already do better and should keep: warm spare session, percentile jitter buffer on vsync, zero-copy
surface decode, in-buffer seeks, the fast feed (`play_speed` 2–4), keyframe feed for 16×.

---

## 5. Recommendations

Effort: **S** up to half a day, **M** 1–2 days, **L** 3–5 days, **XL** more than a week. "Both" = web and
Android.

### Port (worth having, in this order)

| # | What | Effort | Why |
| --- | --- | --- | --- |
| P1 | Single-lens / stitch-mode live for the S4 (4.1) (done: W, A, Win) | S to probe, M to wire into both lens menus | Direct hit on the project's main goal: fewer stalls on the weakest link. |
| P2 | Settings that persist: add the cloud param upload after P2P writes (3.0), then use 2730 for S4 quality (3.4) (done: W, A, Win; writes untested) | M | Removes a standing gotcha and the dependence on the eufy app; prerequisite for every setting below. |
| P3 | Android: auto-tracking, linkage, calibrate, turn speed, preset delete / set home / pictures (done: A, Win) | S–M | Already HW-verified on web; the phone is where PTZ gets used. |
| P4 | Two-way talk | M (Android), M (web: `getUserMedia` + AAC encode on the server) | The biggest everyday feature we lack; the SDK already frames and paces it. |
| P5 | Save snapshot / save or share a clip / record live to the phone (done: A, Win; W: clip download only) | M (Android needs `MediaMuxer`; web can reuse the MP4 route) | Local work, no protocol risk. |
| P6 | Snapshot timeline stills (3.8, 4.3) (blocked: the HomeBase refuses the list query, probes-2.md §2; the "Timed snapshots" setting is in all three) | S to probe the table, M–L to build with cache | Makes scrubbing feel instant; fits the timeline we have. |
| P7 | Siren / light alarm button and stop (3.2), spotlight toggle and brightness | M | Core "security" actions; needs supervised tests because it is loud. |
| P8 | Arming mode switch (Home / Away / Disarmed / Schedule) on the home screen | S–M | One param through the SDK path; high daily value. |
| P9 | Notification snooze and device-side per-type switches (3.7) (done: A, Win; untested) | M | Fewer wake-ups and less noise than filtering on the phone. |
| P10 | Core camera settings page: detection on/off, types, sensitivity, clip length, retrigger, pre-record, LED, audio recording, 24/7 switch (done: A, Win; untested. W: motion on/off, live resolution, timed snapshots) | L | Mostly one small payload each once P2 exists. Zones (drawing UI) are a further L. |
| P11 | Event delete and favourite (3.9) (delete done: A, Win, untested; favourite built but hidden: the HomeBase doesn't take it) | S–M | Simple DB commands; delete needs a confirm. |
| P12 | Lock: lock/unlock with state, then auto-lock (done: A, Win) | M | SDK has it; two locks sit unused in our apps. Users/fingerprints: skip. |

### Improve (things we have, using what eufy does)

| # | What | Effort |
| --- | --- | --- |
| I1 | Try `cmd:5` in-place seek and pause/resume with repeated fields on 24/7 (4.4) (done: pause/resume in W, A, Win; `cmd:5` is ignored on 24/7, probes-2.md §3) | S (probe), M if it works |
| I2 | Scan live frames for SEI and, if present, draw tracking boxes (4.6) (probed: no boxes in the SEI, probes-2.md §5) | S (probe), M (overlay) |
| I3 | Send `1350/1427` after the first frame and compare start/stall numbers (4.7) (probed: no measurable effect, probes-2.md §6; not sent by the apps) | S |
| I4 | Use pushed range updates instead of polling (4.8) (probed: the HomeBase sends none unasked, probes-2.md §4; keep polling) | S |
| I5 | S4 PTZ extras: cruise, 360° look, default angle (3.5) (done: A, Win; untested) | M |
| I6 | Faces: show the familiar and stranger lists with pictures; rename (3.10) (lists with pictures done: A, Win, read-only; no rename) | M |
| I7 | Multi-camera live grid and Android picture-in-picture (done: grid A, Win; picture-in-picture A) | M–L |
| I8 | Wi-Fi tools for the S4: scan, signal test, channel busy-ness (read-only ones in 3.6) on the camera page (signal test done: A, Win; channel busy-ness unsupported, probes-2.md §8; scan not sent) | S–M |

### Skip

- Storage format / clear / repair / RAID, factory reset, changing a camera's Wi-Fi: destructive or can strand
  a device; keep them in the eufy app.
- AI add-on features, keypad, migration, HomeKit/Alexa switches, NAS/RTSP setup: no hardware or no need
  (RTSP made the S4 worse).
- Geofencing, device sharing/invites, homes and rooms, automations: cloud-heavy, little value for one
  household; revisit only if someone else needs access.
- Subscriptions, shop, professional monitoring, clip donation, feedback, surveys.
- Unpacking the app's Java layer: would need running eufy's protected code. Not needed for anything above.
- WebRTC transport (4.5): keep as a research note; XL and uncertain.

---

## 6. Open questions to settle with short, supervised probes

1. S4 live with a one-entry `chn_list` (which `sensor` values = bullet / PTZ; does `stitch_mode` change the
   layout) — read-only apart from starting a stream. (Answered: probes-2.md §1.)
2. `upload_devs_params` body, then one harmless round trip (e.g. write the current value back). (The apps now send
   it after each setting write; not yet tried on the hardware.)
3. `snapshot_pic_info` query shape (inner 10066) and whether the S4 already has stills (param 6453). (Answered:
   probes-2.md §2.)
4. 6001 `cmd:5` and `cmd:1`/`cmd:2` on a running 24/7 feed. (Answered: probes-2.md §3.)
5. Which alarm branch (1202 vs 15023) this firmware accepts — loud, user present. (Still open.)
6. SEI presence in S4 / 8160 live frames. (Answered: probes-2.md §5.)

## 7. Where the working files are

Scratch only (outside the repo; cleared by a reboot or cleanup):

- Per-model command tables extracted from the plugins (tab-separated: identifier, parser:version, command,
  sub-command, payload, notify, params read) and the command-name → number lists:
  `%TEMP%\…\scratchpad\work\T8172.tsv`
  (and `T8030.tsv`, `T8160.tsv`, `T8600.tsv`, `T8506.tsv`, `*.codes.tsv` in the same folder), with the
  extraction scripts `extract.cjs`, `cls.cjs`, `fn.cjs` (text processing only).
- Hermes string tables of the app's React Native bundles:
  `%TEMP%\…\scratchpad\work\hbc`
- APK splits, jadx output, unpacked bundles and native-library strings:
  `%TEMP%\…\scratchpad\apk`

These are eufy's copyrighted material: keep them local.
