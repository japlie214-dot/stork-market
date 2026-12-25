//! Zones, calendar arithmetic as Go's time does it, and str.format_time, which
//! writes a time by a Java SimpleDateFormat pattern, as TradingView does.

use std::sync::Arc;

use chrono::{DateTime, Offset, TimeZone};
use chrono_tz::{OffsetName, Tz};
use rb_lang::tf;

use crate::builtins::{given, need};
use crate::compile::{CResult, Compiler, Cx, VKind, text_x};
use crate::lex::{Text, err_at};
use crate::parse::CallX;
use crate::run::Machine;

/// Go's *time.Location: an IANA zone, or a fixed offset named as Java names it
/// (GMT+05:30).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Zone {
    Tz(Tz),
    /// offset in seconds east of UTC
    Fixed { name: Arc<str>, offset: i32 },
}

impl Default for Zone {
    fn default() -> Self {
        Zone::Tz(Tz::UTC)
    }
}

impl From<Tz> for Zone {
    fn from(tz: Tz) -> Self {
        Zone::Tz(tz)
    }
}

/// An instant in a zone.
pub(crate) struct Civil {
    pub year: i64,
    /// 1 to 12
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
    /// 0 is Sunday
    pub weekday: u32,
    /// days since 1 January 1970, in the zone
    pub days: i64,
    /// seconds east of UTC
    pub offset: i32,
    /// the zone's name then, as EST or +0545
    pub abbr: String,
}

impl Civil {
    /// The day of the year, from 1.
    pub fn year_day(&self) -> i64 {
        self.days - days_from_civil(self.year, 1, 1) + 1
    }

    /// The ISO 8601 week.
    pub fn iso_week(&self) -> i64 {
        let thursday = self.days + 3 - i64::from((self.weekday + 6) % 7);
        let (year, _, _) = civil_from_days(thursday);
        (thursday - days_from_civil(year, 1, 1)) / 7 + 1
    }
}

/// The date `days` after 1 January 1970 (Howard Hinnant's algorithm).
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A signed offset as tzdata writes a zone with no name: +05 or +0545.
fn numeric_abbr(offset: i32) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.unsigned_abs() / 60;
    match minutes % 60 {
        0 => format!("{sign}{:02}", minutes / 60),
        m => format!("{sign}{:02}{m:02}", minutes / 60),
    }
}

/// +hhmm, or +hh:mm with sep.
fn offset_text(offset: i32, sep: &str) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.unsigned_abs() / 60;
    format!("{sign}{:02}{sep}{:02}", minutes / 60, minutes % 60)
}

impl Zone {
    pub fn fixed(name: impl Into<Arc<str>>, offset: i32) -> Zone {
        Zone::Fixed { name: name.into(), offset }
    }

    /// Go's time.LoadLocation, but for "Local": a script's times would differ
    /// by who runs it.
    pub fn load(name: &str) -> Option<Zone> {
        if name.is_empty() || name == "UTC" {
            return Some(Zone::default());
        }
        name.parse::<Tz>().ok().map(Zone::Tz)
    }

    /// The zone's name, as Location.String() gives it.
    pub fn name(&self) -> &str {
        match self {
            Zone::Tz(tz) => tz.name(),
            Zone::Fixed { name, .. } => name,
        }
    }

    /// The offset and the name in force at utc seconds.
    fn lookup(&self, utc: i64) -> (i32, String) {
        match self {
            Zone::Fixed { name, offset } => (*offset, name.to_string()),
            Zone::Tz(tz) => {
                // Past what chrono holds, the rule at its end.
                const BOUND: i64 = 8_000_000_000_000;
                let at = DateTime::from_timestamp(utc.clamp(-BOUND, BOUND), 0).unwrap_or_default().naive_utc();
                let o = tz.offset_from_utc_datetime(&at);
                let offset = o.fix().local_minus_utc();
                let name = o.abbreviation().map_or_else(|| numeric_abbr(offset), str::to_owned);
                (offset, name)
            }
        }
    }

    fn offset_at(&self, utc: i64) -> i64 {
        match self {
            Zone::Fixed { offset, .. } => i64::from(*offset),
            Zone::Tz(_) => i64::from(self.lookup(utc).0),
        }
    }

    /// The instant ms (Unix milliseconds) in the zone.
    pub(crate) fn civil(&self, ms: i64) -> Civil {
        let utc = ms.div_euclid(1000);
        let (offset, abbr) = self.lookup(utc);
        let local = utc.saturating_add(i64::from(offset));
        let days = local.div_euclid(86_400);
        let secs = local.rem_euclid(86_400) as u32;
        let (year, month, day) = civil_from_days(days);
        Civil {
            year,
            month,
            day,
            hour: secs / 3600,
            minute: secs / 60 % 60,
            second: secs % 60,
            millis: ms.rem_euclid(1000) as u32,
            weekday: (days + 4).rem_euclid(7) as u32,
            days,
            offset,
            abbr,
        }
    }

    /// Go's time.Date(…).UnixMilli(): fields past their range carry over, and
    /// a time a DST change skips or repeats takes the offset Go takes.
    pub(crate) fn date(&self, year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
        // Far enough past any chart, and far from overflowing.
        const LIMIT: i64 = 1_000_000_000_000;
        let held = |v: i64| v.clamp(-LIMIT, LIMIT);
        let m0 = held(month) - 1;
        let year = (held(year) + m0.div_euclid(12)).clamp(-1_000_000_000, 1_000_000_000);
        let month = m0.rem_euclid(12) as u32 + 1;
        let days = i128::from(days_from_civil(year, month, 1)) + i128::from(held(day)) - 1;
        let local = days * 86_400
            + i128::from(held(hour)) * 3600
            + i128::from(held(minute)) * 60
            + i128::from(held(second));
        let local = local.clamp(i128::from(i64::MIN / 2000), i128::from(i64::MAX / 2000)) as i64;
        let utc = local - self.offset_at(local - self.offset_at(local));
        utc * 1000
    }

    /// ms as Go's "2006-01-02 15:04 MST" writes it.
    pub(crate) fn stamp(&self, ms: i64) -> String {
        let c = self.civil(ms);
        format!("{:04}-{:02}-{:02} {:02}:{:02} {}", c.year, c.month, c.day, c.hour, c.minute, c.abbr)
    }
}

/// year, month, dayofmonth, dayofweek, hour, minute, second or weekofyear of c.
pub(crate) fn time_part(c: &Civil, part: &str) -> f64 {
    match part {
        "year" => c.year as f64,
        "month" => f64::from(c.month),
        "dayofmonth" => f64::from(c.day),
        "dayofweek" => f64::from(c.weekday) + 1.0,
        "hour" => f64::from(c.hour),
        "minute" => f64::from(c.minute),
        "second" => f64::from(c.second),
        _ => c.iso_week() as f64,
    }
}

/// str.format_time(time, format, timezone): time, in the exchange's zone where
/// timezone is not given or empty.
pub(crate) fn compile_format_time(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let params = ["time", "format", "timezone"];
    need(x, a, &params, &["time"])?;
    for i in 1..params.len() {
        if given(&a[i]) && a[i].k != VKind::Str {
            return Err(err_at(&a[i].tok, tf!("%s 的参数 %s 要是文字", &*x.func, params[i])));
        }
    }
    let value = a[0].num();
    let pattern = given(&a[1]).then(|| a[1].text());
    let zone = given(&a[2]).then(|| a[2].text());
    Ok(text_x(move |m| {
        let mut value = value(m);
        let pattern: Text = match &pattern {
            Some(p) => p(m),
            None => "yyyy-MM-dd'T'HH:mm:ssZ".into(),
        };
        let mut loc = m.env.loc.clone();
        if let Some(zone) = &zone {
            let zone = zone(m);
            if !zone.is_empty() {
                match format_time_location(&zone) {
                    Some(z) => loc = z,
                    None => m.run_err(tf!("str.format_time 认不出时区 %q", &*zone)),
                }
            }
        }
        if value.is_nan() {
            value = 0.0; // na is the Unix epoch, as on TradingView
        }
        if value.is_infinite() || value < -9_223_372_036_854_775_808.0 || value >= 9_223_372_036_854_775_808.0 {
            m.run_err(tf!("str.format_time 的时间 %v 超出了能写的范围", value));
        }
        format_time_text(m, &loc.civil(value as i64), &pattern).into()
    }))
}

/// The zone of an IANA name or of UTC/GMT and an offset: H, HH, H:mm, HH:mm or
/// HHmm after its sign. A zone of an offset alone is named as Java names it,
/// GMT+05:30, and one of no offset GMT.
pub(crate) fn format_time_location(zone: &str) -> Option<Zone> {
    if zone == "UTC" || zone == "GMT" {
        return Some(Zone::fixed("GMT", 0));
    }
    if let Some(offset) = zone.strip_prefix("UTC")
        && !offset.is_empty()
    {
        return offset_zone(offset);
    }
    if let Some(offset) = zone.strip_prefix("GMT")
        && offset.starts_with(['+', '-'])
    {
        return offset_zone(offset);
    }
    if zone == "Local" {
        // the machine's zone: a script's text would differ by who runs it
        return None;
    }
    Zone::load(zone)
}

/// The zone of offset, a sign and H, HH, H:mm, HH:mm or HHmm.
pub(crate) fn offset_zone(offset: &str) -> Option<Zone> {
    if offset.len() < 2 || !offset.starts_with(['+', '-']) {
        return None;
    }
    let (sign, rest) = offset.split_at(1);
    let (mut hours, mut minutes, colon) = match rest.split_once(':') {
        Some((h, m)) => (h, m, true),
        None => (rest, "", false),
    };
    if colon && minutes.len() != 2 || hours.len() > 2 && (colon || hours.len() != 4) {
        return None;
    }
    if hours.len() == 4 {
        (hours, minutes) = (hours.get(..2)?, hours.get(2..)?);
    } else if !colon {
        minutes = "00";
    }
    // Digits alone: Rust's parser would take a plus sign, Go's does not.
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u8>().ok()).flatten()
    };
    let (h, mi) = (number(hours)?, number(minutes)?);
    if h > 23 || mi > 59 {
        return None;
    }
    let mut seconds = i32::from(h) * 3600 + i32::from(mi) * 60;
    if seconds == 0 {
        return Some(Zone::fixed("GMT", 0));
    }
    if sign == "-" {
        seconds = -seconds;
    }
    Some(Zone::fixed(format!("GMT{sign}{h:02}:{mi:02}"), seconds))
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];
const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// at written by pattern: a run of one letter is a field, text in quotes and
/// what is no letter is as it is.
fn format_time_text(m: &Machine, at: &Civil, pattern: &str) -> String {
    let b = pattern.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut quoted = false;
    let mut i = 0;
    // The weekday of 1 January of at's year, or of the 1st of its month.
    let weekday_of = |month: u32| {
        let days = days_from_civil(at.year, month, 1);
        (days + 4).rem_euclid(7)
    };
    while i < b.len() {
        let ch = b[i];
        if ch == b'\'' {
            if i + 1 < b.len() && b[i + 1] == b'\'' {
                out.push(b'\'');
                i += 2;
            } else {
                quoted = !quoted;
                i += 1;
            }
            continue;
        }
        if quoted || !ch.is_ascii_alphabetic() {
            out.push(ch);
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < b.len() && b[end] == ch {
            end += 1;
        }
        let width = end - i;
        let mut number: i64 = -1;
        let mut text = |s: &str| out.extend_from_slice(s.as_bytes());
        match ch {
            b'y' => {
                number = at.year;
                if width == 2 {
                    number %= 100;
                }
            }
            b'M' => {
                let name = MONTHS[at.month as usize - 1];
                match width {
                    1 | 2 => number = i64::from(at.month),
                    3 => text(&name[..3]),
                    _ => text(name),
                }
            }
            b'd' => number = i64::from(at.day),
            b'D' => number = at.year_day(),
            b'E' => {
                let name = WEEKDAYS[at.weekday as usize];
                text(if width < 4 { &name[..3] } else { name });
            }
            b'w' => {
                // the US week: from Sunday, the one of 1 January the first, in
                // late December too
                number = 1;
                if at.month != 12 || i64::from(at.day) + 6 - i64::from(at.weekday) <= 31 {
                    number = (at.year_day() - 1 + weekday_of(1)) / 7 + 1;
                }
            }
            b'W' => {
                // weeks from Sunday, the one of the 1st the first
                number = (i64::from(at.day) - 1 + weekday_of(at.month)) / 7 + 1;
            }
            b'a' => text(if at.hour < 12 { "AM" } else { "PM" }),
            b'h' => number = i64::from((at.hour + 11) % 12 + 1),
            b'H' => number = i64::from(at.hour),
            b'm' => number = i64::from(at.minute),
            b's' => number = i64::from(at.second),
            b'S' => number = i64::from(at.millis),
            b'Z' => text(&offset_text(at.offset, "")),
            b'z' => {
                if width >= 4 {
                    m.run_err(tf!("str.format_time 不支持时区全名 %q，请用 z 或 Z", &pattern[i..end]));
                }
                if at.abbr.starts_with(['+', '-']) {
                    // Etc/GMT-3's +03
                    text("GMT");
                    text(&offset_text(at.offset, ":"));
                } else {
                    text(&at.abbr);
                }
            }
            _ => m.run_err(tf!("str.format_time 不支持格式符 %q", &pattern[i..end])),
        }
        if number >= 0 {
            out.extend_from_slice(format!("{number:0width$}").as_bytes());
        }
        i = end;
    }
    if quoted {
        m.run_err(tf!("str.format_time 的格式 %q 里有引号没配对", pattern));
    }
    String::from_utf8_lossy(&out).into_owned()
}
