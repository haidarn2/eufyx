//! The window's Direct3D 11 swap chain: flip model (the compositor shows our buffer directly, no extra copy), a
//! frame-latency waitable object so we never queue frames ahead of the display (lowest latency), and tearing allowed
//! where supported (so full-screen video can flip on its own timing).

use windows::core::Interface;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::WaitForSingleObjectEx;

pub struct Gfx {
    pub device: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain2,
    rtv: Option<ID3D11RenderTargetView>,
    waitable: HANDLE,
    pub size: [u32; 2],
    tearing: bool,
}

/// One D3D11 device for UI and video (the media crate's decoder shares it); multithread-protected because decoding
/// runs on its own thread.
pub fn create_device() -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let mut dev = None;
        let mut ctx = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let dev = dev.unwrap();
        if let Ok(mt) = dev.cast::<windows::Win32::Graphics::Direct3D10::ID3D10Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        Ok((dev, ctx.unwrap()))
    }
}

impl Gfx {
    pub fn new(hwnd: HWND, device: ID3D11Device, ctx: ID3D11DeviceContext, size: [u32; 2]) -> windows::core::Result<Self> {
        unsafe {
            let dxgi_dev: IDXGIDevice = device.cast()?;
            let adapter = dxgi_dev.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let mut tearing = windows::core::BOOL(0);
            if let Ok(f5) = factory.cast::<IDXGIFactory5>() {
                let _ = f5.CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &mut tearing as *mut _ as _, std::mem::size_of_val(&tearing) as u32);
            }
            let tearing = tearing.as_bool();
            let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
            if tearing {
                flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32;
            }
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size[0].max(1),
                Height: size[1].max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: flags,
                ..Default::default()
            };
            let sc1 = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            // Alt+Enter is ours (F11), not DXGI's exclusive mode.
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let swap: IDXGISwapChain2 = sc1.cast()?;
            let _ = swap.SetMaximumFrameLatency(1);
            let waitable = swap.GetFrameLatencyWaitableObject();
            let mut g = Gfx { device, ctx, swap, rtv: None, waitable, size, tearing };
            g.make_rtv()?;
            Ok(g)
        }
    }

    fn make_rtv(&mut self) -> windows::core::Result<()> {
        unsafe {
            let back: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            self.rtv = rtv;
        }
        Ok(())
    }

    pub fn resize(&mut self, size: [u32; 2]) -> windows::core::Result<()> {
        if size == self.size || size[0] == 0 || size[1] == 0 {
            return Ok(());
        }
        self.rtv = None;
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.Flush();
            let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
            if self.tearing {
                flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32;
            }
            self.swap.ResizeBuffers(0, size[0], size[1], DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(flags as i32))?;
        }
        self.size = size;
        self.make_rtv()
    }

    /// Wait until the display can take a new frame (at most ~one refresh), then bind and clear the back buffer.
    pub fn begin(&mut self, clear: [f32; 4]) {
        unsafe {
            WaitForSingleObjectEx(self.waitable, 100, true);
            if let Some(rtv) = &self.rtv {
                self.ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                self.ctx.ClearRenderTargetView(rtv, &clear);
            }
        }
    }

    pub fn present(&mut self, vsync: bool) {
        unsafe {
            let flags = if !vsync && self.tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) };
            let _ = self.swap.Present(if vsync { 1 } else { 0 }, flags);
        }
    }
}
