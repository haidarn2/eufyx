//! Does Windows' AAC decoder MFT take AAC-ELD (eufy's ASC F8 F0 30 00, 16 kHz mono)? And does FDK decode it?
//! Encodes a 440 Hz tone as raw AAC-ELD with FDK, then offers it to both.

#[cfg(windows)]
include!("win/probe_aac.rs");

#[cfg(not(windows))]
fn main() {
    eprintln!("This example is for Windows.");
}
