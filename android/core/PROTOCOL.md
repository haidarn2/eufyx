# Native protocol notes (`dev.eufyfix.core.direct`)

What `DirectBackend` speaks, where it came from, and what was checked on the real hardware (HomeBase 3 T8030,
S4 T8172 on channel 6, T8160 battery cameras). SDK line numbers refer to
`node_modules/@mega-yfue/eufy-sdk/dist/index.js` (0.6.0). Portions are ported from that SDK (Apache-2.0, see NOTICE).

Legend: **HW** = verified on the hardware, **x-check** = result compared with the Node server, **untested** = built,
not run (writes/moves are not executed by rule).

## Cloud (Cloud.kt, Session.kt, Devices.kt, Properties.kt)

- **Session** (`EufySession`): the SDK's persisted fields (`persist`, ~2608): userId, accountUserId, authToken, geoKey,
  region, countryCode, estimatedDomain, openudid, phoneModel, mediaUserAgent, shareKey, keyIdent, tokenExpiresAt,
  savedAt. Usable while `tokenExpiresAt − 300 s` is ahead (`isSessionValid`, 183). Stored as that JSON through the
  api `SessionStore`, so `.eufy-session.json` imports as is. **HW** (resumed the Node server's file read-only).
- **Headers** (`baseHeaders`, ~1810): app-name eufy_mega, app-version 6.0.41_26142, os/phone/country duplicates
  with `-` and `_`, `openudid` (the token is bound to it), `user-agent: ktor-client`; authed calls add
  `x-auth-token`, `authorization`, `gtoken = md5(accountUserId)`.
- **Signed POST** (`postSigned`, 1968): body = base64(iv ‖ AES-128-CBC(shareKey[0..16], json)); headers
  `x-encryption-info: algo_ecdh`, `x-key-ident`, `x-request-ts`, `x-request-once`, `x-signature =
  HMAC-SHA256(utf8(shareKey hex[0..32]), "ts+once+body")`, `x-replay-info: replay`. Content type text/plain for
  `/passport/` and eufylife hosts, else JSON, switching once on 403/4416, 10000 or HTTP 400. A string `data` in the
  answer is decrypted the same way. Code 4404 ("identity error") → one key re-exchange and retry; 401 with a token
  message → `SessionExpiredException`. **HW**.
- **Key exchange** (`prepareKeyExchange`/`finishKeyExchange` 55–96, `exchangeSessionKey` 1941): P-256 pair; the
  uncompressed public key hex is AES-128-CBC'd with the app's local key and HMAC'd with it; the server key comes back
  the same way; shareKey = hex(ECDH x)[0..32]. Mega host `app-openapi-<region>.eufy.com/openapi/oauth/key/exchange`
  (local key `2500a7d5…`), eufylife host `/v3/openapi/oauth/key/exchange` (local key `118c12c8…`, its own key).
  **HW** for eufylife (needed for ciphers); the mega key is the stored one.
- **Devices** (`DeviceRegistry.getDevices` ~30383, `record` 30632): `house/get_house_list`, `house/get_devs_list` per
  house (+ `{}`), then each device's `devicemanage/get_device_param_list` overlaid on the list's params. **HW**,
  ~1.1 s for 10 devices.
- **Properties**: `ParamTables.kt` and the Windows core's `param_tables.rs` are generated from the SDK itself: the
  SECURITY_PARAMS dictionary plus, per model, the capability property specs the SDK's resolver produces (name, param,
  type, inversion, read aliases, withheld params). For the models on this account (T8172, T8160, T8600, T8030, T8506)
  from their real records (`tools/gen-props.mjs <session.json> <out.json>`, kept in `tools/observed-models.json` so
  the tables regenerate without a session); for ~60 other cameras, doorbells and HomeBases from a made-up record each
  (`tools/gen-catalog.mjs <out.json>`: model code, eufy DeviceType where the SDK ties it to the model, HomeBase or
  standalone, and the params that prove battery / spotlight / pan-tilt). Both tables at once:
  `node android/core/tools/gen-kt.cjs <ParamTables.kt> <param_tables.rs> android/core/tools/observed-models.json
  <catalog.json>` (real records first; the rest are marked "untested" in the output). A made-up record has no thing
  description, so its models get fewer settings specs than a real one; unknown params are still named from the
  dictionary. A model in no table still gets its family's capabilities (`DeviceMapper.fallbackCapabilities`, SDK
  `codecFromModel` + `codecBaseline`: a camera has live view, snapshots and events; pan/tilt when it reports preset
  params). **untested** beyond the five models here. Value
  rules follow `Device.applyParams` (14961) + `coerce` + server.mjs `primitiveProps`; special decoders ported:
  nightVision, charging, powerSource, locked, radar switch. **x-check**: identical to `/api/devices` for all 10
  devices except live-changing values (RSSI, counters) and `rotationSpeed` (only reported over P2P).
- **Ciphers** (`getCiphers` 2332, `cipherKeysFor` 23790): `security-app[-<shard>].eufylife.com
  /v3/app/cipher/get_ciphers {cipher_ids, user_id: station admin_user_id, station_sn}` → `ecc_private_key`. Cached
  per cipher id. **HW** (cipher 139).
- **Password login** (`loginRoundTrip` ~2440, `encryptLoginPassword` 98): estimate_domain, password =
  AES-256-CBC(ECDH(own, server static key), iv = shared[0..16]), captcha 100032/100033 → `/passport/generate/captcha`,
  `fa_info` → `/app/sendmsg/verify_code`, fresh authed key exchange after success. Exposed as `DirectAuth`.
  **untested** (never executed, by rule).

## P2P session (P2PWire.kt, P2PSession.kt, Stations.kt)

- **Datagram**: `[F1 type][len u16 BE][payload]` (`frameMessage` 16167). Types: LOCAL_LOOKUP F130, CHECK_CAM F141,
  PING/PONG F1E0/E1, DATA F1D0, ACK F1D1, END F1F0; answers LOCAL_LOOKUP_RESP F141, CAM_ID F142, CAM_ADDR F143.
- **LAN handshake** (`sendLookups` 17839, `onMessage` 17955, `beginCheckCam` 18016, `onConnected` 18066):
  LOCAL_LOOKUP `00 00` to the station's LAN IP:32108 (+ broadcast) every 100 ms for 2 s, then 1 s; the station answers
  **from its session port** (random per session), we send CHECK_CAM `[did 20][00 00 00]` there (and ±3 ports); CAM_ID
  = connected. Then CMD_GATEWAYINFO (1100) and PING every 5 s (echoing the last PONG payload). Nothing in the LAN
  path carries our own address. **HW**: ~290 ms to CAM_ID, ~460 ms to the level-2 key (790 ms with the first cipher
  fetch).
  - Firewall/NAT: because the first answer comes from a different port than the one we sent to, a port-restricted
    stateful filter drops it. Reproduced on this PC: a JDK without a Windows-firewall inbound rule never sees an
    answer; a JDK with one connects at once. The SDK's cloud lookup/relay path (not ported) is what works through
    such NATs. A phone on the same Wi-Fi is not affected.
- **DATA framing** (`buildCommandHeader` 16353, `buildRawCommandPayload` 16421): `[D1 dataType][seq u16 BE]"XZYH"
  [cmd u16 LE]` + `[len u16 LE][00 00][magic 2][channel][signCode][streamId][00]` + data. Inbound frames have a
  16-byte header `"XZYH"[cmd][len u32][version][?][channel][signCode][type][?]` (`parseDataFrameHeader` 16440).
- **Reliability** (`onData` 19162, reorder 19196–19260, `reassemble` 19273): every inbound DATA datagram is ACKed
  `[D1 dt][00 01][seq]`; delivery is in order per data type with a 250 ms (700 ms video) wait for holes, 128 held
  max; frames are reassembled across datagrams (also a header cut by a datagram boundary). Our DATA datagrams are
  retransmitted every 150 ms until ACKed, for up to 3 s (the SDK does this for live starts / answered commands).
- **Level 1**: AES-128-ECB, zero-padded, key = last 7 chars of the station serial + 9 chars of the DID from its
  first `-` (`p2pCommandEncryptionKey` 16212).
- **Level 2** (`negotiateLevel2Key` 17583, `deriveLevel2KeyFromGatewayInfo` 16286, `encryptLevel2` 18894,
  `decryptLevel2` 17656): the GATEWAYINFO v8 answer is `[cipher id u16 LE][2][ECIES envelope 129]`; ECIES with the
  cipher's ECC key gives the 32-byte AES-256-GCM key. Sealed body = `[tag 16][nonce 12][u32 LE 0x01020300+n]
  [ciphertext]`, AAD "eufy security", signCode 8 (`[8,0]` magic). Inbound signCode 2/8 frames open the same way
  (ciphertext at 28/32). **HW**.
- **ECIES** (`eufyKdf` 16227, `eciesUnwrap` 16238): `[ephemeral compressed point 33][iv 16][ct 48][hmac 32]`, KDF =
  HMAC-SHA256 chain over "ECIES", AES-128-CBC with kdf[0..16], HMAC key kdf[16..48]. Unit-tested with SDK vectors.
- **Envelopes**: 1350 SET_PAYLOAD `{account_id, cmd, mChannel, mValue3, payload}` (`sendControlLevel2` 18437);
  1700 `{commandType, data}` (`sendRawLevel2Bytes` 18471); results are a 4-byte code (or 132-byte padded) frame on
  the same command id and channel (`handleFrame` 19341, `sendAnswered`); 1700 queries answer with a notify
  `{cmd, payload}`.
- **Sessions**: one control session per station (database, 24/7, downloads, commands, rebuilt when the heartbeat goes
  unanswered for 15 s) and a dedicated session per live view, as the SDK does for a T8030 (`openMediaSession` 23649,
  `OWN_LIVE_SESSION_MODELS`). A warm spare media session is kept (3 min) so a live start skips the handshake;
  `DirectBackend.warmUp()` opens both ahead of time.
- Also ported: the station table query after level 2 (`STATION_TABLE_QUERY`, 23377), the CMD_GET_DEVICE_PING
  (1152) reply, END on close.

## Live (LiveStream.kt, Media.kt)

- **Start** (`startLiveMedia` 18121, `sendMediaPayloadLevel2` 18723): 1350 / 1003, mValue3 1003, stream id
  `10 + (level2Seq & 127)`, payload `{ClientOS:"IOS", accountId, camera_type:0, entrytype:0, key: our P-256 public
  point X‖Y hex, streamtype:2}`; if a plaintext keyframe answers, the next start offers a 1024-bit RSA modulus
  ("Android") instead (`attachedStartKey`/`settleAttachedKey` 18822). Re-sent every 3 s until video, then after 6 s
  of silence (`LiveStream.start`/`armStallWatch` ~20440). Stop: 1350 / 1004.
- **Own-session start** (a camera that is its own station, no HomeBase; `startLiveMedia`/`startLiveJson` 18121–18245,
  `stopLiveMedia` 18512): over the camera's one session (no media session or spare), outer 1700 with
  `{commandType:1000, data:{cmd:1000, account_id, accountId, mValueStrSub, mChannel, mValue3:0, mValue5:0, msg_id:1,
  camera_type:0, entrytype:0, extValue:1000, ivalue:1, restore:0, streamtype:2, video_type:12, timestamp,
  transaction, encryptkey: our RSA modulus}}`, level-2, signCode 8, frame type 10; each keyframe's media key comes
  RSA-wrapped. A bare 1139 every 3 s while it flows; stop: the channel as a 4-byte LE body under 1004, level-2. The
  level-1, in-the-clear and refused-level-2 variants are not ported (the session needs a level-2 key). **untested**
  (no standalone camera here).
- **S4 lens** (research/probes-2.md §1): the S4 remembers the last lens a start asked for, so every S4 start says
  (`EufyBackend.live(…, lens)`, `LiveStream.lensFields`): wide `camera_type:0, stitch_mode:1, chn_list:[{sensor:0,
  cameraType:0}]`; PTZ `camera_type:1, stitch_mode:1, chn_list:[{sensor:1,cameraType:1}]`; PiP wide main
  `stitch_mode:7, station_video_type:2, chn_list:[], pip_cord:{x1:650,y1:650,x2:1000,y2:1000}`; PiP PTZ main
  `stitch_mode:7, station_video_type:0, chn_list:[]`; both = the plain start, then `1350/6202 {camera_id:0,
  channel_id, msgType:16}` (mValue3 0) on the same session after its first unit, the output held until a stacked
  keyframe (2 s at most). Each keyframe's SPS gives the picture size. **HW** 2026-12-06 (night): both 2688×3040 →
  1280×1440 after 443 ms, 1131 kbit/s; wide 1280×720 710–731 kbit/s; PTZ 1280×720 319 kbit/s (once opening with
  ~2 s of 2688×3040); PiP wide main 785 kbit/s; PiP PTZ main 561 kbit/s (opening with one 2688×1520 keyframe).
- **Video** (`VideoFrameDecoder` 20216): 22-byte header (len, flags bit0 key, seq, width/height, 6-byte epoch-ms
  stamp at 14 on HB3); keyframes carry the 129-byte ECIES envelope with the media key, bodies are AES-256-GCM (tag @151,
  nonce @167, data @179). On the S4, P-frames arrive in clear (signCode 0) and are taken as plain Annex-B. Split units
  are joined (`AccessUnitAssembler` 20276; live accepts 64,000 and 409,600-byte pieces — pieces up to ~330 KB were
  seen whole). Keyframes lacking VPS/SPS/PPS get the last ones prefixed. Timestamps: the 6-byte stamp (epoch ms,
  ~0.5 s ahead of the PC clock), else the u32 camera clock anchored to arrival.
- **Audio** (`openSealedAudio` 20369, `AUDIO_CODECS`): codec id at byte 5 (0 AAC-LC ADTS, 2 G.711 A-law, 7 AAC-ELD with
  AudioSpecificConfig `f8f03000` = `Audio.AAC_ELD_ASC`); sealed `[tag @16][nonce @32][data @44]` when the stream is
  encrypted. Audio frames are stamped with the latest video stamp.
- **HW**: S4 — first frame 1.1–2.2 s cold (0.75 s handshake + 0.2–1.3 s to the camera's keyframe), 0.25–0.45 s
  warm; ~12 fps by stamp at night (14 fps in one daytime run), H.265 1920×2160 after a 1280×1440 first keyframe;
  AAC-LC 16 kHz mono; ffmpeg decodes every frame. T8160 "Back" (one 10 s test): first frame 3.1 s after the start
  (camera wake), H.265 3840×2160 → 2304×1296, AAC-LC; clean decode.

## Station database (StationDb.kt; P2PSession.readDatabase/requestImage)

- CMD_DATABASE 1306 inside a level-1 1350 envelope `{account_id, cmd:1306, mChannel:255, mValue3:0, payload:{cmd:
  inner, table, payload: query, transaction}}` (`queryDatabase` 18953); the answer arrives in chunks, the first
  complete `{…"data":[…]}` wins, `mIntRet ≠ 0` is a refusal (`readDatabase` 19045, `firstTableRows` ~17209).
- Events: inner 10011 on `history_record_info` with `start_date = end_date = yyyyMMdd`, count 250; rows of this
  camera with a `.zxvideo` storage path and a finished end time; types from `record_crop_picture_info.detection_type`
  (1|2 person, 4 vehicle, 8 pet, else motion) — lib/playback.mjs. **HW, x-check**: 79/79 identical for the S4 on
  2026-12-04.
- Latest picture: inner 10013 → `{device_sn, payload:{crop_hb3_path}}`, then CMD_DATABASE_IMAGE 1308 `{payload:[{file}],
  transaction: file}` → JSON `{file, content: base64}` (`requestImage` 18923; base64 decoded leniently like Node).
  **HW, x-check**: same 25,899-byte JPEG and time as `/thumb`.

## 24/7 playback (ContinuousPlayback.kt — port of lib/continuous.mjs)

- Ranges: 1700 / 6000 `{begin_time, end_time, device_sn, sensor_id:0}` → notify `{cmd:6000, payload:{videos}}`.
  **HW, x-check** (Dec 3: three ranges, identical).
- Stream: 1700 / 6001 `{play_type:0, cmd:0, begin_time, device_sn, file_path:"", play_speed, session_id:125, index:0,
  sensor_id:0, key:null}`; `cmd:1` pauses (also the stop), `cmd:2` with the open fields repeated resumes from the
  same place (P-frames first); a new `cmd:0` replaces the feed; `cmd:5` is ignored. Media on channel 101 (clear,
  409,600-byte pieces). Feed rate: speed 16 → 8 (keyframes), 1× with audio → 1, else 2.
- Pacing (all of continuous.mjs): release on the recording clock × speed every 8 ms, re-anchor on gaps (> 3 s, or
  30 s on the keyframe feed) and when starved; at `low+30 s×max(1,speed/2)` ahead (or 3 s ahead while paused) the
  feed is paused (`cmd:1`, nothing cut) and resumed (`cmd:2`) at `max(15 s, 4 s×speed)`, restarted (`cmd:0`) if a
  resume brings nothing in 3 s; refeed from the next keyframe on a
  speed/audio change; gate stale frames after a restart; 45 s / 80 MB history for instant backward seeks; `seek(t,
  hold)` flushes the sink and shows one frame when holding; no audio off 1×; one playback per station (a new one
  ends the old with an error). The sink gets recorded epoch-ms stamps, in real time × speed.
- **HW**: paced 0.99× / 3.99× / 15.7× (speeds 1/4/16), in-buffer seek, far seek + hold (one frame), resume;
  pause/resume (2026-12-06): first frame 27–33 ms after `cmd:2`, after 3 s and 20 s pauses; far seek (`cmd:1`, 300 ms,
  `cmd:0`) landed in 0.4–2.8 s;
  2688×3040 H.265 footage (Dec 3 night) delivered with keyframes up to 412 KiB, 15.0 fps, every frame decodes;
  960×1080 H.264 + AAC on Dec 4. First frame 0.8–1.7 s (incl. connecting).

## Event recordings (EventPlayback.kt)

- CMD_DOWNLOAD_VIDEO 1024 as a level-1 string pair `(storage_path, admin id)` on the camera channel
  (`receiveRecording` 21042); frames 1300/1301 with data type 3 on that channel (clear on HB3, chunk 400,000), 1304
  ends, a 1024 answer of −111 = missing (`RECORDING_STATIONS` T8030). Frames are streamed to the sink as they arrive
  with their recorded stamps (unpaced). One transfer/read at a time per station. **HW, x-check**: a 48 s S4 clip in
  3.3 s, 712 video frames (= the Node server's MP4) + 745 AAC frames, clean decode.

## Commands (Control.kt)

- PTZ: move 1700/6030 `{cmd_type:1, rotate_type, zoom:1}`; zoom 1350/6203 `{x,y,w,h:0, offset:false, orgZoom:0,
  dstZoom}`; preview 1700/6035 `{value}`; home = preset list (1700/6034 `{value:0}` → `{points}`, **HW** read) then
  preview of the `isdefault` slot; aim 1350/6475 `{func:1,id:0,x,y,w:0,h:0,camera_id:0}` with server.mjs's
  `correctAim`. Preset goto/save (6032) deliberately absent. Moves: **untested**.
- `setProperty("nightVision", 0|1|2)`: 1350/1277 `{channel, night_sion}` on envelope channel 0, mValue3 0 (SDK
  `nightVision.write`, ~6336), or 1013 int pair when the camera reports 2002. Other names throw. **untested**.
- Station param table (StationTable.kt): the `1103` frame on channel 255 every session gets after the level-2 key
  (answer to `STATION_TABLE_QUERY`): `params[{dev_type = channel, param_type, param_value}]` plain text,
  `db_bypass_str[{channel, param_type, param_value}]` base64 (twice for 9269/2730 …). Kept per station by
  `Stations.tables`; re-asked with the same read-only query for a fresh read. **HW** read (824 params + ~100
  bypass on the HomeBase 3).
- Camera settings (DeviceSpecs.kt / DeviceSettings.kt), from eufy's T8172/T8160/T8600 plugins, HomeBase branch:
  motion 1700/6040 `{status}` (S4, Garage) or direct 1011 (T8160); sensitivity direct 1210 1–7 (S4 also uploads
  6070; T8160) or 1350/1276 `{channel, sensitivity}` (Garage); detection types 1350/1298 `{ai_detect_type,
  channel}` on envelope channel 0; clip length / retrigger / end clip early direct 1249 / 1250 / 1251 (inverted);
  pre-record 1350/6257 `{value}`; audio 1350/1288 `{record_mute, channel}` (inverted); 24/7 1700/6010 `{enable}`
  (S4); status light direct 1045; notifications 1350/6027 `{onoff}` bitmask (S4) or `{value}` (Garage); snooze
  bare JSON 1271 `{account_id, snooze_time s, startTime, chime_onoff:0, homebase_onoff:0, motion_notify_onoff:1}`,
  cancel `{account_id, snooze_time:0}`, cloud 1271 = base64 `{"snooze_time":N}`. "Direct" = the level-2
  `[channel][value][account_id]` body under that command id (as 1035). Each waits for the station's result code
  (4 bytes or padded 132); no answer counts only if a fresh table shows the value. Then the plugin's `update`
  param is uploaded (storeSettingsInCloud). Reads **HW**; writes **untested**.
- Wi-Fi signal test (S4): bare 1405 on the camera channel → `1351 {cmd:1405, payload:{value}}` at once and again
  ~11 s later (the measurement). **HW**.
- `snapshot()` returns null: the SDK makes one by decoding a live keyframe with ffmpeg, which a pure JVM module
  can't; the app can take a live keyframe and decode it with MediaCodec.

## Not ported / known gaps

- Cloud lookup, hole punching and relay (cameras/stations off the LAN, or behind a port-restricted NAT/firewall).
- Standalone (non-HomeBase) cameras: their live start uses the 1700/1000 own-session start; only HomeBase cameras
  are supported (`cameraChannel` refuses others).
- Talkback, push events/MQTT, battery live "budget" handling, RTSP, other settings.
- AAC-ELD/G.711 audio paths and the RSA live fallback are implemented per the SDK but no camera here uses them.
