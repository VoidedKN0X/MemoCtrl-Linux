// SPDX-License-Identifier: GPL-3.0-only
//! Small helpers: times (milliseconds since 1970, UTC), ids, hashes and dates on this phone.

use sha2::Digest;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A random UUID (v4), the way Android's UUID.randomUUID() writes it.
pub fn uuid() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(sha2::Sha256::digest(data))
}

/// The first 12 bytes of SHA-256, as hex: file and draft names that don't show the account.
pub fn short_hash(s: &str) -> String {
    hex::encode(&sha2::Sha256::digest(s.as_bytes())[..12])
}

// ---------- Calendar arithmetic (UTC), no time zone database needed ----------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// RFC 3339 ("2024-05-01T12:34:56.789Z", "…+02:00") to milliseconds; None when it isn't one.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b't' || b[10] == b' ') {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> { s.get(a..z)?.parse::<i64>().ok() };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let mut i = 19;
    let mut ms = 0i64;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let frac = &s[start..i];
        let digits: String = frac.chars().chain("000".chars()).take(3).collect();
        ms = digits.parse().ok()?;
    }
    let offset_min = match b.get(i) {
        None => 0,
        Some(b'Z') | Some(b'z') => 0,
        Some(c @ (b'+' | b'-')) => {
            let sign = if *c == b'-' { -1 } else { 1 };
            let oh = num(i + 1, i + 3)?;
            let om = if b.get(i + 3) == Some(&b':') { num(i + 4, i + 6)? } else { num(i + 3, i + 5).unwrap_or(0) };
            sign * (oh * 60 + om)
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo, d);
    Some(((days * 86400 + h * 3600 + mi * 60 + se) - offset_min * 60) * 1000 + ms)
}

/// Milliseconds to "2024-05-01T12:34:56Z" (whole seconds, UTC), as Memos writes and reads it.
pub fn to_rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Milliseconds to "2024-05-01T12:34:56.789Z", for "updateTime" the way the Android app sends it.
pub fn to_rfc3339_ms(ms: i64) -> String {
    let base = to_rfc3339(ms);
    format!("{}.{:03}Z", &base[..base.len() - 1], ms.rem_euclid(1000))
}

/// "20240501T123456Z" (UTC), for export file names.
pub fn compact_stamp(ms: i64) -> String {
    to_rfc3339(ms).replace(['-', ':'], "")
}

// ---------- Local dates (the phone's time zone, through GLib) ----------

pub fn local(ms: i64) -> Option<gtk::glib::DateTime> {
    gtk::glib::DateTime::from_unix_local(ms.div_euclid(1000)).ok()
}

/// A day on the phone's calendar, as days since 1970-01-01 (for grouping and heatmaps).
pub fn local_day(ms: i64) -> i64 {
    match local(ms) {
        Some(d) => days_from_civil(d.year() as i64, d.month() as i64, d.day_of_month() as i64),
        None => ms.div_euclid(86_400_000),
    }
}

pub fn today() -> i64 {
    local_day(now_ms())
}

/// (year, month 1-12, day) of a day number.
pub fn ymd(day: i64) -> (i64, i64, i64) {
    civil_from_days(day)
}

pub fn day_of(y: i64, m: i64, d: i64) -> i64 {
    days_from_civil(y, m, d)
}

/// 1 = Monday … 7 = Sunday.
pub fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7) + 1
}

pub fn days_in_month(y: i64, m: i64) -> i64 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    days_from_civil(ny, nm, 1) - days_from_civil(y, m, 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc3339_round_trip() {
        let t = parse_rfc3339("2024-05-01T12:34:56Z").unwrap();
        assert_eq!(to_rfc3339(t), "2024-05-01T12:34:56Z");
        assert_eq!(parse_rfc3339("2024-05-01T14:34:56.5+02:00").unwrap(), t + 500);
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(weekday(0), 4);
    }
}
