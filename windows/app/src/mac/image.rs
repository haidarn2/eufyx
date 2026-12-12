//! Pictures through macOS's ImageIO and Core Graphics: decoding at about the size shown (ImageIO scales a JPEG in
//! its decoder when asked for a thumbnail, so a 4K snapshot costs a fraction of a full decode), and writing JPEGs.

#![allow(non_upper_case_globals)]

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation::url::CFURL;
use core_foundation_sys::base::CFRelease;
use core_foundation_sys::dictionary::CFDictionaryRef;
use core_foundation_sys::string::CFStringRef;

use crate::jpeg::Keep;

type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// RGBA, premultiplied (`kCGImageAlphaPremultipliedLast`), and RGBX (`kCGImageAlphaNoneSkipLast`).
const PREMULTIPLIED_LAST: u32 = 1;
const NONE_SKIP_LAST: u32 = 5;

#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: CFStringRef;
    static kCGImageSourceThumbnailMaxPixelSize: CFStringRef;
    static kCGImageSourceCreateThumbnailWithTransform: CFStringRef;
    static kCGImageDestinationLossyCompressionQuality: CFStringRef;
    fn CGImageSourceCreateWithData(data: Ref, options: CFDictionaryRef) -> Ref;
    fn CGImageSourceCreateImageAtIndex(src: Ref, index: usize, options: CFDictionaryRef) -> Ref;
    fn CGImageSourceCreateThumbnailAtIndex(src: Ref, index: usize, options: CFDictionaryRef) -> Ref;
    fn CGImageDestinationCreateWithURL(url: Ref, kind: CFStringRef, count: usize, options: CFDictionaryRef) -> Ref;
    fn CGImageDestinationAddImage(dest: Ref, image: Ref, properties: CFDictionaryRef);
    fn CGImageDestinationFinalize(dest: Ref) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: CFStringRef;
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGColorSpaceCreateWithName(name: CFStringRef) -> Ref;
    fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bits: usize, row: usize, space: Ref, info: u32) -> Ref;
    fn CGBitmapContextCreateImage(ctx: Ref) -> Ref;
    fn CGContextDrawImage(ctx: Ref, rect: CGRect, image: Ref);
}

/// Releases a Core Foundation object when dropped (null is fine).
struct Owned(Ref);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

/// An sRGB bitmap context over `buf` (`w`×`h`, 4 bytes a pixel).
fn context(buf: &mut [u8], w: usize, h: usize, info: u32) -> Option<Owned> {
    unsafe {
        let space = Owned(CGColorSpaceCreateWithName(kCGColorSpaceSRGB));
        let ctx = CGBitmapContextCreate(buf.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, space.0, info);
        (!ctx.is_null()).then_some(Owned(ctx))
    }
}

/// See [`crate::jpeg::decode`].
pub fn decode(bytes: &[u8], max_w: u32, keep: Keep) -> Option<egui::ColorImage> {
    let data = CFData::from_buffer(bytes);
    let src = Owned(unsafe { CGImageSourceCreateWithData(data.as_concrete_TypeRef() as Ref, ptr::null()) });
    if src.0.is_null() {
        return None;
    }
    // The full picture (not decoded yet: only its size is read here).
    let full = Owned(unsafe { CGImageSourceCreateImageAtIndex(src.0, 0, ptr::null()) });
    if full.0.is_null() {
        return None;
    }
    let (w, h) = unsafe { (CGImageGetWidth(full.0) as u32, CGImageGetHeight(full.0) as u32) };
    if w == 0 || h == 0 {
        return None;
    }
    let dual = keep != Keep::Whole && crate::video::stacked(w, h);
    let tw = w.min(max_w.max(16));
    let th = ((h as u64 * tw as u64) / w as u64).max(1) as u32;
    let scaled = if tw < w {
        let opts: CFDictionary<CFString, CFType> = unsafe {
            CFDictionary::from_CFType_pairs(&[
                (CFString::wrap_under_get_rule(kCGImageSourceCreateThumbnailFromImageAlways), CFBoolean::true_value().as_CFType()),
                (CFString::wrap_under_get_rule(kCGImageSourceThumbnailMaxPixelSize), CFNumber::from(tw.max(th) as i64).as_CFType()),
                (CFString::wrap_under_get_rule(kCGImageSourceCreateThumbnailWithTransform), CFBoolean::false_value().as_CFType()),
            ])
        };
        let t = Owned(unsafe { CGImageSourceCreateThumbnailAtIndex(src.0, 0, opts.as_concrete_TypeRef()) });
        if t.0.is_null() {
            return None;
        }
        t
    } else {
        full
    };
    let (sw, sh) = unsafe { (CGImageGetWidth(scaled.0), CGImageGetHeight(scaled.0)) };
    let (ow, oh) = if dual { (sw, (sh / 2).max(1)) } else { (sw, sh) };
    let mut buf = vec![0u8; ow * oh * 4];
    let ctx = context(&mut buf, ow, oh, PREMULTIPLIED_LAST)?;
    // Core Graphics' origin is the bottom left: the top half (wide lens) is drawn shifted down by the half not kept.
    let y = if dual && keep == Keep::Wide { oh as f64 - sh as f64 } else { 0.0 };
    unsafe { CGContextDrawImage(ctx.0, CGRect { x: 0.0, y, w: sw as f64, h: sh as f64 }, scaled.0) };
    drop(ctx);
    Some(egui::ColorImage::from_rgba_premultiplied([ow, oh], &buf))
}

/// Write BGR24 rows as a JPEG (ImageIO's encoder, quality 0.9).
pub fn write_jpeg(path: &Path, w: u32, h: u32, bgr: &[u8]) -> Result<(), String> {
    let (w, h) = (w as usize, h as usize);
    let mut rgbx = vec![255u8; w * h * 4];
    for (d, s) in rgbx.chunks_exact_mut(4).zip(bgr.chunks_exact(3)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
    }
    let ctx = context(&mut rgbx, w, h, NONE_SKIP_LAST).ok_or("no bitmap")?;
    let image = Owned(unsafe { CGBitmapContextCreateImage(ctx.0) });
    if image.0.is_null() {
        return Err("no image".into());
    }
    let url = CFURL::from_path(path, false).ok_or("bad path")?;
    let dest = Owned(unsafe { CGImageDestinationCreateWithURL(url.as_concrete_TypeRef() as Ref, CFString::from_static_string("public.jpeg").as_concrete_TypeRef(), 1, ptr::null()) });
    if dest.0.is_null() {
        return Err(format!("can't write {}", path.display()));
    }
    let props: CFDictionary<CFString, CFNumber> =
        unsafe { CFDictionary::from_CFType_pairs(&[(CFString::wrap_under_get_rule(kCGImageDestinationLossyCompressionQuality), CFNumber::from(0.9f64))]) };
    unsafe { CGImageDestinationAddImage(dest.0, image.0, props.as_concrete_TypeRef()) };
    if unsafe { CGImageDestinationFinalize(dest.0) } {
        Ok(())
    } else {
        Err(format!("can't write {}", path.display()))
    }
}

/// The region set in macOS (System Settings → General → Language & Region), as a country code.
pub fn region() -> Option<String> {
    use core_foundation_sys::locale::{kCFLocaleCountryCode, CFLocaleCopyCurrent, CFLocaleGetValue};
    unsafe {
        let loc = Owned(CFLocaleCopyCurrent() as Ref);
        let v = CFLocaleGetValue(loc.0 as _, kCFLocaleCountryCode);
        (!v.is_null()).then(|| CFString::wrap_under_get_rule(v as CFStringRef).to_string())
    }
}
