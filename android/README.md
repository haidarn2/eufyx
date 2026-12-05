# eufy-fix for Android

A native Android app for the same cameras as the web app: home screen with each camera's latest event
picture and today's activity, Live (with lens crop, pinch zoom, PTZ, night vision), and Playback (24/7
timeline with scrubbing and speeds, event clips). Kotlin + Jetpack Compose; video is decoded by the phone's
hardware decoder straight onto a `SurfaceView`.

## Modules

| Module | What it is |
| --- | --- |
| `api` | The backend contract (`dev.eufyfix.core.api`): devices, live/playback streams as a `MediaSink`, events, pictures, PTZ, settings, sign-in. Pure Kotlin. |
| `core` | The **native backend**: eufy cloud + P2P straight to the HomeBase, ported from `@mega-yfue/eufy-sdk` (Apache-2.0, see `core/NOTICE`). Pure Kotlin/JVM, so it runs and is tested on a desktop against the real HomeBase (`./gradlew :core:run --args="…"`). See `core/PROTOCOL.md`. |
| `app` | The Android app. Talks only to `api`; picks a backend: native, or the eufy-fix Node server (`ServerBackend`). |

## Build and run

Tooling used (installed on the dev PC): JDK 21 (Temurin), Android SDK in
`%LOCALAPPDATA%\Android\Sdk` (platform 37.2, build-tools 37.0.0, emulator + `android-36` x86_64 image),
Gradle 9.9.3 via the wrapper, AGP 9.5.3, Kotlin 2.5.0.

```bash
cd android
export JAVA_HOME="/c/Program Files/Eclipse Adoptium/jdk-21.0.13.10002-hotspot"
./gradlew :app:assembleDebug        # app/build/outputs/apk/debug/app-debug.apk
./gradlew :app:assembleRelease      # minified (R8), ~2.7 MB, signed with the debug key for testing
adb install -r app/build/outputs/apk/release/app-release.apk
```

`local.properties` (not committed) holds `sdk.dir=C\:/Users/<you>/AppData/Local/Android/Sdk`.
Emulator: `emulator -avd eufyfix` (Pixel 7, Android 16, hardware-accelerated via WHPX).

## Connection modes (Settings)

- **Direct**: the phone signs in to eufy and talks to the HomeBase over the LAN itself. No PC needed.
  The session is stored encrypted with an Android Keystore key (`KeystoreSessionStore`).
  For testing, a session can be copied in from the PC:
  `adb push .eufy-session.json /data/local/tmp/s.json && adb shell run-as dev.eufyfix.app sh -c 'mkdir -p files && cp /data/local/tmp/s.json files/session.import.json' && adb shell rm /data/local/tmp/s.json`
  (it is encrypted and the plain copy deleted on first launch).
- **eufy-fix server**: uses the Node server's REST API and frames-mode WebSockets. The server listens on
  127.0.0.1, so this works from the emulator (`http://10.0.2.2:8080`); a phone would need the server
  reachable on the LAN (it has no auth, so don't expose it beyond your network).

## Performance notes

- **Video**: `MediaCodec` in async mode, decoding to a `SurfaceView` surface (zero-copy, composited as an
  overlay). Low-latency and realtime-priority flags; a hardware decoder that supports the frame size is
  preferred (the S4's 4K mode is 2688×3040, taller than some decoders allow, in which case it falls back to
  a decoder that does). Parameter sets go in as csd. 4K keyframes are ~450 KB, so input buffers are sized
  to at least 2 MB.
- **Jitter buffer** (`Pacer`): the same scheme as the web player. Each frame is presented at
  `arrival-mapping + p95(lateness) + 30 ms` via `releaseOutputBuffer(index, timeNs)`, so SurfaceFlinger shows
  it on the right vsync and the decoder never waits. It ignores startup bursts and corrects drift. Measured on the
  emulator through the server: S4 live first frame 0.9 s, buffer ~200 ms.
- **Lens crop, zoom, pan** are `SurfaceView` view transforms (scale/translation): the compositor does
  them, nothing is re-rendered.
- **Audio**: AAC through `MediaCodec`, G.711 decoded in Kotlin, out through a low-latency `AudioTrack`
  that keeps only the video's jitter delay queued.
- **UI**: state reaches Compose at most ~4×/s (no per-frame recomposition); card pictures are decoded off
  the main thread at card size, RGB_565, and a dual-lens picture's top half only (`BitmapRegionDecoder`).
- Streams stop when the app goes to the background and resume when it comes back.

## Testing on the emulator

- `../scratch` style helpers aren't committed; UI automation used `adb shell uiautomator dump` + `input tap`.
- Verified through the server backend: home (pictures, Offline vs Off, Wi-Fi, battery, wired), S4 live
  (both / wide / PTZ crop), playback autoplay from midnight, seeking from event chips, event clips
  (T8160, 3840×2160 HEVC), fullscreen landscape with overlay controls, release build.
