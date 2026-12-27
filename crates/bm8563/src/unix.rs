//! Conversion from Unix time to the RTC's calendar fields.

use crate::DateTime;

impl DateTime {
    /// UTC date and time for a count of seconds since 1970-01-01.
    ///
    /// The BM8563 stores years up to 2099, so do not write a later
    /// date to it.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "each remainder is below its unit, and a u32 epoch ends in 2106"
    )]
    pub const fn from_unix_secs(unix_secs: u32) -> Self {
        let mut days = unix_secs / 86_400;
        let secs = unix_secs % 86_400;
        // 1970-01-01 was a Thursday.
        let weekday = ((days + 4) % 7) as u8;

        let mut year = 1970;
        while days >= days_in_year(year) {
            days -= days_in_year(year);
            year += 1;
        }
        let mut month = 1;
        while days >= days_in_month(year, month) {
            days -= days_in_month(year, month);
            month += 1;
        }

        Self {
            year,
            month,
            day: (days + 1) as u8,
            weekday,
            hours: (secs / 3_600) as u8,
            minutes: ((secs % 3_600) / 60) as u8,
            seconds: (secs % 60) as u8,
        }
    }
}

/// Standard Gregorian leap-year rule.
const fn is_leap(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

/// Days in the given Gregorian year.
const fn days_in_year(year: u16) -> u32 {
    if is_leap(year) { 366 } else { 365 }
}

/// Days in the given Gregorian month (1..=12).
const fn days_in_month(year: u16, month: u8) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Calendar fields for a UTC date and time.
    fn at(ymd: (u16, u8, u8), weekday: u8, hms: (u8, u8, u8)) -> DateTime {
        DateTime {
            year: ymd.0,
            month: ymd.1,
            day: ymd.2,
            weekday,
            hours: hms.0,
            minutes: hms.1,
            seconds: hms.2,
        }
    }

    #[test]
    fn known_epochs_convert_to_their_utc_date() {
        for (epoch, expected) in [
            (0, at((1970, 1, 1), 4, (0, 0, 0))),
            (951_782_400, at((2000, 2, 29), 2, (0, 0, 0))),
            (951_868_799, at((2000, 2, 29), 2, (23, 59, 59))),
            (951_868_800, at((2000, 3, 1), 3, (0, 0, 0))),
            (1_583_020_800, at((2020, 3, 1), 0, (0, 0, 0))),
            (1_779_105_600, at((2026, 5, 18), 1, (12, 0, 0))),
            (4_102_444_799, at((2099, 12, 31), 4, (23, 59, 59))),
        ] {
            assert_eq!(DateTime::from_unix_secs(epoch), expected, "epoch {epoch}");
        }
    }

    #[test]
    fn days_in_month_handles_leap_february() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2025, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
    }
}
