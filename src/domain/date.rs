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
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(11_016), "2000-02-29");
        assert_eq!(date(20_799), "2026-12-12");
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
