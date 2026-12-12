//! eufy-media: the media layer of eufyX for Windows and macOS.
//!
//! - [`Gpu`]: on Windows the one D3D11 device (hardware, video support, multithread protected) the app draws with
//!   and the decoders decode into; on macOS a marker (VideoToolbox needs no device, the app owns its wgpu device).
//! - [`VideoDecoder`]: H.264/H.265 → NV12 pictures in hardware (D3D11 textures, zero-copy; Core Video pixel
//!   buffers on macOS), with a bounded queue and frames handed out at their presentation time.
//! - [`VideoRenderer`]: draws a frame (or part of one) into the app's current render target (NV12 → RGB in a
//!   pixel shader; Direct3D 11, or wgpu on macOS).
//! - [`AudioPlayer`]: AAC-LC / AAC-ELD / G.711 → WASAPI shared mode (Core Audio's default output on macOS), with an
//!   adaptive queue.
//! - [`StreamPlayer`]: one on-screen stream: a [`eufy_core::api::MediaSink`] that paces video and sound
//!   ([`Pacer`]) and drives the above; a port of the Android app's StreamPlayer.
//!
//! - [`mp4`] / [`Recorder`]: a stream (or the frames on screen) stored as an MP4 file, as it came (no re-encoding).
//!
//! All times named `*_ns` are on [`now_ns`] (QueryPerformanceCounter; mach_absolute_time on macOS).

pub mod annexb;
mod audio;
// (Much of the bit reader and the H.265 parsing is for the Windows GPU decoder, which drives the slices itself.)
#[cfg_attr(not(windows), allow(dead_code))]
mod bits;
mod decoder;
mod frame;
#[cfg_attr(not(windows), allow(dead_code))]
mod hevc;
pub mod mp4;
mod pacer;
mod player;
mod rect;
mod recorder;
mod util;

#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod hevc_dxva;
#[cfg(windows)]
mod mft;
#[cfg(windows)]
mod renderer;

#[cfg(target_os = "macos")]
#[path = "mac/audio_out.rs"]
mod audio_out;
#[cfg(windows)]
#[path = "audio_out.rs"]
mod audio_out;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac::{gpu, renderer, vt};

pub use audio::{alaw, AudioPlayer, AudioStats};
pub use decoder::{DecoderListener, DecoderStats, VideoDecoder};
pub use frame::{ColorSpace, Matrix, VideoFrame};
pub use gpu::Gpu;
#[cfg(windows)]
pub use gpu::GpuLock;
pub use pacer::Pacer;
pub use player::{Phase, PlayerState, StreamPlayer};
pub use rect::Rect;
pub use recorder::{RecStatus, Recorder};
pub use renderer::VideoRenderer;
#[cfg(target_os = "macos")]
pub use renderer::VideoTarget;
pub use util::now_ns;
#[cfg(windows)]
pub use util::qpc_to_ns;
