# eufy device plugin scripts (reference only)

The scripts the eufy app loads for each device model, downloaded 2026-12-05 from eufy's CDN
(`aiot-public-cdn-pr.eufy.com`, the `things.bundle.path` each device reports; the `bundle.zipPath` zips
are just compressed copies of the same files). They map the app's actions to P2P wire commands and are
the ground truth used for the S4's PTZ go-anywhere, tracking, calibration and HomeBase playback here.

| File | Device |
| --- | --- |
| `T8030Handle.mix.js` | HomeBase 3 |
| `T8172Handle.mix.js` | eufyCam S4 (bullet + PTZ) |
| `T8160Handle.mix.js` | battery cameras |
| `T8600Handle.mix.js` | Garage camera |
| `T8506Handle.mix.js` | smart locks |

- Read only. Never run them.
- They are eufy's proprietary code: keep them local, don't publish them.
- Search tip: command ids are written in JS shorthand, e.g. `APP_CMD_PLAYBACK_SYNC_DATA:6e3` is 6000.
  A plain `[0-9]+` match stops at the `e`.
