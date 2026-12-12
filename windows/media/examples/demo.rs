//! eufy-media demo: a raw Win32 window with a flip-model, waitable swap chain, showing synthetic camera streams
//! through StreamPlayer exactly as the app will: a fake "network" thread delivers access units and sound at real
//! time with jitter, Wi-Fi-like stalls and sound lagging the picture; the player paces, decodes on the GPU and the
//! window draws the newest frame with VideoRenderer when told a new one is due.
//!
//! The scripted run covers: H.265 1280x1440, a seek (flush), a seek into 2688x3040 footage (size change), a switch
//! to H.264, an H.264 size change (1280x1440 -> 1920x1080), mute/unmute, and the app's layouts (whole frame, one lens,
//! pan/zoom, two lenses side by side). It prints measurements once a second and a summary at the end.
//!
//! Test files (made by ffmpeg, see the crate's notes) are read from $EUFY_MEDIA_TEST or the first argument.
//!
//! cargo run --release --example demo -- [dir] [--seconds N] [--no-measure] [--no-jitter]
//! Sound is decoded and paced but played at volume 0 (inaudible).
//! Keys: 1 frame, 2 top lens, 3 bottom lens, 4 side by side, 5 zoom, S seek back 10 s, M mute, Esc quit.

#[cfg(windows)]
include!("win/demo.rs");

#[cfg(not(windows))]
fn main() {
    eprintln!("This example is for Windows.");
}
