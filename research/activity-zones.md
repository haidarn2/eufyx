# Activity zones, privacy zones and detection settings (research 2026-12-08)

How eufy's app reads and writes activity zones, privacy zones and the detection settings for the cameras here, what
eufyX already has, and a plan to add zone drawing to the three apps. Nothing was written to the HomeBase, a camera or
the cloud while finding this out.

Hardware: HomeBase 3 (T8030), S4 (T8172P1xxxxxxxxx, channel 6), T8160 ×5 (channels 0, 1, 2, 3, 5), Garage T8600
(channel 4). Tags used below:

- **code**: read from eufy's plugin scripts (`reference/eufy-plugins/*Handle.mix.js`) or the SDK.
- **measured**: read from the real system today, read-only: the cloud device list (`probe raw`), the cloud param copy
  (`research p2 cloudparams`), the HomeBase's param table (`research p2 stparams`), and eufy's thing descriptions
  (`/app/things/get_things_list`, product-level data, fetched with a copy of the web server's session).
- **inferred**: worked out from the above but not seen on the wire.

## 1. Summary

- Zones are polygons in **0–1000 normalised coordinates** of the lens's picture (x right, y down), not a grid
  (code + measured). eufy's editor uses hexagons (6 points) for activity zones and rectangles for privacy zones
  (thing descriptions, measured).
- The S4 keeps separate zones per lens: the wide lens has one zone list, the PTZ lens has **one list per preset
  position**. Each has its own command (6476 / 6487 activity, 6477 / 6478 privacy, all `1350` envelopes). Those
  values are only on the HomeBase (its param table), **not in the cloud copy** (measured).
- The battery cameras and the Garage camera use the older pair: activity zones **1204** (`APP_CMD_SET_MDETECTPARAM`,
  outer command, no envelope) and privacy zones **1350/1295**. Both values are also in the cloud copy (measured).
- Detection settings (on/off, sensitivity, detection types) are already in the Android and Windows cores and pages
  (writes not yet tried on the hardware); the web has only the on/off switch. Missing everywhere: zones, test mode,
  the S4's per-sensor sensitivity, and the S4's combined detection/notification type frame.
- eufy draws zones over a **live picture** in a native view (`ActivityZonePlayer`, `PrivacyZoneplayer` in the app's
  bundles; the Java side is packed, so the exact picture source isn't readable). eufyX can draw over the latest event
  picture or a preset picture first (no stream, no PTZ move) and offer a live frame as an option.

## 2. Coordinates and limits

### 2.1 Coordinate system (code, confirmed by measured values)

The app's editor works in fractions 0–1 of the picture. The plugin converts each point with the lens's
`activityzone_config` / `set_privacy_zone` description:

| Description field | Meaning |
| --- | --- |
| `normalized` | 1: device values are 0–1000. 0: device values are pixels of `zoneWidth` × `zoneHeight`. |
| `sideNum` | Points per polygon the editor makes (6 = hexagon, 4 = rectangle). |
| `polyNum` | Most zones per list. |
| `panNum`, `positionNum` | PTZ lens: lists per position, and how many positions. |
| `zoneWidth`, `zoneHeight` | Only used when `normalized` is 0. |

- To the device (normalised): `v = min(1000, round(f × 1000 + 0.5))`. The extra 0.5 means a point on the left edge
  is stored as 1, not 0; the S4's 6201 value has several `x:1` points, which matches (measured).
- From the device: `f = v / 1000`.
- A list only takes rectangles (4 points) or hexagons (6 points), and every polygon in a list must have the same
  number of points; others are dropped silently (`ZoneInfo.addPot`, `ZoneInfoIPC.addPot`). The S4's privacy lists
  are added unchecked (any point count).
- If no description is held the plugin falls back to `{sideNum 6, normalized 1, polyNum 2, panNum 1, positionNum 4,
  1280×720}`.

### 2.2 Per-model limits (measured, thing descriptions)

| Model | Activity zones | Privacy zones |
| --- | --- | --- |
| S4 (T8172) | hexagons, normalised, up to **4**, PTZ: per position (`panNum 1`, `positionNum 8`) | rectangles, normalised, up to **4**, PTZ: `positionNum 2`; `is_support_dynamic_privacy_zone` true |
| T8160 | hexagons, normalised, up to **2** | rectangles, normalised, up to **2** |
| T8600 | hexagons, normalised, up to **2** | rectangles, normalised, up to **2** |

eufy's own copy (bundle strings): "Only motion in the selected zones triggers alerts. (If no zone is selected, the
whole camera view is monitored.)", "Activity zones need to be set within the view of a preset position … You can
separately add activity zones for each position", "Activity Zone - Fixed" / "Activity Zone - Movable", "Each device
supports up to 2 privacy zones", and for the S4: "After enabling privacy zone functionality, features related to
pan, tilt, and zoom will be disabled, including … AI Tracking".

## 3. Wire formats

All envelopes go on the camera's channel. `1350` = `{account_id, cmd, mChannel, mValue3: 0, payload}` answered by a
result code under 1350 (eufyX's `Wire.Payload`). Cloud upload = `v3/app/upload_devs_params` with the param shown.

### 3.1 S4 (T8172): per-lens zones (code: `SetActiveZoneIPCParser`, `SetPrivacyZoneIPCParser`)

| What | Frame | Payload sent | Cloud upload (both lenses, whole lists) |
| --- | --- | --- | --- |
| Activity, wide lens | 1350 / **6476** (`APP_CMD_SET_GUN_ACTIVE_AND_ALARM_ZONE`) | `{list:[{sensor_id:0, activezone:{polygens:[{points:[{x,y}…]}…]}}]}` | 6476 and 6487, base64 JSON |
| Activity, PTZ lens | 1350 / **6487** (`…BALL_ACTIVE_AND_ALARM_ZONE`) | `{list:[{sensor_id:1, posZoneList:[{index:<position>, activezone:{polygens:[…]}}]}]}`, only the position edited | 6487 (that position replaced or added in the held list) and 6476 |
| Privacy, wide lens | 1350 / **6477** (`…GUN_PRESET_ZONE`) | `{list:[{sensor_id:0, privacyzone:{polygens:[{points:[…]}…]}}]}` | 6477 and 6478 |
| Privacy, PTZ lens | 1350 / **6478** (`…BALL_PRESET_ZONE`) | `{list:[{sensor_id:1, privacyzone:{polygens:[{index, points:[…]}…]}}]}` | 6478 (merged by `index`) and 6477 |
| Privacy zones on/off (PTZ lock) | 1350 / **6248** `{PrivacyZoneSwitch: 0/1}` (thing `disable_ptz_turn_switch`) | | 6248 |
| Turn to a privacy zone's angle | 1350 / 6479 `{index}` (`camera_preset_zone_go`) | moves the PTZ | none |

- "GUN" is the fixed wide lens (sensor 0), "BALL" the PTZ lens (sensor 1); 9240 lists them as `[{id:0,type:0},
  {id:1,type:1}]` (measured).
- Activity polygons may carry `level`, `label` and `isSaved:1`; those come from the AI add-on's zone editor
  (`aic_activityzone_config`, 1350/6497). The values here have none (measured).
- **Read** (measured): the four values are only in the HomeBase's param table, as `db_bypass_str` entries for
  channel 6, base64 twice:
  - 6476 = `{list:[{activezone:{polygens:[{points:[6 points]}]}, sensor_id:0}]}`: one hexagon on the wide lens.
  - 6487 = `{list:[{posZoneList:[{activezone:{polygens:[1 polygon]}, index:0}], sensor_id:1}]}`: a zone at
    position 0.
  - 6477 = `{list:[{privacyzone:{polygens:[]}, sensor_id:0}]}`, 6478 the same for sensor 1: no privacy zones.
  - 6248 = 0.
  - None of these are in the cloud copy (`get_devs_params`, 115 entries for the S4). The table also caches the last
    payload sent through the HomeBase, and these match the plugin's frame shapes exactly.
  - Read in full on 2026-12-10 (`EUFY_DEPTH=12 … research p2 stparams`): 6476 = one hexagon (1,495) (960,500)
    (1000,637) (995,1000) (2,1000) (2,711); 6487 position 0 = (1,378) (435,152) (999,483) (1000,999) (2,1000)
    (2,681), the same as 6201 position 0. That `index` is the preset slot is still to confirm (the preset pictures,
    1700/6097, are two lenses stacked 640×720 like the event pictures, PTZ lens in the bottom half).
- Older S4 zone params are also in the table (measured): 6201 (`COMMAND_APP_SET_PRESET_ZONE`) `[{position:0,
  active:[hexagon (1,386) (360,172) (978,495) (976,1000) (1,1000) (1,794)]}, {position:1..9, active:[]}]`, 6266
  (out-of-view zones, positions 0–2, empty), 6042 and 6234 `{polygens:[]}`. eufy's S4 page doesn't write these now;
  read them but don't write them.

### 3.2 T8160 and T8600: 1204 and 1295 (code: `SetActiveZoneParser1204`, `SetActiveZoneParser1700`, `SetPrivacyZoneParser1295`)

| What | Frame | Payload | Cloud upload |
| --- | --- | --- | --- |
| Activity zones | outer command **1204** on the camera channel, no envelope | `{account:<admin id>, DetSensitivity:0, MoveDetStatus:0/1, Normalized:0, zonecount:n, polygens:[{points:[{x,y}…]}…], points:[rectangles of the 4-point polygons as {LeftPointX, LeftPointY, RightPointX, RightPointY}]}` | 1204 = base64 of the same JSON |
| Privacy zones | 1350 / **1295** (`APP_CMD_SET_PRIVACYPARAM`) | `{account, DetSensitivity:500, MoveDetStatus:0/1, Normalized:1, points:[{LeftPointX, LeftPointY, RightPointX, RightPointY}…]}` (top-left and bottom-right corners) | 1295 = URL-safe base64 of the same; and **6248** = 1 when any zone exists, 0 when none (cloud only) |

- The Garage camera's plugin sends 1700/6042 only when the camera is standalone. On a HomeBase it sends 1204, the
  same as the T8160 (code); its zone is in 1204 (measured).
- `MoveDetStatus` is 1 when there are polygons. `Normalized` stays 0 in the activity payload although the points
  are 0–1000; that is what the plugin sends, so copy it.
- **Frame form (inferred, to check)**: the plugin's output is `{cmd: 1204, params: {…}}` with no sub-command, the same
  shape as the snooze (1271), whose frame is the bare JSON under outer command 1271 (SDK capture). So 1204 is
  probably the bare JSON body (with its own `account` field, no added `account_id`) under outer command 1204.
  (2026-12-10: the snooze parser's params already hold `account_id: this.userId`, and the captured frame is exactly
  those params, so the host sends a plugin's params as they are; for 1204 that is the body with `account`.
  Confirmed on the hardware 2026-12-10, §9.)
- **Read** (measured): 1204 and 1295 are plain params in both the cloud copy and the station table (`dev_type` =
  channel):
  - T8160 channel 3: 1204 = `{"Normalized":1,"polygens":[{"points":[(44,22) (703,22) (1000,22) (1000,985) (39,985)
    (188,363)]}]}`
  - T8600 channel 4: 1204 = `{"Normalized":1,"polygens":[{"points":[(0,341) (759,194) (1000,477) (1000,1000)
    (415,997) (0,997)]}]}`
  - The other cameras: 1204 empty (no zone: the whole picture). 1295 empty or `{"points":[]}`.
  - The stored value is shorter than what the plugin sends (only `Normalized` and `polygens`), so the camera or the
    HomeBase rewrites it. Read both forms.

### 3.3 Detection settings (code; values measured today)

| Setting | S4 | T8160 | T8600 | Read from |
| --- | --- | --- | --- | --- |
| Motion detection on/off | 1700/6040 `{status}` | direct 1011 | 1700/6040 | cloud + table |
| Sensitivity (7 steps, shown 1–7, default 4) | direct 1210 `{value:"1".."7", channel}`, also upload 6070 | direct 1210 | 1350/1276 `{channel, sensitivity}` | cloud + table (S4 1210 = 4; T8160s 4–7) |
| Per-sensor sensitivity (S4) | 1350/**6275**, payload = the whole list `[{sensor_type:1, id:1..4, sensitivity}, {sensor_type:2, id:1, sensitivity}]`, upload 6275 = that JSON | — | — | table only (measured `1,4,4,4` and `1`) |
| Detection types | 1350/1298 with envelope channel 0; S4 (reports 6028, so `device_motion_detection__v2`): `{ai_detect_type, push_detect_type, ai_notification, channel}`, upload 1298 and 6028 | `{ai_detect_type, channel}` | `{ai_detect_type, channel}` | cloud + table (S4 0x3000F, T8160s 0x30003 / 0x3000F / 0x3800F) |
| Per-lens detection types (S4) | 9269 `{ai_detect_type, ai_switch, ai_use_global, ai_notification, channel, list:[{sensor_id, ai_detect_type, ai_notification}]}` | — | — | table only, read by eufy's page |
| Test mode (camera flashes on motion) | direct 1243 `{value: 1 on, 2 off}` (on a HomeBase; 1700/6072 is the standalone branch) | same | same | 1243 / 6072 |
| Sound detection | 1700/6043 `{status}`, type 6046 `{type}`, sensitivity 6044 `{index}`, turn to sound 1350/6208 | — | — | cloud + table |
| Anti-theft | 1350/2735 `{value}` | listed in thing | — | |

Detection type bits (thing descriptions): person 3 (recognition 1 + detection 2), vehicle 4, pet 8, all other motion
32768 (1<<15), vehicle recognition 1<<18 (AI add-on); 0x30000 (196608) is the "on" base the T8160/T8600 pages send
with the person bit. The Garage's list has no pet. 6073 (`{cur_mode, test_mode, mode0..2:[{id, sst}]}`, a PIR range
mode) is in the S4's table, but eufy's S4 page doesn't offer it.

## 4. How eufy's app draws zones

- The editor is a native view over **live video**: `BCRNActivityZonePlayerView`, `://native/video/ActivityZoneplayer`,
  `PrivacyZoneplayer`, `BCCamera3ActivityZoneModule` (eufyCam 3 family). This is inferred from names in the app's
  React Native bundles; the Java code is packed, so the exact picture used (live frame or last still) isn't readable.
- The editor gives the plugin `{sensor_id, index, pots:[{points:[{x,y} 0..1]}]}` (privacy on the PTZ:
  `privacyZoneList:[{index, pots}]`); the plugin does the 0–1000 conversion above.
- Adding a zone makes a hexagon whose corners are dragged ("Tap + to create … set the position and size"). Copy also
  covers "At least one zone is required" for some features, "Are you sure you want to delete this zone?", and
  "Activity zone cannot exceed …" / "requires at least …" limits.
- PTZ lens: one zone set per preset position ("Set at least one preset position"); the app turns the PTZ to the
  position to draw over it. A privacy zone on the PTZ lens turns PTZ control and tracking off (6248).

## 5. What eufyX has today

| | Web | Android | Windows |
| --- | --- | --- | --- |
| Motion on/off | yes (`server.mjs` `cameraSettingSpecs`) | yes (`DeviceSpecs.kt`, `CameraSettingsSection.kt`) | yes (`device_specs.rs`, `camera.rs` / `settings_device.rs`) |
| Sensitivity, detection types | no | yes | yes |
| Zones (read or write), test mode, S4 per-sensor sensitivity, sound detection | no | no | no |
| Station table incl. `db_bypass_str` (needed for S4 zones) | **no**: the SDK reads only `params` (`channelReport`), not `db_bypass_str` | yes (`StationTable.kt`) | yes (`station_table.rs`) |
| Pictures to draw on | latest event picture (`/api/devices/:sn/thumb`), live | latest event picture, preset picture (6097), live decode | same as Android |

Setting writes in all three apps are still **untested on the hardware** (CLAUDE.md, PROTOCOL.md). Two notes on what
is there now:
- The S4's detection-type write sends `{ai_detect_type, channel}`; eufy's S4 page sends `push_detect_type` and
  `ai_notification` too, and uploads 6028. Check before relying on it (it may reset the S4's per-type notifications).
- The 1298 bit list matches eufy's.

## 6. Plan

### 6.1 Shared core (Kotlin first, then the Rust port; same tables)

1. **Model** (in `android/api`, mirrored in `windows/core/src/api.rs`):
   `ZonePoint(x, y)` in 0..1; `Zone(points)`; `ZoneList(kind: ACTIVITY | PRIVACY, lens: 0 wide / 1 PTZ,
   position: Int?, zones)`; `ZoneLimits(maxZones, sides, perPosition, positions)`;
   `CameraZones(lists, limits, ptzLockedByPrivacy)`. API: `zones(sn)`, `setZones(sn, list)`.
2. **ZoneSpecs** (new `ZoneSpecs.kt` / `zone_specs.rs` beside DeviceSpecs, pure and unit-tested):
   - decode 6476/6477/6478/6487 (base64 twice in the table), 1204 (both the long and the short stored form) and 1295
     (URL-safe base64, rectangles);
   - encode them exactly as in §3, with eufy's rounding;
   - check point counts and limits;
   - limits per family from §2.2. Fetching `get_things_list` (cached per model) can come later for other models.
   - Tests: the measured values above as fixtures (scrubbed), round trips, and a 0/1 edge check (0 → 1, 1 → 1000).
3. **Wire**: S4 and 1295 use the existing `Wire.Payload`. 1204 needs a bare-JSON variant without `account_id`
   (`Wire.Json` adds `account_id`; the 1204 body has its own `account`). Cloud uploads go in `Plan.cloud` (several
   params; S4 writes upload both lenses' lists, 1295 also uploads 6248).
4. **Read path**: station table first (`DeviceSettings.params`), cloud for 1204/1295 when there's no table.
5. Port to Rust (`zone_specs.rs`, `device_settings.rs`), same tests.
6. **Web**: the SDK doesn't keep `db_bypass_str`. Ask the table again over the raw session
   (`client.getP2pSessions().get(stationSn)`, `sendRawLevel2(ff00000087030000, 0, 1103)`, read the 1103 answer on
   `session.on("data")`) and parse it in a new `lib/zones.mjs` (the same tables as ZoneSpecs). 1204/1295 also come in
   the SDK's `params`.

### 6.2 Detection settings to add alongside (small, same DeviceSpecs pattern)

- Web: sensitivity and detection types (copy the native specs).
- All: test mode switch (direct 1243 `{value: 1 / 2}` on a HomeBase). S4 per-sensor sensitivity (6275 list), shown as "Motion
  sensors 1–4" and "Radar"; the scale needs checking (1 and 4 seen).
- S4 detection types: send eufy's full v5 frame (keep the read `push_detect_type`/`ai_notification`).

### 6.3 Zone editor UI (each app)

- **Picture**: the latest event picture (no stream, no battery cost; S4: 640×720 stacked, top half = wide lens), with
  a "Live" button that grabs a live keyframe for a sharper picture. S4 PTZ positions: the preset picture (1700/6097,
  read-only), so the PTZ doesn't have to move. Crop to the lens and keep its aspect (16:9).
- **Editing**: tap + to add a hexagon in the middle; drag corners; drag inside to move; delete; at most `maxZones`.
  Privacy zones are rectangles (two corners). Fill zones half-transparent. "No zones: the whole picture is watched."
- **S4**: lens switch (Wide / PTZ); for PTZ, a position strip from `ptzPresets` with their pictures. A privacy zone on
  the PTZ lens shows eufy's warning that it turns PTZ and tracking off.
- **Save**: one write per list, wait for the HomeBase's answer, then re-read the table and redraw from what it holds.
- Where: an "Activity zones" row in each camera page (Windows `camera.rs`, Android `CameraSettingsSection.kt` → a new
  `ZoneEditorScreen.kt`, web `device.js` → a canvas page under `/#/device/<sn>/zones`).
- Self-tests: `EUFYX_SELFTEST=zones` (Windows) opens the editor over a stored picture with fixture zones and saves a
  screenshot; no write.

### 6.4 Order

1. Read-only first: ZoneSpecs decode, show existing zones over the pictures in all three apps (no writes). Ask the
   user whether the overlay matches what eufy's app shows; that checks the coordinate frame and the S4 lens crop.
2. Then writes, one model at a time, with the user's OK (§7).

## 7. Risks and what must be checked on the hardware

Needs the user's approval (writes):

1. **S4 wide lens 6476**: first resend the value just read (no change) to confirm the frame and answer code; then a
   real edit the user picks, re-read 6476 from a fresh table, check in eufy's app, and restore if wanted.
2. **S4 PTZ 6487**: confirm the position index means the preset slot and that sending one position keeps the others.
   No PTZ moves needed (don't send 6479).
3. **1204 on a T8160** (best on one whose zone the user doesn't mind; channel 3 has one): confirm the frame form
   (bare JSON, `account` field). The camera may be asleep: see whether the HomeBase answers at once or after it wakes.
4. **1295 privacy** on a T8160, then clearing it again (privacy zones black out part of recordings).
5. **Cloud upload** of the zone params: check that `get_devs_params` shows them and that a camera restart keeps them.
6. **S4 privacy zones** (6477/6478 + 6248): only if the user wants them; they turn PTZ control and tracking off.
7. The detection-setting writes already in the apps (sensitivity, types, test mode, 6275) are also unverified.

Other risks:

- Mirror/rotate (1207): unknown whether zone coordinates follow the flipped picture. None of these cameras uses it
  now; hide the editor (or flip the overlay) when it's on, after a check.
- The S4 live picture changes size (1280×720 → 1920×1080, stacked or single lens); zones are in fractions, so draw
  them over the lens area, never in pixels.
- The thing description could change the limits for a model; fetch it rather than hard-coding when other models are
  added.
- Writes to a battery camera may wait until it wakes; the existing "confirmed by a fresh table" fallback covers a
  missing answer.

## 8. Other models

The plugin library is shared, so the same parsers cover other eufy cameras; only which parser and version a model
uses changes (its `set_active_zone` / `set_privacy_zone` getter and its thing description):

The command column is code; the "likely used by" column is inferred from the names and branches, except the S4,
T8160 and T8600 rows.

| Parser | Command | Likely used by |
| --- | --- | --- |
| `SetActiveZoneParser1204` / `1700` (HomeBase branch) | 1204 | eufyCam 2/3 family, Garage on a HomeBase |
| `SetActiveZoneParser1700` (standalone) / `V2` v2, v5 | 1700/6042 | indoor and standalone cameras |
| `SetActiveZoneIPCParser` | 1350/6476 + 6487 | dual-lens bullet + PTZ (S4) |
| `SetActiveZoneParserV2` v3 | 1700/6042, or 1350/6234 for the second lens (`camera_id` 1) | other dual-lens cameras |
| `SetActiveZoneParserV2` v1 | 1350/6201 (per preset position) | older PTZ cameras |
| `SetActiveZoneParserV2` v4 | 1204 as rectangles | older cameras |
| `SetActiveZoneParserV2` v6 | 1204 points, or 1350/2702 for a porch lens (`camera_id`) | doorbells with a second lens |
| `SetActiveZoneParserV2` v7 | 1350/6711 `{list:[{sensorId, zoneList:[{zoneType, activeZone}]}]}` | multi-type zones |
| `SetActiveZoneParserV2` v8 | 1700/1009 `{polygonArray:[{pointArray}]}`, upload 2006 | video doorbells |
| `SetPrivacyZoneParser1295` / `1295Percent` | 1350/1295 rectangles | most cameras |
| `SetPrivacyZoneIPCParser` | 1350/6477 + 6478 | S4 |

A model table keyed by the parser (as DeviceSpecs is keyed by family) and the thing description's limits would cover
these without new drawing code.

## 9. Status (2026-12-10)

Built in all three apps from §6.1 and §6.3 (activity zones only; privacy zones, test mode and the §6.2 detection
settings not yet): `ZoneSpecs.kt` / `zone_specs.rs` / `lib/zones.mjs` with the fixtures above as tests, an
"Activity zones" row in each camera page's Detection section, and an editor over the latest event picture (the S4's
wide lens, top half) or a preset picture (S4 PTZ positions). Reads checked on the hardware for all seven cameras.
Differences from eufy's app: plain rounding (eufy's `+0.5` moves every point by one per save) and the picture is a
still, not live video.

Writes checked on 2026-12-10 with the user's OK, each list sent back unchanged (`:core:run --args="zoneresend <sn>
[lens] [position]"`, which refuses unless the write matches the held table point for point):

- §7.1 S4 wide lens 6476: the HomeBase answered 0 in 107 ms; a fresh table held the same zone.
- §7.3 T8160 (channel 3) 1204, bare JSON with `account`: answered 0 in 1.7 s (the camera woke); the same zone after.
- §7.5 cloud upload: `get_devs_params` then held 6476 and 6487 for the S4 (not there before) and 1204 for the T8160
  in the plugin's form (`{account, DetSensitivity, …}`), the points unchanged.

Still to check: a real edit (and that eufy's app shows it), §7.2 (6487 per position, and that `index` is the
preset slot), and a camera restart keeping the zones.
