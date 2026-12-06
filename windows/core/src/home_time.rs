//! The house's clock (Kotlin `HomeTime`). Recordings are filed by the HomeBase's own wall-clock time (event rows,
//! day folders, the time burned into the picture), so days, "today" and times of day are the HomeBase's, whatever
//! zone the PC is in. Set from the HomeBase's `time_zone` once the device list is in ([`crate::Backend::devices`]
//! does it); until then, the PC's zone.
//!
//! Windows has no tz database to match against, so the POSIX rule itself is the zone: its offsets are evaluated
//! directly (`Mm.w.d[/time]` rules, which is what eufy sends).

use chrono::{DateTime, Datelike, Local, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use std::sync::RwLock;

use crate::api::{Device, DeviceKind};

/// A transition rule: month 1..12, week 1..5 (5 = last), weekday 0 = Sunday, seconds into the (local) day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule { pub month: u32, pub week: u32, pub weekday: u32, pub time: i32 }

/// A POSIX TZ zone: standard offset, and optionally daylight time between two yearly rules. Offsets in seconds EAST
/// of Greenwich (the opposite of POSIX's sign).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PosixZone { pub std: i32, pub dst: Option<(i32, Rule, Rule)> }

/// The zone the house clock uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HomeZone { Local, Posix(PosixZone) }

impl Rule {
    /// The local date/time this rule fires in `year` (in seconds since the epoch on a naive UTC clock).
    fn local_secs(&self, year: i32) -> i64 {
        let first = NaiveDate::from_ymd_opt(year, self.month, 1).unwrap();
        let dow_first = first.weekday().num_days_from_sunday();
        let mut day = 1 + (7 + self.weekday as i64 - dow_first as i64) % 7 + (self.week.min(5) as i64 - 1) * 7;
        let dim = days_in_month(year, self.month) as i64;
        while day > dim { day -= 7; }
        let d = NaiveDate::from_ymd_opt(year, self.month, day as u32).unwrap();
        d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() + self.time as i64
    }
}

fn days_in_month(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1).unwrap().pred_opt().unwrap().day()
}

impl PosixZone {
    /// Offset (seconds east) at an instant.
    pub fn offset_at(&self, epoch: i64) -> i32 {
        let Some((dst, start, end)) = self.dst else { return self.std };
        let year = DateTime::<Utc>::from_timestamp(epoch + self.std as i64, 0).map(|d| d.year()).unwrap_or(1970);
        let on = start.local_secs(year) - self.std as i64; // start: wall clock still on standard time
        let off = end.local_secs(year) - dst as i64; // end: wall clock on daylight time
        let in_dst = if on < off { epoch >= on && epoch < off } else { epoch >= on || epoch < off };
        if in_dst { dst } else { self.std }
    }
    pub fn is_fixed(&self) -> bool { self.dst.is_none() }
}

impl HomeZone {
    pub fn offset_at(&self, epoch: i64) -> i32 {
        match self {
            HomeZone::Posix(z) => z.offset_at(epoch),
            HomeZone::Local => Local.timestamp_opt(epoch, 0).single().map(|t| t.offset().local_minus_utc()).unwrap_or(0),
        }
    }

    /// Epoch second of a wall-clock time (in a DST overlap the first of the two; in a gap, shifted forward).
    pub fn epoch(&self, t: NaiveDateTime) -> i64 {
        let naive = t.and_utc().timestamp();
        match self {
            HomeZone::Local => match Local.from_local_datetime(&t) {
                LocalResult::Single(x) => x.timestamp(),
                LocalResult::Ambiguous(a, b) => a.timestamp().min(b.timestamp()),
                LocalResult::None => naive - self.offset_at(naive - 86_400) as i64,
            },
            HomeZone::Posix(z) => {
                let mut offs = vec![z.std];
                if let Some((d, _, _)) = z.dst { offs.push(d); }
                let mut valid: Vec<i64> = offs.iter().map(|&o| naive - o as i64).filter(|&e| z.offset_at(e) as i64 == naive - e).collect();
                valid.sort();
                match valid.first() {
                    Some(&e) => e,
                    // A gap (spring forward): the offset before the transition, like java.time.
                    None => naive - z.offset_at(naive - 86_400) as i64,
                }
            }
        }
    }

    pub fn local(&self, epoch: i64) -> NaiveDateTime {
        DateTime::<Utc>::from_timestamp(epoch + self.offset_at(epoch) as i64, 0).map(|d| d.naive_utc()).unwrap_or_default()
    }
}

static ZONE: RwLock<HomeZone> = RwLock::new(HomeZone::Local);

pub fn zone() -> HomeZone { *ZONE.read().unwrap() }

fn now_epoch() -> i64 { Utc::now().timestamp() }

pub fn today() -> NaiveDate { now().date() }
pub fn now() -> NaiveDateTime { zone().local(now_epoch()) }

/// Epoch second of the house's midnight starting `d`.
pub fn day_start(d: NaiveDate) -> i64 { zone().epoch(d.and_time(NaiveTime::MIN)) }

/// Epoch second of a house wall-clock time (in a DST overlap, the first of the two).
pub fn epoch(t: NaiveDateTime) -> i64 { zone().epoch(t) }

pub fn date(epoch_sec: i64) -> NaiveDate { zone().local(epoch_sec).date() }

/// "yyyy-MM-dd" of today on the house clock.
pub fn today_string() -> String { today().format("%Y-%m-%d").to_string() }

/// The house's zone from a device list: a HomeBase's rule, else any device's.
pub fn set_from(devices: &[Device]) {
    let rule = devices.iter().find(|d| d.kind == DeviceKind::HomeBase && d.time_zone().is_some()).and_then(|d| d.time_zone())
        .or_else(|| devices.iter().find_map(|d| d.time_zone()));
    set(rule);
}

/// From the HomeBase's `time_zone` (e.g. "EST5EDT,M3.2.0,M11.1.0|1.1203"); unreadable or None keeps the current zone.
pub fn set(posix: Option<&str>) {
    if let Some(z) = zone_of(posix) { *ZONE.write().unwrap() = z; }
}

/// A POSIX TZ rule as a zone; the PC's own zone when its offsets agree over this year and the next (the usual case, at
/// home, which also keeps any historic quirks of the named zone).
pub fn zone_of(posix: Option<&str>) -> Option<HomeZone> {
    let rules = rules_of(posix?)?;
    let start = NaiveDate::from_ymd_opt(Utc::now().year(), 1, 1)?.and_time(NaiveTime::MIN).and_utc().timestamp();
    let same = (0..2 * 366 * 4).all(|i| {
        let t = start + i * 6 * 3600;
        HomeZone::Local.offset_at(t) == rules.offset_at(t)
    });
    Some(if same { HomeZone::Local } else { HomeZone::Posix(rules) })
}

/// Parse "STDoffset[DST[offset][,start[/time],end[/time]]]" (only the Mm.w.d rule form).
pub fn rules_of(posix: &str) -> Option<PosixZone> {
    let s = posix.split('|').next().unwrap_or("").trim();
    let mut p = Cursor { s: s.as_bytes(), i: 0 };
    p.name()?;
    let std = -(p.offset()?);
    if p.at_end() { return Some(PosixZone { std, dst: None }); }
    p.name()?;
    let dst = if p.peek() != Some(b',') && !p.at_end() { -(p.offset()?) } else { std + 3600 };
    if p.at_end() { return None; } // DST named but no rule: unknown dates
    p.expect(b',')?;
    let start = p.rule()?;
    p.expect(b',')?;
    let end = p.rule()?;
    Some(PosixZone { std, dst: Some((dst, start, end)) })
}

struct Cursor<'a> { s: &'a [u8], i: usize }

impl Cursor<'_> {
    fn at_end(&self) -> bool { self.i >= self.s.len() }
    fn peek(&self) -> Option<u8> { self.s.get(self.i).copied() }
    fn expect(&mut self, c: u8) -> Option<()> { if self.peek() == Some(c) { self.i += 1; Some(()) } else { None } }

    /// "EST" or "<+03>".
    fn name(&mut self) -> Option<()> {
        if self.peek() == Some(b'<') {
            let e = self.s[self.i..].iter().position(|&c| c == b'>')? + self.i;
            self.i = e + 1;
            return Some(());
        }
        let st = self.i;
        while !self.at_end() && self.s[self.i].is_ascii_alphabetic() { self.i += 1; }
        if self.i - st >= 3 { Some(()) } else { None }
    }

    /// [+-]hh[:mm[:ss]] in seconds (POSIX sign: positive is west of Greenwich).
    fn offset(&mut self) -> Option<i32> {
        let mut sign = 1;
        if self.peek() == Some(b'+') { self.i += 1 } else if self.peek() == Some(b'-') { sign = -1; self.i += 1 }
        let mut parts: Vec<i32> = Vec::new();
        while parts.len() < 3 {
            let st = self.i;
            while !self.at_end() && self.s[self.i].is_ascii_digit() { self.i += 1; }
            if st == self.i { if parts.is_empty() { return None } else { break } }
            parts.push(std::str::from_utf8(&self.s[st..self.i]).ok()?.parse().ok()?);
            if self.peek() == Some(b':') { self.i += 1 } else { break }
        }
        Some(sign * (parts[0] * 3600 + parts.get(1).copied().unwrap_or(0) * 60 + parts.get(2).copied().unwrap_or(0)))
    }

    /// "Mm.w.d[/time]" (default time 02:00).
    fn rule(&mut self) -> Option<Rule> {
        if self.peek() != Some(b'M') { return None; }
        self.i += 1;
        let mut nums = [0u32; 3];
        for (k, n) in nums.iter_mut().enumerate() {
            let st = self.i;
            while !self.at_end() && self.s[self.i].is_ascii_digit() { self.i += 1; }
            if st == self.i { return None; }
            *n = std::str::from_utf8(&self.s[st..self.i]).ok()?.parse().ok()?;
            if k < 2 { self.expect(b'.')?; }
        }
        let time = if self.peek() == Some(b'/') { self.i += 1; self.offset()? } else { 7200 };
        if !(1..=12).contains(&nums[0]) || !(1..=5).contains(&nums[1]) || nums[2] > 6 { return None; }
        Some(Rule { month: nums[0], week: nums[1], weekday: nums[2], time })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(iso: &str) -> i64 { DateTime::parse_from_rfc3339(iso).unwrap().timestamp() }

    #[test]
    fn eastern_rules_match_toronto() {
        // The account's HomeBase: "EST5EDT,M3.2.0,M11.1.0|1.1203". Toronto's offsets at these instants.
        let r = rules_of("EST5EDT,M3.2.0,M11.1.0|1.1203").unwrap();
        let cases = [
            ("2026-01-15T12:00:00Z", -5), ("2026-03-08T06:59:00Z", -5), ("2026-03-08T07:01:00Z", -4), ("2026-07-01T12:00:00Z", -4),
            ("2026-11-01T05:59:00Z", -4), ("2026-11-01T06:01:00Z", -5), ("2027-03-14T07:01:00Z", -4), ("2027-11-07T05:59:00Z", -4),
        ];
        for (iso, h) in cases { assert_eq!(r.offset_at(t(iso)), h * 3600, "{iso}"); }
    }

    #[test]
    fn zone_of_finds_same_rules() {
        let z = zone_of(Some("EST5EDT,M3.2.0,M11.1.0|1.1203")).unwrap();
        assert_eq!(z.offset_at(t("2026-07-01T12:00:00Z")), -4 * 3600);
        assert_eq!(z.offset_at(t("2026-12-06T12:00:00Z")), -5 * 3600);
    }

    #[test]
    fn other_forms() {
        assert_eq!(zone_of(Some("CST-8")).unwrap().offset_at(0), 8 * 3600);
        assert_eq!(zone_of(Some("<+03>-3")).unwrap().offset_at(0), 3 * 3600);
        // Central Europe: last Sunday of March / October, at 02:00 and 03:00 (Paris's offsets).
        let cet = rules_of("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        for (iso, h) in [("2026-03-29T00:59:00Z", 1), ("2026-03-29T01:01:00Z", 2), ("2026-10-25T00:59:00Z", 2), ("2026-10-25T01:01:00Z", 1)] {
            assert_eq!(cet.offset_at(t(iso)), h * 3600, "{iso}");
        }
        // Southern hemisphere: Sydney, DST from the first Sunday of October to the first Sunday of April.
        let syd = rules_of("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        assert_eq!(syd.offset_at(t("2026-01-15T00:00:00Z")), 11 * 3600);
        assert_eq!(syd.offset_at(t("2026-07-15T00:00:00Z")), 10 * 3600);
        assert!(zone_of(Some("AEST-10AEDT,M10.1.0,M4.1.0/3")).is_some());
        assert!(zone_of(Some("garbage")).is_none());
        assert!(zone_of(Some("")).is_none());
    }

    #[test]
    fn wall_clock_to_epoch() {
        let z = HomeZone::Posix(rules_of("EST5EDT,M3.2.0,M11.1.0").unwrap());
        let midnight = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap().and_time(NaiveTime::MIN);
        assert_eq!(z.epoch(midnight), t("2026-07-01T04:00:00Z"));
        // Fall-back overlap: 01:30 happens twice; the first (EDT) is chosen.
        let overlap = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap().and_hms_opt(1, 30, 0).unwrap();
        assert_eq!(z.epoch(overlap), t("2026-11-01T05:30:00Z"));
        // Spring-forward gap: 02:30 doesn't exist; shifted forward to 03:30 EDT.
        let gap = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap().and_hms_opt(2, 30, 0).unwrap();
        assert_eq!(z.epoch(gap), t("2026-03-08T07:30:00Z"));
        assert_eq!(z.local(t("2026-07-01T04:00:00Z")), midnight);
    }
}
