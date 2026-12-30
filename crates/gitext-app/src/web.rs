//! What the parts that talk to web servers share: text of a server made safe to show, encoding
//! for addresses, the times servers write, and opening a page in the browser.

use std::fmt::Write as _;

use egui::Context;

use crate::desktop::open_url;

/// The most of one line of a server that is shown.
const LINE: usize = 500;
/// The longest address that is opened.
const ADDRESS: usize = 4000;

/// Characters that are not shown: controls, and the ones that reorder text.
pub(crate) fn hidden(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `text` of a server as one line.
pub(crate) fn one_line(text: &str) -> String {
    let shown = text.chars().map(|c| if hidden(c) { ' ' } else { c });
    shown.take(LINE).collect::<String>().trim().to_owned()
}

fn keep(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

fn percent(text: &str, also: impl Fn(u8) -> bool) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if keep(byte) || also(byte) {
            out.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Text for one value of an address: everything but letters, digits and `-._~` is encoded.
pub(crate) fn encode(text: &str) -> String {
    percent(text, |_| false)
}

/// A path as a user writes it, such as `job/My Project/`: what an address cannot hold is
/// encoded, the separators and what is encoded already stay.
pub(crate) fn encode_path(text: &str) -> String {
    percent(text, |b| b"/:@!$&'()*+,;=%".contains(&b))
}

/// Whether `address` is a web page the browser may be given: `http` or `https`, and nothing in
/// it that could be read as something else.
pub(crate) fn is_web_address(address: &str) -> bool {
    let lower = address.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://"))
        && address.len() <= ADDRESS
        && !address.contains(|c: char| c.is_whitespace() || hidden(c))
}

/// Open `address`, if it is a web page. Returns whether it is one.
pub(crate) fn open_page(ctx: &Context, address: &str) -> bool {
    let web = is_web_address(address);
    if web {
        open_url(ctx, address);
    }
    web
}

/// The days from 1970-01-01 to a date (Howard Hinnant's `days_from_civil`).
fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The digits of `text` between `from` and `to` as a number.
fn number(text: &str, from: usize, to: usize) -> Option<i64> {
    let digits = text.get(from..to)?;
    digits.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    digits.parse().ok()
}

/// The unix time in seconds of a civil date and time in UTC, if it is one.
fn civil(date: (i64, i64, i64), time: (i64, i64, i64)) -> Option<i64> {
    let (year, month, day) = date;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days(year, month, day) * 86_400 + time.0 * 3600 + time.1 * 60 + time.2)
}

/// `Z`, nothing, `+01:00` or `+0100` as seconds.
fn offset(text: &str) -> Option<i64> {
    let sign = match text.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return Some(0),
    };
    let hours = number(text, 1, 3)?;
    let at = if text.as_bytes().get(3) == Some(&b':') {
        4
    } else {
        3
    };
    let minutes = number(text, at, at + 2).unwrap_or(0);
    Some(sign * (hours * 3600 + minutes * 60))
}

/// `2026-12-30T10:20:30.123Z`, or with an offset such as `+01:00`, or with a space for the `T`,
/// as milliseconds since the unix epoch.
pub(crate) fn iso_time(text: &str) -> Option<i64> {
    let date = (
        number(text, 0, 4)?,
        number(text, 5, 7)?,
        number(text, 8, 10)?,
    );
    let time = (
        number(text, 11, 13)?,
        number(text, 14, 16)?,
        number(text, 17, 19)?,
    );
    // After the seconds: perhaps a fraction, then `Z` or the offset.
    let mut rest = text.get(19..)?;
    let mut millis = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        let end = fraction
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(fraction.len());
        let mut scale = 100;
        for digit in fraction[..end].bytes().take(3) {
            millis += i64::from(digit - b'0') * scale;
            scale /= 10;
        }
        rest = &fraction[end..];
    }
    Some((civil(date, time)? - offset(rest.trim_start())?) * 1000 + millis)
}

/// `20261230T102030+0100`, as TeamCity writes it, as milliseconds since the unix epoch.
pub(crate) fn compact_time(text: &str) -> Option<i64> {
    let date = (
        number(text, 0, 4)?,
        number(text, 4, 6)?,
        number(text, 6, 8)?,
    );
    let time = (
        number(text, 9, 11)?,
        number(text, 11, 13)?,
        number(text, 13, 15)?,
    );
    Some((civil(date, time)? - offset(text.get(15..)?)?) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_of_servers_are_read() {
        assert_eq!(iso_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            iso_time("2023-07-16T13:00:00.000Z"),
            Some(1_689_512_400_000)
        );
        assert_eq!(
            iso_time("2019-03-04T10:01:28.8604499+00:00"),
            Some(1_551_693_688_860)
        );
        assert_eq!(iso_time("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(iso_time("1970-01-01 00:00:01"), Some(1000));
        assert_eq!(iso_time("yesterday"), None);
        assert_eq!(compact_time("19700101T010000+0100"), Some(0));
        assert_eq!(
            compact_time("20230716T130000-0000"),
            Some(1_689_512_400_000)
        );
        assert_eq!(compact_time("2023"), None);
    }

    #[test]
    fn addresses_are_encoded_and_checked() {
        assert_eq!(encode("a b&c=d#é"), "a%20b%26c%3Dd%23%C3%A9");
        assert_eq!(encode_path("job/My Project/%20"), "job/My%20Project/%20");
        assert!(is_web_address("https://ci.example.com/build/1"));
        assert!(is_web_address("HTTP://ci:8080/"));
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://ci.example.com/a b",
            "https://ci.example.com/\u{202e}",
        ] {
            assert!(!is_web_address(bad), "{bad}");
        }
    }
}
