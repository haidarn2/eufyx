# HomeBase 3 capabilities and performance opportunities (measured 2026-12-06)

Measured from the PC (wired, 192.168.1.x) against the HomeBase 3 `T8030P1xxxxxxxxx` (wired, 192.168.1.x, firmware
`main_sw_version` **3.8.9.4**) with the native core's probe on JDK 25. Everything was read-only: session handshakes,
live start/stop, 24/7 play/stop, event list / picture / clip reads, a gentle TCP connect scan. No setting was changed,
no footage or picture was written to disk.

The probe code is `android/core/src/main/kotlin/dev/eufyfix/core/tools/Research.kt` (`probe research <what> …`, hooked
into `Probe.kt` with one line). It was committed later; at the time nothing else in `core`/`app` was edited.

**M** = measured here. **G** = a guess or an inference that was not tested directly.

## Ranked opportunities

| # | What | Gain | Confidence |
| --- | --- | --- | --- |
| 1 | LAN handshake shortcut: answer the lookup with `F1 42` instead of CHECK_CAM | −230 to −270 ms on every cold P2P session | M, 12/12 raw + 10/10 live starts |
| 2 | Event list: `need_ai:0` + `res_unzip:0` (zlib answer) | 729 KiB → 19 KiB per day read; 480 → 245 ms on the LAN; much more over the relay (G) | M |
| 3 | Clip end: don't wait for the finish frame (it comes exactly 2.0 s after the last media) | 2 s sooner "ended", next clip / pictures start 2 s sooner | M, 6/6 |
| 4 | Clip cancel: `CMD_DOWNLOAD_CANCEL` 1051 works | backing out of a clip frees the HomeBase in ~40 ms instead of a 1.5–8 s drain | M, 2/2 |
| 5 | Start the first live view on the control session (live + database share a session fine) | skips a whole session connect when no spare is ready: ~450 ms on LAN, ~3.5 s over the relay (G for relay) | M on LAN |
| 6 | Database reads from two sessions at once: one is silently dropped; the 30 s timeout turns that into a 30 s hang | reliability: 3–4 s timeout + one retry | M, 2/2 |
| 7 | Event pictures: batch / pipeline requests, and keep them on disk | 8 warm pictures in 0.14–0.18 s instead of 0.24 s; cold ones cost 0.2–2 s each whatever the method, so the disk cache is the real win | M |
| 8 | Persist the cipher (ECC) key and the device list | −335 ms on the first connect after launch (M); connect without waiting ~1.1 s for the cloud list (G) | M / G |
| 9 | Prefetch the next clip on a second session | next clip plays instantly; two downloads at once run at ~24 Mbit/s each | M |
| 10 | Multi-camera live: one session per camera | 3 cameras at once worked; one session carries only one live stream | M |
| 11 | LAN discovery by subnet broadcast | finds the HomeBase when the cloud's LAN address is stale; the answer carries its P2P id | M |
| 12 | 24/7 seek latency: not fixable on the wire; cache scrub thumbnails, raise the no-answer limit | perceived latency only | M (data), G (cause) |

Things tested that do **not** help are at the end, with a list of commands worth testing together with the user.

---

## 1. LAN handshake shortcut (−250 ms per cold session)

**Measured.** The standard handshake is LOOKUP → RESP → CHECK_CAM (`F1 41`) → CAM_ID (`F1 42`):

| Step | Time |
| --- | --- |
| LOOKUP → RESP (from the session port) | 1.7–2.3 ms |
| CHECK_CAM → CAM_ID | **265–275 ms**, constant |
| CAM_ID → our GATEWAYINFO acked | ~62 ms |
| acked → GATEWAYINFO answer | 70–110 ms |
| total to the GATEWAYINFO answer | 400–445 ms |

During those 270 ms the HomeBase sends 51 packets of type `F1 43` (48 bytes, carrying its P2P id), one every 5 ms,
and only then CAM_ID. That is its NAT-punch routine, pointless on a LAN.

Sending **`F1 42` with the same payload as CHECK_CAM** (`[did 20][00 00 00]`) to the port the lookup answer came from,
instead of CHECK_CAM, and treating the session as connected at once:

| Variant | GATEWAYINFO acked | answered |
| --- | --- | --- |
| standard (wait for CAM_ID) | 326–342 ms | 400–449 ms |
| GATEWAYINFO sent right after CHECK_CAM | 331–337 ms | 402–428 ms (no gain) |
| **`F1 42` instead of CHECK_CAM, then GATEWAYINFO** | **63–126 ms** | **134–217 ms** (12 of 12) |
| answer the first `F1 43` with `F1 42` / echo it | no gain | no gain |
| CHECK_CAM and `F1 42` together | no gain (CHECK_CAM starts the slow routine) | |
| CHECK_CAM straight to 32108, no lookup | no answer | |

The HomeBase never sends CAM_ID back in the fast variant; the session just works. Checked end to end with the real
`P2PSession` (probe switch `EUFY_FAST=1 EUFY_DEBUG_P2P=1`, which swaps the packet type and marks the session connected
on the lookup answer):

- level-2 key ready at **162–263 ms** after creating the session (standard: 431–472 ms);
- S4 live, cold session: first keyframe at **419, 426, 459, 601 ms** in a calm run (standard, same conditions: 664–685 ms);
- two such sessions stayed up 25 s, heartbeat round trip 0 ms, commands answered in 62–70 ms.

**Code.** `P2PSession.kt`:
- `onDatagram`, branch `R_LOCAL_LOOKUP_RESP`: when the answer is from a LAN address, send `F1 42` + `checkCamPayload(did)`
  to that address and call `onConnected(addr)` right away, instead of `beginCheckCam`. Keep `beginCheckCam` for
  `R_LOOKUP_ADDR` (the remote punch needs it).
- Fallback: if the peer hasn't acknowledged anything ~500 ms after that, set `peer = null` and run the CHECK_CAM path.
- `P2PWire.kt`: add `val P2P_RDY = byteArrayOf(0xF1.toByte(), 0x42)`.

**Risk.** It is an undocumented shortcut, tested on this one HomeBase and firmware. The fallback makes a refusal cost
half a second once. Retransmission already covers a lost first GATEWAYINFO.

What's left after this is the HomeBase's own pace: it handles a command about every 60–70 ms (a command round trip is
54–76 ms on a wire where the ping round trip is 0 ms), so GATEWAYINFO costs two of those.

## 2. Event list: lighter query, compressed answer

**Measured** (`history_record_info`, inner 10011, one day, warm control session):

| Query | Answer | Time |
| --- | --- | --- |
| today's app query (`need_ai:1, res_unzip:1`) | 465–729 KiB, 6 tables | 323–529 ms |
| `need_ai:0` | 297 KiB, 3 tables | 236–246 ms |
| `need_ai:1, res_unzip:0` | 47 KiB | ~250 ms |
| **`need_ai:0, res_unzip:0`** | **19.4 KiB** (inflates to 302 KiB) | 247 ms |

- `need_ai:1` appends `person_basic_info` (50 rows), `face_feature_info` (300) and `reid_feature_info` (365) to every
  answer: about 430 KiB of face data the day read never uses. With `need_ai:0` the rows (149) and
  `record_crop_picture_info` (141, the detection types) are identical, plus `record_heat_map_info`.
- `res_unzip:0` returns one frame (signCode 2) whose body is a plain **zlib stream** (first byte `0x78`); inflating it
  gives the same JSON text.
- `count` is a real limit (`count:20` → 20 rows) but doesn't make the read faster (327 ms): the cost is fixed overhead.
- A range of days still answers only the first day (confirmed again).

**Code.**
- `StationDb.readDay`: `"need_ai" to 0, "res_unzip" to 0`. (`people()` reads `person_basic_info` by itself; leave it.)
- `P2PSession.readDatabase`: when the accumulated bytes start with `0x78` rather than `{`, run them through
  `java.util.zip.Inflater`; once `finished()`, hand the text to `DatabaseText.firstTableRows`. The "may this chunk close
  the object" test (last byte `}`) doesn't apply to the zlib form.

**Gain.** LAN: about half the time. Remote: 38× fewer bytes per day read through the relay, which is where it will
show (G: the relay's throughput wasn't measured, the phone being disconnected).

**Risk.** Low. Fall back to `res_unzip:1` if inflating fails.

## 3. A clip's finish frame comes exactly 2.0 s late

**Measured** (S4 clips over CMD_DOWNLOAD_VIDEO 1024):

| | |
| --- | --- |
| request → first frame | 330–450 ms on the control session (590–1020 ms seen on a fresh session / cold file) |
| transfer of a 20 s, 3.1 MB clip | 0.19–1.1 s (24–100 Mbit/s, ~1000-byte datagrams, no holes) |
| last media frame → `DOWNLOAD_FINISH` (1304) | **1993, 1995, 1998, 2000, 2001, 2006 ms** |

So a 20 s clip is fully on the PC 0.65–1.1 s after asking, but "finished" arrives at 2.6–3.1 s. `EventPlayback.download`
holds the station queue (`b.db.queued`) and delays `sink.onEnd` until then, so the next clip, the pictures and day
reads behind it all wait 2 s for nothing.

The event row carries `frame_num`: 298 for a clip that delivered 298 video frames, 170 for one that delivered 171.

**Code.** `EventPlayback.kt`: pass the row's `frame_num` to `download`; treat the clip as complete once
`units >= frame_num - 2` and no media has come for ~200 ms: call `sink.onEnd(null)` and return (releasing the queue),
leaving a short-lived listener to swallow the late 1304. Keep the finish frame and the idle timeout as the fallback.

**Risk.** Low; `frame_num` was off by one once, hence the margin plus the quiet check.

## 4. Cancelling a download works (1051)

**Measured.** `CMD_DOWNLOAD_CANCEL` 1051 (eufy's `stop_download_event_stream`, plugin `{cmd: STOP_DOWNLOAD_VIDEO}`)
sent mid-transfer: the last media frame arrived **35–42 ms** later, no finish frame followed, and the same clip
downloaded cleanly right after (298/298 frames). Both forms worked: `sendIntString(1051, channel, 0, adminUserId,
channel)` and the bare `sendCommand(1051, channel)`.

**Code.** `EventPlayback.kt`: in the `closed()` branch send 1051 and wait ~150 ms of quiet instead of
`DRAIN_QUIET_MS` 1.5 s / `DRAIN_MAX_MS` 8 s; remove the "there's no known cancel" note. `P2PWire.kt` `Cmd`: add
`DOWNLOAD_CANCEL = 1051`.

**Risk.** Low.

## 5. Live view: what the HomeBase does

**Measured.**

| | S4 (mains, Wi-Fi) | T8160 South Gate (battery) |
| --- | --- | --- |
| start → first keyframe, session ready | 185–356 ms usual; 0.4–1.9 s when the first keyframe is the big one (below) | 1.5–3.3 s, typically 2.3 s (camera wake) |
| first frame is a keyframe | always (made on request; nothing arrives before it) | always |
| picture | 1280×1440 stacked, HEVC, 15 fps, GOP 2.0 s, 0.45–0.8 Mbit/s, AAC | first keyframe 3840×2160 (~148 KiB), 2304×1296 from ~0.6 s; 16 fps, GOP 2.0 s |
| cold session + start today | 664–685 ms | 2.8–3.1 s |

- The S4's live quality param 1020 reads **0 (Auto)** in the cloud record, and the stream stayed at 1280×1440 for 12 s.
- The S4 sometimes opens with a **2688×3040, ~477 KiB keyframe** and then continues at 1280×1440 (roughly a third
  of the starts here, mostly when it had streamed seconds before). Those starts are the slow ones. Nothing in the start payload
  controlled it.
- **One live stream per session**: starting South Gate on the session already streaming the S4 ended the S4's video.
- **Three cameras on three sessions** at once all streamed (S4 first keyframe at 303 ms).
- The **same camera on two sessions** gives both the identical frames; the second viewer joining forces a new keyframe
  (67 ms after the first one). So a second viewer (the Node server) costs nothing extra.
- **Live and database on one session** work together: a day read took 445 ms while 15 fps kept flowing.
- A battery camera restarted 3 s after a stop still took 1.5–3.3 s: it does not stay awake.
- The level-2 key is **different for every session** (4 of 4), so it can't be cached to skip GATEWAYINFO.
- At least 7 sessions from the probe were open at once next to the Node server's (one connect attempt out of 8 timed
  out, the next one succeeded). No clean limit was found; it wasn't pushed further.

**Code.**
- `DirectBackend.live` / `Stations.mediaSession`: when no warm spare exists (first live after launch, after
  `resume()`, or on the relay), start the stream on the control session if it carries no live stream, and prepare
  the spare in the background. Needs "one live per session" bookkeeping in `Stations`, and `LiveStream`'s `onStopped`
  must not close a shared session.
- A camera grid needs one `mediaSession` per tile; `Stations` keeps one spare, so open the others in parallel.
- For battery cameras the 2.3 s wake dominates. The only lever is starting sooner: begin the stream on touch-down or
  when a notification for that camera arrives (app side, `PlayerController`).

**Risk.** Medium for sharing the control session (24/7 playback also uses it; both are video data type, on different
channels). Tested only as live + database.

## 6. Database reads collide across sessions

**Measured.** Two day reads sent at the same moment on two sessions: one answered in ~400–460 ms, the other got
**nothing at all** (0 KiB) until its timeout, both times tried. A read alone on a second session is fine (454 ms).
Pictures (1308) on two sessions at once were all answered, and so were two clip downloads.

The phone and the Node server both read today's events on a timer, so this can happen in normal use, and
`StationDb.readDay` waits `timeoutMs = 30_000`.

**Code.** `StationDb.readDay` (and `people`, `latestPicture`'s summary read): timeout ~4 s on the LAN (a read takes
0.25–0.55 s), ~10 s when `session.path` is `relay`, then one retry. `P2PSession.readDatabase` already waits 1.5 s
after a timeout before the next read.

**Risk.** Low.

## 7. Event pictures

**Measured** (`CMD_DATABASE_IMAGE` 1308, `<event folder>/snapshort.jpg`, 4–29 KiB each):

| How | 8 pictures, files already read once (warm) | 8 pictures, first read (cold) |
| --- | --- | --- |
| one at a time (today) | 238 ms (15–38 ms each) | 1.9–3.9 s (73–2009 ms each) |
| **one request listing 8 files** | 325 ms | 2.7–5.3 s |
| 8 requests sent back to back | 183 ms, answers in order | 2.1–2.3 s |
| 4 + 4 over two sessions | 131–140 ms | 0.8 s (one run) |

- `payload: [{file}, {file}, …]` really does return one answer per file, each tagged with its `file`.
- Several requests can be in flight; answers come in order and are tagged, so they can be matched.
- The cost is the HomeBase's disk: a first read of a file takes 0.2–2 s, a repeat 12–30 ms. No request shape avoids
  the first read.

**Code.**
- App: keep event pictures on disk keyed by path (the path holds the event's timestamp, the file never changes).
  Today `StationDb.images` is a 40-entry memory cache.
- `P2PSession.requestImage`: add a `requestImages(files)` that sends them back to back (or as one payload) and
  completes each by its `file` tag; `StationDb.eventPicture` can then feed the visible rows in one go instead of the
  one-at-a-time `pictureGates`.

**Risk.** Low.

## 8. Cold start: cipher key and device list

**Measured.** The first session of a process reaches level-2 at 783–894 ms, later ones at 431–472 ms: the difference
(~335 ms) is the `get_ciphers` cloud call. `Stations.cipherCache` lives in memory only.

**Code.** Persist `cipherCache` the way `DirectBackend` persists DSK keys (`remoteKeys` store, Keystore-encrypted on
the phone). Persisting the device list the same way would let `resume()` start the P2P connect before the cloud
answers (G: the ~1.1 s list fetch is from PROTOCOL.md, not re-measured). The app never calls `warmUp()`; `resume()`
reconnects the control session only.

**Risk.** The ECC key is a secret; store it only encrypted. A stale key shows as a failed level-2 derivation: refetch.

## 9. Parallel clip downloads

**Measured.** Two different clips on two sessions at the same time: both complete, 23.7 and 25.9 Mbit/s, first frames
at 422 and 625 ms. A download on a fresh second session works (first frame 590 ms).

**Code.** `EventPlayback.open`: an optional prefetch of the next event on the spare/second session while the current
one plays (clips are 2–4 MB). `StationDb.queued` currently serialises clips with pictures and day reads on the one
control session.

**Risk.** Low on the wire. Not tested: pictures on one session during a download on another (G: fine, both mixes
that were tested worked).

## 10. LAN discovery

**Measured.** A lookup to the subnet broadcast `192.168.x.255:32108` was answered in 1.5 ms, and the 24-byte answer
carries the HomeBase's P2P id. The same lookup to `255.255.255.255` got no answer from this PC. `P2PSession.sendLookups`
uses `255.255.255.255` plus the address from the cloud record, and cloud addresses do go stale (the S4's is).

**Code.** `P2PSession.sendLookups`: also send to each up interface's broadcast address
(`NetworkInterface.interfaceAddresses[].broadcast`), and accept a lookup answer only if its id equals `didBuf`.

## 11. 24/7 playback

**Measured** (S4, footage 6–9 h old, `play_speed` 2, 21 + 14 starts):

- The HomeBase accepts the play command in 3–16 ms (1700 result code 0); the first frame follows later.
- Asking for a place **30 s ahead of the previous feed's start** (which had already been read past): **99–195 ms**.
- Any other place: 0.3–4 s usually, with 7.3 s and 10.6 s seen once each.
- Asking for the same place again is not faster (2.0–4.0 s four times for one place), so it isn't a disk cache.
- Roughly, the wait grows with the position inside a ~5-minute stretch: about 0.3–0.5 s at its start, ~1.2 s in the
  middle, 2–4 s near its end. **G:** the HomeBase scans the file from its beginning to the time asked for. The file
  boundaries did not line up with the 5-minute marks in this data, and the two long outliers don't fit.
- The fast feed delivered 30–85 s of footage per second of wall time at 2688×3040 (network-bound).
- Range queries on a warm session: 177–226 ms for 1 h, 312 ms for a day, 532 ms for 7 days.
- Storage info 317 ms, face roster 50 ms, latest picture 108 ms (29 ms once the summary is cached).

**Code.**
- `ContinuousPlayback.REASK_MS` is 8 s; two starts here took 7.3 and 10.6 s. Consider 12 s (as `NO_FOOTAGE_MS`),
  with the caveat that those two came during back-to-back test seeks.
- The wait can't be removed from the client. What hides it: scrub thumbnails cached on the phone, filled by one
  forward pass with the keyframe feed (`play_speed` 8); a continuous forward read is the case the HomeBase serves fast.

## 12. Network services on the HomeBase

**Measured** (TCP connect scan of 1–65535, 64 at a time, 10 minutes):

- Open: **53** (DNS), **10402**, **10600**. Every other port gives no answer at all (dropped, not refused).
- 10402 and 10600 accept a connection and close it after 0.4–0.5 s whatever is sent (nothing, an HTTP GET, an RTSP
  OPTIONS, a TLS hello). No banner. **G:** eufy's own binary services (perhaps the MultiBridge camera link). Left alone.
- No HTTP, ONVIF or RTSP (554 is closed while RTSP is off in eufy's settings).
- UDP 32108 is the P2P lookup port.

So there is no local API beside the P2P protocol.

## 13. Recordings still being written (notification taps)

**Measured** (2026-12-08, firmware 3.8.9.4; probes `watch`, `underway` in `Probe.kt` and `p2 recview` in `Probes2.kt`):

- `history_record_info` lists an event **only once it has finished**. In 20 minutes, none of 14 new events appeared
  early: a 39 s S4 clip appeared 3 s after its end, a 2-minute Shed clip 4 s after its end. The record id is given at
  the start, though (ids appear out of order), and the push carries it. The old "listed while recording" assumption
  (commit 9f73437) was wrong.
- The file exists from the first second: `<drive>/CameraNN/yyyyMM/<start>/<start>.zxvideo`, NN = the camera's channel.
  The path's second can be one before the row's `start_time`. `CMD_DOWNLOAD_VIDEO` answers −111 for a missing file
  in 10–20 ms and 0 for one that exists.
- Downloading a file still being written sends it from the start, keeps sending while it grows, and sends the finish
  frame about 2 s after the writes pause. A file asked for in its first second is still empty: accepted, nothing sent,
  no finish frame.
- The HomeBase sends its own event notice to a session that has a stream open: `1351/ch255 {cmd:2037, payload:{msg_type:18,
  event_type, device_sn, name, channel, cipher, create_time, trigger_time, file_path, …}}`, with the full file path.
  The Google push likely carries the same `file_path`; not yet seen on the phone.
- APP_CMD_RECORD_VIEW `1350/1025 {key, filepath, ClientOS, channel}`, the plugin's event open for an HB3 below 4.2.0.0,
  works like a live start (same key exchange and frames). It plays a finished 43 s clip in about 8 s, first frame in
  0.14 s, then sends `1026/ch255` (5 bytes) at the end. On a growing file it sends what's there and stops, like a download.
- No P2P notice marks a recording's start on an idle control session (8 minutes listened: only 1400 camera wake frames).

**Code.** `EventPlayback.openUnderWay` / `EufyBackend.recordingUnderWay`. It takes the push's `file_path`, or sweeps
the seconds `at+2 … at−45`, newest first. Then it downloads in rounds, passing on only frames newer than the last one
sent (the stamps are the same in every round). It stops after 8 s with nothing new.

**24/7 footage not saved yet** (2026-12-08, S4; probes `research p2 pb`, `crscan`, `crtable`):
- 6001 `play_type:0` at a time 25 s ago (inside the stretch not saved yet; the 6000 tail was 141–212 s behind now):
  accepted (1700 code 0), then **no frame in 12 s**, and a −110 at the stop. The 24/7 player can't reach that stretch.
- 24/7 files are **not** at the event layout: `CMD_DOWNLOAD_VIDEO` on `<drive>/CameraNN/yyyyMM/<s>/<s>.zxvideo` for every
  second of the last 15 minutes answered −111 for all 901 (9.6 s for the sweep), with 24/7 recording throughout.
- The plugin keeps 24/7 files in the station table `file_record_info` (`start_utc`, `end_utc` in ms; used by its delete).
  Reading it with inner 10000 (`{device_sn, sensor_id, start_utc, end_utc}` and `{device_sn}`) gave no complete answer
  in 20 s, twice. Not tried further.
- So the striped stretch can't be played yet. What the apps do instead: resting on an event inside it plays that event
  (its own file, listed seconds after it ends); elsewhere in it, live.

**Results.** North gate, 20 s clip, opened 4 s in: found in 0.77 s, first frame 1.5 s later, all 300 frames, the newest
at most 4.5 s behind real time. S4, 11 s clip: found in 0.81 s, first frame 1.8 s later, all 157 frames.

## 14. Ethernet link speed (100 Mb/s or gigabit)

**Question.** Some people report a HomeBase 3 linking at 100 Mb/s instead of 1000 Mb/s. Which speed is this one using?

**Public reports** (searched 2026-12-08). We found no eufy statement, support article or firmware note about it. The
few user reports on the eufy/Anker forums (an amber router-port light, "100 Mb on a 1 Gb port") are mostly about
older HomeBases, whose ports are 10/100 by design. Retailers list the HomeBase 3 with a gigabit port, so a 100 Mb/s
link on it points to the usual causes. Gigabit needs all four wire pairs and 100 Mb/s only two, so a cable or plug
with one bad pair quietly falls back to 100. Other causes: a 10/100 port on the router or switch, a port fixed at
100, or an old switch, adapter or powerline link in between. There is no known firmware bug or fix.

**What the HomeBase reports (read from code, not measured).** Nothing gives the link speed: not the cloud record,
not the cloud param list, not eufy's plugin, not the SDK. The cloud param `1265 wanMode` is `1` here; it is the
connection type (**G:** wired vs Wi-Fi), not a speed. `1268 GET_WAN_LINK_STATUS` is named `get_wifi_info` in the
plugin, and it also answers the 1269 RSSI test. **G:** it is about the HomeBase's Wi-Fi/repeater link. It was not
sent. There is no HTTP, SNMP or LLDP on the HomeBase (§12).

**Measured** (2026-12-08). The PC is wired, with its adapter linked at 2.5 Gbit/s, so the PC's link isn't the
limit. Test: the 24/7 fast feed from the S4, with `research c247` at `play_speed` 2 and 3, footage 4–7 h old,
5–6 s per run. The bytes counted are video frame payload, without P2P/UDP/IP headers:

| `play_speed` | payload | time, first → last frame | rate |
| --- | --- | --- | --- |
| 2 | 77.2 MiB | 5.0 s | 129 Mbit/s |
| 2 | 67.1 MiB | 5.0 s | 112 Mbit/s |
| 2 | 83.0 MiB | 5.0 s | 139 Mbit/s |
| 3 | 112.2 MiB | 6.0 s | 157 Mbit/s |

During the last run, the PC's own receive counter (`Get-NetAdapterStatistics`) read 165 Mbit/s averaged over 4 s,
and 178 Mbit/s for the best second.

A 100 Mb/s link carries at most about 95 Mbit/s of UDP payload, and no switch can buffer 5 s of the excess. Every
run went well past that. So the HomeBase's port, and every hop between it and the PC, was running at gigabit (the
only speed above 100 for its port). Confidence: high, for the time of the test. The "network-bound" fast feed in §11
is limited by the P2P flow, not by a 100 Mb/s link. The 24–100 Mbit/s clip transfers in §3 are short bursts and
don't test the link.

**Re-checking.** A link renegotiates whenever either end restarts or the cable is replugged, so a marginal cable can
come up at 100 another time. To check again, run
`./gradlew -q :core:run --args="research c247 <S4 sn> <begin>,<begin> 2 5000"` with begin times a few hours old.
Any rate clearly above about 95 Mbit/s means gigabit. Without the probe, check the router's or switch's port-status
page (it should say 1000 full duplex). The port LED also tells on many switches, but the colours depend on the
model. The eufy app doesn't show the speed. If the link shows 100, swap in a known-good Cat5e or better cable, try
another port, and take any 10/100 device out of the path. Then power-cycle the HomeBase so it negotiates again.

---

## Tested, no gain

| Idea | Result |
| --- | --- |
| Per-lens S4 stream via the app's start fields (`camera_type` 1/2, `chn_list:[{sensor}]`, `stitch_mode:1`) | Always 1280×1440 stacked. (The app's real `chn_list` contents aren't in the plugin, so these were guesses.) |
| Live start sealed at level 1, sent before GATEWAYINFO returns | Works, but no faster (715–739 ms vs 664–685 ms), and 1 of 8 produced no video. Don't. |
| Event clip as a stream, 6001 `play_type:1` (what the app does on firmware ≥ 4.2) | Refused, code −110, on firmware 3.8.9.4. |
| Larger `count`, multi-day `start_date…end_date` | No time gain; multi-day answers only the first day. |
| Caching the level-2 key | Different every session. |

## Worth testing with the user (not sent: effect or payload not clearly read-only)

- **1025 `APP_CMD_RECORD_VIEW`** `{key, filepath, ClientOS, channel, mValue5}` and **1026 `APP_CMD_RECORD_PLAY_CTRL`**
  `{type, frame}`: the app's event-stream view and its pause/seek on this firmware. The `type` values are unknown; it
  might also be the missing resume for 24/7.
- **6001 `cmd:4`** with `relation_list` ("cross event" playback) and `cmd:5` (seek on other hubs).
- **6249 `APP_CMD_GET_HD_SNAPSHOT`**: a fresh picture from a camera; could give Direct mode its `snapshot()`. It
  probably wakes the camera and stores a file.
- **1020 streaming quality, 9207 `SET_STREAM_CONFIG`** (`sensor_id, stream_id, width, height, fps, brate`), **6243 /
  6205** (lens view mode): these are settings. 9207 looks like the way to shape the S4's sub-stream.
- A HomeBase firmware update to ≥ 4.2 changes how the app opens live and event streams (plugin `v7` path), so
  re-measure after one.

## Left in place

- `android/core/src/main/kotlin/dev/eufyfix/core/tools/Research.kt` and the `"research"` line in `Probe.kt`
  (committed since). Run with `./gradlew :core:run -PprobeJava=<jdk25 java.exe> --args="research <what> …"`; subcommands:
  `rawlookup`, `rawfast`, `handshake`, `sessions`, `live-cold`, `live-warm`, `live-var`, `live-multi`, `live-shared`,
  `live-l1`, `images`, `evlist`, `evraw`, `clip`, `evstream`, `c247`, `ranges`, `pick`.
- Known flaw in it: `evlist`'s chunk counters always print 0 (the byte totals in its `par=` mode are right).
- Scratchpad: only the scan and banner scripts and the run wrapper remain; the raw device dump and scan output were deleted.

---

## Implemented in `android/core` (2026-12-06, later the same day)

Items 1–4, 6 (timeout + retry), 8 (cipher key) and 11 (subnet broadcast lookup) above are now in the core, each
with its fallback, and the Windows core (a port) has the same. Measured after the change:
level-2 key at 147–199 ms after creating a session (was 431–482 ms), S4 cold live first keyframe at 399–469 ms
(was 664–685 ms), a day list in 6–19 KiB and 100–390 ms, a 20 s clip's `onEnd` at 0.79–0.96 s (was 2.6–3.1 s),
the next clip's first frame 0.5 s after backing out of one. Not done: live on the control session (item 5),
picture batching (7), clip prefetch (9).

Since then (to 2026-12-09): one session per camera (10) is how the live grids of up to 8 cameras work; event pictures
are kept on disk (part of 7); the 24/7 no-answer limit is 8 s, and a seek pauses and plays elsewhere on the same
connection, which cancels the search under way (12; CLAUDE.md, 24/7). The cipher keys and each HomeBase's DSK key are
kept between runs (8), encrypted.

Also added, **never sent in any test**: after a setting write the station confirms, the param is uploaded to eufy's
cloud (`POST security-app…/v3/app/upload_devs_params {device_sn, station_sn, params:[{param_type, param_value}]}`,
the request eufy's plugin scripts spell out for their cloud-only settings). `probe research upload-preview <sn>`
prints the request without sending it.
