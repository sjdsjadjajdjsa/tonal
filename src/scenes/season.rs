//! The time of year, for the December icon and the Christmas theme.

/// The month (1 to 12) of `ms` since the epoch, in UTC.
pub fn month(ms: i64) -> u32 {
    const DAY: i64 = 86_400_000;
    // Howard Hinnant's civil_from_days.
    let z = ms.div_euclid(DAY) + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    (if mp < 10 { mp + 3 } else { mp - 9 }) as u32
}

/// The year of `ms` since the epoch, in UTC.
pub fn year(ms: i64) -> i32 {
    // Days to a year: the 400-year cycle of 146097 days, then the year within it.
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    (yoe + era * 400 + i64::from(mp >= 10)) as i32
}

/// True all through December, by the computer's own clock and time zone.
pub fn christmas() -> bool {
    month(now_ms() + utc_offset_ms()) == 12
}

/// The year now, in local time.
pub fn this_year() -> i32 {
    year(now_ms() + utc_offset_ms())
}

/// How far local time is ahead of UTC. Windows falls back to UTC, hours off at most.
pub fn utc_offset_ms() -> i64 {
    #[cfg(unix)]
    {
        // SAFETY: localtime_r writes only into `tm`, which outlives the call.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if !libc::localtime_r(&now, &mut tm).is_null() {
                return tm.tm_gmtoff * 1000;
            }
        }
    }
    0
}

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_from_dates() {
        // 2026-12-13, 2027-01-01, 2026-11-30 23:59 and 2028-02-29, all UTC.
        assert_eq!(month(1_797_120_000_000), 12);
        assert_eq!(month(1_798_761_600_000), 1);
        assert_eq!(month(1_796_083_140_000), 11);
        assert_eq!(month(1_835_395_200_000), 2);
        assert_eq!(year(1_797_120_000_000), 2026);
        assert_eq!(year(1_798_761_600_000), 2027);
        assert_eq!(year(1_835_395_200_000), 2028);
    }
}
