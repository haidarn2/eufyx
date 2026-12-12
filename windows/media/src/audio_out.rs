//! The sound's way out on Windows: WASAPI shared mode on the default output, event driven (the device sets the audio
//! thread's [`Wake`] each period) with a 20 ms device buffer: the queue (and its policy) lives in [`crate::audio`].

use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

use crate::util::{com_init, mmcss, Wake};

/// How long the audio thread sleeps with an output open when nothing sets its wake-up (the device sets it each period).
pub(crate) const POLL_MS: u32 = 500;

/// The audio thread's setup: COM, and the "Pro Audio" MMCSS class.
pub(crate) fn thread_init() {
    com_init();
    mmcss("Pro Audio");
}

pub(crate) struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    pub(crate) buffer_frames: u32,
    pub(crate) rate: u32,
    pub(crate) channels: u32,
    device_id: String,
}

impl Output {
    pub(crate) const NAME: &'static str = "WASAPI";

    /// 16-bit PCM at `rate` × `channels` on the default device, started.
    pub(crate) fn open(wake: &Wake, rate: u32, channels: u32) -> windows::core::Result<Output> {
        unsafe {
            let dev = default_device()?;
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: channels as u16,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * channels * 2,
                nBlockAlign: (channels * 2) as u16,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            // 20 ms device buffer: the queue (and its policy) lives on our side.
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &wfx, None)?;
            client.SetEventHandle(wake.handle())?;
            let buffer_frames = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            Ok(Output { client, render, buffer_frames, rate, channels, device_id: device_id(&dev) })
        }
    }

    /// Frames in the device buffer not played yet; None once the device is gone.
    pub(crate) fn padding(&self) -> Option<u32> { unsafe { self.client.GetCurrentPadding() }.ok() }

    /// Hand the device `frames` more: `fill` writes them (interleaved) and says whether they're all silence.
    /// Err: the device is gone.
    pub(crate) fn write(&self, frames: u32, fill: impl FnOnce(&mut [i16]) -> bool) -> Result<(), ()> {
        unsafe {
            let p = self.render.GetBuffer(frames).map_err(|_| ())? as *mut i16;
            let dst = std::slice::from_raw_parts_mut(p, frames as usize * self.channels as usize);
            let silent = fill(dst);
            self.render.ReleaseBuffer(frames, if silent { AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 } else { 0 }).map_err(|_| ())
        }
    }

    /// Drop what the device holds (a flush) and carry on.
    pub(crate) fn restart(&self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = self.client.Reset();
            let _ = self.client.Start();
        }
    }

    pub(crate) fn stop(&self) {
        unsafe { let _ = self.client.Stop(); }
    }

    /// The default output is another device now.
    pub(crate) fn moved(&self) -> bool { default_device_id().is_some_and(|id| id != self.device_id) }
}

fn default_device() -> windows::core::Result<IMMDevice> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        en.GetDefaultAudioEndpoint(eRender, eConsole)
    }
}

fn device_id(d: &IMMDevice) -> String {
    unsafe {
        match d.GetId() {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                s
            }
            Err(_) => String::new(),
        }
    }
}

fn default_device_id() -> Option<String> { default_device().ok().map(|d| device_id(&d)) }
