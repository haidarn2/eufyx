//! Camera pictures: JPEG → an egui image at about the size it's shown, decoded by the system (WIC on Windows, ImageIO
//! on macOS: `mac/image.rs`). Both scale in the decoder when asked for a smaller size, so a 4K snapshot costs a
//! fraction of a full decode. A stacked dual-lens picture (taller than wide: wide lens on top, PTZ lens below) can keep
//! just one lens. Runs off the UI thread.

#[cfg(windows)]
use std::cell::RefCell;

#[cfg(windows)]
use windows::core::GUID;
#[cfg(windows)]
use windows::Win32::Graphics::Imaging::*;
#[cfg(windows)]
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

#[cfg(windows)]
thread_local! {
    static FACTORY: RefCell<Option<IWICImagingFactory>> = const { RefCell::new(None) };
}

#[cfg(windows)]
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

/// What to keep of a stacked dual-lens picture; any other picture is kept whole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keep {
    /// The whole picture (both lenses, if stacked).
    Whole,
    /// The top half, the wide lens: camera cards.
    Wide,
    /// The bottom half, the PTZ lens: event pictures.
    Ptz,
}

/// Decode `jpeg` to at most `max_w` pixels wide (never upscaled), cropped to one lens by `keep` when it's stacked
/// ([crate::video::stacked]).
#[cfg(target_os = "macos")]
pub fn decode(jpeg: &[u8], max_w: u32, keep: Keep) -> Option<egui::ColorImage> { crate::mac::image::decode(jpeg, max_w, keep) }

/// Decode `jpeg` to at most `max_w` pixels wide (never upscaled), cropped to one lens by `keep` when it's stacked
/// ([crate::video::stacked]).
#[cfg(windows)]
pub fn decode(jpeg: &[u8], max_w: u32, keep: Keep) -> Option<egui::ColorImage> {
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
        let dual = keep != Keep::Whole && crate::video::stacked(w, h);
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
            let y = if keep == Keep::Ptz { th - oh } else { 0 };
            let r = WICRect { X: 0, Y: y as i32, Width: ow as i32, Height: oh as i32 };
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

/// Decode at full size (captcha pictures: small, any format the system reads, PNG included).
pub fn decode_any(bytes: &[u8]) -> Option<egui::ColorImage> { decode(bytes, 4096, Keep::Whole) }

#[cfg(test)]
mod tests {
    use super::*;

    /// A stacked picture (red wide lens over a blue PTZ lens) keeps the half asked for; a one-lens picture stays whole.
    #[test]
    fn stacked_halves() {
        let p = std::env::temp_dir().join(format!("eufyx-stacked-test-{}.jpg", std::process::id()));
        let (w, h) = (32usize, 64usize);
        let mut bgr = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for _ in 0..w {
                bgr.extend_from_slice(if y < h / 2 { &[0, 0, 255] } else { &[255, 0, 0] });
            }
        }
        crate::files::write_jpeg(&p, w as u32, h as u32, &bgr).unwrap();
        let d = std::fs::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        let centre = |img: &egui::ColorImage| img[(img.width() / 2, img.height() / 2)];
        let wide = decode(&d, 64, Keep::Wide).unwrap();
        assert_eq!([wide.width(), wide.height()], [32, 32]);
        assert!(centre(&wide).r() > 200 && centre(&wide).b() < 60, "{:?}", centre(&wide));
        let ptz = decode(&d, 64, Keep::Ptz).unwrap();
        assert_eq!([ptz.width(), ptz.height()], [32, 32]);
        assert!(centre(&ptz).b() > 200 && centre(&ptz).r() < 60, "{:?}", centre(&ptz));
        assert_eq!(decode(&d, 64, Keep::Whole).unwrap().height(), 64);

        crate::files::write_jpeg(&p, 32, 18, &bgr[..32 * 18 * 3]).unwrap();
        let d = std::fs::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(decode(&d, 64, Keep::Ptz).unwrap().height(), 18);
    }
}
