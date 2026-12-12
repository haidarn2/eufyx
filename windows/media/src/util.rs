//! Small shared helpers: the monotonic clock, the wake-up signal the worker threads sleep on, and (Windows) COM
//! wrappers that may cross threads and errors.

#[cfg(windows)]
pub use win::*;
#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(windows)]
mod win {
    use std::sync::OnceLock;
    use windows::core::{Error, HRESULT};
    use windows::Win32::Foundation::{CloseHandle, E_FAIL, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::{
        CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
        INFINITE, TIMER_ALL_ACCESS,
    };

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

    /// What a worker thread sleeps on: an auto-reset event (set after queueing, so no wake-up is lost) and a
    /// high-resolution timer for timed waits (the default 15.6 ms timer tick would show frames late). Set from any
    /// thread; waited on by one.
    pub(crate) struct Wake {
        event: HANDLE,
        timer: Option<HANDLE>,
    }

    // The handles are used from any thread.
    unsafe impl Send for Wake {}
    unsafe impl Sync for Wake {}

    impl Wake {
        pub(crate) fn new() -> Wake {
            let event = unsafe { CreateEventW(None, false, false, None) }.expect("event");
            let timer = unsafe { CreateWaitableTimerExW(None, windows::core::PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.ok();
            Wake { event, timer }
        }

        /// The event itself (WASAPI sets it when the device wants sound).
        pub(crate) fn handle(&self) -> HANDLE { self.event }

        pub(crate) fn set(&self) {
            unsafe { let _ = SetEvent(self.event); }
        }

        /// Sleep until set or until `deadline_ns` ([`now_ns`]; None: no limit). Waits are held to 50 µs..100 ms.
        pub(crate) fn wait_until(&self, deadline_ns: Option<i64>) {
            unsafe {
                match (deadline_ns, self.timer) {
                    (Some(t), Some(tm)) => {
                        let now = now_ns();
                        let due = -((t - now).clamp(50_000, 100_000_000) / 100);
                        if SetWaitableTimer(tm, &due, 0, None, None, false).is_ok() {
                            WaitForMultipleObjects(&[self.event, tm], false, INFINITE);
                        } else {
                            WaitForSingleObject(self.event, ((t - now) / 1_000_000).clamp(1, 100) as u32);
                        }
                    }
                    (Some(t), None) => {
                        WaitForSingleObject(self.event, ((t - now_ns()) / 1_000_000).clamp(1, 100) as u32);
                    }
                    (None, _) => {
                        WaitForSingleObject(self.event, INFINITE);
                    }
                }
            }
        }

        /// Sleep until set or for `ms` (None: no limit). True when it was set.
        pub(crate) fn wait_ms(&self, ms: Option<u32>) -> bool {
            unsafe { WaitForSingleObject(self.event, ms.unwrap_or(INFINITE)) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for Wake {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.event);
                if let Some(t) = self.timer {
                    let _ = CloseHandle(t);
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::Duration;

    #[repr(C)]
    struct TimebaseInfo {
        numer: u32,
        denom: u32,
    }

    extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_timebase_info(info: *mut TimebaseInfo) -> i32;
        fn pthread_set_qos_class_self_np(qos: u32, relative_priority: i32) -> i32;
    }

    /// The media clock: mach_absolute_time in nanoseconds (the clock `std::time::Instant`, Core Audio and Core Video
    /// use on macOS). Every `*_ns` value in this crate is on it.
    pub fn now_ns() -> i64 {
        static TB: OnceLock<(u64, u64)> = OnceLock::new();
        let (n, d) = *TB.get_or_init(|| {
            let mut i = TimebaseInfo { numer: 1, denom: 1 };
            unsafe { mach_timebase_info(&mut i) };
            (i.numer.max(1) as u64, i.denom.max(1) as u64)
        });
        let t = unsafe { mach_absolute_time() };
        ((t as u128 * n as u128) / d as u128) as i64
    }

    /// Run the calling thread at "user interactive" quality of service (the scheduler's class for work the user
    /// is watching: decoding, sound).
    pub(crate) fn interactive_thread() {
        const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
        unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
    }

    /// What a worker thread sleeps on: a flag and a condition variable (set after queueing, so no wake-up is lost).
    /// Set from any thread; waited on by one.
    pub(crate) struct Wake {
        set: Mutex<bool>,
        cv: Condvar,
    }

    impl Wake {
        pub(crate) fn new() -> Wake { Wake { set: Mutex::new(false), cv: Condvar::new() } }

        pub(crate) fn set(&self) {
            *self.set.lock().unwrap() = true;
            self.cv.notify_one();
        }

        /// Sleep until set or until `deadline_ns` ([`now_ns`]; None: no limit). Waits are held to 50 µs..100 ms.
        pub(crate) fn wait_until(&self, deadline_ns: Option<i64>) {
            let ms = deadline_ns.map(|t| Duration::from_nanos((t - now_ns()).clamp(50_000, 100_000_000) as u64));
            self.wait(ms);
        }

        /// Sleep until set or for `ms` (None: no limit). True when it was set.
        pub(crate) fn wait_ms(&self, ms: Option<u32>) -> bool { self.wait(ms.map(|m| Duration::from_millis(m as u64))) }

        fn wait(&self, limit: Option<Duration>) -> bool {
            let mut g = self.set.lock().unwrap();
            if !*g {
                g = match limit {
                    Some(d) => self.cv.wait_timeout_while(g, d, |s| !*s).unwrap().0,
                    None => self.cv.wait_while(g, |s| !*s).unwrap(),
                };
            }
            std::mem::replace(&mut *g, false)
        }
    }
}
