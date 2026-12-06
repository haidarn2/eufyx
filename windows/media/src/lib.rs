//! eufy-media: the media layer of eufyX for Windows.
//!
//! - [`Gpu`]: the one D3D11 device (hardware, video support, multithread protected) the app draws with and the
//!   decoders decode into.
//! - [`VideoDecoder`]: H.264/H.265 → NV12 textures on that device, in hardware, zero-copy, with a bounded queue
//!   and frames handed out at their presentation time.
//! - [`VideoRenderer`]: draws a frame (or part of one) into the app's current render target (NV12 → RGB in a
//!   pixel shader).
//! - [`AudioPlayer`]: AAC-LC / AAC-ELD / G.711 → WASAPI shared mode, event driven, with an adaptive queue.
//! - [`StreamPlayer`]: one on-screen stream: a [`eufy_core::api::MediaSink`] that paces video and sound
//!   ([`Pacer`]) and drives the above; a port of the Android app's StreamPlayer.
//!
//! - [`mp4`] / [`Recorder`]: a stream (or the frames on screen) stored as an MP4 file, as it came (no re-encoding).
//!
//! All times named `*_ns` are on [`now_ns`] (QueryPerformanceCounter).

pub mod annexb;
mod audio;
mod bits;
mod decoder;
mod frame;
mod gpu;
mod hevc;
mod hevc_dxva;
mod mft;
pub mod mp4;
mod pacer;
mod player;
mod recorder;
mod renderer;
mod util;

pub use audio::{alaw, AudioPlayer, AudioStats};
pub use decoder::{DecoderListener, DecoderStats, VideoDecoder};
pub use frame::{ColorSpace, Matrix, VideoFrame};
pub use gpu::{Gpu, GpuLock};
pub use pacer::Pacer;
pub use player::{Phase, PlayerState, StreamPlayer};
pub use recorder::{RecStatus, Recorder};
pub use renderer::{Rect, VideoRenderer};
pub use util::{now_ns, qpc_to_ns};
