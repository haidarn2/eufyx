//! Where saved pictures and videos go (the user's Pictures\eufyX and Videos\eufyX, wherever Windows keeps those
//! folders; Pictures/eufyX and Movies/eufyX on macOS), their names, and a decoded frame → JPEG (the system's own
//! encoder: WIC, or ImageIO). `EUFYX_SAVE_DIR` puts both in one folder instead (tests).

use std::path::{Path, PathBuf};

#[cfg(windows)]
use windows::core::{GUID, HSTRING};
#[cfg(windows)]
use windows::Win32::Graphics::Imaging::*;
#[cfg(windows)]
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
#[cfg(windows)]
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT};

#[cfg(windows)]
fn known(id: &GUID, fallback: &str) -> PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            if let Some(s) = s.filter(|s| !s.is_empty()) {
                return PathBuf::from(s);
            }
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join(fallback)
}

/// The user's own folder of that name (macOS keeps them in the home folder, under fixed names).
#[cfg(target_os = "macos")]
fn known(name: &str) -> PathBuf { PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(name) }

fn dir(base: PathBuf) -> std::io::Result<PathBuf> {
    let d = match std::env::var_os("EUFYX_SAVE_DIR") { Some(d) => PathBuf::from(d), None => base.join("eufyX") };
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// Pictures\eufyX (made if needed).
#[cfg(windows)]
pub fn pictures_dir() -> std::io::Result<PathBuf> { dir(known(&FOLDERID_Pictures, "Pictures")) }
/// Videos\eufyX (made if needed).
#[cfg(windows)]
pub fn videos_dir() -> std::io::Result<PathBuf> { dir(known(&FOLDERID_Videos, "Videos")) }
/// Pictures/eufyX (made if needed).
#[cfg(target_os = "macos")]
pub fn pictures_dir() -> std::io::Result<PathBuf> { dir(known("Pictures")) }
/// Movies/eufyX (made if needed).
#[cfg(target_os = "macos")]
pub fn videos_dir() -> std::io::Result<PathBuf> { dir(known("Movies")) }

/// Show a saved file in Explorer / the Finder, selected.
pub fn reveal(p: &Path) {
    #[cfg(windows)]
    {
        // (Explorer wants /select,"path" as is: a whole quoted argument, as .arg() makes one, opens Documents.)
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(p).spawn();
}

/// A file name from a camera name and a moment ("yyyy-MM-dd HH.mm.ss"), safe for Windows.
pub fn clean_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let t = t.trim().trim_end_matches('.').to_string();
    if t.is_empty() { "camera".into() } else { t }
}

/// `dir\base.ext`, or `dir\base (2).ext` … when taken.
pub fn unique(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    p
}

/// Now, as a file-name stamp.
pub fn now_stamp() -> String { chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string() }

/// "yyyy-MM-dd HH:mm:ss" (an event's start) as a file-name stamp.
pub fn stamp_of(s: &str) -> String { s.replace(':', ".") }

/// The folder, shortened for a hint ("Pictures\eufyX").
pub fn short(p: &Path) -> String {
    let parent = p.parent().unwrap_or(p);
    let names: Vec<String> = parent.iter().rev().take(2).map(|s| s.to_string_lossy().to_string()).collect();
    format!("{}{}{}", names.get(1).cloned().unwrap_or_default(), std::path::MAIN_SEPARATOR, names.first().cloned().unwrap_or_default())
}

/// Tightly packed NV12 (`w`×`h`) → BGR24 rows, keeping rows `y0..y0+rows` (a lens of a stacked dual-lens picture).
pub fn nv12_to_bgr(nv12: &[u8], w: usize, h: usize, y0: usize, rows: usize, bt709: bool, full_range: bool) -> Vec<u8> {
    let (kr, kb) = if bt709 { (0.2126f32, 0.0722f32) } else { (0.299, 0.114) };
    let kg = 1.0 - kr - kb;
    let (ys, yo, cs) = if full_range { (1.0f32, 0.0f32, 1.0f32) } else { (255.0 / 219.0, 16.0, 255.0 / 224.0) };
    let mut out = vec![0u8; w * rows * 3];
    let uv = &nv12[w * h..];
    for y in 0..rows {
        let sy = y0 + y;
        for x in 0..w {
            let l = (nv12[sy * w + x] as f32 - yo) * ys;
            let ci = (sy / 2) * w + (x & !1);
            let cb = (uv[ci] as f32 - 128.0) * cs;
            let cr = (uv[ci + 1] as f32 - 128.0) * cs;
            let r = l + 2.0 * (1.0 - kr) * cr;
            let b = l + 2.0 * (1.0 - kb) * cb;
            let g = (l - kr * r - kb * b) / kg;
            let o = (y * w + x) * 3;
            out[o] = b.round().clamp(0.0, 255.0) as u8;
            out[o + 1] = g.round().clamp(0.0, 255.0) as u8;
            out[o + 2] = r.round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Write BGR24 rows as a JPEG (ImageIO's encoder).
#[cfg(target_os = "macos")]
pub fn write_jpeg(path: &Path, w: u32, h: u32, bgr: &[u8]) -> Result<(), String> { crate::mac::image::write_jpeg(path, w, h, bgr) }

/// Write BGR24 rows as a JPEG (WIC's encoder, its default quality).
#[cfg(windows)]
pub fn write_jpeg(path: &Path, w: u32, h: u32, bgr: &[u8]) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = f.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), 0x4000_0000 /* GENERIC_WRITE */)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut props = None;
        enc.CreateNewFrame(&mut frame, &mut props)?;
        let frame = frame.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        frame.Initialize(props.as_ref())?;
        frame.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WritePixels(h, w * 3, bgr)?;
        frame.Commit()?;
        enc.Commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(clean_name("Front: door/1?"), "Front_ door_1_");
        assert_eq!(clean_name("  "), "camera");
        assert_eq!(stamp_of("2026-12-06 14:03:22"), "2026-12-06 14.03.22");
        let p: PathBuf = ["Users", "x", "Pictures", "eufyX", "a.jpg"].iter().collect();
        assert_eq!(short(&p), format!("Pictures{}eufyX", std::path::MAIN_SEPARATOR));
    }

    #[test]
    fn colours() {
        // 2×2 NV12: white luma, neutral chroma → white; limited-range black → black.
        let white = [235u8, 235, 235, 235, 128, 128];
        assert!(nv12_to_bgr(&white, 2, 2, 0, 2, true, false).iter().all(|&v| v == 255));
        let black = [16u8, 16, 16, 16, 128, 128];
        assert!(nv12_to_bgr(&black, 2, 2, 0, 2, true, false).iter().all(|&v| v == 0));
        // Pure red in BT.709 limited range: Y 63, Cb 102, Cr 240.
        let red = [63u8, 63, 63, 63, 102, 240];
        let px = nv12_to_bgr(&red, 2, 2, 1, 1, true, false);
        assert_eq!(px.len(), 6);
        assert!(px[2] > 250 && px[1] < 8 && px[0] < 8, "{px:?}");
    }

    #[test]
    fn jpeg_file() {
        let p = std::env::temp_dir().join(format!("eufyx-jpeg-test-{}.jpg", std::process::id()));
        let bgr = vec![128u8; 16 * 8 * 3];
        write_jpeg(&p, 16, 8, &bgr).unwrap();
        let d = std::fs::read(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        assert!(d.starts_with(&[0xFF, 0xD8]));
        let img = crate::jpeg::decode(&d, 64, crate::jpeg::Keep::Whole).unwrap();
        assert_eq!([img.width(), img.height()], [16, 8]);
    }
}
