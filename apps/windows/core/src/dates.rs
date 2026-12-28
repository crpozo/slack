//! Dates as packages/shared/src/dates.ts has them: `YYYY-MM-DD` texts and moments in the
//! company's time zone. Ecuador doesn't change its clocks: always five hours behind UTC.

use std::time::{SystemTime, UNIX_EPOCH};

use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};

const COMPANY: UtcOffset = match UtcOffset::from_hms(-5, 0, 0) {
    Ok(offset) => offset,
    Err(_) => UtcOffset::UTC,
};

/// This moment, in milliseconds since 1970: how the server writes all of them.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |it| it.as_millis() as i64)
}

/// `at` on the clocks of the company.
pub fn company(at: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(at.div_euclid(1000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .to_offset(COMPANY)
}

pub fn company_date(at: i64) -> Date {
    company(at).date()
}

/// When `date` starts in the company.
pub fn midnight(date: Date) -> i64 {
    moment(date, Time::MIDNIGHT)
}

/// `date` and `time` of the company as a moment.
pub fn moment(date: Date, time: Time) -> i64 {
    date.with_time(time).assume_offset(COMPANY).unix_timestamp() * 1000
}

/// `None`: it isn't `YYYY-MM-DD`, or there is no such day.
pub fn parse(text: &str) -> Option<Date> {
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let mut parts = text.splitn(3, '-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let shape = (year.len(), month.len(), day.len()) == (4, 2, 2);
    if !shape || ![year, month, day].into_iter().all(digits) {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

/// `2026-12-28`
pub fn iso(date: Date) -> String {
    let month = u8::from(date.month());
    format!("{:04}-{month:02}-{:02}", date.year(), date.day())
}

pub fn add_days(date: Date, days: i64) -> Date {
    date.checked_add(Duration::days(days)).unwrap_or(date)
}

/// From one to the other; negative if `to` is earlier.
pub fn days_between(from: Date, to: Date) -> i64 {
    (to - from).whole_days()
}

/// 0 is Sunday and 6 Saturday, as in JavaScript.
pub fn day_of_week(date: Date) -> u8 {
    date.weekday().number_days_from_sunday()
}

/// `Dec`
pub fn short_month(month: Month) -> String {
    month.to_string().chars().take(3).collect()
}

/// `10:30 AM`
pub fn clock(time: Time) -> String {
    let (half, hour) = match time.hour() {
        0 => ("AM", 12),
        hour @ 1..=11 => ("AM", hour),
        12 => ("PM", 12),
        hour => ("PM", hour - 12),
    };
    format!("{hour}:{:02} {half}", time.minute())
}

/// `Dec 28, 10:30 AM`, on the company's clocks.
pub fn short_moment(at: i64) -> String {
    let at = company(at);
    let (month, time) = (short_month(at.month()), clock(at.time()));
    format!("{month} {}, {time}", at.day())
}

/// `describeEventWhen` of packages/shared/src/calendar.ts. `days`: of something that lasts
/// whole days, the first and the last.
pub fn describe_when(start_at: i64, days: Option<(&str, &str)>) -> String {
    match days {
        Some((start, end)) if start == end => start.to_owned(),
        Some((start, end)) => format!("{start} → {end}"),
        None => short_moment(start_at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_the_companys() {
        // 2026-12-29 03:30 UTC is still the 28th in Ecuador.
        let at = 1_798_515_000_000;
        assert_eq!(iso(company_date(at)), "2026-12-28");
        assert_eq!(short_moment(at), "Dec 28, 10:30 PM");
        let day = parse("2026-12-28").unwrap();
        assert_eq!(iso(company_date(midnight(day))), "2026-12-28");
        assert_eq!(iso(company_date(midnight(day) - 1)), "2026-12-27");
        assert_eq!(iso(add_days(day, 4)), "2027-01-01");
        assert_eq!(days_between(day, add_days(day, 4)), 4);
        assert_eq!(day_of_week(day), 1);
    }

    #[test]
    fn what_isnt_a_date_is_refused() {
        for text in [
            "2026-02-30",
            "2026-1-05",
            "26-01-05",
            "+026-01-05",
            "hoy",
            "",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(clock(Time::MIDNIGHT), "12:00 AM");
        assert_eq!(
            describe_when(0, Some(("2026-01-01", "2026-01-01"))),
            "2026-01-01"
        );
        assert_eq!(
            describe_when(0, Some(("2026-01-01", "2026-01-03"))),
            "2026-01-01 → 2026-01-03"
        );
    }
}
