//! The sound's way out on macOS: Core Audio's default output unit (it follows the system's output device by itself),
//! fed 16-bit PCM from a small buffer of ours that plays the part of WASAPI's device buffer. The audio thread tops
//! that buffer up every few milliseconds; the unit's render callback (Core Audio's real-time thread) only copies out
//! of it. The queue (and its policy) lives in [`crate::audio`].

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicI16, AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::mac::*;
use crate::util::Wake;

/// How often the audio thread tops the buffer up when nothing else wakes it (the buffer holds [`BUFFER_MS`]).
pub(crate) const POLL_MS: u32 = 5;
/// The buffer standing in for the device's: enough for Core Audio's ~10 ms pulls with a poll or two missed.
const BUFFER_MS: u32 = 40;

/// The audio thread's setup: user-interactive quality of service.
pub(crate) fn thread_init() { crate::util::interactive_thread(); }

/// What the render callback reads: interleaved samples, not played yet. Lock-free, one writer (the audio thread) and
/// one reader (Core Audio's real-time thread, which must never wait): `head` and `tail` count samples since the start
/// and only grow; a slot is `count % len`.
struct Ring {
    slots: Box<[AtomicI16]>,
    /// Read up to here (moved by the reader, or by a flush, always by compare-and-swap or after one).
    head: AtomicUsize,
    /// Written up to here (moved by the writer only).
    tail: AtomicUsize,
    channels: usize,
}

impl Ring {
    fn queued(&self) -> usize { self.tail.load(Ordering::Acquire).saturating_sub(self.head.load(Ordering::Acquire)) }
}

pub(crate) struct Output {
    unit: AudioUnit,
    ring: *const Ring,
    pub(crate) buffer_frames: u32,
    pub(crate) rate: u32,
    pub(crate) channels: u32,
    scratch: Mutex<Vec<i16>>,
}

// The unit is driven from the audio thread only; the ring is shared with Core Audio's thread through its atomics.
unsafe impl Send for Output {}

extern "C" fn render(refcon: *mut c_void, flags: *mut u32, _time: *const c_void, _bus: u32, frames: u32, data: *mut AudioBufferList) -> i32 {
    // SAFETY: the refcon is the output's ring, freed only after the unit is disposed of.
    let ring = unsafe { &*(refcon as *const Ring) };
    let list = unsafe { &mut *data };
    let buf = &mut list.mBuffers[0];
    let dst = unsafe { std::slice::from_raw_parts_mut(buf.mData as *mut i16, buf.mDataByteSize as usize / 2) };
    let want = (frames as usize * ring.channels).min(dst.len());
    let head = ring.head.load(Ordering::Acquire);
    let n = want.min(ring.tail.load(Ordering::Acquire).saturating_sub(head));
    let len = ring.slots.len();
    for (i, d) in dst[..n].iter_mut().enumerate() {
        *d = ring.slots[(head + i) % len].load(Ordering::Relaxed);
    }
    // A flush moved `head` meanwhile: what was read is stale, play silence instead.
    let got = if ring.head.compare_exchange(head, head + n, Ordering::AcqRel, Ordering::Acquire).is_ok() { n } else { 0 };
    dst[got..].fill(0);
    if got == 0 {
        unsafe { *flags |= kAudioUnitRenderAction_OutputIsSilence };
    }
    0
}

impl Output {
    pub(crate) const NAME: &'static str = "Core Audio";

    /// 16-bit PCM at `rate` × `channels` on the default output, started. (`_wake`: WASAPI's; Core Audio is polled.)
    pub(crate) fn open(_wake: &Wake, rate: u32, channels: u32) -> Result<Output, String> {
        unsafe {
            let desc = AudioComponentDescription {
                componentType: kAudioUnitType_Output,
                componentSubType: kAudioUnitSubType_DefaultOutput,
                componentManufacturer: kAudioUnitManufacturer_Apple,
                componentFlags: 0,
                componentFlagsMask: 0,
            };
            let comp = AudioComponentFindNext(ptr::null_mut(), &desc);
            if comp.is_null() {
                return Err("no default output".into());
            }
            let mut unit: AudioUnit = ptr::null_mut();
            let st = AudioComponentInstanceNew(comp, &mut unit);
            if st != 0 || unit.is_null() {
                return Err(format!("no output unit ({st})"));
            }
            let fmt = AudioStreamBasicDescription {
                mSampleRate: rate as f64,
                mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
                mBytesPerPacket: 2 * channels,
                mFramesPerPacket: 1,
                mBytesPerFrame: 2 * channels,
                mChannelsPerFrame: channels,
                mBitsPerChannel: 16,
                mReserved: 0,
            };
            let buffer_frames = rate * BUFFER_MS / 1000;
            // Twice the buffer: the audio thread never fills past `buffer_frames`, so the writer never laps the reader.
            let slots = (0..buffer_frames as usize * channels as usize * 2).map(|_| AtomicI16::new(0)).collect();
            let ring = Box::into_raw(Box::new(Ring { slots, head: AtomicUsize::new(0), tail: AtomicUsize::new(0), channels: channels as usize }));
            let cb = AURenderCallbackStruct { inputProc: render, inputProcRefCon: ring as *mut c_void };
            let fail = |what: &str, st: i32| {
                AudioComponentInstanceDispose(unit);
                drop(Box::from_raw(ring));
                format!("{what} ({st})")
            };
            let st = AudioUnitSetProperty(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &fmt as *const _ as *const c_void, std::mem::size_of_val(&fmt) as u32);
            if st != 0 {
                return Err(fail("format refused", st));
            }
            let st = AudioUnitSetProperty(unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb as *const _ as *const c_void, std::mem::size_of_val(&cb) as u32);
            if st != 0 {
                return Err(fail("no render callback", st));
            }
            let st = AudioUnitInitialize(unit);
            if st != 0 {
                return Err(fail("output didn't initialise", st));
            }
            let st = AudioOutputUnitStart(unit);
            if st != 0 {
                AudioUnitUninitialize(unit);
                return Err(fail("output didn't start", st));
            }
            Ok(Output { unit, ring, buffer_frames, rate, channels, scratch: Mutex::new(Vec::new()) })
        }
    }

    fn ring(&self) -> &Ring { unsafe { &*self.ring } }

    /// Frames in the buffer not played yet (the unit is never "gone": it follows the default device).
    pub(crate) fn padding(&self) -> Option<u32> { Some((self.ring().queued() / self.channels as usize) as u32) }

    /// Hand the output `frames` more: `fill` writes them (interleaved) and says whether they're all silence.
    pub(crate) fn write(&self, frames: u32, fill: impl FnOnce(&mut [i16]) -> bool) -> Result<(), ()> {
        let mut tmp = self.scratch.lock().unwrap();
        tmp.clear();
        tmp.resize(frames as usize * self.channels as usize, 0);
        fill(&mut tmp);
        let ring = self.ring();
        let len = ring.slots.len();
        let tail = ring.tail.load(Ordering::Relaxed);
        // (Never more than the free room: anything past it would overwrite samples not played yet.)
        let n = tmp.len().min(len - ring.queued());
        for (i, s) in tmp[..n].iter().enumerate() {
            ring.slots[(tail + i) % len].store(*s, Ordering::Relaxed);
        }
        ring.tail.store(tail + n, Ordering::Release);
        Ok(())
    }

    /// Drop what the buffer holds (a flush) and carry on.
    pub(crate) fn restart(&self) {
        let ring = self.ring();
        ring.head.store(ring.tail.load(Ordering::Relaxed), Ordering::Release);
    }

    pub(crate) fn stop(&self) {
        unsafe { AudioOutputUnitStop(self.unit) };
    }

    /// Never: the default output unit moves to a new default device by itself.
    pub(crate) fn moved(&self) -> bool { false }
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            AudioOutputUnitStop(self.unit);
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
            drop(Box::from_raw(self.ring as *mut Ring));
        }
    }
}
