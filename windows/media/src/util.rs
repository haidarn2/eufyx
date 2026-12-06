//! Small shared helpers: the monotonic clock, COM wrappers that may cross threads, errors.

use std::sync::OnceLock;
use windows::core::{Error, HRESULT};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

fn qpc_freq() -> i64 {
    static F: OnceLock<i64> = OnceLock::new();
    *F.get_or_init(|| {
        let mut f = 0i64;
        unsafe { let _ = QueryPerformanceFrequency(&mut f); }
        f.max(1)
    })
}

/// The media clock: QueryPerformanceCounter in nanoseconds (the same clock DXGI frame statistics and
/// `std::time::Instant` use on Windows). Every `*_ns` value in this crate is on it.
pub fn now_ns() -> i64 {
    let mut c = 0i64;
    unsafe { let _ = QueryPerformanceCounter(&mut c); }
    qpc_to_ns(c)
}

/// A raw QPC reading (e.g. DXGI_FRAME_STATISTICS::SyncQPCTime) on the [`now_ns`] scale.
pub fn qpc_to_ns(qpc: i64) -> i64 {
    let f = qpc_freq();
    ((qpc as i128) * 1_000_000_000 / f as i128) as i64
}

pub(crate) fn fail(msg: impl AsRef<str>) -> Error {
    Error::new(E_FAIL, msg.as_ref())
}

/// A COM pointer that is used from more than one thread. Media Foundation's interfaces aren't marked
/// Send in windows-rs, but the objects we wrap (free-threaded MFTs, their samples, the DXGI device manager,
/// WASAPI clients used from one thread at a time) are safe to move.
pub(crate) struct SendCom<T>(pub T);
unsafe impl<T> Send for SendCom<T> {}
unsafe impl<T> Sync for SendCom<T> {}

impl<T: Clone> Clone for SendCom<T> {
    fn clone(&self) -> Self { SendCom(self.0.clone()) }
}

/// COM for the calling thread (multithreaded apartment), once per thread.
pub(crate) fn com_init() {
    thread_local!(static INIT: () = unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    });
    INIT.with(|_| {});
}

/// Media Foundation, once per process.
pub(crate) fn mf_startup() -> windows::core::Result<()> {
    static R: OnceLock<Result<(), HRESULT>> = OnceLock::new();
    let r = R.get_or_init(|| unsafe {
        com_init();
        windows::Win32::Media::MediaFoundation::MFStartup(
            windows::Win32::Media::MediaFoundation::MF_VERSION,
            windows::Win32::Media::MediaFoundation::MFSTARTUP_LITE,
        )
        .map_err(|e| e.code())
    });
    r.map_err(|hr| Error::new(hr, "MFStartup failed"))
}

/// Raise the calling thread into an MMCSS class ("Playback", "Audio", "Pro Audio", ...). The handle is kept
/// for the thread's life (reverting it on exit doesn't matter: the thread is ending).
pub(crate) fn mmcss(task: &str) {
    use windows::core::HSTRING;
    let mut idx = 0u32;
    unsafe {
        let _ = windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW(&HSTRING::from(task), &mut idx);
    }
}
