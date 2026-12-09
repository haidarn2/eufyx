//! The player's logic (Android's PlayerController.kt): one view where the right edge of today's timeline is live and
//! everything left of it is the recordings. Which stream runs, the day being browsed, autoplay, seeking, switching
//! between live and a recording without the picture going blank (the outgoing stream stays on screen until the
//! incoming one has a picture: [`StreamPlayer::handover`]), reconnecting, and the live edge.
//!
//! Owned by the UI thread: [`Controller::tick`] runs each frame (timers are deadlines, background answers arrive on a
//! channel), and the screen calls its actions.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::NaiveDate;
use eufy_core::{Backend, CameraSetting, CameraState, Device, Lens, MediaSink, PropValue, PtzOp, RecordedEvent, StreamHandle};
use eufy_media::{Phase, PlayerState, StreamPlayer};

pub use crate::player_ui::PlayerScreen;
use crate::model::Model;
use crate::realtime::{ClipHandle, RealtimeSink};
use crate::rt::{self, Job, Tx};
use crate::util::{self, clock12, day_label, now_ms, DAY};

/// How long a switch between live and a recording may go without a picture before it's started afresh.
const SWITCH_TIMEOUT: Duration = Duration::from_secs(10);
/// A gap after the last saved 24/7 footage longer than this is a gap in the recording, not footage being saved.
pub const PENDING_MAX_S: i32 = 15 * 60;
/// The today watcher's beat (events every 60 s; ranges see [RANGES_EVERY]).
const TODAY_TICK: Duration = Duration::from_secs(5);
/// The live-edge range poll: at most this often, and only near the live edge.
const RANGES_EVERY: Duration = Duration::from_secs(30);
/// "Near the live edge": within this of the end of the saved footage (seconds).
const EDGE_NEAR_S: i32 = 10 * 60;

pub fn pending_message(gap: i32) -> String { format!("Still being saved · ready in {}", if gap <= 120 { "about a minute" } else { "a few minutes" }) }

/// One day's 24/7 footage and events, in seconds of that day.
#[derive(Clone, Default, PartialEq)]
pub struct DaySpan {
    pub ranges: Vec<(i32, i32)>,
    pub events: Vec<RecordedEvent>,
}

#[derive(Clone, Debug, PartialEq)]
enum Autoplay {
    Start,
    Latest,
    Event(String),
    /// From outside: a moment (unix seconds).
    At(i64),
    /// The timeline's resting place on a day just scrolled into.
    SeekAt(i32),
}

enum PMsg {
    Day { token: u64, day: NaiveDate, events: Result<Vec<RecordedEvent>, String>, ranges: Result<Vec<(i32, i32)>, String> },
    Adjacent { day: NaiveDate, prev: Option<DaySpan>, next: Option<DaySpan> },
    Ranges { day: NaiveDate, ranges: Vec<(i32, i32)>, then: RangesThen },
    EventsFresh { day: NaiveDate, events: Vec<RecordedEvent> },
    LatestDay { day: Option<NaiveDate> },
    Switch { seq: u64, ok: bool },
    /// The recording looked for at `at` (unix seconds) is listed now: play it.
    EventFound { day: NaiveDate, at: i64, events: Vec<RecordedEvent> },
    /// The recording looked for at `at` didn't turn up.
    EventNotFound { at: i64 },
    PresetSaved { slot: i32, ok: bool },
    /// A preset was reached at this zoom (its saved one).
    PresetZoom(i32),
    /// A PTZ move went (true: turned away from home) or it went home (false).
    PtzAway(bool),
    /// A message that goes away by itself (a PTZ error).
    Flash(String),
    /// A notice from the camera (`{cmd, payload}` on its channel).
    Notice { id: u16, cmd: i32, payload: String },
    NightVisionFailed { prev: Option<i64>, err: String },
    /// The live view resolution setting, read when the menu opens.
    Resolution(CameraSetting),
    ResolutionFailed { prev: CameraSetting, err: String },
}

#[derive(Clone, Copy, PartialEq)]
enum RangesThen {
    Nothing,
    /// The catch-up check: carry on into newly saved footage from `pos`, or go live.
    CatchUp(i32),
}

pub struct Controller {
    pub sn: String,
    pub player: StreamPlayer,
    backend: Arc<Backend>,
    tx: Tx<PMsg>,
    rx: std::sync::mpsc::Receiver<PMsg>,
    pub device: Option<Device>,
    continuous: bool,
    /// "live" (the live edge) or "playback" (a recording, behind live).
    pub tab: &'static str,
    pub hint: Option<String>,
    hint_until: Option<Instant>,
    /// A switch between kinds of stream under way: "live" | "cont" | "clip" until its first picture.
    pub pending: Option<&'static str>,
    on_screen: Option<&'static str>,
    switch_seq: u64,
    switch_deadline: Option<(u64, &'static str, Instant)>,
    pub lens: String,
    pub muted: bool,
    pub message: Option<String>,
    pub route: Option<String>,
    route_at: Instant,
    pub night_vision: Option<i64>,
    /// The live view resolution setting (eufy's options for this model), read when the menu opens; None: none.
    pub resolution: Option<CameraSetting>,
    // ---- playback ----
    pub day: NaiveDate,
    pub ranges: Vec<(i32, i32)>,
    pub events: Vec<RecordedEvent>,
    pub prev_day: Option<DaySpan>,
    pub next_day: Option<DaySpan>,
    pub loading: bool,
    /// None | "cont" | "clip"
    pub mode: Option<&'static str>,
    pub clip: Option<RecordedEvent>,
    /// The event just clicked in a list: highlighted at once, before its picture arrives (None once it has, or
    /// after going elsewhere).
    pub picked: Option<String>,
    pub paused: bool,
    pub speed: i32,
    /// Timeline zoom: seconds shown across its width.
    pub span: f32,
    pub clip_end: String,
    autoplay: Option<Autoplay>,
    load_token: u64,
    load_job: Job,
    adjacent_job: Job,
    loaded_day: Option<NaiveDate>,
    /// Live starting: today's day loads after its first picture (or 4 s).
    today_wait: Option<(NaiveDate, Instant)>,
    retries: VecDeque<i64>,
    retry_at: Option<Instant>,
    pub recoveries: u32,
    last_recovery: Option<Instant>,
    stall_note_at: Option<Instant>,
    resume_at: Option<i32>,
    resume_paused: bool,
    backgrounded: bool,
    target_ms: i64,
    target_hold: bool,
    /// A notification's moment (unix seconds) whose recording is being looked for (see `wait_for_event_at`).
    waiting_for_event: Option<i64>,
    wait_job: Job,
    cont_recoveries: VecDeque<i64>,
    cont_recover_at: i64,
    cont_recover_pending: Option<(i32, Instant, i64, NaiveDate)>,
    clip_end_pending: Option<(String, Instant)>,
    last_phase: Phase,
    check_at: Instant,
    today_tick: Instant,
    today_ticks: u32,
    /// When the 24/7 ranges were last asked for (the live-edge poll waits 30 s from it).
    ranges_asked: Option<Instant>,
    catch_up_busy: bool,
    pub crosshair: String,
    pub aim_sent: u32,
    pub ptz_zoom: i32,
    /// `ptz_zoom` is what the camera reported (6203) or we set since, not just the last value saved here.
    zoom_known: bool,
    zoom_send: Option<(i32, Instant)>,
    /// Preset slots being saved / just saved: slot → (0 saving, 1 saved, 2 failed, since).
    pub preset_state: std::collections::HashMap<i32, (u8, Instant)>,
    /// Slots saved since last asked (their pictures are read again: see `take_saved_presets`).
    saved_presets: Vec<i32>,
    /// The PTZ lens is turned away from home, as far as this app knows: the camera can't be asked where it points,
    /// so this follows the moves made here (kept per camera across visits). Home clears it.
    pub ptz_away: bool,
    /// Opened at an event or a time: where playback is headed until it has a picture (the timeline shows it).
    aim_sec: Option<i32>,
    /// PTZ moves refused until then, and why ("still storing the preset", "calibrating"): as the web app does.
    move_lock: Option<(Instant, &'static str)>,
    /// The message that clears itself, and when (see `flash`).
    flash: Option<(String, Instant)>,
    /// A PTZ camera's notices (the zoom it reports) while the player is open.
    _notices: Option<eufy_core::NoticeWatch>,
}

fn ranges_of_day(rg: Vec<eufy_core::Range>, from: i64) -> Vec<(i32, i32)> {
    rg.into_iter().map(|r| (((r.start_sec - from).max(0)) as i32, ((r.end_sec - from) as i32).min(DAY))).filter(|r| r.1 > r.0).collect()
}

async fn fetch_ranges(b: &Backend, sn: &str, d: NaiveDate) -> Result<Vec<(i32, i32)>, String> {
    let from = util::day_start(d);
    let to = (from + DAY as i64).min(util::now_sec());
    if to <= from {
        return Ok(vec![]);
    }
    b.continuous_ranges(sn, from, to).await.map(|rg| ranges_of_day(rg, from)).map_err(|e| e.to_string())
}

impl Controller {
    pub fn new(m: &mut Model, media: &crate::app::Media, sn: &str) -> Controller {
        let player = StreamPlayer::new(media.gpu.clone());
        let muted = m.settings.muted();
        player.set_muted(muted);
        if std::env::var("EUFYX_SILENT").ok().as_deref() == Some("1") {
            player.set_volume(0.0);
        }
        let rp = media.repaint.clone();
        player.set_frame_callback(Some(Box::new(move || rp())));
        let (tx, rx) = rt::channel(&m.ctx);
        let device = m.device(sn).cloned();
        let nv = device.as_ref().and_then(|d| d.props.get("nightVision")).and_then(PropValue::as_i64);
        let now = Instant::now();
        // The PTZ lens's zoom as the camera reports it (6203): it can change without us (a preset, return-to-home,
        // the eufy app), so the rail follows the camera rather than what was last set here.
        let notices = device.as_ref().filter(|d| d.has_ptz()).map(|_| {
            let tx = tx.clone();
            m.backend.watch_notices(sn, Arc::new(move |id, cmd, p: &serde_json::Value| {
                tx.send(PMsg::Notice { id, cmd, payload: p.to_string() });
            }))
        });
        Controller {
            sn: sn.to_string(),
            player,
            backend: m.backend.clone(),
            tx,
            rx,
            device,
            continuous: m.records_continuously(sn),
            tab: "live",
            hint: None,
            hint_until: None,
            pending: None,
            on_screen: None,
            switch_seq: 0,
            switch_deadline: None,
            lens: m.settings.lens(sn),
            muted,
            message: None,
            route: None,
            route_at: now,
            night_vision: nv,
            resolution: None,
            day: util::today(),
            ranges: vec![],
            events: vec![],
            prev_day: None,
            next_day: None,
            loading: false,
            mode: None,
            clip: None,
            picked: None,
            paused: false,
            speed: m.settings.playback_speed(),
            span: 3.0 * 3600.0,
            clip_end: m.settings.clip_end(),
            autoplay: None,
            load_token: 0,
            load_job: Job::default(),
            adjacent_job: Job::default(),
            loaded_day: None,
            today_wait: None,
            retries: VecDeque::new(),
            retry_at: None,
            recoveries: 0,
            last_recovery: None,
            stall_note_at: None,
            resume_at: None,
            resume_paused: false,
            backgrounded: false,
            target_ms: 0,
            target_hold: false,
            waiting_for_event: None,
            wait_job: Job::default(),
            cont_recoveries: VecDeque::new(),
            cont_recover_at: 0,
            cont_recover_pending: None,
            clip_end_pending: None,
            last_phase: Phase::Idle,
            check_at: now,
            today_tick: now + TODAY_TICK,
            today_ticks: 0,
            ranges_asked: None,
            catch_up_busy: false,
            crosshair: m.settings.crosshair(),
            aim_sent: 0,
            ptz_zoom: m.settings.ptz_zoom(sn).clamp(1, 8),
            zoom_known: false,
            zoom_send: None,
            preset_state: Default::default(),
            saved_presets: Vec::new(),
            ptz_away: m.settings.ptz_away(sn),
            aim_sec: None,
            move_lock: None,
            flash: None,
            _notices: notices,
        }
    }

    pub fn backend(&self) -> &Arc<Backend> { &self.backend }

    /// Refuse PTZ moves for `secs` (the camera is storing a preset, or calibrating).
    pub fn lock_moves(&mut self, secs: u64, reason: &'static str) { self.move_lock = Some((Instant::now() + Duration::from_secs(secs), reason)); }
    pub fn unlock_moves(&mut self) { self.move_lock = None; }

    /// A move is refused now (and says why).
    fn moves_locked(&mut self) -> bool {
        match self.move_lock {
            Some((until, why)) if Instant::now() < until => {
                let left = until.saturating_duration_since(Instant::now()).as_secs() + 1;
                self.flash(format!("Hold still: the camera is {why} ({left} s)…"), 3);
                true
            }
            _ => false,
        }
    }

    pub fn state(&self) -> PlayerState { self.player.state() }

    pub fn link_stats(&self) -> Option<eufy_core::LinkStats> { self.backend.link_stats(&self.sn) }

    /// Live can be shown: the camera is on.
    pub fn can_live(&self) -> bool { self.device.as_ref().map(|d| d.state() == CameraState::On).unwrap_or(true) }
    pub fn has_ptz(&self) -> bool { self.device.as_ref().map(|d| d.has_ptz()).unwrap_or(false) }
    /// Playback as a day timeline (24/7 footage to scrub through), else the day's events as clips.
    pub fn timeline_view(&self) -> bool { self.continuous || !self.ranges.is_empty() }

    pub fn day_start_sec(&self) -> i64 { util::day_start(self.day) }
    pub fn is_today(&self) -> bool { self.day == util::today() }
    pub fn covered(&self, sec: i32) -> bool { self.ranges.iter().any(|r| sec >= r.0 && sec < r.1) }
    pub fn now_sec(&self, now_ms: i64) -> i32 { ((now_ms / 1000) - self.day_start_sec()) as i32 }

    /// Today, recording 24/7: where the stretch the HomeBase hasn't saved yet starts (it runs to now).
    pub fn pending_from(&self, now: i32) -> Option<i32> {
        if !self.is_today() {
            return None;
        }
        let end = self.ranges.last()?.1;
        (0..=PENDING_MAX_S).contains(&(now - end)).then_some(end)
    }

    /// Where the recording being shown is (seconds of the day): the picture's time, or mid-switch, where it's going.
    pub fn head_sec(&self, st: &PlayerState) -> Option<i32> {
        if st.handing_over && self.pending == Some("clip") {
            if let Some(c) = &self.clip {
                return Some(c.start_sec);
            }
        }
        // A 24/7 seek under way: where it's going, until its picture is up. Not the position: right after a switch
        // from live that's still the live picture's time (now), and the timeline would flick to live and back.
        if (self.mode == Some("cont") || (st.handing_over && self.pending == Some("cont"))) && self.pending != Some("clip") {
            if let Some(s) = st.seeking_to {
                return Some(((s / 1000) - self.day_start_sec()) as i32);
            }
        }
        // No picture yet (an event or a time just opened, the day still loading): where it's headed, not "now".
        self.playhead_sec(st.position_ms).or_else(|| st.seeking_to.map(|s| ((s / 1000) - self.day_start_sec()) as i32)).or(self.aim_sec)
    }

    /// How far behind live the picture is (seconds), today; None when live or on another day.
    pub fn behind_sec(&self, st: &PlayerState, now_ms: i64) -> Option<i32> {
        if self.tab == "live" || !self.is_today() {
            return None;
        }
        let at = st.seeking_to.map(|s| ((s / 1000) - self.day_start_sec()) as i32).or_else(|| self.head_sec(st))?;
        Some((self.now_sec(now_ms) - at).max(0))
    }

    /// Show a message about something passing (a refused move, a PTZ error) that clears itself: over live nothing
    /// else would take it down until the stream changed.
    fn flash(&mut self, s: String, secs: u64) {
        self.flash = Some((s.clone(), Instant::now() + Duration::from_secs(secs)));
        self.message = Some(s);
    }

    pub fn show_hint(&mut self, s: impl Into<String>) {
        self.hint = Some(s.into());
        self.hint_until = Some(Instant::now() + Duration::from_millis(3500));
    }

    /// `at`: opened at a moment (unix seconds, a notification): playback there.
    pub fn open(&mut self, m: &mut Model, start_tab: &str, event: Option<RecordedEvent>, at: Option<i64>) {
        m.player_open.store(true, std::sync::atomic::Ordering::Relaxed);
        self.route = self.backend.route(&self.sn);
        if let Some(at) = at {
            self.show_playback_at(at)
        } else if start_tab == "playback" {
            self.show_playback(event)
        } else {
            self.show_live()
        }
    }

    pub fn close(&mut self, m: &mut Model) {
        m.player_open.store(false, std::sync::atomic::Ordering::Relaxed);
        self.stop_playback();
        self.player.set_frame_callback(None);
    }

    /// Minimised: stop streaming (remember where playback was).
    pub fn on_background(&mut self) {
        if self.backgrounded {
            return;
        }
        self.backgrounded = true;
        self.resume_at = if self.tab == "playback" {
            let st = self.state();
            let headed = st.seeking_to.map(|s| ((s / 1000) - self.day_start_sec()) as i32);
            (if st.handing_over { headed } else { None }).or_else(|| self.playhead_sec(st.position_ms)).or(headed).or(self.resume_at)
        } else {
            None
        };
        self.resume_paused = self.tab == "playback" && self.paused;
        // Still looking for a notification's recording: look again when back in front.
        if let Some(at) = self.waiting_for_event {
            self.autoplay = Some(Autoplay::At(at));
        }
        self.stop_playback();
    }

    /// Back in front: live picks up again, playback continues where it was.
    pub fn on_foreground(&mut self, _m: &mut Model) {
        if !self.backgrounded {
            return;
        }
        self.backgrounded = false;
        if self.tab == "live" {
            return self.show_live();
        }
        if self.autoplay.is_some() {
            if !self.loading {
                self.maybe_autoplay();
            }
            return;
        }
        let Some(sec) = self.resume_at else { return };
        let clip_there = self.events.iter().find(|e| sec >= e.start_sec && sec <= e.end_sec).cloned();
        if self.covered(sec) {
            self.seek_to(sec, self.resume_paused)
        } else if let Some(c) = clip_there {
            self.play_clip(c)
        } else if self.can_live() && self.pending_from(self.now_sec(now_ms())).map(|p| sec >= p).unwrap_or(false) {
            self.show_live()
        }
    }

    // ---- live -------------------------------------------------------------------------------------------

    /// Live from scratch.
    pub fn show_live(&mut self) {
        self.stop_playback();
        self.tab = "live";
        self.message = None;
        self.retries.clear();
        self.retry_at = None;
        self.start_live();
        self.show_today(true);
    }

    /// To the live edge from wherever the view is (the recording stays until live has a picture). `band`: asked
    /// for a moment in the stretch not saved yet.
    pub fn go_live(&mut self, band: bool) {
        self.picked = None;
        if !self.can_live() {
            let off = self.device.as_ref().map(|d| d.state() == CameraState::Offline).unwrap_or(false);
            self.message = Some(if off { "Live isn't available: the camera is offline." } else { "Live isn't available: the camera is off." }.into());
            return;
        }
        if band {
            if let Some(p) = self.pending_from(self.now_sec(now_ms())) {
                let gap = self.now_sec(now_ms()) - p;
                self.show_hint(pending_message(gap));
            }
        }
        let st = self.state();
        if self.tab == "live" {
            // Already live: after a failure, try again.
            if self.pending.is_none() && matches!(st.phase, Phase::Error | Phase::Ended | Phase::Idle) {
                self.show_live();
            }
            return;
        }
        self.message = None;
        self.retries.clear();
        self.tab = "live";
        self.mode = None;
        self.clip = None;
        self.paused = false;
        self.resume_at = None;
        self.autoplay = None;
        if self.waiting_for_event.is_some() {
            self.stop_waiting();
            self.message = None;
        }
        self.show_today(false);
        if self.on_screen == Some("live") && st.handing_over {
            self.cancel_switch();
        } else if self.has_picture(&st) {
            let (b, sn, lens) = (self.backend.clone(), self.sn.clone(), self.live_lens());
            self.switch_stream("live", 1, None, Box::new(move |sink| b.live(&sn, sink, true, lens)));
        } else {
            self.start_live();
        }
    }

    fn start_live(&mut self) {
        let (b, sn, lens) = (self.backend.clone(), self.sn.clone(), self.live_lens());
        self.direct("live");
        self.player.play(1, None, move |sink| b.live(&sn, sink, true, lens));
    }

    /// A fresh live stream taking over (a stall): the picture stays meanwhile.
    fn live_handover(&mut self) {
        self.switch_seq += 1;
        self.pending = None;
        self.on_screen = Some("live");
        let (b, sn, lens) = (self.backend.clone(), self.sn.clone(), self.live_lens());
        self.player.handover(None, None, None, move |sink| b.live(&sn, sink, true, lens));
    }

    fn has_picture(&self, st: &PlayerState) -> bool { self.on_screen.is_some() && st.width > 0 && matches!(st.phase, Phase::Playing | Phase::Ended) }

    fn direct(&mut self, kind: &'static str) {
        self.switch_seq += 1;
        self.switch_deadline = None;
        self.pending = None;
        self.on_screen = Some(kind);
    }

    fn cancel_switch(&mut self) {
        self.switch_seq += 1;
        self.switch_deadline = None;
        self.pending = None;
        self.player.cancel_handover();
    }

    /// Make before break: open `kind` beside the stream on screen; switch on its first picture; if it fails (or
    /// shows nothing for a while) start it the plain way.
    fn switch_stream(&mut self, kind: &'static str, speed: i32, seeking_to: Option<i64>, open: Box<dyn FnOnce(Arc<dyn MediaSink>) -> Box<dyn StreamHandle> + Send>) {
        self.switch_seq += 1;
        let seq = self.switch_seq;
        self.pending = Some(kind);
        self.switch_deadline = Some((seq, kind, Instant::now() + SWITCH_TIMEOUT));
        let tx = self.tx.clone();
        self.player.handover(Some(speed), seeking_to, Some(Box::new(move |ok| tx.send(PMsg::Switch { seq, ok }))), open);
    }

    /// The switch didn't work out: start `kind` the plain way.
    fn fallback(&mut self, kind: &'static str) {
        match kind {
            "live" => self.start_live(),
            "cont" => {
                let (at, hold, speed, muted) = (self.target_ms, self.target_hold, self.speed, self.muted);
                let (b, sn) = (self.backend.clone(), self.sn.clone());
                self.direct("cont");
                self.player.play(speed, Some(at), move |sink| {
                    let h = b.playback(&sn, at / 1000, sink, speed, !muted);
                    if hold {
                        h.seek(at, true);
                    }
                    h
                });
            }
            "clip" => {
                if let Some(c) = self.clip.clone() {
                    self.direct("clip");
                    let open = self.clip_opener(&c);
                    self.player.play(1, None, open);
                }
            }
            _ => {}
        }
    }

    fn show_today(&mut self, after_picture: bool) {
        let today = util::today();
        if self.day == today && self.loaded_day == Some(today) {
            return;
        }
        self.today_wait = None;
        self.day = today;
        self.autoplay = None;
        self.loaded_day = Some(today);
        if !after_picture {
            return self.load_day(None, false);
        }
        self.ranges.clear();
        self.events.clear();
        self.prev_day = None;
        self.next_day = None;
        // Live gets the link to itself until its first picture (or a few seconds).
        self.today_wait = Some((today, Instant::now() + Duration::from_secs(4)));
    }

    pub fn toggle_mute(&mut self, m: &mut Model) {
        self.muted = !self.muted;
        m.settings.set_muted(self.muted);
        self.player.set_audio(!self.muted);
    }

    /// A dual-lens camera whose live stream takes a lens (the S4).
    pub fn dual_lens(&self) -> bool { self.device.as_ref().map(|d| d.dual_lens()).unwrap_or(false) }

    /// The lens live asks the camera for (ignored by cameras other than the S4).
    fn live_lens(&self) -> Lens { Lens::from_id(&self.lens) }

    /// Live on the S4 the lens is the stream's: a new choice restarts it (make before break: the picture on screen
    /// stays until the new one's first frame). Recordings hold both lenses; there it's only which part is shown.
    pub fn choose_lens(&mut self, m: &mut Model, v: &str) {
        let changed = self.lens != v;
        self.lens = v.to_string();
        m.settings.set_lens(&self.sn, v);
        if !changed || self.tab != "live" || !self.dual_lens() || self.backgrounded || self.on_screen != Some("live") {
            return;
        }
        let st = self.state();
        if self.has_picture(&st) || st.handing_over {
            self.live_handover();
        } else if self.pending.is_none() {
            self.start_live();
        }
    }

    pub fn choose_crosshair(&mut self, m: &mut Model, v: &str) {
        self.crosshair = v.to_string();
        m.settings.set_crosshair(v);
    }

    // ---- PTZ: only ever from the user's own input -------------------------------------------------------------

    /// Turn the PTZ lens to (x, y), 0..1 of the wide lens.
    pub fn aim_at(&mut self, x: f32, y: f32) {
        if self.moves_locked() {
            return;
        }
        self.aim_sent += 1;
        self.ptz(PtzOp::Aim((x as f64).clamp(0.0, 1.0), (y as f64).clamp(0.0, 1.0)));
    }

    /// Save the current position into preset slot `i` (the user's long press).
    pub fn save_preset(&mut self, i: i32) {
        if self.moves_locked() {
            return;
        }
        self.preset_state.insert(i, (0, Instant::now()));
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            let r = b.ptz(&sn, PtzOp::SavePreset(i)).await;
            if let Err(e) = &r {
                tx.send(PMsg::Flash(format!("Couldn't save preset {}: {e}", i + 1)));
            }
            tx.send(PMsg::PresetSaved { slot: i, ok: r.is_ok() });
        });
    }

    /// Shown at once; sent once the clicks pause (150 ms), so quick clicks make one move.
    pub fn zoom_ptz(&mut self, m: &mut Model, level: i32) {
        let z = level.clamp(1, 8);
        if z == self.ptz_zoom {
            return;
        }
        self.ptz_zoom = z;
        m.settings.set_ptz_zoom(&self.sn, z);
        self.zoom_send = Some((z, Instant::now() + Duration::from_millis(150)));
    }

    /// A preset (None: home): the camera moves there and takes the zoom it was saved with; the zoom rail follows.
    /// False when moves are on hold.
    /// A favourite or a delete made from an event row: the same in this player's own list.
    pub fn apply_edit(&mut self, c: &crate::event_edit::Change) {
        use crate::event_edit::Change;
        match c {
            Change::Favorite { sn, id, on } if *sn == self.sn => {
                for e in self.events.iter_mut().chain(self.clip.iter_mut()).filter(|e| e.id == *id) {
                    e.favorite = *on;
                }
            }
            Change::Removed { sn, ids } if *sn == self.sn => self.events.retain(|e| !ids.contains(&e.id)),
            _ => {}
        }
    }

    pub fn go_to_preset(&mut self, preset: Option<i32>) -> bool { self.go_to_preset_then(preset, None) }

    /// The same; `done` hears whether the camera took the move (for a step that must only follow a move that went).
    pub fn go_to_preset_then(&mut self, preset: Option<i32>, done: Option<tokio::sync::oneshot::Sender<bool>>) -> bool {
        if self.moves_locked() {
            return false;
        }
        self.zoom_send = None;
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        let current = self.zoom_known.then_some(self.ptz_zoom);
        rt::spawn(async move {
            let r = b.go_to_preset(&sn, preset, current).await;
            if let Some(d) = done {
                let _ = d.send(r.is_ok());
            }
            match r {
                Ok(z) => {
                    tx.send(PMsg::PresetZoom(z));
                    tx.send(PMsg::PtzAway(preset.is_some()));
                }
                Err(e) => tx.send(PMsg::Flash(format!("PTZ: {e}"))),
            }
        });
        true
    }

    /// Remember whether the PTZ lens is away from home (the floating Home button shows while it is).
    pub fn mark_ptz_away(&mut self, m: &mut Model, away: bool) {
        if self.ptz_away != away {
            self.ptz_away = away;
            m.settings.set_ptz_away(&self.sn, away);
        }
    }

    /// The preset slots saved since the last call (the pad reads their new pictures).
    pub fn take_saved_presets(&mut self) -> Vec<i32> { std::mem::take(&mut self.saved_presets) }

    pub fn ptz(&mut self, op: PtzOp) {
        let moves = matches!(op, PtzOp::Move(_) | PtzOp::Aim(..) | PtzOp::Preview(_) | PtzOp::Home | PtzOp::CruiseOnce | PtzOp::LookAround);
        if moves && self.moves_locked() {
            return;
        }
        // Where it points afterwards, once the camera took it: a turn of any kind leaves home, home is home.
        let away = match op {
            PtzOp::Move(_) | PtzOp::Aim(..) | PtzOp::Preview(_) | PtzOp::CruiseOnce | PtzOp::LookAround => Some(true),
            PtzOp::Home => Some(false),
            _ => None,
        };
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            match b.ptz(&sn, op).await {
                Ok(()) => {
                    if let Some(a) = away {
                        tx.send(PMsg::PtzAway(a));
                    }
                }
                Err(e) => tx.send(PMsg::Flash(format!("PTZ: {e}"))),
            }
        });
    }

    pub fn set_night_vision(&mut self, v: i64) {
        let prev = self.night_vision;
        self.night_vision = Some(v);
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            if let Err(e) = b.set_property(&sn, "nightVision", PropValue::Int(v)).await {
                tx.send(PMsg::NightVisionFailed { prev, err: e.to_string() });
            }
        });
    }

    /// Read the live view resolution setting (when the menu opens).
    pub fn load_resolution(&self) {
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            if let Ok(Some(s)) = b.camera_settings(&sn, false).await {
                if let Some(r) = s.settings.into_iter().find(|x| x.key == "liveResolution") { tx.send(PMsg::Resolution(r)); }
            }
        });
    }

    /// Only on the user's pick in the menu; the stream adapts on its own (eufy's app doesn't restart it either).
    pub fn set_resolution(&mut self, v: i64) {
        let Some(prev) = self.resolution.clone() else { return };
        if let Some(r) = &mut self.resolution { r.value = Some(v); }
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        rt::spawn(async move {
            if let Err(e) = b.set_camera_setting(&sn, "liveResolution", v).await {
                tx.send(PMsg::ResolutionFailed { prev, err: e.to_string() });
            }
        });
    }

    // ---- playback --------------------------------------------------------------------------------------------

    pub fn show_playback(&mut self, event: Option<RecordedEvent>) {
        self.stop_playback();
        self.resume_at = None;
        self.tab = "playback";
        self.message = None;
        self.day = event.as_ref().and_then(|e| util::parse_day(&e.start)).unwrap_or_else(util::today);
        self.aim_sec = event.as_ref().map(|e| e.start_sec);
        self.autoplay = Some(event.as_ref().map(|e| Autoplay::Event(e.id.clone())).unwrap_or(Autoplay::Start));
        self.span = if event.is_some() { 1800.0 } else { 3.0 * 3600.0 };
        self.load_day(None, false);
    }

    /// Playback at a moment (unix seconds): the event that starts there, else the 24/7 footage.
    pub fn show_playback_at(&mut self, at_sec: i64) {
        self.stop_playback();
        self.resume_at = None;
        self.tab = "playback";
        self.message = None;
        self.day = eufy_core::home_time::date(at_sec);
        self.aim_sec = Some((at_sec - self.day_start_sec()) as i32);
        self.autoplay = Some(Autoplay::At(at_sec));
        self.span = 1800.0;
        self.load_day(None, false);
    }

    /// Another day (the arrows): `latest` plays its latest recording.
    pub fn set_day(&mut self, d: NaiveDate, latest: bool) {
        if d > util::today() {
            return;
        }
        self.stop_playback();
        self.resume_at = None;
        self.tab = "playback";
        self.message = None;
        self.day = d;
        self.aim_sec = None;
        self.autoplay = latest.then_some(Autoplay::Latest);
        self.load_day(None, false);
    }

    fn load_adjacent(&mut self) {
        let d = self.day;
        let need_prev = self.prev_day.is_none();
        let need_next = self.next_day.is_none() && d < util::today();
        if !need_prev && !need_next {
            return;
        }
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        self.adjacent_job.set(rt::spawn(async move {
            let mut prev = None;
            let mut next = None;
            if need_prev {
                let p = d.pred_opt().unwrap();
                let rg = fetch_ranges(&b, &sn, p).await.unwrap_or_default();
                let ev = b.events(&sn, &util::day_string(p), false).await.unwrap_or_default();
                prev = Some(DaySpan { ranges: rg, events: ev });
                tx.send(PMsg::Adjacent { day: d, prev: prev.clone(), next: None });
            }
            if need_next {
                let n = d.succ_opt().unwrap();
                let rg = fetch_ranges(&b, &sn, n).await.unwrap_or_default();
                let ev = b.events(&sn, &util::day_string(n), false).await.unwrap_or_default();
                next = Some(DaySpan { ranges: rg, events: ev });
            }
            tx.send(PMsg::Adjacent { day: d, prev: None, next });
            let _ = prev;
        }));
    }

    /// The timeline came to rest in the day before or after: that day becomes the one shown, playing from there.
    fn cross_day(&mut self, sec: i32) {
        let forward = sec >= DAY;
        let d = if forward { self.day.succ_opt() } else { self.day.pred_opt() };
        let Some(d) = d else { return };
        if d > util::today() {
            return;
        }
        let at = if forward { sec - DAY } else { sec + DAY };
        let cur = DaySpan { ranges: std::mem::take(&mut self.ranges), events: std::mem::take(&mut self.events) };
        let adj = if forward { self.next_day.take() } else { self.prev_day.take() };
        self.resume_at = None;
        self.message = None;
        self.day = d;
        if forward {
            self.prev_day = Some(cur);
        } else {
            self.next_day = Some(cur);
        }
        self.aim_sec = Some(at);
        self.autoplay = Some(Autoplay::SeekAt(at));
        self.load_day(adj, true);
    }

    fn load_day(&mut self, prefill: Option<DaySpan>, keep_adjacent: bool) {
        self.load_job.cancel();
        self.ranges_asked = Some(Instant::now());
        self.today_wait = None;
        self.stop_waiting();
        let d = self.day;
        self.loaded_day = Some(d);
        self.loading = true;
        let pf = prefill.unwrap_or_default();
        self.ranges = pf.ranges;
        self.events = pf.events;
        if !keep_adjacent {
            self.prev_day = None;
            self.next_day = None;
        }
        self.load_token += 1;
        let token = self.load_token;
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        self.load_job.set(rt::spawn(async move {
            let b2 = b.clone();
            let sn2 = sn.clone();
            let day = util::day_string(d);
            let ev = rt::rt().spawn(async move { b2.events(&sn2, &day, false).await.map_err(|e| e.to_string()) });
            let ranges = fetch_ranges(&b, &sn, d).await;
            let events = ev.await.unwrap_or_else(|e| Err(e.to_string()));
            tx.send(PMsg::Day { token, day: d, events, ranges });
        }));
    }

    fn on_day(&mut self, m: &mut Model, events: Result<Vec<RecordedEvent>, String>, ranges: Result<Vec<(i32, i32)>, String>) {
        let both_failed = events.is_err() && ranges.is_err();
        self.ranges = ranges.clone().unwrap_or_default();
        if !self.ranges.is_empty() {
            m.learn_continuous(&self.sn, true);
            self.continuous = m.records_continuously(&self.sn);
        }
        self.events = events.clone().unwrap_or_default();
        self.loading = false;
        if both_failed || (events.is_err() && matches!(self.autoplay, Some(Autoplay::Event(_)))) {
            // A failed read isn't "nothing recorded" or "that event is gone": say so and stop here (no hunt through
            // other days over a link that isn't answering; picking the day again reads it again).
            self.autoplay = None;
            if self.tab == "playback" {
                self.message = Some(format!("Couldn't load this day: {}", events.err().unwrap_or_default()));
            }
            return;
        } else if self.events.is_empty() && self.ranges.is_empty() && self.autoplay.is_none() && self.tab == "playback" {
            self.message = Some("Nothing recorded on this day.".into());
        }
        self.maybe_autoplay();
        self.load_adjacent();
    }

    fn maybe_autoplay(&mut self) {
        if self.backgrounded {
            return;
        }
        let Some(a) = self.autoplay.take() else { return };
        // Went live meanwhile: only a day scrolled into still plays.
        if self.tab != "playback" && !matches!(a, Autoplay::SeekAt(_)) {
            return;
        }
        match a {
            Autoplay::SeekAt(s) => self.seek_near(s),
            Autoplay::Event(id) => match self.events.iter().find(|e| e.id == id).cloned() {
                Some(e) => self.play_event(e),
                None => self.message = Some("That event isn't on the HomeBase any more.".into()),
            },
            Autoplay::Latest => {
                if let Some(e) = self.events.last().cloned() {
                    self.play_event(e)
                } else if let Some(r) = self.ranges.last().copied() {
                    self.seek_to(r.0.max(r.1 - 60), false)
                }
            }
            Autoplay::At(at) => {
                let rel = (at - self.day_start_sec()) as i32;
                let e = self.events.iter().filter(|e| (e.start_sec - rel).abs() <= 90).min_by_key(|e| (e.start_sec - rel).abs()).cloned();
                let sec = (rel - 10).max(0);
                if let Some(e) = e {
                    self.play_event(e)
                } else if self.timeline_view() && self.covered(sec) {
                    self.seek_to(sec, false)
                } else {
                    self.wait_for_event_at(at)
                }
            }
            Autoplay::Start => {
                if !self.ranges.is_empty() && self.is_today() {
                    // Today: start ~10 minutes ago (or 10 minutes before the end of the footage before a gap).
                    let t = self.now_sec(now_ms()) - 600;
                    let r = self.ranges.iter().rev().find(|r| r.0 <= t).copied();
                    let at = match r {
                        None => self.ranges[0].0,
                        Some(r) if t < r.1 => t,
                        Some(r) => r.0.max(r.1 - 600),
                    };
                    self.seek_to(at, false)
                } else if let Some(r) = self.ranges.first().copied() {
                    self.seek_to(r.0, false)
                } else if !self.events.is_empty() {
                    // Clips start from the newest, a 24/7 camera's day from its first event.
                    let e = if self.timeline_view() { self.events[0].clone() } else { self.events.last().unwrap().clone() };
                    self.play_clip(e)
                } else {
                    self.find_latest_day()
                }
            }
        }
    }

    /// A recording looked for (from a moment given from outside): read the day again a few times.
    fn wait_for_event_at(&mut self, at_sec: i64) {
        self.message = Some("Finding the recording…".into());
        self.waiting_for_event = Some(at_sec);
        let (b, sn, tx, d, start) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), self.day, self.day_start_sec());
        self.wait_job.set(rt::spawn(async move {
            for k in 0..6 {
                if k > 0 {
                    rt::sleep_ms(3000).await;
                }
                if let Ok(fresh) = b.events(&sn, &util::day_string(d), true).await {
                    let rel = (at_sec - start) as i32;
                    if fresh.iter().any(|e| (e.start_sec - rel).abs() <= 90) {
                        tx.send(PMsg::EventFound { day: d, at: at_sec, events: fresh });
                        return;
                    }
                    tx.send(PMsg::EventsFresh { day: d, events: fresh });
                }
            }
            tx.send(PMsg::EventNotFound { at: at_sec });
        }));
    }

    /// Stop looking for a notification's recording (another day, another recording, or the player closing).
    fn stop_waiting(&mut self) {
        self.wait_job.cancel();
        self.waiting_for_event = None;
    }

    fn find_latest_day(&mut self) {
        let (b, sn, tx) = (self.backend.clone(), self.sn.clone(), self.tx.clone());
        self.load_job.set(rt::spawn(async move {
            for i in 1..=14 {
                let d = util::today() - chrono::Duration::days(i);
                if let Ok(ev) = b.events(&sn, &util::day_string(d), false).await {
                    if !ev.is_empty() {
                        tx.send(PMsg::LatestDay { day: Some(d) });
                        return;
                    }
                }
            }
            tx.send(PMsg::LatestDay { day: None });
        }));
    }

    /// Seconds since midnight of the picture on screen.
    pub fn playhead_sec(&self, position_ms: i64) -> Option<i32> {
        match self.mode {
            Some("cont") if position_ms > 0 => Some(((position_ms / 1000) - self.day_start_sec()) as i32),
            // Clip frames carry the recording's own clock: epoch ms from the HomeBase, else ms from the clip's start.
            Some("clip") => self.clip.as_ref().map(|c| if position_ms > 1_000_000_000_000 { ((position_ms / 1000) - self.day_start_sec()) as i32 } else { c.start_sec + (position_ms / 1000) as i32 }),
            _ => None,
        }
    }

    pub fn tap(&mut self, sec: i32) {
        self.picked = None;
        self.stop_waiting();
        if !self.is_today() || sec < self.now_sec(now_ms()) {
            if self.covered(sec) {
                return self.seek_to(sec, false);
            }
            if let Some(e) = self.events.iter().find(|e| sec >= e.start_sec - 2 && sec <= e.end_sec).cloned() {
                return self.play_clip(e);
            }
            self.message = Some(format!("Nothing recorded at {}.", clock12(sec, false)));
        } else {
            self.message = Some("That hasn't happened yet.".into());
        }
    }

    pub fn play_event(&mut self, e: RecordedEvent) {
        self.picked = Some(e.id.clone());
        if self.covered(e.start_sec) {
            self.seek_to(e.start_sec - 2, false)
        } else {
            self.play_clip(e)
        }
    }

    /// 24/7 from `sec` of the day: in the running stream if there is one, else a new one (from live: opened beside
    /// it). Today, in the stretch not saved yet: live.
    pub fn seek_to(&mut self, sec: i32, hold: bool) {
        self.autoplay = None;
        self.stop_waiting();
        self.aim_sec = Some(sec);
        if self.can_live() {
            if let Some(p) = self.pending_from(self.now_sec(now_ms())) {
                if sec >= p {
                    return self.go_live(true);
                }
            }
        }
        let ms = (self.day_start_sec() + sec.max(0) as i64) * 1000;
        self.message = None;
        // Paused by the user and now seeking to play: the stream is told to carry on too (as the web app does), or it
        // would show the one frame and stay paused under a button that says it's playing.
        let unpause = self.paused && !hold;
        self.paused = hold;
        let st = self.state();
        let streaming = matches!(st.phase, Phase::Playing | Phase::Connecting);
        self.tab = "playback";
        self.clip = None;
        self.target_ms = ms;
        self.target_hold = hold;
        if self.pending == Some("cont") && st.handing_over {
            self.mode = Some("cont");
            self.player.seek(ms, hold);
            return;
        }
        if self.on_screen == Some("cont") && streaming {
            if self.pending.is_some() {
                self.cancel_switch();
            }
            self.mode = Some("cont");
            if unpause {
                self.player.resume();
            }
            self.player.seek(ms, hold);
            return;
        }
        self.mode = Some("cont");
        let (b, sn, speed, muted) = (self.backend.clone(), self.sn.clone(), self.speed, self.muted);
        let open = move |sink: Arc<dyn MediaSink>| {
            let h = b.playback(&sn, ms / 1000, sink, speed, !muted);
            if hold {
                h.seek(ms, true);
            }
            h
        };
        if self.on_screen == Some("live") && self.has_picture(&st) {
            self.switch_stream("cont", speed, Some(ms), Box::new(open));
        } else {
            self.direct("cont");
            self.player.play(speed, Some(ms), open);
        }
    }

    fn clip_opener(&self, e: &RecordedEvent) -> impl FnOnce(Arc<dyn MediaSink>) -> Box<dyn StreamHandle> + Send + 'static {
        let (b, sn, id) = (self.backend.clone(), self.sn.clone(), e.id.clone());
        move |sink: Arc<dyn MediaSink>| {
            let rt = RealtimeSink::new(sink);
            let inner = b.event_playback(&sn, &id, rt.clone());
            Box::new(ClipHandle { rt, inner }) as Box<dyn StreamHandle>
        }
    }

    pub fn play_clip(&mut self, e: RecordedEvent) {
        self.aim_sec = Some(e.start_sec);
        self.autoplay = None;
        self.stop_waiting();
        self.tab = "playback";
        self.mode = Some("clip");
        self.clip = Some(e.clone());
        self.paused = false;
        self.message = None;
        let open = self.clip_opener(&e);
        if self.on_screen == Some("live") && self.has_picture(&self.state()) {
            self.switch_stream("clip", 1, None, Box::new(open));
        } else {
            self.direct("clip");
            self.player.play(1, None, open);
        }
    }

    /// The timeline came to rest at `sec`: play from there; in a gap, the event there, else the next recording after
    /// it (forward, never back to before the gap).
    pub fn seek_near(&mut self, sec: i32) {
        self.picked = None;
        if !(0..DAY).contains(&sec) {
            return self.cross_day(sec);
        }
        if self.is_today() {
            let now = self.now_sec(now_ms());
            let pf = self.pending_from(now);
            let in_band = pf.map(|p| sec >= p).unwrap_or(false);
            if in_band || sec >= now {
                // An event there has its own file, saved and listed seconds after it ends: play it.
                if sec < now - 5 {
                    if let Some(e) = self.events.iter().find(|e| sec >= e.start_sec - 2 && sec <= e.end_sec).cloned() {
                        return self.play_clip(e);
                    }
                }
                if self.can_live() {
                    return self.go_live(in_band && sec < now - 5);
                }
                if let Some(p) = pf {
                    self.show_hint(pending_message(now - p));
                    let first = self.ranges.last().map(|r| r.0).unwrap_or(0);
                    return self.seek_to(first.max(p - 10), false);
                }
                self.message = Some("That hasn't happened yet.".into());
                return;
            }
        }
        if self.covered(sec) {
            return self.seek_to(sec, false);
        }
        if let Some(e) = self.events.iter().find(|e| sec >= e.start_sec - 2 && sec <= e.end_sec).cloned() {
            return self.play_clip(e);
        }
        let next_range = self.ranges.iter().find(|r| r.0 > sec).map(|r| r.0);
        let next_event = self.events.iter().find(|e| e.start_sec > sec).cloned();
        match (next_range, next_event) {
            (Some(nr), ne) if ne.as_ref().map(|e| nr <= e.start_sec).unwrap_or(true) => self.seek_to(nr, false),
            (_, Some(e)) => self.play_event(e),
            _ if self.is_today() && self.can_live() => self.go_live(false),
            _ if !self.is_today() => self.cross_day(DAY),
            _ => {
                if let Some(r) = self.ranges.last().copied() {
                    self.seek_to(r.0.max(r.1 - 10), false)
                } else if let Some(e) = self.events.last().cloned() {
                    self.play_event(e)
                } else {
                    self.message = Some(format!("Nothing recorded at {}.", clock12(sec, false)));
                }
            }
        }
    }

    pub fn toggle_play(&mut self) {
        if self.mode.is_none() {
            if let Some(s) = self.resume_at {
                if self.covered(s) {
                    return self.seek_to(s, false);
                }
            }
            self.autoplay = Some(Autoplay::Start);
            return self.maybe_autoplay();
        }
        self.paused = !self.paused;
        if self.paused {
            self.player.pause()
        } else {
            self.player.resume()
        }
    }

    pub fn skip(&mut self, seconds: i32) {
        let st = self.state();
        let Some(pos) = st.seeking_to.map(|s| ((s / 1000) - self.day_start_sec()) as i32).or_else(|| self.head_sec(&st)) else { return };
        if self.mode == Some("cont") {
            // As a seek on the timeline: a gap goes on to the next recording, and midnight to the next day.
            return self.seek_near(pos + seconds);
        }
        let target = (pos + seconds).clamp(0, DAY - 1);
        if let Some(c) = self.clip.clone() {
            if self.covered(target) {
                self.seek_to(target, false)
            } else if target < c.start_sec || target > c.end_sec {
                self.tap(target)
            }
        }
    }

    pub fn change_speed(&mut self, m: &mut Model, v: i32) {
        self.speed = v;
        m.settings.set_playback_speed(v);
        if self.mode == Some("cont") {
            self.player.set_speed(v);
        }
    }

    pub fn next_event(&mut self, forward: bool) {
        let pos = self.head_sec(&self.state()).unwrap_or(0);
        let e = if forward { self.events.iter().find(|e| e.start_sec > pos + 3).cloned() } else { self.events.iter().rev().find(|e| e.start_sec < pos - 3).cloned() };
        match e {
            Some(e) => self.play_event(e),
            None if forward && self.is_today() && self.can_live() => self.go_live(false),
            None => {}
        }
    }

    /// Play / pause the clip; once it has ended (or failed), play it again.
    pub fn clip_play_pause(&mut self) {
        let phase = self.state().phase;
        if let (Some(c), Some("clip")) = (self.clip.clone(), self.mode) {
            if matches!(phase, Phase::Ended | Phase::Error) {
                return self.play_clip(c);
            }
        }
        self.toggle_play()
    }

    pub fn choose_clip_end(&mut self, m: &mut Model, v: &str) {
        self.clip_end = v.to_string();
        m.settings.set_clip_end(v);
    }

    fn stop_playback(&mut self) {
        self.player.stop();
        self.stop_waiting();
        self.switch_seq += 1;
        self.switch_deadline = None;
        self.pending = None;
        self.on_screen = None;
        self.mode = None;
        self.clip = None;
        self.paused = false;
    }

    fn refresh_ranges(&mut self, then: RangesThen) {
        if !self.is_today() || self.loading {
            return;
        }
        let (b, sn, tx, d) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), self.day);
        self.ranges_asked = Some(Instant::now());
        if then != RangesThen::Nothing {
            self.catch_up_busy = true;
        }
        rt::spawn(async move {
            let from = util::day_start(d);
            let ranges = b.continuous_ranges(&sn, from, util::now_sec()).await.map(|rg| ranges_of_day(rg, from)).unwrap_or_default();
            tx.send(PMsg::Ranges { day: d, ranges, then });
        });
    }

    // ---- the loop ----------------------------------------------------------------------------------------------

    /// Run each frame: background answers, timers, and the watchers (live retry, stalls, clip end, 24/7 health,
    /// catch-up, today's refresh). Returns when it next needs to run.
    pub fn tick(&mut self, m: &mut Model) -> Option<Instant> {
        let now = Instant::now();
        // Copied only when it changed (this runs every frame).
        if let Some(d) = m.device(&self.sn) {
            if self.device.as_ref() != Some(d) {
                self.device = Some(d.clone());
            }
        }
        self.continuous = m.records_continuously(&self.sn);
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                PMsg::Day { token, day, events, ranges } => {
                    if token == self.load_token && day == self.day {
                        self.on_day(m, events, ranges);
                    }
                }
                PMsg::Adjacent { day, prev, next } => {
                    if day == self.day {
                        if prev.is_some() {
                            self.prev_day = prev;
                        }
                        if next.is_some() {
                            self.next_day = next;
                        }
                    }
                }
                PMsg::Ranges { day, ranges, then } => {
                    if then != RangesThen::Nothing {
                        self.catch_up_busy = false;
                    }
                    if day == self.day && !self.loading && !ranges.is_empty() && ranges != self.ranges {
                        self.ranges = ranges;
                    }
                    if let RangesThen::CatchUp(pos) = then {
                        if self.tab == "playback" && self.mode == Some("cont") && self.pending.is_none() && !self.paused {
                            let new_end = self.ranges.last().map(|r| r.1).unwrap_or(0);
                            if new_end > pos + 5 && self.covered(pos + 1) {
                                m.log(&format!("[player] playback reached the end of a saved file ({}); more saved since", clock12(pos, true)));
                                self.seek_to(pos + 1, false);
                                self.check_at = now + Duration::from_secs(3);
                            } else {
                                self.show_hint("Caught up · now live");
                                self.go_live(false);
                            }
                        }
                    }
                }
                PMsg::EventsFresh { day, events } => {
                    if day == self.day && !self.loading && events != self.events {
                        self.events = events;
                    }
                }
                PMsg::EventFound { day, at, events } => {
                    // Only if still looking for it (not gone live, to another day or another recording meanwhile).
                    if self.waiting_for_event == Some(at) && day == self.day && self.tab == "playback" && !self.loading {
                        self.waiting_for_event = None;
                        self.message = None;
                        self.events = events;
                        let rel = (at - self.day_start_sec()) as i32;
                        let e = self.events.iter().filter(|e| (e.start_sec - rel).abs() <= 90).min_by_key(|e| (e.start_sec - rel).abs()).cloned();
                        if let Some(e) = e {
                            self.play_event(e);
                        }
                    }
                }
                PMsg::EventNotFound { at } => {
                    if self.waiting_for_event == Some(at) {
                        self.waiting_for_event = None;
                        self.message = Some("That recording isn't on the HomeBase (yet).".into());
                    }
                }
                PMsg::LatestDay { day } => {
                    if self.tab == "playback" {
                        match day {
                            Some(d) => {
                                self.set_day(d, true);
                                self.message = Some(format!("Nothing recorded today. Showing {}, the most recent day with recordings.", day_label(d)));
                            }
                            None => self.message = Some("Nothing recorded in the last two weeks.".into()),
                        }
                    }
                }
                PMsg::Switch { seq, ok } => {
                    if seq == self.switch_seq {
                        if let Some(kind) = self.pending {
                            if ok {
                                self.pending = None;
                                self.on_screen = Some(kind);
                                self.switch_deadline = None;
                            } else {
                                m.log(&format!("[player] switch to {kind} failed; starting it afresh"));
                                self.fallback(kind);
                            }
                        }
                    }
                }
                PMsg::Flash(s) => self.flash(s, 6),
                PMsg::Notice { id, cmd, payload } => {
                    m.log(&format!("[notice] {} {id} cmd {cmd} {}", eufy_core::mask(Some(&self.sn)), eufy_core::push::mask_serials(&payload).chars().take(300).collect::<String>()));
                    if cmd == 6203 {
                        let v: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
                        let z = v.get("dstZoom").and_then(|z| z.as_f64().or_else(|| z.as_str().and_then(|s| s.parse().ok())));
                        if let Some(z) = z.filter(|z| *z >= 1.0) {
                            let z = (z.round() as i32).clamp(1, 8);
                            if self.zoom_send.is_none() {
                                self.zoom_known = true;
                            }
                            if self.zoom_send.is_none() && z != self.ptz_zoom {
                                self.ptz_zoom = z;
                                m.settings.set_ptz_zoom(&self.sn, z);
                            }
                        }
                    }
                }
                PMsg::PresetZoom(z) => {
                    self.ptz_zoom = z.clamp(1, 8);
                    self.zoom_known = true;
                    m.settings.set_ptz_zoom(&self.sn, self.ptz_zoom);
                }
                PMsg::PtzAway(a) => self.mark_ptz_away(m, a),
                PMsg::PresetSaved { slot, ok } => {
                    self.preset_state.insert(slot, (if ok { 1 } else { 2 }, Instant::now()));
                    if ok {
                        self.saved_presets.push(slot);
                        // The S4 applies a save a few seconds late: moving before then saves the new position.
                        self.lock_moves(10, "still storing the preset");
                        self.flash(format!("Saved as preset {}. Hold still for a few seconds while the camera stores it.", slot + 1), 10);
                    }
                }
                PMsg::NightVisionFailed { prev, err } => {
                    self.night_vision = prev;
                    self.flash(format!("Couldn't change night vision: {err}"), 6);
                }
                PMsg::Resolution(r) => self.resolution = Some(r),
                PMsg::ResolutionFailed { prev, err } => {
                    self.resolution = Some(prev);
                    self.flash(format!("Couldn't change the resolution: {err}"), 6);
                }
            }
        }
        self.preset_state.retain(|_, (s, t)| *s == 0 || t.elapsed() < Duration::from_millis(2500));
        if self.flash.as_ref().is_some_and(|(_, until)| now >= *until) {
            // (Only if it's still the one showing.)
            let (text, _) = self.flash.take().unwrap();
            if self.message.as_deref() == Some(text.as_str()) {
                self.message = None;
            }
        }
        if self.hint_until.map(|t| now >= t).unwrap_or(false) {
            self.hint = None;
            self.hint_until = None;
        }
        if let Some((z, at)) = self.zoom_send {
            if now >= at {
                self.zoom_send = None;
                self.ptz(PtzOp::Zoom(z));
            }
        }
        if now >= self.route_at {
            self.route = self.backend.route(&self.sn);
            self.route_at = now + Duration::from_secs(1);
        }
        let st = self.state();
        // Live starting: today's day after its first picture.
        if let Some((d, deadline)) = self.today_wait {
            if st.phase == Phase::Playing || now >= deadline {
                self.today_wait = None;
                if self.day == d && !self.load_job.active() {
                    self.load_day(None, false);
                }
            }
        }
        // A switch that shows nothing for a while: start it afresh.
        if let Some((seq, kind, deadline)) = self.switch_deadline {
            if now >= deadline {
                self.switch_deadline = None;
                if seq == self.switch_seq && self.pending == Some(kind) && st.handing_over && !self.backgrounded {
                    m.log(&format!("[player] switch to {kind}: no picture after 10 s; starting it afresh"));
                    self.fallback(kind);
                }
            }
        }
        // Phase changes.
        if st.phase != self.last_phase {
            self.last_phase = st.phase;
            self.on_phase(m, &st);
        }
        // The live retry's back-off.
        if let Some(at) = self.retry_at {
            if now >= at {
                self.retry_at = None;
                let p = self.state();
                if self.tab == "live" && !self.backgrounded && !p.handing_over && matches!(p.phase, Phase::Error | Phase::Ended) {
                    self.start_live();
                    self.message = None;
                } else if self.message.as_deref() == Some("Reconnecting…") {
                    self.message = None;
                }
            }
        }
        if let Some((c, at)) = self.clip_end_pending.clone() {
            if now >= at {
                self.clip_end_pending = None;
                self.on_clip_end(&c);
            }
        }
        if let Some((sec, at, asked_ms, asked_day)) = self.cont_recover_pending {
            if now >= at {
                self.cont_recover_pending = None;
                // (Not when the user went elsewhere meanwhile, another place or another day, or it plays again.)
                let still = self.target_ms == asked_ms && self.day == asked_day && matches!(self.state().phase, Phase::Error | Phase::Ended);
                if still && self.tab == "playback" && self.mode == Some("cont") && !self.backgrounded {
                    m.log(&format!("[player] 24/7 stream stopped at {}: opening it again", clock12(sec, true)));
                    self.show_hint("Reconnecting to the recording…");
                    self.stop_playback();
                    self.backend.link_stalled(&self.sn);
                    self.seek_to(sec, false);
                }
            }
        }
        if let Some(at) = self.stall_note_at {
            if now >= at {
                self.stall_note_at = None;
                if self.state().handing_over {
                    self.message = Some("Reconnecting…".into());
                }
            }
        }
        if self.message.as_deref() == Some("Reconnecting…") && !st.handing_over && st.phase == Phase::Playing && self.retry_at.is_none() {
            self.message = None;
        }
        // Every half second: stalls (live) and catching up (24/7).
        if now >= self.check_at {
            self.check_at = now + Duration::from_millis(500);
            self.watch_stalls(m, &st);
            self.watch_catch_up(m, &st);
        }
        if now >= self.today_tick {
            self.today_tick = now + TODAY_TICK;
            self.today_ticks += 1;
            self.watch_today();
        }
        // The next deadline.
        let mut next = self.check_at.min(self.today_tick).min(self.route_at);
        for t in [self.hint_until, self.retry_at, self.today_wait.map(|t| t.1), self.switch_deadline.map(|t| t.2), self.clip_end_pending.as_ref().map(|t| t.1), self.cont_recover_pending.map(|t| t.1), self.stall_note_at, self.zoom_send.map(|t| t.1)].into_iter().flatten() {
            next = next.min(t);
        }
        Some(next)
    }

    fn on_phase(&mut self, m: &mut Model, st: &PlayerState) {
        let stopped = matches!(st.phase, Phase::Error | Phase::Ended);
        // Live reconnects on its own when the stream drops: at most 5 tries a minute, backing off 1, 2, 4… s.
        if self.tab == "live" && !self.backgrounded && stopped && !st.handing_over {
            let now = now_ms();
            while self.retries.front().map(|t| now - t > 60_000).unwrap_or(false) {
                self.retries.pop_front();
            }
            if self.retries.len() >= 5 {
                self.message = Some(format!("The live stream keeps dropping ({}). Click LIVE to try again.", st.error.clone().unwrap_or_else(|| "ended".into())));
            } else {
                self.retries.push_back(now);
                self.message = Some("Reconnecting…".into());
                self.retry_at = Some(Instant::now() + Duration::from_millis(1000u64 << (self.retries.len() - 1).min(4)));
            }
        }
        // A clip that played to its end: next / loop / stop (after a beat).
        if st.phase == Phase::Ended && self.mode == Some("clip") && self.tab == "playback" && self.clip_end != "stop" {
            if let Some(c) = &self.clip {
                self.clip_end_pending = Some((c.id.clone(), Instant::now() + Duration::from_millis(700)));
            }
        }
        // 24/7 that failed or stopped mid-footage: open it again (≤ 3 a minute). At the end of what's saved, the
        // catch-up check goes live instead.
        if stopped && self.tab == "playback" && self.mode == Some("cont") && !self.backgrounded && self.pending.is_none() {
            let asked = ((self.target_ms / 1000) - self.day_start_sec()) as i32;
            let unanswered = st.error.as_deref().map(|e| e.contains("no footage") || e.contains("stopped answering")).unwrap_or(false);
            let sec = if unanswered { None } else { self.playhead_sec(st.position_ms) }.unwrap_or(asked);
            let end = self.ranges.last().map(|r| r.1);
            let at_end = self.is_today() && end.map(|e| sec >= e - 30).unwrap_or(false);
            if !at_end && (self.covered(sec) || self.covered(sec + 2)) {
                let now = now_ms();
                while self.cont_recoveries.front().map(|t| now - t > 60_000).unwrap_or(false) {
                    self.cont_recoveries.pop_front();
                }
                if self.cont_recoveries.len() < 3 {
                    self.cont_recoveries.push_back(now);
                    self.cont_recover_at = now;
                    // A seek the HomeBase never answered: a fresh connection at once gets no answer either (measured
                    // 2026-12-08, 0 of 3), so give it a few seconds first.
                    let wait = if unanswered { 8_000 } else { 150 };
                    if unanswered { self.show_hint("The HomeBase is busy. Trying again in a moment…"); }
                    self.cont_recover_pending = Some((sec, Instant::now() + Duration::from_millis(wait), self.target_ms, self.day));
                }
            }
        }
        let _ = m;
    }

    fn on_clip_end(&mut self, id: &str) {
        let still = self.clip.as_ref().map(|c| c.id == id).unwrap_or(false) && self.mode == Some("clip") && self.tab == "playback" && !self.backgrounded && self.clip_end != "stop" && self.state().phase == Phase::Ended;
        if !still {
            return;
        }
        let c = self.clip.clone().unwrap();
        if self.clip_end == "loop" {
            return self.play_clip(c);
        }
        if let Some(i) = self.events.iter().position(|e| e.id == c.id) {
            if let Some(n) = self.events.get(i + 1).cloned() {
                self.play_event(n);
            }
        }
    }

    /// Live video stopped arriving while the stream still counts as up (a Wi-Fi roam): after 2.5 s without video,
    /// drop the station's sessions and hand over to a fresh stream; the frozen picture stays until it has one.
    fn watch_stalls(&mut self, m: &mut Model, st: &PlayerState) {
        if self.tab != "live" || self.on_screen != Some("live") || self.backgrounded || st.phase != Phase::Playing || st.handing_over || st.last_video_ns == 0 {
            return;
        }
        let quiet = (eufy_media::now_ns() - st.last_video_ns) / 1_000_000;
        if quiet < 2500 || self.last_recovery.map(|t| t.elapsed() < Duration::from_secs(8)).unwrap_or(false) {
            return;
        }
        self.last_recovery = Some(Instant::now());
        self.recoveries += 1;
        m.log(&format!("[player] live: no video for {quiet} ms; moving to a fresh session"));
        self.backend.link_stalled(&self.sn);
        self.live_handover();
        self.stall_note_at = Some(Instant::now() + Duration::from_millis(2500));
    }

    /// 24/7 playback that caught up with the end of what's saved: carry on into newer footage, or go live.
    fn watch_catch_up(&mut self, m: &mut Model, st: &PlayerState) {
        if self.tab != "playback" || self.mode != Some("cont") || self.on_screen != Some("cont") || self.pending.is_some() {
            return;
        }
        if self.paused || self.backgrounded || !self.can_live() || !self.is_today() || self.catch_up_busy {
            return;
        }
        if st.seeking_to.is_some() || st.handing_over {
            return;
        }
        let Some(pos) = self.playhead_sec(st.position_ms) else { return };
        let Some(end) = self.ranges.last().map(|r| r.1) else { return };
        let quiet = if st.last_video_ns != 0 { (eufy_media::now_ns() - st.last_video_ns) / 1_000_000 } else { 0 };
        // Mid-footage, nothing for 6 s while "playing": the HomeBase stopped sending; open it afresh.
        if st.phase == Phase::Playing && quiet > 6000 && pos < end - 30 && self.covered(pos + 1) && now_ms() - self.cont_recover_at > 15_000 {
            self.cont_recover_at = now_ms();
            m.log(&format!("[player] 24/7 stream went quiet at {} ({quiet} ms): opening it again", clock12(pos, true)));
            self.show_hint("Reconnecting to the recording…");
            self.stop_playback();
            self.backend.link_stalled(&self.sn);
            self.seek_to(pos + 1, false);
            return;
        }
        let now = self.now_sec(now_ms());
        if now - end > PENDING_MAX_S || pos < end - 30 || st.last_video_ns == 0 {
            return;
        }
        let starved = st.phase == Phase::Ended || (st.phase == Phase::Playing && quiet > 2500);
        if starved {
            // The HomeBase saves 24/7 in ~5-minute files: if another has landed since, carry on into it.
            self.refresh_ranges(RangesThen::CatchUp(pos));
        }
    }

    /// At (or near) the live edge, today: live, or the recording within 10 minutes of the end of what's saved (or of
    /// now). Only there does the "still being saved" stretch matter enough to keep asking the HomeBase for ranges.
    fn near_live_edge(&self) -> bool {
        if !self.is_today() {
            return false;
        }
        if self.tab == "live" {
            return true;
        }
        let st = self.state();
        let now = self.now_sec(now_ms());
        let Some(head) = st.seeking_to.map(|s| ((s / 1000) - self.day_start_sec()) as i32).or_else(|| self.head_sec(&st)) else { return false };
        let end = self.ranges.last().map(|r| r.1).unwrap_or(now).min(now);
        head >= end - EDGE_NEAR_S
    }

    /// Today: keep the timeline current: the 24/7 ranges every 30 s while the view is at or near the live edge (the
    /// HomeBase pushes no range updates; far back, or on another day, nothing is polled, and coming near the edge
    /// again asks at once), the events every minute; past midnight live moves on.
    fn watch_today(&mut self) {
        if self.backgrounded || self.loading {
            return;
        }
        if self.tab == "live" && self.day != util::today() {
            return self.show_today(false);
        }
        if !self.is_today() {
            return;
        }
        if (self.continuous || !self.ranges.is_empty()) && self.near_live_edge() && self.ranges_asked.map(|t| t.elapsed() >= RANGES_EVERY).unwrap_or(true) {
            self.refresh_ranges(RangesThen::Nothing);
        }
        if self.today_ticks % (60 / TODAY_TICK.as_secs() as u32) == 0 {
            let (b, sn, tx, d) = (self.backend.clone(), self.sn.clone(), self.tx.clone(), self.day);
            rt::spawn(async move {
                if let Ok(events) = b.events(&sn, &util::day_string(d), true).await {
                    tx.send(PMsg::EventsFresh { day: d, events });
                }
            });
        }
    }
}
