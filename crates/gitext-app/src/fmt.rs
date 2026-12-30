//! Date formatting for the grid and the commit info panel.
//!
//! `relative_date` ports `LocalizationHelpers.GetRelativeDateString(displayWeeks: false)`; the
//! absolute form is `YYYY-MM-DD HH:MM:SS` in local time (GE uses the culture's "G" format).

use gitext_i18n::trf;

/// One of GE's "{0} {1:unit|units} ago" templates with `n` of them.
pub(crate) fn ago(n: i64, template: &str) -> String {
    trf(template, &[&n, &n])
}

/// "5 minutes ago" style text for a commit made at `then` (unix seconds), seen at `now`.
///
/// Mirrors the C# thresholds: under a minute in seconds, under 45 minutes in minutes, under a
/// day in hours, under 30 days in days, under a year in months, else years.
pub fn relative_date(now: i64, then: i64) -> String {
    let ts = now - then;
    let delta = ts.abs();
    if delta < 60 {
        return ago(ts % 60, "{0} {1:second|seconds} ago");
    }
    if delta < 45 * 60 {
        return ago((ts / 60) % 60, "{0} {1:minute|minutes} ago");
    }
    if delta < 24 * 3600 {
        let hours = if delta < 3600 {
            ((ts / 60) % 60).signum()
        } else {
            (ts / 3600) % 24
        };
        return ago(hours, "{0} {1:hour|hours} ago");
    }
    let days = ts / 86_400;
    if delta < 30 * 86_400 {
        return ago(days, "{0} {1:day|days} ago");
    }
    if delta < 365 * 86_400 {
        return ago(
            (days as f64 / 30.0).round_ties_even() as i64,
            "{0} {1:month|months} ago",
        );
    }
    ago(
        (days as f64 / 365.0).round_ties_even() as i64,
        "{0} {1:year|years} ago",
    )
}

/// `YYYY-MM-DD HH:MM:SS` for `unix` shifted by `offset` seconds (a UTC offset).
pub fn format_civil(unix: i64, offset: i64) -> String {
    let t = unix + offset;
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

/// The local UTC offset in seconds at `unix`, 0 if it cannot be determined.
pub fn local_offset(unix: i64) -> i64 {
    // SAFETY: `localtime_r` only reads `t` and writes the zero-initialised `tm` we own.
    unsafe {
        let t: libc::time_t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            0
        } else {
            tm.tm_gmtoff as i64
        }
    }
}

/// `YYYY-MM-DD HH:MM:SS` in local time.
pub fn full_date(unix: i64) -> String {
    format_civil(unix, local_offset(unix))
}

/// "3 days ago (2026-12-17 10:00:00)", the commit info form.
pub fn relative_and_full(now: i64, then: i64) -> String {
    format!("{} ({})", relative_date(now, then), full_date(then))
}

/// Seconds since the unix epoch now.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_thresholds() {
        let now = 1_000_000_000;
        assert_eq!(relative_date(now, now), "0 seconds ago");
        assert_eq!(relative_date(now, now - 1), "1 second ago");
        assert_eq!(relative_date(now, now - 59), "59 seconds ago");
        assert_eq!(relative_date(now, now - 60), "1 minute ago");
        assert_eq!(relative_date(now, now - 44 * 60), "44 minutes ago");
        assert_eq!(relative_date(now, now - 50 * 60), "1 hour ago");
        assert_eq!(relative_date(now, now - 5 * 3600), "5 hours ago");
        assert_eq!(relative_date(now, now - 86_400), "1 day ago");
        assert_eq!(relative_date(now, now - 29 * 86_400), "29 days ago");
        assert_eq!(relative_date(now, now - 45 * 86_400), "2 months ago");
        assert_eq!(relative_date(now, now - 400 * 86_400), "1 year ago");
        assert_eq!(relative_date(now, now - 800 * 86_400), "2 years ago");
    }

    #[test]
    fn civil_dates() {
        assert_eq!(format_civil(0, 0), "1970-01-01 00:00:00");
        assert_eq!(format_civil(1_700_000_000, 0), "2023-11-14 22:13:20");
        assert_eq!(format_civil(1_700_000_000, 3600), "2023-11-14 23:13:20");
        assert_eq!(format_civil(951_782_400, 0), "2000-02-29 00:00:00");
        assert_eq!(format_civil(-1, 0), "1969-12-31 23:59:59");
    }
}
