//! Dates as the web app writes them, in this computer's time zone.

use time::{Date, OffsetDateTime, UtcOffset};

fn local(ms: i64) -> OffsetDateTime {
    let utc = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}

pub fn day_of(ms: i64) -> Date {
    local(ms).date()
}

/// `09:05`
pub fn time_of(ms: i64) -> String {
    let at = local(ms);
    format!("{:02}:{:02}", at.hour(), at.minute())
}

/// `Today`, `Yesterday` or `Monday, December 28`.
pub fn day_label(day: Date, today: Date) -> String {
    match (today - day).whole_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => format!("{}, {} {}", day.weekday(), day.month(), day.day()),
    }
}
