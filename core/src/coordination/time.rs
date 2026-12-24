//! Strict RFC 3339 UTC-millisecond parsing and formatting. Unparseable
//! timestamps fail closed; comparisons never use string ordering.

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

fn take_digits(bytes: &[u8], pos: &mut usize, count: usize) -> Option<i64> {
    if *pos + count > bytes.len() {
        return None;
    }
    let mut value: i64 = 0;
    for &b in &bytes[*pos..*pos + count] {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(b - b'0');
    }
    *pos += count;
    Some(value)
}

fn expect(bytes: &[u8], pos: &mut usize, byte: u8) -> Option<()> {
    if bytes.get(*pos) == Some(&byte) {
        *pos += 1;
        Some(())
    } else {
        None
    }
}

pub fn parse_rfc3339_millis(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let year = take_digits(bytes, &mut pos, 4)?;
    expect(bytes, &mut pos, b'-')?;
    let month = take_digits(bytes, &mut pos, 2)? as u32;
    expect(bytes, &mut pos, b'-')?;
    let day = take_digits(bytes, &mut pos, 2)? as u32;
    expect(bytes, &mut pos, b'T')?;
    let hour = take_digits(bytes, &mut pos, 2)?;
    expect(bytes, &mut pos, b':')?;
    let minute = take_digits(bytes, &mut pos, 2)?;
    expect(bytes, &mut pos, b':')?;
    let second = take_digits(bytes, &mut pos, 2)?;
    let mut millis = 0i64;
    if bytes.get(pos) == Some(&b'.') {
        pos += 1;
        let start = pos;
        while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
        }
        if pos == start {
            return None;
        }
        for (i, &b) in bytes[start..pos].iter().take(3).enumerate() {
            millis += i64::from(b - b'0') * 10i64.pow(2 - i as u32);
        }
    }
    let offset_seconds = match bytes.get(pos) {
        Some(b'Z') => {
            pos += 1;
            0i64
        }
        Some(sign @ (b'+' | b'-')) => {
            pos += 1;
            let oh = take_digits(bytes, &mut pos, 2)?;
            expect(bytes, &mut pos, b':')?;
            let om = take_digits(bytes, &mut pos, 2)?;
            if oh > 23 || om > 59 {
                return None;
            }
            let magnitude = oh * 3600 + om * 60;
            if *sign == b'+' {
                -magnitude
            } else {
                magnitude
            }
        }
        _ => return None,
    };
    if pos != bytes.len() {
        return None;
    }
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(((days * 86400 + hour * 3600 + minute * 60 + second) + offset_seconds) * 1000 + millis)
}

pub fn iso8601_millis(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let hour = rem / 3_600_000;
    let minute = (rem % 3_600_000) / 60_000;
    let second = (rem % 60_000) / 1000;
    let milli = rem % 1000;
    if milli == 0 {
        format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
    } else {
        format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z")
    }
}

#[cfg(test)]
mod time_tests {
    use super::*;

    #[test]
    fn rfc3339_offsets_and_boundaries() {
        assert_eq!(
            parse_rfc3339_millis("2026-01-01T00:00:00Z"),
            parse_rfc3339_millis("2026-01-01T01:00:00+01:00")
        );
        assert_eq!(
            parse_rfc3339_millis("2026-01-01T00:00:00.1239Z"),
            parse_rfc3339_millis("2026-01-01T00:00:00.123Z").map(|v| v + 0)
        );
        let ms = parse_rfc3339_millis("2026-03-01T12:34:56Z").unwrap();
        assert_eq!(parse_rfc3339_millis(&iso8601_millis(ms)), Some(ms));
        assert!(parse_rfc3339_millis("2026-02-30T00:00:00Z").is_none());
        assert!(parse_rfc3339_millis("2026-01-01T00:00:60Z").is_none());
        assert!(parse_rfc3339_millis("2026-01-01 00:00:00Z").is_none());
    }
}
