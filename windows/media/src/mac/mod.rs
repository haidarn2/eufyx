//! The macOS side of the media layer: VideoToolbox decoding ([`vt`]), drawing with wgpu ([`renderer`]) and the
//! system calls they make ([`ffi`]). Core Audio output is `audio_out.rs` here.

mod ffi;
pub(crate) mod gpu;
pub(crate) mod renderer;
pub(crate) mod vt;

pub(crate) use ffi::*;
