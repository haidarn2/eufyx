# Native protocol notes (`dev.eufyfix.core.direct`)

What `DirectBackend` speaks, where it came from, and what was checked on the real hardware (HomeBase 3 T8030,
S4 T8172 on channel 6, T8160 battery cameras). SDK line numbers refer to
`node_modules/@mega-yfue/eufy-sdk/dist/index.js` (0.6.0). Portions are ported from that SDK (Apache-2.0, see NOTICE).

Legend: **HW** = verified on the hardware, **x-check** = result compared with the Node server, **untested** = built,
not run (writes/moves are not executed by rule).

The Windows core (`windows/core`, Rust) is a port of this one and speaks the same wire; each `.rs` file names the
Kotlin file it ports. Where they differ (push), it's said below.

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
  LOCAL_LOOKUP `00 00` to the station's LAN IP:32108 (+ broadcast) every 100 ms for 2 s (from the session's first turn,
  below), then 1 s; the station answers
  **from its session port** (random per session), we send CHECK_CAM `[did 20][00 00 00]` there (and ±3 ports); CAM_ID
  = connected. Then CMD_GATEWAYINFO (1100) and PING every 5 s (echoing the last PONG payload). Nothing in the LAN
  path carries our own address. **HW**: ~290 ms to CAM_ID, ~460 ms to the level-2 key (790 ms with the first cipher
  fetch).
  - Firewall/NAT: because the first answer comes from a different port than the one we sent to, a port-restricted
    stateful filter drops it. Reproduced on this PC: a JDK without a Windows-firewall inbound rule never sees an
    answer; a JDK with one connects at once. The cloud lookup and relay path (next section) is what works through
    such NATs. A phone on the same Wi-Fi is not affected.
  - **LAN shortcut** (research/homebase-capabilities.md §1): the station answers CHECK_CAM with ~270 ms of NAT
    punching before its CAM_ID; on the LAN, answering its lookup reply with P2P_RDY (`F1 42` body = CHECK_CAM's)
    opens the session at once. The station sends no CAM_ID then: the session counts as connected and is confirmed by
    the first ACK or DATA, else CHECK_CAM as before. **HW**: the first command answered ~250 ms sooner.
  - **Same-port collision** (Windows app log, 2026-12-08): lookups from two of our sessions that reach the HomeBase in
    the same millisecond are answered with the same session port, which only one session can have. The other answered
    it with P2P_RDY, waited out the 500 ms fallback, sent CHECK_CAM to a dead port and looked up again, sometimes
    colliding again: a grid of four ready at 0.1, 1.7 and 2.2 s; a player opened with no control session had its
    control session ready at 0.9–1.4 s (once 7.6 s) against ~0.2 s alone. After answering a lookup the HomeBase seems
    to leave others unanswered for ~0.5 s (**inferred** from log timing, not probed: a session started ~0.2 s after
    another always had its answer 361–371 ms in). So our sessions to a station take turns at the LAN lookup
    (`LanTurnstile.kt`, Windows `lan_turn.rs`): one at a time until it has its answer; live views first, then the
    control session, then the spare (a control session or spare waits 20 ms before taking a free turn, so a live view
    started alongside goes first). A turn ends when the session gets its answer, connects any other way or closes,
    when it stops asking for 250 ms, or after 800 ms while others wait (back in line). Only the LAN lookup waits: the
    cloud lookup, punch and relay never do. As a backstop, an answer naming a port another of our sessions has is
    ignored and the session keeps looking (no P2P_RDY, no fallback, still the fast cadence). The spare opens only once
    no live view to the station is still connecting. Sessions to one station so connect ~0.5 s apart, and the grids
    start all their tiles at once.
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

## From anywhere (P2PSession.kt, P2PWire.kt, DirectBackend.cloudLookup)

- **What it needs**: the station's DSK key (cloud `devicerelation/get_dsk_keys`, SDK `getDskKeys`) and its lookup
  servers, decoded from the device record's `app_conn` (else `p2p_conn`; SDK `decodeP2PCloudIPs`), port 32100. Both
  are kept between runs (Android: Keystore-encrypted; Windows: DPAPI, `remote-keys.bin`) with the cloud cipher keys,
  so a cold start away from home doesn't wait on the cloud; a kept DSK key is used until it expires and refreshed in
  the background once 12 h old. Without one, a connect waits at most 3 s for the cloud, then goes LAN-only.
- **Lookup**: LOOKUP_WITH_KEY `F1 26` (our DID, our own outbound address, `02 05 01 05`, the DSK key) to every
  lookup server, or LOOKUP_WITH_KEY2 / ListReq_DSK `F1 6A` (DID, DSK key) when our address isn't known; repeated
  until answered. The servers accept (P2P_REQ_ACK result 0) and answer the station's public address (`F1 40`), and
  both sides punch through their NATs with CHECK_CAM. The cloud path starts a moment after the LAN one, so at home
  the LAN wins; off Wi-Fi there's no LAN head start.
- **Relay**: if no direct path 2.5 s after the servers accepted (0.8 s on mobile data), a eufy relay is tried while
  the punch keeps going, and whichever connects first wins: the relay list (ListReq_DSK), RLY_HELLO `F1 70` → `F1 71`,
  RLY_PORT `F1 72` → `F1 73`, RLY_REQ `F1 80` → `F1 81`, then RLY_TO `F1 82` / RLY_PKT `F1 83` and RLY_RDY `F1 84`. A
  handshake stuck at a step starts over with another relay.
- The session reports its path (LAN, direct, relay): the players' Local / Remote / Relay badge.
- **HW**: on mobile data (an IPv6-only carrier with 464XLAT) the punch never connects and the relay does, 0.3 s
  after it starts (~3.5 s in all); live (first frame 0.76 s, ~14 fps) and 24/7 playback work through it.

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
  channel_id, msgType:16}` (mValue3 0) on the same session after its first unit; for 2 s after it a unit is shown only
  while the latest keyframe was stacked (the first unit too, when it is one: no waiting for the next), so a
  single-lens keyframe holds the picture until the next stacked one. Each keyframe's SPS gives the picture size. **HW** 2026-12-06 (night): both 2688×3040 →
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
- Seeks: at most one play every 1.5 s (a seek waits its turn, the latest place wins); a far seek pauses and plays
  elsewhere on the same connection, which cancels the search under way. A seek to where the play under way already
  goes (from its start to 2 s past it: the open, and the hold-seek the player sends right after it) asks nothing new
  and takes that play's answer (holding on its first frame), so opening with "hold" is one play. The places a seek left are kept (6 places,
  24 MB) so going back is instant. Older footage takes 0.6–4.6 s to start, so a play unanswered for 8 s (12 s with
  "no footage") counts as stuck and the player reopens it on a fresh connection; a play on a fresh connection right
  after giving one up never answers, so it isn't tried sooner. **HW** 2026-12-08 (`research p2 pb`): the new place
  answered 8 of 8 times in 0.5–1.9 s; a fresh connection's play right after a given-up one 0 of 3, even 3 s later.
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
  dstZoom}`; preview 1700/6035 `{value}` (then the zoom the preset was saved with); home = preset list (1700/6034
  `{value:0}` → `{points}`, **HW** read) then preview of the `isdefault` slot; aim 1350/6475
  `{func:1,id:0,x,y,w:0,h:0,camera_id:0}` with server.mjs's `correctAim`. **HW** (used in the apps).
- Presets: 6032 is "goto" on other cameras but on the S4 it stores the slot, so it is only ever sent as an explicit
  save from the user's long press (6097 picture first, then 6032). Delete 1700/6033 `{value}`; make home 1350/6242
  `{index, settingstate:0}`. Preset picture: 1700/6097 `{value}` answered by a notify `{data, index}` where `data` is
  a JPEG in **URL-safe** base64 (`_9j_4AAQ…`: decode leniently, both alphabets). **HW**.
- PTZ extras (server.mjs / SDK `PTZ_CMD`, HW-verified on the web): turn speed 1700/6015 `{value: 1|3|5}`;
  auto-tracking 1700/6016 `{value}`; bullet→PTZ linkage 1350/6474 `{enable}` (neither reported back);
  calibrate 1350/6251 `{res:0}`, done when the 1351 notify's `error_info` is -503 (up to a minute). From eufy's
  plugins, **untested**: auto-cruise 1700/6031 `{value}`; play the route once 1700/6038 `{curise_type:9}` (eufy's
  spelling); 360° look 6038 `{curise_type:10}`; return to the default angle 1700/6093 `{value}` and its idle time
  6094 `{value: seconds}` (the T8172 plugin registers no parser for these, so they may do nothing on the S4).
- On/off (`enabled`): 1350/6250 `{switch: 0 on | 1 off}` (S4, APP_PRIVACY) or the direct binary 1035 frame, 0 on |
  1 off (battery cameras). Rename: SET_DEVICE_NAME 1217, the 261-byte body at signCode 8 on channel 255; the
  HomeBase passes the name on to the cloud.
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
- Activity zones (ZoneSpecs.kt, research/activity-zones.md): points 0–1000 of one lens's picture, hexagons as
  eufy's editor makes them, at most 4 per list on the S4 and 2 on the T8160 / T8600. S4: wide lens 1350/6476
  `{list:[{sensor_id:0, activezone:{polygens:[{points:[{x,y}…]}]}}]}`, PTZ lens 1350/6487 `{list:[{sensor_id:1,
  posZoneList:[{index: preset slot, activezone}]}]}` (only the edited position; the HomeBase keeps the others);
  both read from the station table's `db_bypass_str` (not in the cloud copy); the cloud upload is both lenses'
  whole values. T8160 / T8600: bare JSON under outer command 1204 with the plugin's own `account` field (no
  `account_id`): `{account, DetSensitivity:0, MoveDetStatus, Normalized:0, zonecount, polygens, points:[the
  four-cornered polygons as rectangles]}`; the station keeps `{Normalized:1, polygens}`, so a missing answer is
  checked against the table by points (`Plan.check`), not as text. eufy rounds with `round(f×1000+0.5)`, which
  moves points by one per save; ours rounds plainly (0–1000: the T8600's list holds 0). Reads **HW** (all seven
  cameras); writes **HW** for 6476 and 1204 sent back unchanged (answered at once, table and cloud copy hold them);
  6487 and real edits untested.
- Wi-Fi signal test (S4): bare 1405 on the camera channel → `1351 {cmd:1405, payload:{value}}` at once and again
  ~11 s later (the measurement). **HW**.
- `snapshot()` returns null: the SDK makes one by decoding a live keyframe with ffmpeg, which a pure JVM module
  can't. The apps save the picture they're showing instead.

## HomeBase page (StationInfo.kt)

- Storage: 1350 envelope `{cmd: 1307 APP_CMD_DISHMRG_NOTIFY, payload: {cmd: 11001 APP_CMD_DISKINFO, version: 0,
  mChannel: 255}}` (the HomeBase 3 plugin's `get_storage_info` v2), answered by a notify whose `body` holds
  `emmc_info` / `hdd_info` / `move_disk_info`. **HW** read. Never the storage writes (11003, 11004, 11021).
- The cloud record and params, with secrets (`p2p_conn`, `app_conn`, members, …) left out.

## Event edits (EventEdits.kt)

- Delete (`HbDeleteEventParser`): 1350 with cmd 10001 (APP_CMD_EVNETS_DELETE), `payload: {payload: [...], table:
  "history_record_info"}`, each entry naming the row both ways `{id, record_id}` (the script passes the app's list
  through, so the shape isn't known from it). The day is read again afterwards. Only from the user's delete.
  **untested**. 24/7 footage is never deleted.
- Favourite (`EventVideoToFavoritesParser`): CMD_DATABASE 1306 inner 10002 (PLAYBACK_COLLECTION), `payload:
  [{data: [{field: "has_lock", val: "1" | "0"}], id: <record_id>}]`. **HW: doesn't work.** The HomeBase answers
  with a 132-byte all-zero 1350 frame, changes nothing and stalls its database reads for ~1 min; during the tries
  (2026-12-08) the S4's 24/7 recording also stopped for 20 minutes. Tried: level 1 and level 2, channel 255 and the
  camera's, with and without `transaction`, the id as a number and as text. Hidden in the apps
  (`EventActions.FAVOURITES`, `event_edit::FAVOURITES`). Don't retry without the user's OK.

## People (Faces.kt)

- The event album query with `need_ai: 1` also returns `person_basic_info` (one row per person: `person_id`,
  `name`; unfamiliar ones auto-named "StrangerN") and `face_feature_info` (face pictures per person: `person_id`,
  `face_picture_content` = the file on the station, `create_time`, `update_time`): whole tables, whatever the day
  (measured: 50 people, 300 faces). Pictures through CMD_DATABASE_IMAGE 1308. Read-only; names and pictures are kept
  in memory only. **HW** read.

## Locks (LockFrames.kt, LockControl.kt)

- T8506 locks are their own station. Lock / unlock and auto-lock travel as an `ff09` frame inside a 1940
  TRANSFER_PAYLOAD pass-through (SDK `transport/ff09.ts`): `ff 09 | size u16 LE | 03 00 02 | u16 BE (0x4000 | code)
  | ciphertext | xor of every byte before`. Plaintext: TLV fields 0xA1, 0xA2, …, zero-padded to 16, AES-128-CBC with
  PKCS#7; key = ASCII(last 12 chars of the owner's admin id) ‖ u32 BE(keyTime), IV = the lock's serial zero-padded;
  keyTime travels in the clear as the envelope's `time`. Unit-tested against vectors from the SDK's own code.
- Each command opens a short session to the lock and closes it (batteries). The envelope is sealed per the lock's
  CMD_GATEWAYINFO answer: T8506 refuses level 2 and takes it in the clear (SDK `CLEAR_FF09_MODELS`). Sent five times
  200 ms apart; the lock answers with its own 1940 frame whose `time` is the command's (status byte 0 = done).
- State: the cloud's param 6000 ("4" locked, "3" unlocked) plus pushes; the device list is read again after a
  command. Auto-lock read: **HW**. Lock / unlock: not run from the PC (writes).

## Push notifications (push/)

- Android: the phone's own Google Play services. `EufyFirebase` makes a Firebase installation in eufy's project
  (public values from the SDK), the phone's Google service registers for eufy's sender id with it, and that token is
  given to eufy. `PushReceiver` normalizes each push (SDK `normalizePushEvent`), finds its device, fetches the
  picture and drops duplicates (eufy often sends an event twice). eufy keeps one push token per sign-in. **HW**.
- Windows: its own Google MCS connection (`windows/core/src/push/`: check-in, registration, the MCS socket), the
  same normalization. **HW**.
- A push's `file_path` (or a sweep of the seconds around its time) finds a recording still being written
  (`EventPlayback.openUnderWay`, research/homebase-capabilities.md §13).

## Not ported / known gaps

- Standalone (non-HomeBase) cameras: listed, reached over their own P2P id, live with the own-session start above;
  events, 24/7 and settings use the HomeBase paths and may not answer. **untested** (none here).
- Event favourites (above): built, but the HomeBase doesn't take the command.
- Talkback, eufy's MQTT, battery live "budget" handling, RTSP, activity zones (research/activity-zones.md), other
  settings.
- AAC-ELD/G.711 audio paths and the RSA live fallback are implemented per the SDK but no camera here uses them.
