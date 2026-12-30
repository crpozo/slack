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

/// The hour of what is from today, and the day of the rest: `09:05`, `Dec 27`.
pub fn short(ms: i64) -> String {
    let day = day_of(ms);
    match day == day_of(crate::chat::now_ms()) {
        true => time_of(ms),
        false => format!(
            "{} {}",
            slack_core::dates::short_month(day.month()),
            day.day()
        ),
    }
}

/// `Mon 09:05`
pub fn weekday_time(ms: i64) -> String {
    let weekday: String = day_of(ms).weekday().to_string().chars().take(3).collect();
    format!("{weekday} {}", time_of(ms))
}

/// `Today`, `Yesterday` or `Monday, December 28`.
pub fn day_label(day: Date, today: Date) -> String {
    match (today - day).whole_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => format!("{}, {} {}", day.weekday(), day.month(), day.day()),
    }
}

/// `voice-2026-12-28-1305.m4a`, as the web names them.
pub fn voice_name() -> String {
    let at = local(crate::chat::now_ms());
    let (month, day) = (u8::from(at.month()), at.day());
    format!(
        "voice-{}-{month:02}-{day:02}-{:02}{:02}.m4a",
        at.year(),
        at.hour(),
        at.minute()
    )
}
