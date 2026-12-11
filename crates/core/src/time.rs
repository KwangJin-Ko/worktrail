//! Timestamps and the journal-day rule.
//!
//! Timestamps travel as RFC 3339 UTC strings. Internally the fold and the server use
//! `i64` milliseconds since the Unix epoch. Every timestamp the server stores or emits is
//! formatted by [`fmt_ts`] with fixed millisecond precision (`2026-12-09T01:40:00.000Z`),
//! so stored strings compare correctly as text.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// Current time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// Parse any RFC 3339 timestamp (with offset or `Z`) into epoch milliseconds.
pub fn parse_ts(s: &str) -> Option<i64> {
    s.trim().parse::<Timestamp>().ok().map(|t| t.as_millisecond())
}

/// Format epoch milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn fmt_ts(ms: i64) -> String {
    match Timestamp::from_millisecond(ms) {
        Ok(ts) => format!("{ts:.3}"),
        Err(_) => "1970-01-01T00:00:00.000Z".to_string(),
    }
}

/// Parse and re-format a timestamp into the canonical form.
pub fn normalize_ts(s: &str) -> Option<String> {
    parse_ts(s).map(fmt_ts)
}

/// Parse `YYYY-MM-DD`.
pub fn parse_date(s: &str) -> Option<Date> {
    let s = s.trim();
    if s.len() != 10 {
        return None;
    }
    s.parse::<Date>().ok()
}

/// Look up an IANA time zone, falling back to UTC when the name is unknown.
pub fn tz_or_utc(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

/// Journal date of an instant: the civil date in `tz` after shifting back by the
/// day-boundary hour, so work done at 02:00 still belongs to the previous day when the
/// boundary is 04:00.
pub fn local_date_of(ms: i64, tz: &TimeZone, day_boundary_hour: i8) -> String {
    let ts = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    let dt = ts.to_zoned_datetime(tz.clone()).datetime();
    let shifted = dt.checked_sub((day_boundary_hour as i64).hours()).unwrap_or(dt);
    shifted.date().to_string()
}

/// UTC range `[start, end)` in epoch milliseconds covered by a journal date.
pub fn day_bounds(date: &str, tz: &TimeZone, day_boundary_hour: i8) -> Option<(i64, i64)> {
    let d = parse_date(date)?;
    let start = d.at(day_boundary_hour.clamp(0, 23), 0, 0, 0);
    let end = d.tomorrow().ok()?.at(day_boundary_hour.clamp(0, 23), 0, 0, 0);
    let s = tz.to_timestamp(start).ok()?.as_millisecond();
    let e = tz.to_timestamp(end).ok()?.as_millisecond();
    Some((s, e))
}

/// Add (or subtract) whole days to a `YYYY-MM-DD` date.
pub fn add_days(date: &str, days: i64) -> Option<String> {
    let d = parse_date(date)?;
    d.checked_add(days.days()).ok().map(|d| d.to_string())
}

/// Epoch milliseconds of a civil local time (`hour:minute`) on a calendar date in `tz`.
pub fn local_time_ms(date: &str, hour: i8, minute: i8, tz: &TimeZone) -> Option<i64> {
    let d = parse_date(date)?;
    tz.to_timestamp(d.at(hour, minute, 0, 0)).ok().map(|t| t.as_millisecond())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seoul() -> TimeZone {
        TimeZone::get("Asia/Seoul").expect("tzdb has Asia/Seoul")
    }

    #[test]
    fn parse_and_format_round_trip() {
        let ms = parse_ts("2026-12-09T01:40:00Z").unwrap();
        assert_eq!(fmt_ts(ms), "2026-12-09T01:40:00.000Z");
        // Offsets are converted to UTC, fractions are kept at millisecond precision.
        assert_eq!(
            normalize_ts("2026-12-09T10:40:00.123456+09:00").unwrap(),
            "2026-12-09T01:40:00.123Z"
        );
        assert!(parse_ts("not a time").is_none());
        assert!(parse_ts("2026-12-09").is_none());
    }

    #[test]
    fn canonical_strings_sort_like_instants() {
        let a = fmt_ts(parse_ts("2026-12-09T01:40:00Z").unwrap());
        let b = fmt_ts(parse_ts("2026-12-09T01:40:00.5Z").unwrap());
        let c = fmt_ts(parse_ts("2026-12-09T01:40:01Z").unwrap());
        assert!(a < b && b < c);
    }

    #[test]
    fn local_date_uses_time_zone() {
        // 2026-12-08 23:30 UTC is 2026-12-09 08:30 in Seoul.
        let ms = parse_ts("2026-12-08T23:30:00Z").unwrap();
        assert_eq!(local_date_of(ms, &seoul(), 4), "2026-12-09");
        assert_eq!(local_date_of(ms, &TimeZone::UTC, 0), "2026-12-08");
    }

    #[test]
    fn work_after_midnight_stays_on_previous_day() {
        // 02:30 Seoul on the 10th is still the journal day of the 9th (boundary 04:00)...
        let ms = parse_ts("2026-12-09T17:30:00Z").unwrap();
        assert_eq!(local_date_of(ms, &seoul(), 4), "2026-12-09");
        // ...03:59:59 too, and 04:00 starts the 10th.
        assert_eq!(local_date_of(parse_ts("2026-12-09T18:59:59Z").unwrap(), &seoul(), 4), "2026-12-09");
        assert_eq!(local_date_of(parse_ts("2026-12-09T19:00:00Z").unwrap(), &seoul(), 4), "2026-12-10");
        // With boundary 0 the calendar date is used.
        assert_eq!(local_date_of(ms, &seoul(), 0), "2026-12-10");
    }

    #[test]
    fn day_bounds_match_local_date() {
        let (s, e) = day_bounds("2026-12-09", &seoul(), 4).unwrap();
        assert_eq!(fmt_ts(s), "2026-12-08T19:00:00.000Z");
        assert_eq!(fmt_ts(e), "2026-12-09T19:00:00.000Z");
        assert_eq!(local_date_of(s, &seoul(), 4), "2026-12-09");
        assert_eq!(local_date_of(e - 1, &seoul(), 4), "2026-12-09");
        assert_eq!(local_date_of(e, &seoul(), 4), "2026-12-10");
        assert!(day_bounds("2026-13-01", &seoul(), 4).is_none());
    }

    #[test]
    fn date_arithmetic() {
        assert_eq!(add_days("2026-12-31", 1).unwrap(), "2027-01-01");
        assert_eq!(add_days("2026-03-01", -1).unwrap(), "2026-02-28");
        assert!(parse_date("2026-2-3").is_none());
        assert_eq!(
            fmt_ts(local_time_ms("2026-12-09", 9, 30, &seoul()).unwrap()),
            "2026-12-09T00:30:00.000Z"
        );
    }
}
