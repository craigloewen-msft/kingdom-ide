//! A span of whole UTC calendar days, as the metrics screen measures it.
//!
//! Days are counted from the Unix epoch so the arithmetic is plain integers
//! and compiles to wasm; [`civil`] and [`days_from_civil`] convert to and from
//! year, month and day.

use crate::metrics::DAY_MS;
use crate::Timestamp;
use serde::{Deserialize, Serialize};

/// The longest span that may be measured, in days.
pub const MAX_DAYS: i64 = 365;

/// From and to, both inclusive, as days since 1970-01-01.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateRange {
    pub from: i64,
    pub to: i64,
}

/// The day `t` falls on.
pub fn day_of(t: Timestamp) -> i64 {
    t.0.div_euclid(DAY_MS)
}

/// Year, month (1-12) and day (1-31) of a day number.
pub fn civil(day: i64) -> (i64, u32, u32) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The day number of a year, month and day.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "2025-06-10".
pub fn iso(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Reads GitHub's "2026-12-21T16:00:00Z" as milliseconds since the epoch.
pub fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    let (date, time) = s.trim().split_once('T')?;
    let day = parse_iso(date)?;
    let time = time.strip_suffix('Z')?;
    let mut parts = time.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || h > 23 || m > 59 || !(0.0..61.0).contains(&sec) {
        return None;
    }
    Some(((day * 24 + h) * 60 + m) * 60_000 + (sec * 1000.0) as i64)
}

/// Reads "YYYY-MM-DD", refusing anything that is not a real date.
pub fn parse_iso(s: &str) -> Option<i64> {
    let mut parts = s.trim().split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || d == 0 {
        return None;
    }
    let day = days_from_civil(y, m, d);
    (civil(day) == (y, m, d)).then_some(day)
}

/// "10 Jun 2025".
pub fn label(day: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, m, d) = civil(day);
    format!("{d} {} {y}", MONTHS[(m - 1) as usize])
}

impl DateRange {
    /// The last `days` days, today included.
    pub fn last(days: i64, today: i64) -> Self {
        DateRange {
            from: today - days + 1,
            to: today,
        }
    }

    /// How many days it covers.
    pub fn days(&self) -> i64 {
        self.to - self.from + 1
    }

    /// Put right: in order, not past today, no longer than [`MAX_DAYS`].
    pub fn clamp(self, today: i64) -> Self {
        let (mut from, mut to) = (self.from.min(self.to), self.from.max(self.to));
        to = to.min(today);
        from = from.min(to).max(to - MAX_DAYS + 1);
        DateRange { from, to }
    }

    /// The first instant measured: midnight UTC at the start of `from`.
    pub fn start(&self) -> Timestamp {
        Timestamp(self.from * DAY_MS)
    }

    /// The instant measuring stops: the end of `to`, or `now` if that is sooner.
    pub fn end(&self, now: Timestamp) -> Timestamp {
        Timestamp(((self.to + 1) * DAY_MS - 1).min(now.0))
    }

    /// The same length, `steps` lengths later (negative for earlier).
    pub fn shift(&self, steps: i64) -> Self {
        let by = self.days() * steps;
        DateRange {
            from: self.from + by,
            to: self.to + by,
        }
    }

    /// "12 May – 10 Jun 2025".
    pub fn describe(&self) -> String {
        let (fy, _, _) = civil(self.from);
        let (ty, _, _) = civil(self.to);
        let from = label(self.from);
        let from = if fy == ty {
            from.trim_end_matches(&format!(" {fy}")).to_string()
        } else {
            from
        };
        if self.from == self.to {
            label(self.to)
        } else {
            format!("{from} \u{2013} {}", label(self.to))
        }
    }
}

/// The ranges offered with one click, with their names; the second is the default.
pub fn presets(today: i64) -> Vec<(&'static str, DateRange)> {
    let (y, m, _) = civil(today);
    let month_start = days_from_civil(y, m, 1);
    let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    vec![
        ("Last 7 days", DateRange::last(7, today)),
        ("Last 30 days", DateRange::last(30, today)),
        ("Last 90 days", DateRange::last(90, today)),
        (
            "This month",
            DateRange {
                from: month_start,
                to: today,
            },
        ),
        (
            "Last month",
            DateRange {
                from: days_from_civil(py, pm, 1),
                to: month_start - 1,
            },
        ),
        (
            "Year to date",
            DateRange {
                from: days_from_civil(y, 1, 1),
                to: today,
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_github_times() {
        assert_eq!(parse_rfc3339_ms("1970-01-02T00:00:01Z"), Some(86_401_000));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.5Z"), Some(500));
        assert_eq!(parse_rfc3339_ms("2026-12-21"), None);
        assert_eq!(parse_rfc3339_ms("2026-12-21T25:00:00Z"), None);
    }

    fn d(s: &str) -> i64 {
        parse_iso(s).unwrap()
    }

    #[test]
    fn civil_round_trips() {
        assert_eq!(d("1970-01-01"), 0);
        for day in [-1000, 0, 59, 11_016, 19_000, 20_000] {
            let (y, m, dd) = civil(day);
            assert_eq!(days_from_civil(y, m, dd), day);
        }
        assert_eq!(iso(d("2024-02-29")), "2024-02-29");
    }

    #[test]
    fn parse_refuses_non_dates() {
        for bad in [
            "",
            "2025-13-01",
            "2025-02-29",
            "2025-1",
            "x-y-z",
            "2025-01-01-1",
        ] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }

    #[test]
    fn presets_follow_the_calendar() {
        let p = presets(d("2024-03-15"));
        let get = |n: &str| p.iter().find(|(k, _)| *k == n).unwrap().1;
        assert_eq!(get("Last 7 days").days(), 7);
        assert_eq!(get("Last 30 days").to, d("2024-03-15"));
        assert_eq!(get("This month").from, d("2024-03-01"));
        let last = get("Last month");
        assert_eq!((last.from, last.to), (d("2024-02-01"), d("2024-02-29")));
        assert_eq!(get("Year to date").from, d("2024-01-01"));
        let jan = presets(d("2025-01-10"));
        assert_eq!(jan[4].1.from, d("2024-12-01"));
        assert_eq!(jan[4].1.to, d("2024-12-31"));
    }

    #[test]
    fn clamp_puts_a_range_right() {
        let today = d("2025-06-10");
        let r = DateRange {
            from: today + 5,
            to: today - 3,
        }
        .clamp(today);
        assert_eq!((r.from, r.to), (today - 3, today));
        let long = DateRange {
            from: today - 1000,
            to: today,
        }
        .clamp(today);
        assert_eq!(long.days(), MAX_DAYS);
    }

    #[test]
    fn describe_and_shift() {
        let r = DateRange {
            from: d("2025-05-12"),
            to: d("2025-06-10"),
        };
        assert_eq!(r.describe(), "12 May \u{2013} 10 Jun 2025");
        assert_eq!(r.shift(-1).to, d("2025-05-11"));
        let end = r.end(Timestamp(i64::MAX));
        assert_eq!(day_of(end), r.to);
        assert_eq!(day_of(r.start()), r.from);
        assert_eq!(day_of(Timestamp(r.start().0 - 1)), r.from - 1);
    }
}
