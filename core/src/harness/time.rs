//! Strict RFC 3339 timestamps for every deadline comparison in this
//! domain. Text comparison is not a time comparison: the same instant can
//! be written with different offsets or fractional seconds, so all gating
//! parses to integer UTC epoch milliseconds first. Anything that does not
//! parse returns `None` and every caller must fail closed — an unparseable
//! deadline is never treated as far past or far future.
//!
//! Precision is milliseconds; extra fractional digits are truncated (the
//! fraction is positive, so truncation rounds toward zero). Leap seconds
//! (`:60`) are rejected rather than smeared.

/// Days from the civil epoch for a proleptic Gregorian date
/// (Howard Hinnant's algorithm, valid for year 0..=9999 here).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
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

/// Parse a strict RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.f…](Z|±HH:MM)`)
/// into UTC epoch milliseconds. Returns `None` for any deviation: bad
/// ranges (month 13, February 30, hour 24, second 60), bad offsets
/// (`+99:99`), a missing offset or any trailing garbage.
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
