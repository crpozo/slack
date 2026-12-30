//! Moments on the clock of this computer, and dates as the web's calendar writes them.

use slack_core::apps::calendar::{Event, Kind};
use slack_core::dates::{clock, company_date, now_ms, short_month};
use time::{Date, OffsetDateTime, Time, UtcOffset};

use crate::ui::when;

pub const HALF_HOUR: i64 = 30 * 60_000;

fn local(at: i64) -> OffsetDateTime {
    let utc = OffsetDateTime::from_unix_timestamp(at.div_euclid(1000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}

pub fn time_of(at: i64) -> Time {
    local(at).time()
}

/// `date` and `time` of this clock as a moment.
pub fn moment(date: Date, time: Time) -> i64 {
    let wall = date.with_time(time);
    let mut at = wall.assume_utc();
    // The second time, with the offset there is on that day.
    for _ in 0..2 {
        at = wall.assume_offset(UtcOffset::local_offset_at(at).unwrap_or(UtcOffset::UTC));
    }
    at.unix_timestamp() * 1000
}

pub fn today() -> Date {
    when::day_of(now_ms())
}

/// The next o'clock or half past.
pub fn next_half_hour(now: i64) -> (Date, Time) {
    let at = local((now + HALF_HOUR - 1).div_euclid(HALF_HOUR) * HALF_HOUR);
    (at.date(), at.time())
}

/// This much later on the same day.
pub fn after(time: Time, minutes: u16) -> Time {
    let total = u16::from(time.hour()) * 60 + u16::from(time.minute()) + minutes;
    let total = total.min(23 * 60 + 59);
    let (hour, minute) = ((total / 60) as u8, (total % 60) as u8);
    Time::from_hms(hour, minute, 0).unwrap_or(time)
}

/// Whether it takes whole days, which are the same everywhere.
pub fn is_whole(event: &Event) -> bool {
    event.all_day || event.kind != Kind::Meeting
}

/// The first and the last day it is drawn on.
pub fn days_of(event: &Event) -> (Date, Date) {
    match is_whole(event) {
        true => (event.first_day(), event.last_day()),
        false => (
            when::day_of(event.start_at),
            when::day_of(event.start_at.max(event.end_at - 1)),
        ),
    }
}

// --- Written -----------------------------------------------------------------------------

/// `9:00am`
pub fn short_clock(time: Time) -> String {
    clock(time).replace(' ', "").to_lowercase()
}

/// `9:00am - 10:00am`
pub fn hours(start: i64, end: i64) -> String {
    let (start, end) = (short_clock(time_of(start)), short_clock(time_of(end)));
    format!("{start} - {end}")
}

fn weekday(date: Date) -> String {
    date.weekday().to_string().chars().take(3).collect()
}

/// `Mon`, or `Mon 12/28`.
pub fn heading(date: Date, with_date: bool) -> String {
    match with_date {
        true => format!(
            "{} {}/{}",
            weekday(date),
            u8::from(date.month()),
            date.day()
        ),
        false => weekday(date),
    }
}

/// `Mon, Nov 2`, with the year if it isn't this one.
pub fn day(date: Date) -> String {
    let month = short_month(date.month());
    let day = format!("{}, {month} {}", weekday(date), date.day());
    match date.year() == company_date(now_ms()).year() {
        true => day,
        false => format!("{day}, {}", date.year()),
    }
}

/// `Mon, Nov 2 – Fri, Nov 6`, or only one.
pub fn days(first: Date, last: Date) -> String {
    match first == last {
        true => day(first),
        false => format!("{} – {}", day(first), day(last)),
    }
}

/// `December 28, 2026`
pub fn long(date: Date) -> String {
    format!("{} {}, {}", date.month(), date.day(), date.year())
}

/// The title of a week: `Dec 21 – 27, 2026`, `Nov 30 – Dec 6, 2026`.
pub fn week(first: Date, last: Date) -> String {
    let short = |date: Date| format!("{} {}", short_month(date.month()), date.day());
    let year = last.year();
    match () {
        () if first.year() != year => {
            format!(
                "{}, {} – {}, {year}",
                short(first),
                first.year(),
                short(last)
            )
        }
        () if first.month() != last.month() => {
            format!("{} – {}, {year}", short(first), short(last))
        }
        () => format!("{} – {}, {year}", short(first), last.day()),
    }
}

/// When an event is: its dates, or `Mon, Dec 28, 9:00 AM – 10:00 AM` on this clock.
pub fn describe(event: &Event) -> String {
    if is_whole(event) {
        return days(event.first_day(), event.last_day());
    }
    let (start, end) = (local(event.start_at), time_of(event.end_at));
    let (date, month) = (start.date(), short_month(start.month()));
    format!(
        "{}, {month} {}, {} – {}",
        weekday(date),
        date.day(),
        clock(start.time()),
        clock(end)
    )
}

/// What a person may write for an hour: `9:30`, `9:30 PM`, `21:30`, `930`, `9 am`.
pub fn read_time(text: &str) -> Option<Time> {
    let text = text.to_lowercase();
    let written = |c: &char| !c.is_whitespace() && *c != '.';
    let text: String = text.chars().filter(written).collect();
    let ends = |long: &str, short: char| {
        let rest = text.strip_suffix(long);
        rest.or_else(|| text.strip_suffix(short))
    };
    let (clock, evening) = match (ends("am", 'a'), ends("pm", 'p')) {
        (Some(clock), _) => (clock, Some(false)),
        (_, Some(clock)) => (clock, Some(true)),
        _ => (text.as_str(), None),
    };
    let (hour, minute) = match clock.split_once(':') {
        // Not finished yet.
        Some((_, minute)) if minute.len() != 2 => return None,
        Some(parts) => parts,
        None if clock.len() > 2 => clock.split_at_checked(clock.len() - 2)?,
        None => (clock, "0"),
    };
    let (hour, minute): (u8, u8) = (hour.parse().ok()?, minute.parse().ok()?);
    let hour = match evening {
        None => hour,
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(evening) => hour % 12 + if evening { 12 } else { 0 },
    };
    Time::from_hms(hour, minute, 0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slack_core::dates::parse;

    fn at(hour: u8, minute: u8) -> Time {
        Time::from_hms(hour, minute, 0).unwrap()
    }

    #[test]
    fn an_hour_as_people_write_it() {
        for (text, hour, minute) in [
            ("9:30", 9, 30),
            ("09:30 AM", 9, 30),
            ("9:30 p.m.", 21, 30),
            ("21:05", 21, 5),
            ("930", 9, 30),
            ("1530", 15, 30),
            ("9", 9, 0),
            ("12 am", 0, 0),
            ("12pm", 12, 0),
        ] {
            assert_eq!(read_time(text), Some(at(hour, minute)), "{text}");
        }
        for text in ["", "9:3", "25:00", "13 pm", "9:75", "hola", "ñ30"] {
            assert_eq!(read_time(text), None, "{text}");
        }
    }

    #[test]
    fn a_time_goes_and_comes_back() {
        let date = parse("2026-11-03").unwrap();
        let moment = moment(date, at(9, 5));
        assert_eq!((when::day_of(moment), time_of(moment)), (date, at(9, 5)));
        assert_eq!(after(at(9, 45), 30), at(10, 15));
        assert_eq!(after(at(23, 50), 30), at(23, 59));
        assert_eq!(short_clock(at(13, 0)), "1:00pm");
    }

    #[test]
    fn the_title_of_a_week() {
        let week = |first, last| week(parse(first).unwrap(), parse(last).unwrap());
        assert_eq!(week("2026-12-21", "2026-12-27"), "Dec 21 – 27, 2026");
        assert_eq!(week("2026-11-30", "2026-12-06"), "Nov 30 – Dec 6, 2026");
        assert_eq!(
            week("2026-12-28", "2027-01-03"),
            "Dec 28, 2026 – Jan 3, 2027"
        );
        assert_eq!(heading(parse("2026-12-28").unwrap(), true), "Mon 12/28");
        assert_eq!(long(parse("2026-12-28").unwrap()), "December 28, 2026");
    }
}
