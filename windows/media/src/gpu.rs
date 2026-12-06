//! The one Direct3D 11 device the whole app uses: the UI draws with it, the video decoders decode into its
//! textures, and the frames are drawn from those textures with no copies.

use std::sync::{Arc, Mutex};

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};

use crate::util::{fail, SendCom};

/// The shared D3D11 device (hardware, `VIDEO_SUPPORT | BGRA_SUPPORT`, multithread protected) and its
/// immediate context.
///
/// Threading: the device is free-threaded. The immediate context is shared by the UI thread (drawing) and
/// the decoder threads (video decode calls, copies); `ID3D11Multithread` protection serialises each call.
/// A sequence of context calls that must not interleave with another thread's (a decode's begin..end frame)
/// holds [`Gpu::lock`]. The app doesn't need to lock for its own drawing.
pub struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    mt: ID3D11Multithread,
    video_device: Option<ID3D11VideoDevice>,
    video_context: Option<ID3D11VideoContext>,
    adapter_name: String,
    feature_level: D3D_FEATURE_LEVEL,
    dxgi_manager: Mutex<Option<SendCom<IMFDXGIDeviceManager>>>,
}

/// Holds the device's multithread lock (re-entrant) until dropped.
pub struct GpuLock<'a>(&'a ID3D11Multithread);

impl Drop for GpuLock<'_> {
    fn drop(&mut self) {
        unsafe { self.0.Leave() }
    }
}

impl Gpu {
    /// Create the device on the default adapter (the one driving the primary display, so presenting needs no
    /// cross-adapter copy). Set `EUFY_D3D_DEBUG=1` for the debug layer (needs the Graphics Tools feature).
    pub fn new() -> Result<Arc<Gpu>> {
        let mut flags = D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        if std::env::var_os("EUFY_D3D_DEBUG").is_some() {
            flags |= D3D11_CREATE_DEVICE_DEBUG;
        }
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
        let mut device = None;
        let mut context = None;
        let mut level = D3D_FEATURE_LEVEL::default();
        let mut create = |flags| unsafe {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), Some(&mut level), Some(&mut context))
        };
        if create(flags).is_err() {
            // No debug layer installed: carry on without it.
            create(flags & !D3D11_CREATE_DEVICE_DEBUG)?;
        }
        let device = device.ok_or_else(|| fail("no D3D11 device"))?;
        let context = context.ok_or_else(|| fail("no D3D11 context"))?;
        Self::from_parts(device, context, level)
    }

    /// Wrap a device the app already made. It must have been created with `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`
    /// for hardware decoding; multithread protection is switched on here.
    pub fn from_device(device: ID3D11Device) -> Result<Arc<Gpu>> {
        let context = unsafe { device.GetImmediateContext()? };
        let level = unsafe { device.GetFeatureLevel() };
        Self::from_parts(device, context, level)
    }

    fn from_parts(device: ID3D11Device, context: ID3D11DeviceContext, feature_level: D3D_FEATURE_LEVEL) -> Result<Arc<Gpu>> {
        let mt: ID3D11Multithread = context.cast()?;
        unsafe { let _ = mt.SetMultithreadProtected(true); }
        let video_device = device.cast::<ID3D11VideoDevice>().ok();
        let video_context = context.cast::<ID3D11VideoContext>().ok();
        let adapter_name = unsafe {
            device
                .cast::<IDXGIDevice>()
                .and_then(|d| d.GetAdapter())
                .and_then(|a| a.GetDesc())
                .map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string())
                .unwrap_or_default()
        };
        Ok(Arc::new(Gpu { device, context, mt, video_device, video_context, adapter_name, feature_level, dxgi_manager: Mutex::new(None) }))
    }

    pub fn device(&self) -> &ID3D11Device { &self.device }
    /// The immediate context (shared; see the type's notes on threading).
    pub fn context(&self) -> &ID3D11DeviceContext { &self.context }
    pub fn adapter_name(&self) -> &str { &self.adapter_name }
    pub fn feature_level(&self) -> D3D_FEATURE_LEVEL { self.feature_level }
    /// The DXGI factory that made the device (for the app's swap chain).
    pub fn dxgi_factory(&self) -> Result<IDXGIFactory2> {
        unsafe { self.device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent::<IDXGIFactory2>() }
    }

    /// Take the device's multithread lock for a sequence of immediate-context calls.
    pub fn lock(&self) -> GpuLock<'_> {
        unsafe { self.mt.Enter() };
        GpuLock(&self.mt)
    }

    pub(crate) fn video(&self) -> Option<(&ID3D11VideoDevice, &ID3D11VideoContext)> {
        Some((self.video_device.as_ref()?, self.video_context.as_ref()?))
    }

    /// The Media Foundation device manager for this device (made once; MFTs open their own handles on it).
    pub(crate) fn dxgi_manager(&self) -> Result<IMFDXGIDeviceManager> {
        let mut g = self.dxgi_manager.lock().unwrap();
        if let Some(m) = g.as_ref() {
            return Ok(m.0.clone());
        }
        crate::util::mf_startup()?;
        let mut token = 0u32;
        let mut mgr = None;
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut mgr)? };
        let mgr = mgr.ok_or_else(|| fail("no DXGI device manager"))?;
        unsafe { mgr.ResetDevice(&self.device, token)? };
        *g = Some(SendCom(mgr.clone()));
        Ok(mgr)
    }

    /// Whether the GPU decodes this profile in hardware (D3D11 video), at NV12.
    pub fn supports_decode_profile(&self, profile: &windows::core::GUID) -> bool {
        let Some((vd, _)) = self.video() else { return false };
        unsafe {
            let n = vd.GetVideoDecoderProfileCount();
            for i in 0..n {
                if let Ok(p) = vd.GetVideoDecoderProfile(i) {
                    if p == *profile {
                        return vd.CheckVideoDecoderFormat(profile, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12).map(|b| b.as_bool()).unwrap_or(false);
                    }
                }
            }
        }
        false
    }
}
