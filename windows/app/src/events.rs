//! The Events tab (Android's EventsScreen.kt): every camera's events, newest first, as one feed across days. Older
//! days load one at a time as the list nears its end; the day selector follows the day at the top; filter by camera
//! and by what was detected; click an event to play it. Only the rows on screen are laid out (fixed row heights).

use chrono::{Datelike, NaiveDate};
use egui::{Align2, Color32, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use eufy_core::RecordedEvent;

use crate::icons::{self, Icon};
use crate::model::{EventsState, Model, EVENTS_MAX_DAYS};
use crate::theme::*;
use crate::util::{self, clock12, day_label, plural, short_date};
use crate::widgets::*;

const PREFETCH_ROWS: usize = 12;
const EMPTY_PAUSE: usize = 7;

enum Row {
    Day { day: NaiveDate, count: Option<usize>, first: bool },
    Hour { day: NaiveDate, hour: i32 },
    Event { day: NaiveDate, e: RecordedEvent },
    Loading { day: NaiveDate },
    Error { day: NaiveDate, message: String },
    Pause { day: NaiveDate, message: String },
    End { day: NaiveDate, next: NaiveDate },
}

impl Row {
    fn day(&self) -> NaiveDate {
        match self {
            Row::Day { day, .. } | Row::Hour { day, .. } | Row::Event { day, .. } | Row::Loading { day } | Row::Error { day, .. } | Row::Pause { day, .. } | Row::End { day, .. } => *day,
        }
    }
    fn height(&self) -> f32 {
        match self {
            Row::Day { first, .. } => if *first { 30.0 } else { 46.0 },
            Row::Hour { .. } => 34.0,
            Row::Event { .. } => 92.0,
            Row::Loading { .. } => 56.0,
            Row::Error { .. } | Row::Pause { .. } | Row::End { .. } => 84.0,
        }
    }
}

struct Feed {
    rows: Vec<Row>,
    counts: std::collections::HashMap<NaiveDate, usize>,
    paused: bool,
    /// Each row's top, and the height of them all.
    offs: Vec<f32>,
    total: f32,
}

/// What the feed was built from: it's built again only when one of these changes (not every frame).
struct FeedKey {
    version: u64,
    camera: Option<String>,
    kind: Option<String>,
    favourites: bool,
    person: Option<String>,
    seen: Vec<chrono::NaiveDateTime>,
    resume_at: usize,
}

/// A camera's name (None: not one of the cameras).
fn camera_name(m: &Model, sn: &str) -> Option<String> { m.home.cameras.iter().find(|c| c.sn == sn).map(|c| c.name.clone()) }

/// The feed's filters beyond the camera: what was detected, favourites only, one person.
#[derive(Clone, Copy, Default)]
struct Filters<'a> {
    kind: Option<&'a str>,
    favourites: bool,
    person: Option<&'a str>,
    /// When the person's face pictures were taken: an event during one of them (±5 s) is theirs too.
    seen: &'a [chrono::NaiveDateTime],
}

impl Filters<'_> {
    fn any(&self) -> bool { self.kind.is_some() || self.favourites || self.person.is_some() }
    fn keep(&self, e: &RecordedEvent) -> bool {
        self.kind.map(|k| if e.types.is_empty() { k == "motion" } else { e.types.iter().any(|t| t == k) }).unwrap_or(true)
            && (!self.favourites || e.favorite)
            && self.person.map(|p| e.person_ids.iter().any(|x| x == p) || seen_during(self.seen, e)).unwrap_or(true)
    }
}

fn stamp(s: &str) -> Option<chrono::NaiveDateTime> { chrono::NaiveDateTime::parse_from_str(s.trim().get(..19)?, "%Y-%m-%d %H:%M:%S").ok() }

/// One of the times falls within the event (5 s either side).
fn seen_during(seen: &[chrono::NaiveDateTime], e: &RecordedEvent) -> bool {
    if seen.is_empty() {
        return false;
    }
    let (Some(a), Some(b)) = (stamp(&e.start), stamp(&e.end)) else { return false };
    let slack = chrono::Duration::seconds(5);
    seen.iter().any(|t| *t >= a - slack && *t <= b.max(a) + slack)
}

fn build_feed(st: &EventsState, camera: Option<&str>, f: Filters, resume_at: usize) -> Feed {
    let mut rows = Vec::new();
    let mut counts = std::collections::HashMap::new();
    let filtered = camera.is_some() || f.any();
    let mut empty_run = 0;
    let mut empty_newest: Option<NaiveDate> = None;
    for (i, d) in st.days.iter().enumerate() {
        let shown: Option<Vec<&RecordedEvent>> = d.events.as_ref().map(|all| {
            all.iter()
                .filter(|e| camera.map(|c| e.sn == c).unwrap_or(true) && f.keep(e))
                .collect()
        });
        rows.push(Row::Day { day: d.day, count: shown.as_ref().map(|s| s.len()), first: i == 0 });
        match shown {
            None if d.error.is_some() => rows.push(Row::Error { day: d.day, message: d.error.clone().unwrap() }),
            None => rows.push(Row::Loading { day: d.day }),
            Some(shown) => {
                counts.insert(d.day, shown.len());
                let mut last_hour = -1;
                for e in &shown {
                    let h = e.start_sec / 3600;
                    if h != last_hour {
                        last_hour = h;
                        rows.push(Row::Hour { day: d.day, hour: h });
                    }
                    rows.push(Row::Event { day: d.day, e: (*e).clone() });
                }
                if !shown.is_empty() {
                    empty_run = 0;
                } else if i >= resume_at {
                    if empty_run == 0 {
                        empty_newest = Some(d.day);
                    }
                    empty_run += 1;
                }
            }
        }
    }
    let last = st.days.last();
    let paused = empty_run >= EMPTY_PAUSE && !st.end && last.map(|l| !l.loading && l.events.is_some()).unwrap_or(false);
    if let (true, Some(l)) = (paused, last) {
        let what = if filtered { "No matching events" } else { "No events" };
        rows.push(Row::Pause { day: l.day, message: format!("{what} from {} to {}.", short_date(l.day), short_date(empty_newest.unwrap_or(l.day))) });
    }
    if let (true, Some(l)) = (st.end, last) {
        rows.push(Row::End { day: l.day, next: l.day.pred_opt().unwrap_or(l.day) });
    }
    let mut offs = Vec::with_capacity(rows.len());
    let mut y = 4.0;
    for r in &rows {
        offs.push(y);
        y += r.height();
    }
    Feed { rows, counts, paused, offs, total: y + 24.0 }
}

#[derive(Default)]
pub struct EventsUi {
    kind: Option<String>,
    resume_at: usize,
    pending_day: Option<NaiveDate>,
    scroll_to: Option<f32>,
    seen_top: u64,
    /// The filters last seen (camera, kind, favourites, person).
    seen_key: Option<(Option<String>, Option<String>, bool, Option<String>)>,
    top_day: Option<NaiveDate>,
    camera_menu: Option<u64>,
    calendar: Option<(u64, NaiveDate)>,
    offset: f32,
    /// The feed last built, and what from.
    feed: Option<(FeedKey, Feed)>,
    /// Favourites only.
    favourites: bool,
    /// One person's events: (person id, how to call them), and when their face pictures were taken.
    pub person: Option<(String, String)>,
    pub person_seen: Vec<chrono::NaiveDateTime>,
    /// Choosing events to delete, and the ones chosen (serial, id).
    selecting: bool,
    chosen: Vec<(String, String)>,
    /// The People page was asked for (the app opens it).
    pub open_people: bool,
}

impl EventsUi {
    /// The camera menu or the calendar is up: Esc is theirs (not also "back to the cameras").
    pub fn popup_open(&self) -> bool { self.camera_menu.is_some() || self.calendar.is_some() }

    /// Returns an event to play.
    pub fn show(&mut self, ui: &mut Ui, m: &mut Model, f5: bool) -> Option<RecordedEvent> {
        let mut play = None;
        if m.events.days.is_empty() {
            m.load_events(None);
        }
        let camera = m.events_camera.clone();
        let person = self.person.as_ref().map(|p| p.0.as_str());
        // A filter change restarts the empty-day count.
        let same_filters = self.seen_key.as_ref().is_some_and(|k| k.0 == camera && k.1 == self.kind && k.2 == self.favourites && k.3.as_deref() == person);
        if !same_filters {
            if self.seen_key.is_some() {
                self.resume_at = 0;
            }
            self.seen_key = Some((camera.clone(), self.kind.clone(), self.favourites, person.map(str::to_string)));
        }
        // Built again only when the events or the filters changed: this runs every frame while scrolling.
        let stale = !self.feed.as_ref().is_some_and(|(k, _)| {
            k.version == m.events_version && k.camera == camera && k.kind == self.kind && k.favourites == self.favourites && k.person.as_deref() == person && k.seen == self.person_seen && k.resume_at == self.resume_at
        });
        if stale {
            let filters = Filters { kind: self.kind.as_deref(), favourites: self.favourites, person, seen: &self.person_seen };
            let feed = build_feed(&m.events, camera.as_deref(), filters, self.resume_at);
            let key = FeedKey { version: m.events_version, camera: camera.clone(), kind: self.kind.clone(), favourites: self.favourites, person: person.map(str::to_string), seen: self.person_seen.clone(), resume_at: self.resume_at };
            self.feed = Some((key, feed));
        }
        // (Taken out while the page is drawn, put back at the end.)
        let (feed_key, feed) = self.feed.take().unwrap();
        // The chosen events still listed (a delete takes them out of the feed).
        if self.selecting && stale {
            let had = !self.chosen.is_empty();
            self.chosen.retain(|(sn, id)| feed.rows.iter().any(|r| matches!(r, Row::Event { e, .. } if &e.sn == sn && &e.id == id)));
            if had && self.chosen.is_empty() {
                self.selecting = false;
            }
        }
        // A new feed starts at the top.
        if m.events_scroll_top != self.seen_top {
            self.seen_top = m.events_scroll_top;
            self.pending_day = None;
            self.scroll_to = Some(0.0);
        }
        let (offs, total) = (&feed.offs, feed.total);
        if let Some(p) = self.pending_day {
            if let Some(i) = feed.rows.iter().position(|r| matches!(r, Row::Day { day, .. } if *day == p)) {
                self.pending_day = None;
                self.scroll_to = Some(offs[i]);
            }
        }
        let top_day = self.top_day.unwrap_or(m.events.start);
        let today = util::today();

        let full = ui.available_width();
        let col = full.min(744.0);
        let x0 = ui.max_rect().left() + (full - col) / 2.0;
        let short = ui.available_height() < 480.0;
        let refresh = f5 || {
            let (hr, _) = ui.allocate_exact_size(Vec2::new(full, 56.0), Sense::hover());
            if self.selecting {
                if icon_button(ui, Pos2::new(x0 + 28.0, hr.center().y), 40.0, Icon::Close, 20.0, TEXT, Id::unique("ev-sel-cancel"), true).on_hover_text("Stop choosing").clicked() {
                    self.selecting = false;
                    self.chosen.clear();
                }
                let n = self.chosen.len();
                text(ui, Pos2::new(x0 + 56.0, hr.center().y), Align2::LEFT_CENTER, if n == 0 { "Choose events".to_string() } else { format!("{n} chosen") }, bold(18.0), TEXT);
                let can = n > 0 && n <= 50;
                let dl = icon_button(ui, Pos2::new(x0 + col - 72.0, hr.center().y), 40.0, Icon::Download, 20.0, TEXT, Id::unique("ev-sel-download"), n > 0)
                    .on_hover_text("Download the chosen clips (Videos\\eufyX)");
                if dl.clicked() {
                    let mut list = Vec::new();
                    for (sn, id) in &self.chosen {
                        if let Some(e) = m.events.days.iter().flat_map(|d| d.events.iter().flatten()).find(|e| &e.sn == sn && &e.id == id) {
                            list.push(e.clone());
                        }
                    }
                    // Oldest first, as they happened.
                    list.sort_by(|a, b| a.start.cmp(&b.start));
                    crate::downloads::request(ui.ctx(), list);
                    self.selecting = false;
                    self.chosen.clear();
                }
                let del = icon_button(ui, Pos2::new(x0 + col - 28.0, hr.center().y), 40.0, Icon::Trash, 20.0, BAD, Id::unique("ev-sel-delete"), can)
                    .on_hover_text(if n > 50 { "At most 50 at a time" } else { "Delete the chosen events" });
                if del.clicked() {
                    let mut list = Vec::new();
                    for (sn, id) in &self.chosen {
                        if let Some(e) = m.events.days.iter().flat_map(|d| d.events.iter().flatten()).find(|e| &e.sn == sn && &e.id == id) {
                            list.push(e.clone());
                        }
                    }
                    crate::event_edit::request(ui.ctx(), crate::event_edit::Request::Delete(list));
                }
                false
            } else {
                text(ui, Pos2::new(x0 + 20.0, hr.center().y), Align2::LEFT_CENTER, "Events", bold(20.0), TEXT);
                if icon_button(ui, Pos2::new(x0 + col - 116.0, hr.center().y), 40.0, Icon::Person, 20.0, TEXT, Id::unique("ev-people"), true).on_hover_text("People").clicked() {
                    self.open_people = true;
                }
                if icon_button(ui, Pos2::new(x0 + col - 72.0, hr.center().y), 40.0, Icon::Check, 20.0, TEXT, Id::unique("ev-select"), true).on_hover_text("Choose events to download or delete").clicked() {
                    self.selecting = true;
                    self.chosen.clear();
                }
                icon_button(ui, Pos2::new(x0 + col - 28.0, hr.center().y), 40.0, Icon::Refresh, 20.0, TEXT, Id::unique("ev-refresh"), true).on_hover_text(crate::util::REFRESH_HINT).clicked()
            }
        };
        if refresh {
            m.load_events(None);
            self.scroll_to = Some(0.0);
        }
        // Day: ‹ label ›, the label opens a calendar.
        let (dr, _) = ui.allocate_exact_size(Vec2::new(full, if short { 40.0 } else { 44.0 }), Sense::hover());
        let cy = dr.center().y;
        let mut goto: Option<NaiveDate> = None;
        if icon_button(ui, Pos2::new(x0 + 28.0, cy), 40.0, Icon::Left, 20.0, TEXT, Id::unique("ev-prev"), true).on_hover_text("Previous day").clicked() {
            goto = top_day.pred_opt();
        }
        let title = {
            let l = day_label(top_day);
            if l == "Today" || l == "Yesterday" { format!("{l} · {}", util::month_day(top_day)) } else { l }
        };
        let tw = text_width(ui, &title, bold(15.0));
        let lr = Rect::from_min_size(Pos2::new(x0 + 50.0, cy - 18.0), Vec2::new(tw + 46.0, 36.0));
        let lresp = click(ui, lr, Id::unique("ev-cal")).on_hover_text("Pick a day");
        if lresp.hovered() {
            ui.painter().rect_filled(lr, 10, white(0x0C));
        }
        icons::paint_at(ui.painter(), Icon::Calendar, Pos2::new(lr.left() + 18.0, cy), 16.0, MUTED);
        text(ui, Pos2::new(lr.left() + 34.0, cy), Align2::LEFT_CENTER, &title, bold(15.0), TEXT);
        if lresp.clicked() {
            self.calendar = Some((ui.ctx().cumulative_pass_nr(), NaiveDate::from_ymd_opt(top_day.year(), top_day.month(), 1).unwrap()));
        }
        let can_next = top_day < today;
        if icon_button(ui, Pos2::new(lr.right() + 22.0, cy), 40.0, Icon::Right, 20.0, TEXT, Id::unique("ev-next"), can_next).on_hover_text("Next day").clicked() {
            goto = top_day.succ_opt();
        }
        if let Some(n) = feed.counts.get(&top_day) {
            text(ui, Pos2::new(x0 + col - 20.0, cy), Align2::RIGHT_CENTER, plural(*n, "event"), font(12.0), MUTED);
        }
        // Filters: camera (menu), then what was detected.
        ui.add_space(4.0);
        let (fr, _) = ui.allocate_exact_size(Vec2::new(full, 40.0), Sense::hover());
        let mut fc = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(Pos2::new(x0 + 16.0, fr.top() + 3.0), Vec2::new(col - 32.0, 34.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        fc.spacing_mut().item_spacing.x = 8.0;
        let cam_label = camera.as_ref().map(|c| camera_name(m, c).unwrap_or_else(|| c.clone())).unwrap_or_else(|| "All cameras".into());
        let cam_resp = chip(&mut fc, &cam_label, camera.is_some(), None, true, Id::unique("ev-cam"));
        if cam_resp.clicked() {
            self.camera_menu = Some(ui.ctx().cumulative_pass_nr());
        }
        let mut filter_changed = false;
        if chip(&mut fc, "All", self.kind.is_none(), None, false, Id::unique("ev-all")).clicked() {
            self.kind = None;
            filter_changed = true;
        }
        for t in ["person", "vehicle", "pet", "motion"] {
            let on = self.kind.as_deref() == Some(t);
            if chip(&mut fc, &util::event_label(t), on, Some((icons::event_icon(t), event_tint(t))), false, Id::unique(("ev-kind", t))).clicked() {
                self.kind = if on { None } else { Some(t.to_string()) };
                filter_changed = true;
            }
        }
        // Second row: favourites, and the person being followed.
        if crate::event_edit::FAVOURITES || self.person.is_some() {
            let (fr2, _) = ui.allocate_exact_size(Vec2::new(full, 40.0), Sense::hover());
            let mut fc2 = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(Pos2::new(x0 + 16.0, fr2.top() + 3.0), Vec2::new(col - 32.0, 34.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            fc2.spacing_mut().item_spacing.x = 8.0;
            if crate::event_edit::FAVOURITES && chip(&mut fc2, "Favourites", self.favourites, Some((if self.favourites { Icon::StarFill } else { Icon::Star }, WARN)), false, Id::unique("ev-fav")).clicked() {
                self.favourites = !self.favourites;
                filter_changed = true;
            }
            if let Some((_, label)) = self.person.clone() {
                if chip(&mut fc2, &format!("{label}  ×"), true, Some((Icon::Person, PERSON)), false, Id::unique("ev-person")).on_hover_text("Show everyone").clicked() {
                    self.person = None;
                    self.person_seen.clear();
                    filter_changed = true;
                }
                // The days their face was seen (newest first): a jump to each.
                let mut days: Vec<NaiveDate> = self.person_seen.iter().map(|t| t.date()).collect();
                days.dedup();
                for d in days.into_iter().take(5) {
                    if small_chip(&mut fc2, &short_date(d), d == top_day, Id::unique(("ev-seen", d))) {
                        goto = Some(d);
                    }
                }
            }
        }
        ui.add_space(4.0);

        // The feed.
        let area = ui.available_rect_before_wrap();
        let mut scroll = egui::ScrollArea::vertical().id_salt("events-scroll").auto_shrink(false);
        if let Some(o) = self.scroll_to.take() {
            scroll = scroll.vertical_scroll_offset(o);
        }
        let mut last_visible = 0usize;
        let mut first_visible = 0usize;
        let mut retry: Option<NaiveDate> = None;
        let mut resume = false;
        let mut cont: Option<NaiveDate> = None;
        if feed.rows.is_empty() {
            spinner(ui, area.center(), 13.0, MUTED, 2.0);
        } else {
            let out = scroll.show_viewport(ui, |ui, vp| {
                ui.set_height(total);
                ui.set_width(full);
                let base = ui.max_rect().top();
                let first = offs.partition_point(|o| *o + 92.0 < vp.top()).saturating_sub(1);
                first_visible = offs.partition_point(|o| *o < vp.top() + 1.0).saturating_sub(1);
                for i in first..feed.rows.len() {
                    let top = offs[i];
                    if top > vp.bottom() {
                        break;
                    }
                    last_visible = i;
                    let row = &feed.rows[i];
                    let r = Rect::from_min_size(Pos2::new(x0 + 12.0, base + top), Vec2::new(col - 24.0, row.height()));
                    match row {
                        Row::Day { day, count, first } => {
                            let y = r.bottom() - 13.0;
                            let _ = first;
                            text(ui, Pos2::new(r.left() + 8.0, y), Align2::LEFT_CENTER, day_label(*day), bold(15.0), TEXT);
                            if let Some(c) = count {
                                text(ui, Pos2::new(r.right() - 8.0, y), Align2::RIGHT_CENTER, if *c == 0 { "No events".into() } else { plural(*c, "event") }, font(12.0), MUTED);
                            }
                        }
                        Row::Hour { hour, .. } => {
                            text(ui, Pos2::new(r.left() + 8.0, r.bottom() - 11.0), Align2::LEFT_CENTER, util::hour_label(*hour), bold(12.0), MUTED);
                        }
                        Row::Event { e, .. } => {
                            let rr = Rect::from_min_size(r.min, Vec2::new(r.width(), 88.0));
                            let name = camera_name(m, &e.sn);
                            let clicked = event_row(ui, m, e, name.as_deref().or(Some(e.sn.as_str())), rr, false);
                            if self.selecting {
                                let k = (e.sn.clone(), e.id.clone());
                                let on = self.chosen.contains(&k);
                                check_mark(ui, Pos2::new(rr.left() + 22.0, rr.top() + 22.0), on);
                                if clicked {
                                    if on {
                                        self.chosen.retain(|x| *x != k);
                                    } else {
                                        self.chosen.push(k);
                                    }
                                }
                            } else if clicked {
                                play = Some(e.clone());
                            }
                        }
                        Row::Loading { .. } => spinner(ui, r.center(), 10.0, MUTED, 2.0),
                        Row::Error { day, message } => {
                            let l = day_label(*day);
                            let l = if l == "Today" || l == "Yesterday" { l.to_lowercase() } else { l };
                            if feed_note(ui, r, &format!("Couldn't load {l}: {message}"), "Retry", Id::unique(("ev-retry", *day))) {
                                retry = Some(*day);
                            }
                        }
                        Row::Pause { message, .. } => {
                            if feed_note(ui, r, message, "Look further back", Id::unique("ev-pause")) {
                                resume = true;
                            }
                        }
                        Row::End { day, next } => {
                            if feed_note(ui, r, &format!("Showing {EVENTS_MAX_DAYS} days, back to {}.", short_date(*day)), &format!("Continue from {}", short_date(*next)), Id::unique("ev-end")) {
                                cont = Some(*next);
                            }
                        }
                    }
                }
            });
            self.offset = out.state.clamped_offset().y;
        }
        self.top_day = feed.rows.get(first_visible).map(|r| r.day()).or(Some(m.events.start));
        if let Some(d) = retry {
            m.retry_events_day(d);
        }
        if resume {
            self.resume_at = m.events.days.len();
        }
        if let Some(d) = cont {
            m.load_events(Some(d));
        }
        // Near the end of the list: the next older day.
        if !feed.paused && !m.events.end && !feed.rows.is_empty() && last_visible + PREFETCH_ROWS >= feed.rows.len() {
            m.load_older_events();
        }
        // The top error banner after a failed refresh.
        if let Some(top) = m.events.days.first() {
            if let (Some(err), true) = (&top.error, top.events.is_some()) {
                let s = format!("Couldn't refresh: {err}");
                let w = text_width(ui, &s, font(12.0)).min(col - 40.0) + 24.0;
                let r = Rect::from_center_size(Pos2::new(x0 + col / 2.0, area.bottom() - 30.0), Vec2::new(w, 32.0));
                ui.painter().rect_filled(r, 10, PANEL2);
                text_clipped(ui, r.center(), Align2::CENTER_CENTER, &s, font(12.0), TEXT, w - 24.0);
            }
        }
        if filter_changed {
            self.pending_day = Some(top_day);
        }
        if let Some(d) = goto {
            self.go_to(m, &feed, d);
        }

        // The camera menu.
        if let Some(opened) = self.camera_menu {
            let mut cams = m.home.cameras.clone();
            let order = m.settings.camera_order();
            cams.sort_by_key(|d| (order.iter().position(|s| s == &d.sn).unwrap_or(usize::MAX), d.name.to_lowercase()));
            let (picked, close) = popup(ui, Id::unique("ev-cam-menu"), cam_resp.rect.left_bottom() + Vec2::new(0.0, 6.0), Align2::LEFT_TOP, 220.0, opened, |ui| {
                let mut picked: Option<Option<String>> = None;
                if menu_item(ui, "All cameras", camera.is_none(), Id::unique("evm-all")) {
                    picked = Some(None);
                }
                for c in &cams {
                    if menu_item(ui, &c.name, camera.as_deref() == Some(c.sn.as_str()), Id::unique(("evm", &c.sn))) {
                        picked = Some(Some(c.sn.clone()));
                    }
                }
                picked
            });
            if let Some(p) = picked {
                m.events_camera = p;
                self.pending_day = Some(top_day);
                self.camera_menu = None;
            } else if close {
                self.camera_menu = None;
            }
        }
        // The calendar.
        if let Some((opened, month)) = self.calendar {
            let (res, close) = popup(ui, Id::unique("ev-calendar"), lr.left_bottom() + Vec2::new(0.0, 6.0), Align2::LEFT_TOP, 280.0, opened, |ui| calendar(ui, month, top_day));
            match res {
                CalendarResult::Pick(d) => {
                    self.calendar = None;
                    self.go_to(m, &feed, d);
                }
                CalendarResult::Month(mo) => self.calendar = Some((opened, mo)),
                CalendarResult::None if close => self.calendar = None,
                CalendarResult::None => {}
            }
        }
        self.feed = Some((feed_key, feed));
        play
    }

    /// Show a day: scroll to it when it's in the feed, else start the feed over from it (or load it next if it's the
    /// day just below the feed's end).
    fn go_to(&mut self, m: &mut Model, feed: &Feed, d: NaiveDate) {
        if d > util::today() {
            return;
        }
        let mut y = 4.0;
        for r in &feed.rows {
            if matches!(r, Row::Day { day, .. } if *day == d) {
                self.scroll_to = Some(y);
                return;
            }
            y += r.height();
        }
        let last = m.events.days.last();
        if let Some(l) = last {
            if Some(d) == l.day.pred_opt() && !m.events.end && l.events.is_some() && !m.events.days.iter().any(|x| x.loading) {
                self.resume_at = m.events.days.len();
                self.pending_day = Some(d);
                m.load_older_events();
                return;
            }
        }
        m.load_events(Some(d));
    }
}

fn feed_note(ui: &mut Ui, r: Rect, s: &str, action: &str, id: Id) -> bool {
    text_clipped(ui, Pos2::new(r.center().x, r.top() + 22.0), Align2::CENTER_CENTER, s, font(13.0), MUTED, r.width() - 32.0);
    let tw = text_width(ui, action, bold(14.0)) + 24.0;
    let br = Rect::from_center_size(Pos2::new(r.center().x, r.top() + 54.0), Vec2::new(tw, 32.0));
    let resp = click(ui, br, id);
    ui.painter().rect_filled(br, 10, hover_tint(&resp));
    text(ui, br.center(), Align2::CENTER_CENTER, action, bold(14.0), ACCENT);
    resp.clicked()
}

/// One event: its picture (loaded once the row has been on screen a moment), what was detected, the camera, the
/// time. Returns clicked.
pub fn event_row(ui: &mut Ui, m: &mut Model, e: &RecordedEvent, camera: Option<&str>, r: Rect, selected: bool) -> bool {
    let resp = click(ui, r, Id::unique(("ev-row", &e.sn, &e.id)));
    if selected {
        ui.painter().rect_filled(r, 12, alpha(ACCENT, 0.16));
        ui.painter().rect_stroke(r, 12, Stroke::new(1.0, alpha(ACCENT, 0.55)), StrokeKind::Inside);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 12, white(0x0A));
    }
    let types: Vec<String> = if e.types.is_empty() { vec!["motion".into()] } else { e.types.clone() };
    let th = Rect::from_min_size(r.min + Vec2::new(6.0, 6.0), Vec2::new(136.0, 76.5));
    ui.painter().rect_filled(th, 9, PANEL2);
    if ui.is_rect_visible(th) {
        if let Some(tex) = m.event_picture(e) {
            let shape = egui::epaint::RectShape::filled(th, 9, Color32::WHITE).with_texture(tex, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)));
            ui.painter().add(shape);
        } else if m.has_tried_event_picture(e) {
            icons::paint_at(ui.painter(), icons::event_icon(&types[0]), th.center(), 22.0, MUTED);
        }
    }
    let dur = (e.end_sec - e.start_sec).max(0);
    if dur > 0 {
        let s = if dur >= 60 { format!("{}:{:02}", dur / 60, dur % 60) } else { format!("0:{dur:02}") };
        let w = text_width(ui, &s, bold(10.0)) + 10.0;
        let br = Rect::from_min_size(Pos2::new(th.right() - 4.0 - w, th.bottom() - 4.0 - 16.0), Vec2::new(w, 16.0));
        ui.painter().rect_filled(br, 5, black(0x99));
        text(ui, br.center(), Align2::CENTER_CENTER, s, bold(10.0), Color32::WHITE);
    }
    let x = th.right() + 12.0;
    let maxw = r.right() - x - if selected { 116.0 } else { 80.0 }; // the star and download (and delete) sit at the right
    let mut ix = x;
    let y1 = r.center().y - (if camera.is_some() { 20.0 } else { 10.0 });
    for t in &types {
        icons::paint_at(ui.painter(), icons::event_icon(t), Pos2::new(ix + 7.5, y1), 15.0, event_tint(t));
        ix += 19.0;
    }
    let label = types.iter().map(|t| util::event_label(t)).collect::<Vec<_>>().join(" · ");
    text_clipped(ui, Pos2::new(ix + 2.0, y1), Align2::LEFT_CENTER, &label, bold(14.0), TEXT, (maxw - (ix - x)).max(10.0));
    let mut y = y1 + 20.0;
    if let Some(c) = camera {
        text_clipped(ui, Pos2::new(x, y), Align2::LEFT_CENTER, c, font(13.0), Color32::from_rgb(0xC3, 0xC8, 0xD2), maxw);
        y += 19.0;
    }
    let mut tx = x;
    if selected {
        icons::paint_at(ui.painter(), Icon::Play, Pos2::new(x + 5.5, y), 11.0, ACCENT);
        tx += 15.0;
    }
    text(ui, Pos2::new(tx, y), Align2::LEFT_CENTER, clock12(e.start_sec, false), font(12.0), if selected { TEXT } else { MUTED });
    // The star (favourite), download, and on the clip being played, delete.
    let mut other = false;
    if crate::event_edit::FAVOURITES {
        let star = Pos2::new(r.right() - 58.0, r.center().y);
        let sr = icon_button(ui, star, 34.0, if e.favorite { Icon::StarFill } else { Icon::Star }, 18.0, if e.favorite { WARN } else { MUTED }, Id::unique(("ev-star", &e.sn, &e.id)), true)
            .on_hover_text(if e.favorite { "Remove from favourites" } else { "Add to favourites" });
        if sr.clicked() {
            crate::event_edit::request(ui.ctx(), crate::event_edit::Request::Favorite(e.clone(), !e.favorite));
        }
        other = sr.clicked();
    }
    let dl = Pos2::new(r.right() - 22.0, r.center().y);
    if crate::downloads::busy(ui.ctx(), e) {
        let id = Id::unique(("ev-dl", &e.sn, &e.id));
        other |= click(ui, Rect::from_center_size(dl, Vec2::splat(34.0)), id).on_hover_text("Downloading…").clicked();
        spinner(ui, dl, 8.0, ACCENT, 2.0);
    } else if crate::downloads::saved(ui.ctx(), e) {
        let dr = icon_button(ui, dl, 34.0, Icon::Check, 18.0, OK, Id::unique(("ev-dl", &e.sn, &e.id)), true).on_hover_text("Saved (Videos\\eufyX); click to download it again");
        if dr.clicked() {
            crate::downloads::request(ui.ctx(), vec![e.clone()]);
            other = true;
        }
    } else {
        let dr = icon_button(ui, dl, 34.0, Icon::Download, 18.0, MUTED, Id::unique(("ev-dl", &e.sn, &e.id)), true).on_hover_text("Download the clip (Videos\\eufyX)");
        if dr.clicked() {
            crate::downloads::request(ui.ctx(), vec![e.clone()]);
            other = true;
        }
    }
    if selected {
        let tr = icon_button(ui, Pos2::new(r.right() - if crate::event_edit::FAVOURITES { 94.0 } else { 58.0 }, r.center().y), 34.0, Icon::Trash, 17.0, MUTED, Id::unique(("ev-trash", &e.sn, &e.id)), true).on_hover_text("Delete this event");
        if tr.clicked() {
            crate::event_edit::request(ui.ctx(), crate::event_edit::Request::Delete(vec![e.clone()]));
            other = true;
        }
    }
    resp.clicked() && !other
}

/// A round check box (choosing events).
fn check_mark(ui: &Ui, c: Pos2, on: bool) {
    if on {
        ui.painter().circle_filled(c, 11.0, ACCENT);
        icons::paint_at(ui.painter(), Icon::Check, c, 15.0, Color32::WHITE);
    } else {
        ui.painter().circle_filled(c, 11.0, black(0x80));
        ui.painter().circle_stroke(c, 10.0, Stroke::new(1.5, Color32::WHITE));
    }
}

enum CalendarResult {
    None,
    Pick(NaiveDate),
    Month(NaiveDate),
}

/// A month grid; days after today are dimmed.
fn calendar(ui: &mut Ui, month: NaiveDate, selected: NaiveDate) -> CalendarResult {
    let today = util::today();
    let mut res = CalendarResult::None;
    let (hr, _) = ui.allocate_exact_size(Vec2::new(280.0, 36.0), Sense::hover());
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    text(ui, Pos2::new(hr.left() + 6.0, hr.center().y), Align2::LEFT_CENTER, format!("{} {}", MONTHS[month.month0() as usize], month.year()), bold(15.0), TEXT);
    let prev = if month.month() == 1 { NaiveDate::from_ymd_opt(month.year() - 1, 12, 1) } else { NaiveDate::from_ymd_opt(month.year(), month.month() - 1, 1) }.unwrap();
    let next = if month.month() == 12 { NaiveDate::from_ymd_opt(month.year() + 1, 1, 1) } else { NaiveDate::from_ymd_opt(month.year(), month.month() + 1, 1) }.unwrap();
    if icon_button(ui, Pos2::new(hr.right() - 52.0, hr.center().y), 32.0, Icon::Left, 16.0, TEXT, Id::unique("cal-prev"), true).clicked() {
        res = CalendarResult::Month(prev);
    }
    if icon_button(ui, Pos2::new(hr.right() - 16.0, hr.center().y), 32.0, Icon::Right, 16.0, TEXT, Id::unique("cal-next"), next <= today).clicked() {
        res = CalendarResult::Month(next);
    }
    let (wr, _) = ui.allocate_exact_size(Vec2::new(280.0, 24.0), Sense::hover());
    let cw = 280.0 / 7.0;
    for (i, d) in ["M", "T", "W", "T", "F", "S", "S"].iter().enumerate() {
        text(ui, Pos2::new(wr.left() + cw * (i as f32 + 0.5), wr.center().y), Align2::CENTER_CENTER, d, font(12.0), MUTED);
    }
    let lead = month.weekday().num_days_from_monday() as i32;
    let days = (next - month).num_days() as i32;
    let rows = (lead + days + 6) / 7;
    let (gr, _) = ui.allocate_exact_size(Vec2::new(280.0, rows as f32 * 36.0), Sense::hover());
    for k in 0..days {
        let cell = lead + k;
        let (row, c) = (cell / 7, cell % 7);
        let d = month + chrono::Duration::days(k as i64);
        let r = Rect::from_center_size(Pos2::new(gr.left() + cw * (c as f32 + 0.5), gr.top() + 36.0 * (row as f32 + 0.5)), Vec2::splat(32.0));
        let ok = d <= today;
        let resp = click_enabled(ui, r, Id::unique(("cal-day", d)), ok);
        let on = d == selected;
        if on {
            ui.painter().circle_filled(r.center(), 16.0, ACCENT);
        } else if resp.hovered() {
            ui.painter().circle_filled(r.center(), 16.0, white(0x14));
        } else if d == today {
            ui.painter().circle_stroke(r.center(), 15.5, Stroke::new(1.0, ACCENT));
        }
        text(ui, r.center(), Align2::CENTER_CENTER, d.day().to_string(), if on { bold(13.0) } else { font(13.0) }, if !ok { LINE } else if on { Color32::WHITE } else { TEXT });
        if resp.clicked() {
            res = CalendarResult::Pick(d);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(start: &str, end: &str, fav: bool, people: &[&str]) -> RecordedEvent {
        RecordedEvent {
            id: "1".into(), sn: "s".into(), start: start.into(), end: end.into(), start_sec: 0, end_sec: 0, types: vec!["person".into()],
            favorite: fav, person_ids: people.iter().map(|p| p.to_string()).collect(),
        }
    }

    #[test]
    fn filters() {
        let seen = vec![stamp("2026-09-19 18:33:28").unwrap()];
        let f = Filters { kind: None, favourites: false, person: Some("7"), seen: &seen };
        assert!(f.keep(&ev("2026-09-19 18:33:30", "2026-09-19 18:34:00", false, &[])));
        assert!(f.keep(&ev("2026-09-19 18:32:00", "2026-09-19 18:33:24", false, &[])));
        assert!(!f.keep(&ev("2026-09-19 18:34:00", "2026-09-19 18:35:00", false, &[])));
        assert!(f.keep(&ev("2026-10-01 10:00:00", "2026-10-01 10:01:00", false, &["7"])));
        let fav = Filters { favourites: true, ..Default::default() };
        assert!(fav.keep(&ev("2026-10-01 10:00:00", "2026-10-01 10:01:00", true, &[])));
        assert!(!fav.keep(&ev("2026-10-01 10:00:00", "2026-10-01 10:01:00", false, &[])));
        assert!(!Filters::default().any());
    }
}
