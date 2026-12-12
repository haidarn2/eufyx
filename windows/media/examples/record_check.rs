//! Record a camera's live stream to MP4 with [`Recorder`] (read-only on the camera's side: it only watches), then
//! open the file with Windows' own Media Foundation source reader and list what it finds: each stream's type and
//! its samples, so a file our muxer wrote is known to play in Windows.
//!
//! cargo run --release --example record_check -- <sn> <seconds> <out.mp4>
//! cargo run --release --example record_check -- --file <in.mp4>       (check an existing file only)
//! cargo run --release --example record_check -- --event <sn> <eventId> <out.mp4>   (an event clip, downloaded)
//!
//! EUFY_SESSION overrides the session file (read-only).

#[cfg(windows)]
include!("win/record_check.rs");

#[cfg(not(windows))]
fn main() {
    eprintln!("This example is for Windows.");
}
