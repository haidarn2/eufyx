# eufyx for Android

A native Android app for eufy cameras on a HomeBase 3. It signs in to eufy and talks to the HomeBase itself: over
the LAN at home, and through eufy's lookup servers (or a eufy relay) from anywhere else. No PC or server is needed.
Kotlin + Jetpack Compose; video is decoded by the phone's hardware decoder straight onto a `SurfaceView`.

| Home | Player |
| --- | --- |
| ![Home](../docs/screenshots/android-home.png) | ![Player](../docs/screenshots/android-player.png) |

The app is called **eufyx** on the phone, but its application id, Kotlin packages and module names are
still `dev.eufyfix.*`: changing the application id would install it as a separate app (losing the sign-in,
notification registration and settings), so it is left as is for now.

## Features

- **Home**: a card per camera with its latest event picture, state, signal, battery, a power switch, a snooze bell
  and Live · Playback · Events; eufy's own product pictures and names; locks, HomeBases and other devices below.
  Cards can be reordered.
- **Player**: live and the recordings in one view. A timeline with the playhead fixed in the middle; today's right
  end is live. 24/7 playback with pause/resume, scrubbing and speeds 1–16×; event clips for cameras without 24/7.
  Pinch zoom, Local / Remote / Relay badge, picture-in-picture, full screen (the header's button: only the picture;
  a tap shows the way out, Back leaves). The timeline is taller where that covers none of the picture.
- **S4 PTZ**: pad, zoom rail, presets (tap to go, hold to save), the aim crosshair on the wide lens, and "Pan and
  tilt settings" in the player's ⋮ menu while live (turn speed, auto-tracking, bullet → PTZ linkage, calibrate,
  cruise, 360° look, default angle, saved views with pictures).
  The lens (wide, PTZ, both, picture-in-picture) is chosen at the stream.
- **Live grid**: up to 8 cameras at once, placed by a best-fit layout (`ui/GridLayout.kt`): each tile keeps its
  picture shape, PTZ cameras get their own block, and the arrangement showing the most picture wins. The tiles start
  together; the core gives their handshakes to the HomeBase one at a time (see `core/PROTOCOL.md`, same-port collision).
  The S4 is always two tiles, Fixed and PTZ, from its one stream. Press and hold a tile to pick it up (a live copy
  follows the finger; a big one shrinks to about a small tile's size); held over another tile, the grid shows the
  layout the swap would give, the tiles sliding there and an empty slot where the card would land; let go and the card
  settles into it. Save keeps the layout, Reset goes back to the default.
- **Events**: every camera's events as one feed across days, with camera, detection and person filters;
  delete events. Download one event's clip (the button on its row) or a selection (Download), into Movies/eufyX, one
  at a time and carrying on while you move around the app; a downloaded row's button turns into a green check until
  you leave the Events tab. Favourites are hidden until the HomeBase takes them (`EventActions.FAVOURITES`, see
  Status).
- **Keep it**: save a snapshot (Pictures/eufyX), record live, save and share an event clip (Movies/eufyX, MP4, no
  re-encoding).
- **Camera page**: state, connection, hardware, firmware (with a "Firmware update" row when one is pending), rename,
  and settings (Detection, Recording, Video, Indicators, Notifications, snooze; the S4's Wi-Fi signal test).
- **Activity zones** (`ui/ZonesScreen.kt`, from the Detection section): the zones drawn over the latest event
  picture (the S4's wide lens) or a preset's picture (each S4 preset position has its own zones); add, move, reshape
  and delete them, kept as a draft per lens or position until Save.
- **HomeBase page** (read-only): cloud record and params, storage, the live link, its devices, firmware update.
- **Locks** (T8506): card and page with Lock, Unlock (press and hold, then confirm) and auto-lock.
- **People**: the HomeBase's face roster (read-only); tap a person to see their events.
- **Notifications**: eufy's event pushes, per-kind and per-camera filters, text only (the default) or with the
  event's picture (Settings · Notification style). A tap opens the event in the player, even while the HomeBase is
  still recording it.
- **Settings**: start with sound, notifications (on/off, style, which kinds, which cameras), sign out, and About
  (the version and the update check).

## Modules

| Module | What it is |
| --- | --- |
| `api` | The backend contract (`dev.eufyfix.core.api`): devices, live/playback streams as a `MediaSink`, events, pictures, PTZ, settings, sign-in. Pure Kotlin. |
| `core` | The **native backend**: eufy cloud + P2P straight to the HomeBase, ported from `@mega-yfue/eufy-sdk` (Apache-2.0, see `core/NOTICE`). Pure Kotlin/JVM, so it runs and is tested on a desktop against the real HomeBase (`./gradlew :core:run --args="…"`). See `core/PROTOCOL.md`. |
| `app` | The Android app. Talks only to `api`. |

## Install

Download `eufyx-0.5.0-android.apk` from the
[v0.5.0 release](https://github.com/haidarn2/eufyx/releases/tag/v0.5.0) and open it on the phone (allow installs
from that source when Android asks). Android 10 (API 29) or newer. Notifications need Google Play services.

After that the app updates itself: when it starts (at most twice a day) it looks for a new release on GitHub, and an
**Update to …** button appears beside the version at the top of the home screen (and in Settings → About). It downloads the release's APK, checks it against the release's `SHA256SUMS.txt` and
hands it to Android's installer, which asks before installing (the first time, Android also asks to allow installs
from eufyX). A debug build can't take a release APK (another signing key): there the button opens the releases page.

## Build and run

Tooling used (installed on the dev PC): JDK 21 (Temurin), Android SDK in
`%LOCALAPPDATA%\Android\Sdk` (platform 37.2, build-tools 37.0.0, emulator + `android-36` x86_64 image),
Gradle 9.9.3 via the wrapper, AGP 9.5.3, Kotlin 2.5.0.

```bash
cd android
export JAVA_HOME="/c/Program Files/Eclipse Adoptium/jdk-21.0.13.10002-hotspot"
./gradlew :app:assembleDebug        # app/build/outputs/apk/debug/app-debug.apk
./gradlew :app:assembleRelease      # app/build/outputs/apk/release/app-release.apk (R8-minified)
./gradlew test                      # unit tests (core and app)
adb install -r app/build/outputs/apk/release/app-release.apk
```

`local.properties` (not committed) holds `sdk.dir=C\:/Users/<you>/AppData/Local/Android/Sdk`.
Emulator: `emulator -avd eufyfix` (Pixel 7, Android 16, hardware-accelerated via WHPX).

### Release build

Release APKs are signed with a private key whose settings live in `android/keystore.properties`. The file is
gitignored (so are `*.jks` and `*.keystore`), and never committed:

```properties
storeFile=<path to the keystore, relative to android/app/ or absolute>
storePassword=…
keyAlias=…
keyPassword=…
```

Without that file, `assembleRelease` falls back to the debug key, which is fine for testing.

An APK signed with one key can't be installed over the app signed with the other. To switch between a
debug-signed and a release-signed build, uninstall the app first (`adb uninstall dev.eufyfix.app`). That clears
its data, including the sign-in, so you sign in again afterwards.

## Signing in and connecting

- The phone signs in to eufy itself (email, password, country; then a captcha or an emailed code if eufy asks).
  The session is stored encrypted with an Android Keystore key (`KeystoreSessionStore`); the password is not kept.
- At home, the app reaches the HomeBase on the LAN. Elsewhere, eufy's lookup servers give the HomeBase's public
  address and both sides punch through their NATs; if that hasn't connected 2.5 s after the servers accepted the
  request, a eufy relay is tried too. Each HomeBase's remote-access key is kept (encrypted) so a cold start away
  from home doesn't wait on the cloud. The player's badge shows Local, Remote or Relay.
- Android 17+ asks for the Nearby devices permission (local network access) to talk to the HomeBase on the LAN.
- For testing, a session can be copied in from the PC:
  `adb push .eufy-session.json /data/local/tmp/s.json && adb shell run-as dev.eufyfix.app sh -c 'mkdir -p files && cp /data/local/tmp/s.json files/session.import.json' && adb shell rm /data/local/tmp/s.json`
  (it is encrypted and the plain copy deleted on first launch).

## Notifications

Event notifications are delivered by the phone's own Google Play services, as for the eufy app. The app makes a
Firebase installation in eufy's project (`core/.../push/EufyFirebase.kt`), registers for eufy's sender id with the
phone's Google service, and gives eufy that token. Each push reaches `GmsReceiver` (`app/.../push/Alerts.kt`), which
reads it (`PushReceiver`), fetches the picture and posts the notification. Nothing of the app's runs in the
background, and no notification is pinned. A phone without Play services can't get alerts (Settings says so).

eufy keeps one push registration per sign-in, so the app registers under its own sign-in. Tapping a notification
opens the event in the player. The HomeBase lists an event only once it has finished, so a recording still being
written is found by its file and followed until it ends (`EventPlayback.openUnderWay`, see
`research/homebase-capabilities.md` §13).

## Performance notes

- **Video**: `MediaCodec` in async mode, decoding to a `SurfaceView` surface (zero-copy, composited as an
  overlay). Low-latency and realtime-priority flags; a hardware decoder that supports the frame size is
  preferred (the S4's 4K mode is 2688×3040, taller than some decoders allow, in which case it falls back to
  a decoder that does). Parameter sets go in as csd. 4K keyframes are ~450 KB, so input buffers are sized
  to at least 2 MB.
- **Jitter buffer** (`Pacer`): the same scheme as the web player. Each frame is presented at
  `arrival-mapping + p95(lateness) + 30 ms` via `releaseOutputBuffer(index, timeNs)`, so SurfaceFlinger shows
  it on the right vsync and the decoder never waits. It ignores startup bursts and corrects drift. The delay rises
  fast and decays 3% a frame, so it is back under 200 ms about 10 s after a 1 s Wi-Fi stall. S4 live first frame
  measured at 0.9 s, buffer ~200 ms.
- **Switching streams** (live ↔ recording, `StreamPlayer.handover`): the old picture stays up until the new stream's
  first keyframe; then the old stream's queued pictures are dropped (a recording arrives ahead of real time, so
  seconds of it can be queued). Until the recording's picture is up, the timeline shows where the seek is going.
- **Lens crop, zoom, pan** are `SurfaceView` view transforms (scale/translation): the compositor does
  them, nothing is re-rendered.
- **Audio**: AAC through `MediaCodec`, G.711 decoded in Kotlin, out through a low-latency `AudioTrack`
  that keeps only the video's jitter delay queued.
- **UI**: state reaches Compose at most ~4×/s (no per-frame recomposition); card and event pictures are decoded
  off the main thread at the size shown, and of a dual-lens picture only one lens (`BitmapRegionDecoder`): the
  wide lens (top half) for a card, the PTZ lens (bottom half) for an event.
- Streams stop 3 s after the app goes to the background and resume when it comes back.

## Status (2026-12-09, version 0.4.0)

- **Native core, checked from the PC against the real HomeBase** (`./gradlew :core:run --args=…`, see
  `core/PROTOCOL.md`, where **HW** marks what was verified on the hardware):
  - device list, identical to the Node server;
  - P2P session in ~0.3–0.8 s on the LAN; from anywhere through eufy's lookup servers, and on mobile data through a
    eufy relay (~3.5 s, live and 24/7 both work);
  - S4 live: first frame ~1 s cold (0.25–0.45 s with the warm spare session), ~15 fps H.265 + AAC;
  - T8160 live, 4K;
  - events and the latest picture, identical to the Node server;
  - 24/7 ranges and paced playback (seek, hold, pause/resume, 1–16×, 2688×3040 4K keyframes);
  - event recordings, and recordings still being written;
  - camera settings and the S4's signal test (reads).
- **Unit tests:** 93 (core 84, app 9: the grid layout and order, the update check).
- **Done since the last status (0.4.0):** moving tiles in the grid reworked: the card held stays live (with its live
  dot), a big tile's card shrinks, the grid shows where every tile will go before you let go, and the card settles
  into its place without a flash; an S4 is always two tiles (the lock/unlock toggle is gone); event pictures show
  the S4's PTZ lens; the version sits at the top of the home screen with an Update button while a newer release is
  out (no toast), and "Couldn't update · Retry" there if it fails; tapping a face in the events list no longer
  crashes; the release build leaves out debug logging. In 0.3.0: sessions to the HomeBase take turns at the LAN lookup (several cameras
  start sooner; the grid's 350 ms stagger is gone); an S4 first picture that already shows both lenses is shown at
  once; 24/7 opened held asks for one play; the jitter buffer shrinks back 3× faster after a stall; going live from a
  recording no longer flickers; the playhead no longer flicks to live while a seek from live lands; the 1.5 s play
  rule holds after a seek lands; a stuck 24/7 seek's reopen no longer fires after you've moved on; recordings under
  way don't count the station queue against their first-frame limit. In 0.2.0: updates from GitHub releases (Settings → About); event clip downloads with a
  check on the row once saved; preset pictures decode (the HomeBase sends them in URL-safe base64); "Pan and tilt
  settings" moved from a small button on the pad into the player's menu; a seek back from live no longer glides to
  live and back while it starts; 24/7 seeks cancel the search under way; property tables for ~60 more eufy models;
  event favourites hidden (0.2.0). Before that: grid up to 8 cameras, notifications through the phone's Play
  services, notification taps open recordings still under way, firmware update rows, eufy's product pictures and
  names, locks, People, event delete, S4 lens chosen at the stream, 24/7 pause/resume.
- **Event favourites don't work.** eufy's favourite command (CMD_DATABASE inner 10002 on `has_lock`) gets an
  all-zero answer from the HomeBase and changes nothing; each try stalled its event list for about a minute, and
  during the tries the S4's 24/7 recording stopped for 20 minutes. So the star, the Favourites filter and the menu
  row are hidden (`EventActions.FAVOURITES = false`); the code stays for when it's solved.
- **Still marked untested in `core/PROTOCOL.md`:** night vision and settings writes (including snooze, activity
  zones and the cloud upload), event delete, the cruise and default-angle commands (from eufy's plugins), and the password sign-in.
- **App in Direct mode on the emulator:** the cloud part works. P2P was blocked at one time because the HomeBase
  answers from a different port than the one we sent to, and Windows Firewall had no inbound rule for the emulator
  (qemu); on 2026-12-10 it connected (pictures, the HomeBase's table). If it doesn't, allow the emulator's
  `qemu-system-x86_64.exe` through the firewall. A phone on the same Wi-Fi isn't affected.
- **Other models (supported, untested):** the property tables cover ~60 more eufy models, generated from the SDK
  (see `core/PROTOCOL.md`, Properties): HomeBase / HomeBase E / HomeBase 2 / HomeBase Mini / HomeBase Professional S1;
  eufyCam, E, 2, 2C, 2 Pro, 2C Pro, E40, 3C, S3 Pro, C31, E52; SoloCam E20, E40, L20, L40, S40, C20, E30, E42,
  E50, C210, S340, 4G Starlight; Indoor Cam 2K / 1080p / Mini, Pan & Tilt 2K / 1080p / 4K, S350, C210, C220;
  Outdoor Cam / Pro; Floodlight Cam 1080p, E, 2 Pro, 2K, E340, E30; Wall Light Cam S100, S4, S120; Garage-Control
  Cam; video doorbells (wired 2K / 1080p / 2C / Dual, battery 2K / Dual S330 / E340 / 1080p / 2E / C30 / C31). A
  model in none of them still shows as a camera with live view and events (pan/tilt if it reports presets). Pan/tilt
  models (S350, Indoor Cam Pan & Tilt, Floodlight Cam 2 Pro, E340, SoloCam S340 / E30, C210, C220) get the pad,
  zoom, turn speed and presets; go-anywhere aiming, tracking, linkage, calibration, cruise, the default angle and the
  lens picker stay the S4's. None of this has met the hardware.
- **Standalone cameras** (no HomeBase: the camera is its own station): listed as cameras, reached over their own
  P2P id, live view with the SDK's own-session start over the camera's one session (level-2 only). Untested;
  events, 24/7 and settings on them use the HomeBase paths and may not answer. Talkback is not ported.

## Testing on the emulator

- Helper scripts aren't committed; UI automation used `adb shell uiautomator dump` + `input tap`.
- Signing in: copy the PC's session in (see "Signing in and connecting"; debug builds only). Since 2026-12-10 the
  import file is taken only by the session's own store; before, the push store's clear at start deleted it.
- Verified earlier (through the since-removed eufyx server backend): home (pictures, Offline vs Off, Wi-Fi,
  battery, wired), S4 live (both / wide / PTZ crop), playback autoplay from midnight, seeking from event chips,
  event clips (T8160, 3840×2160 HEVC), fullscreen landscape with overlay controls, release build.
