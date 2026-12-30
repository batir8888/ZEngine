//! Minimal calendar date/time formatting (UTC and local time) without external crates.

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

/// Broken-down calendar date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// Days since 1970-01-01 to `(year, month, day)` (Howard Hinnant's algorithm).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y + i64::from(m <= 2), m, d)
}

/// Converts Unix timestamp seconds to UTC [`DateTime`].
pub fn utc_from_unix(secs: i64) -> DateTime {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    DateTime { year: year as i32, month, day, hour: rem / 3600, minute: (rem % 3600) / 60, second: rem % 60 }
}

/// Current UTC date and time.
pub fn utc_now() -> DateTime {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    utc_from_unix(secs)
}

/// Current local date and time (UTC on Emscripten).
pub fn local_now() -> DateTime {
    #[cfg(windows)]
    {
        let mut st = WinSystemTime::default();
        // SAFETY: `st` is a valid out-parameter for `GetLocalTime`.
        unsafe { GetLocalTime(&mut st) };
        st.into_datetime()
    }
    #[cfg(all(unix, not(target_os = "emscripten")))]
    {
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        local_from_unix(secs).unwrap_or_else(|| utc_from_unix(secs))
    }
    #[cfg(target_os = "emscripten")]
    {
        utc_now()
    }
}

/// Converts Unix timestamp seconds to local [`DateTime`] (UTC on Emscripten).
pub fn local_from_unix(secs: i64) -> Option<DateTime> {
    #[cfg(windows)]
    {
        // Windows FILETIME epoch is 1601-01-01 (11_644_473_600 seconds before 1970-01-01), in 100 ns ticks.
        let win_secs = secs.checked_add(11_644_473_600)?;
        if win_secs < 0 {
            return None;
        }
        let ticks = (win_secs as u64).checked_mul(10_000_000)?;
        let ft = WinFileTime { low: ticks as u32, high: (ticks >> 32) as u32 };
        let mut utc_st = WinSystemTime::default();
        let mut local_st = WinSystemTime::default();
        // SAFETY: valid structs passed to standard kernel32 time conversion routines.
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc_st) == 0 {
                return None;
            }
            if SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc_st, &mut local_st) == 0 {
                return Some(utc_st.into_datetime());
            }
        }
        Some(local_st.into_datetime())
    }
    #[cfg(all(unix, not(target_os = "emscripten")))]
    {
        let t = secs as libc_time_t;
        let mut tm = LibcTm::default();
        // SAFETY: `localtime_r` is thread-safe and writes into `tm` when returning non-null.
        let p = unsafe { localtime_r(&t, &mut tm) };
        if p.is_null() {
            return None;
        }
        Some(DateTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec.clamp(0, 59) as u32,
        })
    }
    #[cfg(target_os = "emscripten")]
    {
        Some(utc_from_unix(secs))
    }
}

/// Formats `dt` using common strftime specifiers (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`, `%%`).
pub fn format(dt: DateTime, fmt: &str) -> String {
    let mut out = String::with_capacity(fmt.len() + 8);
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c == '%'
            && let Some(spec) = chars.next()
        {
            match spec {
                'Y' => {
                    let _ = write!(out, "{:04}", dt.year);
                }
                'm' => {
                    let _ = write!(out, "{:02}", dt.month);
                }
                'd' => {
                    let _ = write!(out, "{:02}", dt.day);
                }
                'H' => {
                    let _ = write!(out, "{:02}", dt.hour);
                }
                'M' => {
                    let _ = write!(out, "{:02}", dt.minute);
                }
                'S' => {
                    let _ = write!(out, "{:02}", dt.second);
                }
                '%' => out.push('%'),
                other => {
                    out.push('%');
                    out.push(other);
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct WinSystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[cfg(windows)]
impl WinSystemTime {
    fn into_datetime(self) -> DateTime {
        DateTime {
            year: self.year as i32,
            month: self.month as u32,
            day: self.day as u32,
            hour: self.hour as u32,
            minute: self.minute as u32,
            second: self.second as u32,
        }
    }
}

#[cfg(windows)]
#[repr(C)]
struct WinFileTime {
    low: u32,
    high: u32,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(st: *mut WinSystemTime);
    fn FileTimeToSystemTime(ft: *const WinFileTime, st: *mut WinSystemTime) -> i32;
    fn SystemTimeToTzSpecificLocalTime(
        tz: *const std::ffi::c_void,
        utc: *const WinSystemTime,
        local: *mut WinSystemTime,
    ) -> i32;
}

#[cfg(all(unix, not(target_os = "emscripten")))]
#[allow(non_camel_case_types)]
type libc_time_t = std::ffi::c_long;

#[cfg(all(unix, not(target_os = "emscripten")))]
#[repr(C)]
#[derive(Default)]
struct LibcTm {
    tm_sec: std::ffi::c_int,
    tm_min: std::ffi::c_int,
    tm_hour: std::ffi::c_int,
    tm_mday: std::ffi::c_int,
    tm_mon: std::ffi::c_int,
    tm_year: std::ffi::c_int,
    tm_wday: std::ffi::c_int,
    tm_yday: std::ffi::c_int,
    tm_isdst: std::ffi::c_int,
    tm_gmtoff: std::ffi::c_long,
    tm_zone: *const std::ffi::c_char,
}

#[cfg(all(unix, not(target_os = "emscripten")))]
unsafe extern "C" {
    fn localtime_r(timep: *const libc_time_t, result: *mut LibcTm) -> *mut LibcTm;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_and_formatting_match_known_dates() {
        assert_eq!(format(utc_from_unix(0), "%Y-%m-%d %H:%M:%S UTC"), "1970-01-01 00:00:00 UTC");
        // 2024-02-29 23:59:59 UTC (leap day)
        assert_eq!(format(utc_from_unix(1_709_251_199), "%Y-%m-%d_%H-%M-%S"), "2024-02-29_23-59-59");
        let now = local_now();
        assert!(now.year >= 2024 && (1..=12).contains(&now.month) && (1..=31).contains(&now.day));
        assert!(local_from_unix(1_700_000_000).is_some());
    }
}
