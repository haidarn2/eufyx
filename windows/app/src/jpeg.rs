//! Camera pictures: JPEG → an egui image at about the size it's shown, decoded by Windows (WIC). WIC's JPEG decoder
//! scales in the DCT when asked for a smaller size, so a 4K snapshot costs a fraction of a full decode. A stacked
//! dual-lens picture (taller than wide) keeps only its top half, the wide lens. Runs off the UI thread.

use std::cell::RefCell;

use windows::core::GUID;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

thread_local! {
    static FACTORY: RefCell<Option<IWICImagingFactory>> = const { RefCell::new(None) };
}

fn factory() -> Option<IWICImagingFactory> {
    FACTORY.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                *f = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();
            }
        }
        f.clone()
    })
}

/// Decode `jpeg` to at most `max_w` pixels wide (never upscaled). `crop_dual`: keep the top half of a picture that's
/// taller than ~wide (a stacked dual-lens camera's wide lens).
pub fn decode(jpeg: &[u8], max_w: u32, crop_dual: bool) -> Option<egui::ColorImage> {
    let f = factory()?;
    unsafe {
        let stream = f.CreateStream().ok()?;
        stream.InitializeFromMemory(jpeg).ok()?;
        let dec = f.CreateDecoderFromStream(&stream, &GUID::zeroed(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let dual = crop_dual && h as f32 > w as f32 * 0.9;
        let tw = w.min(max_w.max(16));
        let th = ((h as u64 * tw as u64) / w as u64).max(1) as u32;
        let mut src: IWICBitmapSource = frame.into();
        if tw < w {
            let s = f.CreateBitmapScaler().ok()?;
            s.Initialize(&src, tw, th, WICBitmapInterpolationModeFant).ok()?;
            src = s.into();
        }
        let (ow, oh) = if dual { (tw, (th / 2).max(1)) } else { (tw, th) };
        if dual {
            let c = f.CreateBitmapClipper().ok()?;
            let r = WICRect { X: 0, Y: 0, Width: ow as i32, Height: oh as i32 };
            c.Initialize(&src, &r).ok()?;
            src = c.into();
        }
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&src, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let stride = ow * 4;
        let mut buf = vec![0u8; (stride * oh) as usize];
        conv.CopyPixels(std::ptr::null(), stride, &mut buf).ok()?;
        Some(egui::ColorImage::from_rgba_unmultiplied([ow as usize, oh as usize], &buf))
    }
}

/// Decode at full size (captcha pictures: small, any format WIC reads, PNG included).
pub fn decode_any(bytes: &[u8]) -> Option<egui::ColorImage> { decode(bytes, 4096, false) }
