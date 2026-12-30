//! Meetings that repeat: packages/shared/src/recurrence.ts, and the usual choices of the web's
//! `RepeatFields.tsx`. A series is one meeting with a rule: its own dates are those of the
//! first one, and the rest are never stored, only worked out here.

use serde::{Deserialize, Serialize};
use time::{Date, Month};

use crate::dates::{add_days, day_of_week, days_between, short_month};

pub const MAX_INTERVAL: u32 = 30;
pub const MIN_COUNT: u32 = 2;
pub const MAX_COUNT: u32 = 365;
/// It ends at most this many days after the first meeting: ten years.
pub const MAX_DAYS: i64 = 3660;
/// So that an odd rule never walks for ever.
const MAX_STEPS: usize = 20_000;

/// From 0, Sunday, as [`day_of_week`].
pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Frequency {
    #[default]
    Daily,
    Weekly,
    Monthly,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub freq: Frequency,
    /// Every so many days, weeks or months.
    #[serde(default = "one")]
    pub interval: u32,
    /// Weekly only: the days it happens on, 0 is Sunday, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_weekday: Vec<u8>,
    /// The last date it may happen on. Not with `count`.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "day")]
    pub until: Option<Date>,
    /// How many in all, the first one too. Not with `until`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

fn one() -> u32 {
    1
}

/// `2026-12-28`, or nothing.
pub(crate) mod day {
    use serde::{Deserialize, Deserializer, Serializer};
    use time::Date;

    use crate::dates::{iso, parse};

    pub fn serialize<S: Serializer>(date: &Option<Date>, to: S) -> Result<S::Ok, S::Error> {
        match date {
            Some(date) => to.serialize_str(&iso(*date)),
            None => to.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Date>, D::Error> {
        let text = Option::<String>::deserialize(from)?;
        Ok(text.as_deref().and_then(parse))
    }

    /// Several, without those that aren't dates.
    pub fn list<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Date>, D::Error> {
        let texts = Option::<Vec<String>>::deserialize(from)?.unwrap_or_default();
        Ok(texts.iter().filter_map(|text| parse(text)).collect())
    }
}

/// Why a series can't start on `first`: the first meeting is one of its own dates, and it
/// doesn't end before it or too far after.
pub fn problem(rule: &Rule, first: Date) -> Option<&'static str> {
    if rule.freq == Frequency::Weekly && !rule.by_weekday.contains(&day_of_week(first)) {
        return Some("a weekly meeting must repeat on the weekday of its first date");
    }
    match rule.until {
        Some(until) if until < first => Some("the series can't end before its first meeting"),
        Some(until) if days_between(first, until) > MAX_DAYS => {
            Some("a series can be planned at most ten years ahead")
        }
        _ => None,
    }
}

/// The same day of the month this many after; `None`: that month doesn't have it.
fn month_date(first: Date, months: i64) -> Option<Date> {
    let count = months_of(first) + months;
    let month = u8::try_from(count.rem_euclid(12)).ok()? + 1;
    let year = i32::try_from(count.div_euclid(12)).ok()?;
    Date::from_calendar_date(year, Month::try_from(month).ok()?, first.day()).ok()
}

fn months_of(date: Date) -> i64 {
    i64::from(date.year()) * 12 + i64::from(u8::from(date.month())) - 1
}

/// The days of the week of a weekly rule: those of the rule, or the first meeting's.
fn weekdays_of(rule: &Rule, first: Date) -> Vec<u8> {
    match rule.by_weekday.is_empty() {
        true => vec![day_of_week(first)],
        false => rule.by_weekday.clone(),
    }
}

/// Every date of the series in order, the cancelled ones too (they count for `count`), until
/// it ends or `each` says false. `from`: nobody asks for what is before, so a series without a
/// `count` starts near it.
fn walk(first: Date, rule: &Rule, from: Option<Date>, mut each: impl FnMut(Date) -> bool) {
    let interval = i64::from(rule.interval.max(1));
    let from = from.filter(|from| rule.count.is_none() && *from > first);
    let mut made = 0;
    let mut give = |date: Date| {
        let over = rule.until.is_some_and(|until| date > until)
            || rule.count.is_some_and(|count| made >= count);
        made += 1;
        !over && each(date)
    };
    match rule.freq {
        Frequency::Daily => {
            let start = from.map_or(0, |from| days_between(first, from) / interval);
            for step in (start..).take(MAX_STEPS) {
                if !give(add_days(first, step * interval)) {
                    return;
                }
            }
        }
        Frequency::Weekly => {
            let days = weekdays_of(rule, first);
            let sunday = add_days(first, -i64::from(day_of_week(first)));
            let start = from.map_or(0, |from| days_between(sunday, from) / (7 * interval));
            for step in (start..).take(MAX_STEPS) {
                let week = add_days(sunday, step * 7 * interval);
                for day in &days {
                    let date = add_days(week, i64::from(*day));
                    if date >= first && !give(date) {
                        return;
                    }
                }
            }
        }
        Frequency::Monthly => {
            let between = |from| months_of(from) - months_of(first);
            let start = from.map_or(0, |from| between(from) / interval);
            for step in (start..).take(MAX_STEPS) {
                // The 31st of a month of 30 days is skipped.
                let Some(date) = month_date(first, step * interval) else {
                    continue;
                };
                if !give(date) {
                    return;
                }
            }
        }
    }
}

/// The dates of the series between two, both included, without the cancelled ones.
pub fn dates(first: Date, rule: &Rule, from: Date, to: Date, cancelled: &[Date]) -> Vec<Date> {
    let mut found = Vec::new();
    walk(first, rule, Some(from), |date| {
        if date >= from && date <= to && !cancelled.contains(&date) {
            found.push(date);
        }
        date <= to
    });
    found
}

/// Whether the series has a meeting on `date`, cancelled or not.
pub fn has(first: Date, rule: &Rule, date: Date) -> bool {
    let mut found = false;
    walk(first, rule, Some(date), |it| {
        found = it == date;
        it < date
    });
    found
}

/// The first date from `from` on that isn't cancelled; `None`: the series is over by then.
pub fn next(first: Date, rule: &Rule, from: Date, cancelled: &[Date]) -> Option<Date> {
    let mut found = None;
    walk(first, rule, Some(from), |date| {
        if date >= from && !cancelled.contains(&date) {
            found = Some(date);
        }
        found.is_none()
    });
    found
}

/// `1st`, `22nd`, `13th`
pub fn ordinal(n: u8) -> String {
    let end = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// How it repeats, as a person would say it: `Weekly on Monday`, `Every weekday`,
/// `Every 2 weeks on Mon, Thu`, `Monthly on the 15th, 10 times`, `Daily, until Dec 18, 2026`.
/// `first`: the date of the first meeting.
pub fn describe(rule: &Rule, first: Date) -> String {
    let every = rule.interval;
    let text = match rule.freq {
        Frequency::Daily if every == 1 => "Daily".to_owned(),
        Frequency::Daily => format!("Every {every} days"),
        Frequency::Weekly => {
            let days = weekdays_of(rule, first);
            let name = |day: &u8| WEEKDAYS[usize::from(*day) % 7];
            let names = match &days[..] {
                [day] => name(day).to_owned(),
                days => {
                    let short: Vec<&str> = days.iter().map(|day| &name(day)[..3]).collect();
                    short.join(", ")
                }
            };
            match every {
                1 if days == [1, 2, 3, 4, 5] => "Every weekday".to_owned(),
                1 => format!("Weekly on {names}"),
                _ => format!("Every {every} weeks on {names}"),
            }
        }
        Frequency::Monthly => {
            let day = ordinal(first.day());
            match every {
                1 => format!("Monthly on the {day}"),
                _ => format!("Every {every} months on the {day}"),
            }
        }
    };
    match (rule.count, rule.until) {
        (Some(count), _) => format!("{text}, {count} times"),
        (None, Some(until)) => {
            let month = short_month(until.month());
            format!("{text}, until {month} {}, {}", until.day(), until.year())
        }
        (None, None) => text,
    }
}

// --- The usual choices -------------------------------------------------------------------

/// What the menu of a meeting offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Never,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
    Custom,
}

impl Preset {
    pub const ALL: [Self; 6] = [
        Self::Never,
        Self::Daily,
        Self::Weekdays,
        Self::Weekly,
        Self::Monthly,
        Self::Custom,
    ];

    pub fn label(self, first: Date) -> String {
        match self {
            Self::Never => "Doesn't repeat".into(),
            Self::Daily => "Daily".into(),
            Self::Weekdays => "Every weekday (Monday to Friday)".into(),
            Self::Weekly => format!("Weekly on {}", WEEKDAYS[usize::from(day_of_week(first))]),
            Self::Monthly => format!("Monthly on the {}", ordinal(first.day())),
            Self::Custom => "Custom…".into(),
        }
    }

    /// Which one a rule is.
    pub fn of(rule: Option<&Rule>, first: Date) -> Self {
        let Some(rule) = rule else {
            return Self::Never;
        };
        match (rule.freq, &rule.by_weekday[..]) {
            _ if rule.interval != 1 => Self::Custom,
            (Frequency::Daily, _) => Self::Daily,
            (Frequency::Monthly, _) => Self::Monthly,
            (_, [1, 2, 3, 4, 5]) => Self::Weekdays,
            (_, [day]) if *day == day_of_week(first) => Self::Weekly,
            _ => Self::Custom,
        }
    }

    /// Its rule, which ends as `before` did.
    pub fn rule(self, first: Date, before: Option<&Rule>) -> Option<Rule> {
        let (freq, by_weekday) = match self {
            Self::Never => return None,
            Self::Daily => (Frequency::Daily, Vec::new()),
            Self::Weekdays => (Frequency::Weekly, vec![1, 2, 3, 4, 5]),
            Self::Weekly | Self::Custom => (Frequency::Weekly, vec![day_of_week(first)]),
            Self::Monthly => (Frequency::Monthly, Vec::new()),
        };
        let until = before.and_then(|rule| rule.until);
        Some(Rule {
            freq,
            interval: 1,
            by_weekday,
            until,
            count: before.and_then(|rule| rule.count.filter(|_| until.is_none())),
        })
    }
}

impl Rule {
    /// The first meeting moved: its weekday is always one of a weekly series'. `alone`: the
    /// only one.
    pub fn follow(&mut self, first: Date, alone: bool) {
        let day = day_of_week(first);
        if self.freq != Frequency::Weekly || self.by_weekday.contains(&day) {
            return;
        }
        if alone {
            self.by_weekday.clear();
        }
        self.by_weekday.push(day);
        self.by_weekday.sort_unstable();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{iso, parse};

    fn day(text: &str) -> Date {
        parse(text).unwrap()
    }

    fn weekly(days: &[u8], interval: u32) -> Rule {
        Rule {
            freq: Frequency::Weekly,
            interval,
            by_weekday: days.to_vec(),
            ..Rule::default()
        }
    }

    fn every(freq: Frequency, interval: u32) -> Rule {
        Rule {
            freq,
            interval,
            ..Rule::default()
        }
    }

    fn between(first: &str, rule: &Rule, from: &str, to: &str, cancelled: &[&str]) -> Vec<String> {
        let cancelled: Vec<Date> = cancelled.iter().map(|text| day(text)).collect();
        let found = dates(day(first), rule, day(from), day(to), &cancelled);
        found.into_iter().map(iso).collect()
    }

    #[test]
    fn days_weeks_and_months() {
        let two_days = every(Frequency::Daily, 2);
        assert_eq!(
            between(
                "2026-10-26",
                &two_days,
                "2026-10-26",
                "2026-11-03",
                &["2026-10-30"]
            ),
            ["2026-10-26", "2026-10-28", "2026-11-01", "2026-11-03"]
        );
        let workdays = weekly(&[1, 2, 3, 4, 5], 1);
        assert_eq!(
            between("2026-10-26", &workdays, "2026-11-06", "2026-11-10", &[]),
            ["2026-11-06", "2026-11-09", "2026-11-10"]
        );
        assert_eq!(
            between(
                "2026-10-26",
                &weekly(&[1, 4], 2),
                "2026-10-01",
                "2026-11-30",
                &[]
            ),
            [
                "2026-10-26",
                "2026-10-29",
                "2026-11-09",
                "2026-11-12",
                "2026-11-23",
                "2026-11-26"
            ]
        );
        // The 31st skips the shorter months.
        let monthly = every(Frequency::Monthly, 1);
        assert_eq!(
            between("2026-08-31", &monthly, "2026-08-01", "2027-01-31", &[]),
            ["2026-08-31", "2026-10-31", "2026-12-31", "2027-01-31"]
        );
        // Years later.
        assert_eq!(
            between(
                "2026-10-26",
                &weekly(&[1], 1),
                "2036-01-01",
                "2036-01-14",
                &[]
            ),
            ["2036-01-07", "2036-01-14"]
        );
    }

    #[test]
    fn a_series_ends() {
        let mut rule = every(Frequency::Daily, 1);
        rule.count = Some(3);
        // The cancelled one counts.
        assert_eq!(
            between(
                "2026-10-26",
                &rule,
                "2026-10-01",
                "2026-12-31",
                &["2026-10-27"]
            ),
            ["2026-10-26", "2026-10-28"]
        );
        // It counts from the first one, however late one looks.
        rule.count = Some(5);
        assert_eq!(
            between("2026-10-26", &rule, "2026-10-29", "2026-12-31", &[]),
            ["2026-10-29", "2026-10-30"]
        );
        let mut rule = weekly(&[1], 1);
        rule.until = Some(day("2026-11-09"));
        assert_eq!(
            between("2026-10-26", &rule, "2026-10-01", "2026-12-31", &[]),
            ["2026-10-26", "2026-11-02", "2026-11-09"]
        );
        assert_eq!(next(day("2026-10-26"), &rule, day("2026-11-10"), &[]), None);
    }

    #[test]
    fn whether_it_falls_on_a_date_and_the_next_one() {
        let (first, rule) = (day("2026-10-26"), weekly(&[1, 2, 3, 4, 5], 1));
        assert!(!has(first, &rule, day("2026-10-31")));
        assert!(has(first, &rule, day("2026-11-02")));
        let cancelled = [day("2026-11-02")];
        let found = next(first, &rule, day("2026-10-31"), &cancelled);
        assert_eq!(found, Some(day("2026-11-03")));
    }

    #[test]
    fn what_cant_be() {
        let monday = day("2026-10-26");
        assert!(
            problem(&weekly(&[2], 1), monday)
                .unwrap()
                .contains("weekday")
        );
        assert_eq!(problem(&weekly(&[1, 3], 1), monday), None);
        let mut rule = every(Frequency::Daily, 1);
        rule.until = Some(day("2026-10-01"));
        assert!(problem(&rule, monday).unwrap().contains("before"));
        rule.until = Some(day("2040-01-01"));
        assert!(problem(&rule, monday).unwrap().contains("ten"));
    }

    #[test]
    fn it_reads_like_a_person_would_say_it() {
        let monday = day("2026-10-26");
        let said = |rule: &Rule| describe(rule, monday);
        assert_eq!(said(&weekly(&[1, 2, 3, 4, 5], 1)), "Every weekday");
        assert_eq!(said(&weekly(&[1], 1)), "Weekly on Monday");
        assert_eq!(said(&weekly(&[1, 4], 2)), "Every 2 weeks on Mon, Thu");
        let mut rule = every(Frequency::Daily, 3);
        rule.until = Some(day("2026-12-18"));
        assert_eq!(said(&rule), "Every 3 days, until Dec 18, 2026");
        let mut rule = every(Frequency::Monthly, 1);
        rule.count = Some(6);
        assert_eq!(
            describe(&rule, day("2026-10-22")),
            "Monthly on the 22nd, 6 times"
        );
        let rule = every(Frequency::Monthly, 2);
        assert_eq!(
            describe(&rule, day("2026-10-11")),
            "Every 2 months on the 11th"
        );
    }

    #[test]
    fn the_usual_choices() {
        let monday = day("2026-10-26");
        let of = |rule: &Rule| Preset::of(Some(rule), monday);
        assert_eq!(Preset::of(None, monday), Preset::Never);
        assert_eq!(of(&every(Frequency::Daily, 1)), Preset::Daily);
        assert_eq!(of(&weekly(&[1, 2, 3, 4, 5], 1)), Preset::Weekdays);
        assert_eq!(of(&weekly(&[1], 1)), Preset::Weekly);
        assert_eq!(of(&weekly(&[1, 3], 1)), Preset::Custom);
        assert_eq!(of(&every(Frequency::Monthly, 2)), Preset::Custom);

        let mut before = every(Frequency::Daily, 1);
        before.count = Some(5);
        let rule = Preset::Weekly.rule(monday, Some(&before)).unwrap();
        assert_eq!((rule.by_weekday, rule.count), (vec![1], Some(5)));
        assert_eq!(Preset::Never.rule(monday, Some(&before)), None);

        // Moved to a Wednesday: "weekly on" follows it, and a chosen few gain it.
        let wednesday = day("2026-10-28");
        let mut rule = weekly(&[1], 1);
        rule.follow(wednesday, true);
        assert_eq!(rule.by_weekday, [3]);
        let mut rule = weekly(&[1], 1);
        rule.follow(wednesday, false);
        assert_eq!(rule.by_weekday, [1, 3]);
    }

    #[test]
    fn it_travels_as_the_server_has_it() {
        let text = r#"{"freq":"weekly","interval":2,"byWeekday":[1,4],"until":"2026-12-18"}"#;
        let rule: Rule = serde_json::from_str(text).unwrap();
        assert_eq!(rule.until, Some(day("2026-12-18")));
        assert_eq!(serde_json::to_string(&rule).unwrap(), text);
        let rule: Rule = serde_json::from_str(r#"{"freq":"daily"}"#).unwrap();
        assert_eq!(rule.interval, 1);
    }
}
