# eufyx

**eufyx** (a play on "eufy-fix") is a set of replacement apps for a eufy camera system: a HomeBase 3 with an
eufyCam S4 (dual-lens PTZ), battery cameras and smart locks. The goal is a live view that starts fast and stays up,
plus everything else the eufy app is used for day to day: recordings, 24/7 playback, PTZ, events and notifications.

All three apps talk to the HomeBase directly over eufy's P2P protocol (no RTSP, no NAS). eufy's cloud is used for
sign-in, the device list, keys and push notifications, and to find the HomeBase when away from home.

## The apps

| App | What it is | Highlights |
| --- | --- | --- |
| **Web** (`server.mjs`, `lib/`, `public/`) | A Node server on [`@mega-yfue/eufy-sdk`](https://github.com/mega-yfue/eufy-sdk) and a browser UI. | Low-latency live view (WebCodecs), 24/7 and event playback on one timeline, S4 PTZ with "go anywhere" aiming, events feed, camera and HomeBase pages, browser notifications. |
| **Android** (`android/`) | A native app (Kotlin, Jetpack Compose) with its own protocol core. No server needed; works at home and away. | Hardware decoding, 24/7 and event playback, S4 PTZ, live grid of up to 8 cameras, locks, People, push notifications, snapshots, live recording and clip downloads, picture-in-picture, camera settings. |
| **Windows** (`windows/`) | A native app (Rust, egui + winit, Direct3D 11). One `eufyx.exe`, no runtime. Works at home and away. | GPU decoding straight into the UI's textures, 24/7 and event playback, S4 PTZ, live grid of up to 8 cameras, locks, People, snapshots, live recording and clip downloads, camera settings, Windows toast notifications, tray and start with Windows. |

Common to all three: a home screen of camera cards with each camera's latest event picture; one player where
today's right end of the timeline is live and everything left of it is the recordings; the S4's lenses (wide, PTZ,
both, picture-in-picture) chosen at the stream; PTZ presets, zoom, tracking, linkage and calibration; an events
feed across days with a download button per clip; activity zones drawn on the camera's picture; and a check for new
releases.

## Downloads

From [GitHub Releases](https://github.com/haidarn2/eufyx/releases), release
[`v0.5.0`](https://github.com/haidarn2/eufyx/releases/tag/v0.5.0):

| File | For |
| --- | --- |
| `eufyx-0.5.0-android.apk` | Android 10 or newer |
| `eufyx-0.5.0-windows-x64.zip` | Windows 10 / 11, 64-bit |
| `eufyx-0.5.0-windows-x64.exe` | The same Windows exe on its own (what the Windows app's updater downloads) |
| `eufyx-0.5.0-macos.zip` | macOS 11 or newer, Apple silicon and Intel (`eufyX.app`) |
| `eufyx-0.5.0-web.zip` | The web app (needs Node; see below) |
| `SHA256SUMS.txt` | Each file's SHA-256 (the apps' updaters check against it) |

0.5.0 adds activity zones in all three apps (draw where each camera looks for motion, per lens and, on the S4's
PTZ lens, per preset) and a new logo. Event favourites stay hidden: the HomeBase doesn't take eufy's favourite command
yet (it answers, changes nothing and stalls its event list).

**Updates.** Each app shows its version at the top, beside the name. The Android and Windows apps look for a new
release on GitHub when they start and twice a day (the Mac app too); when there is one, an **Update to …** button appears there (and in
Settings → About) and installs it after checking its SHA-256 (Android asks before installing). The web app's button
leads to Settings, which says how: replace its files with the new web zip. The Android and Windows apps can turn
the check off.

## Install and run

**Android.** Open the APK on the phone and allow installs from that source when asked. Sign in with your eufy
account. Notifications need Google Play services. To build it yourself, see [android/README.md](android/README.md).

**Windows.** Unzip anywhere and run `eufyx.exe`, then sign in. If SmartScreen warns about an unrecognised app,
choose More info → Run anyway. Closing the window keeps it running in the tray (for notifications); quit from the
tray icon. To build it yourself (`cargo build --release -p eufyx` in `windows/`), see
[windows/README.md](windows/README.md).

**macOS.** Unzip and move `eufyX.app` to Applications. It isn't signed by an Apple Developer ID, so the first time
right-click it → Open (or System Settings → Privacy & Security → Open Anyway). It is the Windows app built for the
Mac (same features), in the menu bar instead of the tray; see [windows/README.md](windows/README.md#macos).

**Web.** From the zip or a clone of this repo:

```powershell
npm install      # also pulls a project-local Node 24 (the SDK needs >= 24.5; system Node is untouched)
npm start        # http://127.0.0.1:8080
```

Event clips need **ffmpeg** on `PATH`. Sign in on the page; eufy may ask for a captcha or an emailed code the first
time, then the session is cached in `.eufy-session.json`. Copy `.env.example` to `.env` to log in automatically.
The server listens on `127.0.0.1` only and has no login of its own: don't expose it without adding auth. Details in
[docs/web.md](docs/web.md).

Each app signs in to eufy on its own and keeps its own session. eufy keeps one push registration per sign-in, so
each app's notifications follow its own sign-in.

## Screenshots

| Windows: home | Windows: player | Windows: live grid |
| --- | --- | --- |
| ![Windows home](docs/screenshots/windows-home.png) | ![Windows player](docs/screenshots/windows-player.png) | ![Windows grid](docs/screenshots/windows-grid.png) |

| Android: home | Android: player |
| --- | --- |
| ![Android home](docs/screenshots/android-home.png) | ![Android player](docs/screenshots/android-player.png) |

| Web: home | Web: player |
| --- | --- |
| ![Web home](docs/screenshots/web-home.png) | ![Web player](docs/screenshots/web-player.png) |

## Documentation

| Document | What's in it |
| --- | --- |
| [docs/web.md](docs/web.md) | The web app: running it, how live view, PTZ and playback work on the wire, measurements, the HTTP/WebSocket API. |
| [android/README.md](android/README.md) | The Android app: modules, build, release signing, connecting, notifications, status. |
| [android/core/PROTOCOL.md](android/core/PROTOCOL.md) | The eufy cloud and P2P protocol as implemented in the native cores (Android, and its Windows port): LAN and remote connections, live, 24/7, events, PTZ, settings, locks, faces, push, with what was verified on the hardware. |
| [windows/README.md](windows/README.md) | The Windows app: features, build, where it keeps things, test hooks, tray behaviour. |
| [research/](research/) | Measurements and findings: the eufy app's features (and which of them each app has), the HomeBase's capabilities, activity zones, probe results. |
| [tools/README.md](tools/README.md) | Diagnostic scripts for the web server (stream stats, PTZ latency, aim accuracy, 24/7 playback). |
| [CLAUDE.md](CLAUDE.md) | For working on the repo: layout, build and test commands, hardware rules, protocol facts and gotchas. |

## Repository layout

```
server.mjs, lib/, public/   web app (Node server + browser UI)
android/                    Android app (modules api, core, app)
windows/                    Windows app (crates core, media, app)
research/                   measurements and protocol findings
tools/                      diagnostic scripts for the web server
reference/eufy-plugins/     eufy's device plugin scripts (kept locally, not committed)
docs/                       web app notes and screenshots
```

## How the apps reach the cameras

```
app ──P2P (UDP)──► HomeBase 3 ──► cameras (S4 on Wi-Fi; battery cameras on the HomeBase's radio)
 └──HTTPS──► eufy cloud (sign-in, device list, keys) · Google push (event notifications)
```

- **Live**: a P2P session per stream; frames are paced through an adaptive jitter buffer (95th-percentile
  lateness), the same scheme in all three apps. On the LAN the S4 runs about 150–300 ms behind the HomeBase.
- **Recordings**: the HomeBase's own event database (`history_record_info`, inner cmd 10011) lists a day's events;
  clips are downloaded over P2P by their path on the HomeBase's drive.
- **24/7**: ranges with 1700/6000, playback with 1700/6001 (pause `cmd:1`, resume `cmd:2`), media on channel 101.
- **PTZ**: moves, presets (`preview`, never `goto`: on the S4 it overwrites the slot), zoom, and "go anywhere"
  aiming on the wide lens (1350/6475) with a measured correction.
- **Away from home** (Android, Windows): eufy's lookup servers and NAT hole punching, with a eufy relay as fallback.

The wire details are in [docs/web.md](docs/web.md), [android/core/PROTOCOL.md](android/core/PROTOCOL.md) and
[research/](research/).

## Credits

The protocol work started from [`@mega-yfue/eufy-sdk`](https://github.com/mega-yfue/eufy-sdk) (Apache-2.0). The
Android and Windows cores are ports of it (see `android/core/NOTICE`). eufy's own plugin scripts, used as a
reference for command ids, are eufy's code and are not included in this repository.
