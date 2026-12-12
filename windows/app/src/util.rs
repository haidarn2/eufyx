//! Small shared helpers: time, the 12-hour clock and day labels (Android's ui/Format.kt), the house clock.

use chrono::{Datelike, NaiveDate};
use eufy_core::home_time;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn now_sec() -> i64 { now_ms() / 1000 }

pub const DAY: i32 = 86400;

/// The refresh buttons' hint (with the key that does the same).
pub const REFRESH_HINT: &str = if cfg!(target_os = "macos") { "Refresh (⌘R)" } else { "Refresh (F5)" };

/// 12-hour clock for seconds since midnight: "5:53 AM", or "5:53:08 AM" with seconds.
pub fn clock12(sec: i32, seconds: bool) -> String {
    let s = sec.rem_euclid(86400);
    let h = s / 3600;
    let m = (s / 60) % 60;
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    let ap = if h < 12 { "AM" } else { "PM" };
    if seconds {
        format!("{h12}:{m:02}:{:02} {ap}", s % 60)
    } else {
        format!("{h12}:{m:02} {ap}")
    }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub fn month_day(d: NaiveDate) -> String { format!("{} {}", MONTHS[d.month0() as usize], d.day()) }

/// "Thu, Dec 3".
pub fn weekday_month_day(d: NaiveDate) -> String { format!("{}, {}", WEEKDAYS[d.weekday().num_days_from_monday() as usize], month_day(d)) }

pub fn today() -> NaiveDate { home_time::today() }

/// "Today", "Yesterday", "Thu, Dec 3".
pub fn day_label(d: NaiveDate) -> String {
    let t = today();
    if d == t {
        "Today".into()
    } else if Some(d) == t.pred_opt() {
        "Yesterday".into()
    } else {
        weekday_month_day(d)
    }
}

/// "Dec 3" this year, "Dec 3, 2025" otherwise.
pub fn short_date(d: NaiveDate) -> String {
    if d.year() == today().year() {
        month_day(d)
    } else {
        format!("{}, {}", month_day(d), d.year())
    }
}

/// "2026-12-05 05:53:48" → "today, 5:53 AM" / "yesterday, 4:20 PM" / "Nov 30, 10:49 AM".
pub fn when_label(stamp: Option<&str>) -> String {
    let Some(s) = stamp.filter(|s| s.len() >= 16) else { return String::new() };
    let Ok(day) = NaiveDate::parse_from_str(&s[..10], "%Y-%m-%d") else { return String::new() };
    let h: i32 = s[11..13].parse().unwrap_or(0);
    let m: i32 = s[14..16].parse().unwrap_or(0);
    let t = clock12(h * 3600 + m * 60, false);
    let td = today();
    if day == td {
        format!("today, {t}")
    } else if Some(day) == td.pred_opt() {
        format!("yesterday, {t}")
    } else {
        format!("{}, {t}", month_day(day))
    }
}

/// "1 event", "6 events".
pub fn plural(n: usize, word: &str) -> String { format!("{n} {word}{}", if n == 1 { "" } else { "s" }) }

pub fn event_label(t: &str) -> String {
    match t {
        "person" => "Person".into(),
        "vehicle" => "Vehicle".into(),
        "pet" => "Pet".into(),
        "motion" => "Motion".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

pub fn parse_day(s: &str) -> Option<NaiveDate> { NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok() }

pub fn day_string(d: NaiveDate) -> String { d.format("%Y-%m-%d").to_string() }

/// The HomeBase's midnight of `d`, unix seconds.
pub fn day_start(d: NaiveDate) -> i64 { home_time::day_start(d) }

/// "45 s behind", "2 min behind", "1 h 5 min behind".
pub fn behind_label(s: i32) -> String {
    if s < 60 {
        format!("{s} s behind")
    } else if s < 3600 {
        format!("{} min behind", s / 60)
    } else {
        let (h, m) = (s / 3600, (s % 3600) / 60);
        if m == 0 { format!("{h} h behind") } else { format!("{h} h {m} min behind") }
    }
}

/// "12 AM", "5 PM".
pub fn hour_label(h: i32) -> String {
    match h {
        0 => "12 AM".into(),
        1..=11 => format!("{h} AM"),
        12 => "12 PM".into(),
        _ => format!("{} PM", h - 12),
    }
}

/// Epoch seconds (or ms) as a local date "6 Dec 2026, 14:05"; other text as is.
pub fn date_text(v: &str) -> String {
    let Ok(n) = v.trim().parse::<i64>() else { return v.to_string() };
    if n <= 0 {
        return v.to_string();
    }
    let ms = if n > 100_000_000_000 { n } else { n * 1000 };
    match chrono::DateTime::from_timestamp_millis(ms) {
        Some(t) => {
            let l = t.with_timezone(&chrono::Local);
            format!("{} {} {}, {}", l.day(), MONTHS[l.month0() as usize], l.year(), l.format("%H:%M"))
        }
        None => v.to_string(),
    }
}

/// The last four characters of a serial (for logs: never the whole serial).
pub fn tail4(sn: &str) -> &str { &sn[sn.len().saturating_sub(4)..] }
