//! Times as people and other programs write them. Everywhere else a time is
//! seconds since 1970.

use jiff::{Timestamp, ZonedDateTime};

/// `2026-12-23`, in UTC.
pub fn day(secs: i64) -> Option<String> {
    let t = Timestamp::from_second(secs).ok()?;
    Some(t.strftime("%Y-%m-%d").to_string())
}

/// The start of a day like `2026-12-23`, in UTC.
pub fn day_start(day: &str) -> Option<i64> {
    if day.len() != 10 {
        return None;
    }
    let t: Timestamp = format!("{day}T00:00:00Z").parse().ok()?;
    Some(t.as_second())
}

/// `2026-W52`, the ISO week, in UTC.
pub fn week(secs: i64) -> Option<String> {
    let t = Timestamp::from_second(secs).ok()?;
    Some(t.strftime("%G-W%V").to_string())
}

/// The seconds, to the millisecond, of a time like `2026-12-23T01:02:03.5Z`
/// or one with an offset.
pub fn epoch(rfc3339: &str) -> Option<f64> {
    let t: Timestamp = rfc3339.parse().ok()?;
    Some(t.as_millisecond() as f64 / 1000.0)
}

/// Now, as an HTTP header gives it: `Wed, 23 Dec 2026 01:02:03 GMT`.
pub fn http_date() -> String {
    http(Timestamp::now())
}

fn http(t: Timestamp) -> String {
    t.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Minutes since midnight, on this machine's clock.
pub fn local_minute() -> u32 {
    let now = ZonedDateTime::now();
    now.hour() as u32 * 60 + now.minute() as u32
}

/// `20261223-0102`, on this machine's clock, for a file name.
pub fn local_stamp() -> String {
    ZonedDateTime::now().strftime("%Y%m%d-%H%M").to_string()
}

/// `2026-12-23 14:02 -08:00`, on this machine's clock.
pub fn local_time(secs: i64) -> Option<String> {
    let t = Timestamp::from_second(secs).ok()?;
    let z = t.to_zoned_datetime(jiff::tz::TimeZone::system());
    Some(z.strftime("%Y-%m-%d %H:%M %:z").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_and_write_as_expected() {
        assert_eq!(day(1_798_000_000).as_deref(), Some("2026-12-23"));
        assert_eq!(day(i64::MAX), None);
        assert_eq!(day_start("2026-12-23"), Some(1_797_984_000));
        for bad in ["2026-13-01", "23/12/2026", "tomorrow", "2026-12-23T01"] {
            assert_eq!(day_start(bad), None, "{bad}");
        }
        assert_eq!(week(1_798_000_000).as_deref(), Some("2026-W52"));
        // 2027-01-01 is in the last week of 2026.
        assert_eq!(week(1_798_800_000).as_deref(), Some("2026-W53"));
        assert_eq!(epoch("1970-01-01T00:00:01.2345Z"), Some(1.234));
        assert_eq!(epoch("1970-01-01T01:00:00+01:00"), Some(0.0));
        assert_eq!(
            epoch("2026-12-22T18:26:40.123456+00:00"),
            epoch("2026-12-22T18:26:40.123Z")
        );
        // No offset: not a moment.
        assert_eq!(epoch("2026-12-22T18:26:40"), None);
        assert_eq!(epoch("soon"), None);
        let t = Timestamp::from_second(784_111_777).unwrap();
        assert_eq!(http(t), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert!(local_minute() < 24 * 60);
        assert_eq!(local_stamp().len(), 13);
    }
}
