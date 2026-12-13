//! Today's date, as models are told it: on the user's clock where it can be read.

/// Today's date on this computer's clock, as YYYY-MM-DD.
pub(crate) fn today() -> String {
    match local() {
        Some((year, month, day)) => format!("{year:04}-{month:02}-{day:02}"),
        None => date((super::now() / 86_400) as i64),
    }
}

/// The date `days` after 1970-01-01, as YYYY-MM-DD.
pub(crate) fn date(days: i64) -> String {
    let (year, month, day) = civil(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A moment, in milliseconds since 1970, on a clock `offset` seconds ahead of UTC: the
/// date, and the hours, minutes and seconds into that day.
pub(crate) fn moment(milliseconds: u64, offset: i64) -> (String, i64, i64, i64) {
    let seconds = (milliseconds / 1000) as i64 + offset;
    let into_day = seconds.rem_euclid(86_400);
    (
        date(seconds.div_euclid(86_400)),
        into_day / 3600,
        into_day / 60 % 60,
        into_day % 60,
    )
}

/// The year, month and day `days` after 1970-01-01.
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The days from 1970-01-01 to the date given by year, month and day.
#[cfg(any(windows, test))]
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Howard Hinnant's days-from-civil.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Seconds this computer's clock is ahead of UTC now, as 28,800 in China.
#[cfg(unix)]
// `tm_gmtoff` is a C long, 32 bits on some systems.
#[allow(clippy::useless_conversion)]
pub(crate) fn utc_offset() -> i64 {
    // SAFETY: as in `local`.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        i64::from(tm.tm_gmtoff)
    }
}

/// Seconds this computer's clock is ahead of UTC now, as 28,800 in China.
#[cfg(windows)]
pub(crate) fn utc_offset() -> i64 {
    use windows_sys::Win32::{
        Foundation::SYSTEMTIME,
        System::SystemInformation::{GetLocalTime, GetSystemTime},
    };
    // SAFETY: both only fill in the structure they are given.
    let (local, utc) = unsafe {
        let mut local: SYSTEMTIME = std::mem::zeroed();
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut local);
        GetSystemTime(&mut utc);
        (local, utc)
    };
    let seconds = |time: &SYSTEMTIME| {
        let day = days_from_civil(
            i64::from(time.wYear),
            i64::from(time.wMonth),
            i64::from(time.wDay),
        );
        day * 86_400
            + i64::from(time.wHour) * 3_600
            + i64::from(time.wMinute) * 60
            + i64::from(time.wSecond)
    };
    // Rounded to the minute: the two clocks are read a moment apart.
    let offset = seconds(&local) - seconds(&utc);
    (offset as f64 / 60.).round() as i64 * 60
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn utc_offset() -> i64 {
    0
}

#[cfg(unix)]
fn local() -> Option<(i32, u32, u32)> {
    // SAFETY: `time` with a null pointer only returns the time; `localtime_r` writes
    // into the `tm` it is given and returns null on failure.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return None;
        }
        Some((tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32))
    }
}

#[cfg(windows)]
fn local() -> Option<(i32, u32, u32)> {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    // SAFETY: GetLocalTime only fills in the structure it is given.
    let time = unsafe {
        let mut time: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut time);
        time
    };
    Some((
        i32::from(time.wYear),
        u32::from(time.wMonth),
        u32::from(time.wDay),
    ))
}

#[cfg(not(any(unix, windows)))]
fn local() -> Option<(i32, u32, u32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_count_from_1970_through_leap_days() {
        for days in [-800_000, -1, 0, 59, 11_016, 20_799, 2_000_000] {
            let (year, month, day) = civil(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert!(utc_offset().abs() <= 14 * 3_600);
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(11_016), "2000-02-29");
        assert_eq!(date(20_799), "2026-12-12");
        // 2026-12-14 06:32:05.250 UTC, on clocks in China and New York.
        assert_eq!(
            moment(1_797_229_925_250, 8 * 3_600),
            ("2026-12-14".into(), 14, 32, 5)
        );
        assert_eq!(
            moment(1_797_229_925_250, -5 * 3_600),
            ("2026-12-14".into(), 1, 32, 5)
        );
        assert_eq!(moment(0, -3_600), ("1969-12-31".into(), 23, 0, 0));
    }

    #[test]
    fn today_is_a_date_within_a_day_of_the_utc_one() {
        let today = today();
        let utc = (super::super::now() / 86_400) as i64;
        assert!(
            [date(utc - 1), date(utc), date(utc + 1)].contains(&today),
            "{today}"
        );
    }
}
