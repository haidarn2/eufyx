# Diagnostic scripts

Run with the project's Node 24 while the server is running (`npm start`), e.g.
`node_modules/.bin/node.cmd tools/hiccup.cjs . S4 60`. Scripts that act on the S4 read its serial from
`S4_SN` (set it in your shell; it's printed by `GET /api/devices`).

| Script | What it measures |
| --- | --- |
| `hiccup.cjs . <names> <secs>` | low-latency stream stats per camera: fps, Mbps, gaps > 250 ms, lateness p50/p95, resolution changes |
| `gapcause.cjs` | S4 only: whether stream gaps line up with keyframes (Wi-Fi throughput) or camera-side stalls |
| `pingloop.cjs <ip> <n> <label>` | ping every 200 ms: median / p90 / p99 / loss |
| `movelat.cjs <zoom> <n>` | PTZ click latency: HTTP round trip and time until motion appears in the stream |
| `aimcal.cjs` | bullseye accuracy: aims at an 8-point grid and finds each target in the PTZ image (NCC). Use it to re-measure `correctAim` in server.mjs after remounting the S4 |
| `pb247.cjs` | 24/7 playback: yesterday's footage ranges, then streams from 12:00 (or `PB_T`) for `PB_SECS` s; reports first-frame time, fps, recorded span vs. elapsed and the largest frame step (seams) |
| `pb247-controls.cjs` | 24/7 controls: start, seeks (buffered / history / restart), 4× 8× 16×, audio feed, pause, scrub hold: first-frame times and measured rates |
| `rtsp-check.cjs` | whether the HomeBase serves the camera's RTSP stream (never prints the URL) |

`aimcal.cjs` and `movelat.cjs` move the PTZ; `aimcal.cjs` returns it home at the end.
