//! The holidays nobody has to write down: packages/shared/src/publicHolidays.ts. Ecuador's
//! are days off, its cities' only there, and the United States' are the clients'. Worked out
//! from their rules, so every year has them; when a decree moves one, an admin adds that day.

use time::{Date, Month};

use super::{Event, Kind, span};
use crate::dates::{add_days, day_of_week, iso};

const PREFIX: &str = "public-holiday:";

/// Whose: in the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Whose {
    Ecuador,
    /// Of a city of Ecuador: with its name, and on its own date.
    City,
    States,
}

impl Whose {
    fn code(self) -> &'static str {
        match self {
            Self::Ecuador => "EC",
            Self::City => "LOCAL",
            Self::States => "US",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Self::Ecuador => "🇪🇨",
            Self::City => "📍",
            Self::States => "🇺🇸",
        }
    }

    /// `None`: it isn't one of these, but an admin's.
    pub fn of(event_id: &str) -> Option<Self> {
        let rest = event_id.strip_prefix(PREFIX)?;
        Some(match () {
            () if rest.starts_with("US:") => Self::States,
            () if rest.starts_with("LOCAL:") => Self::City,
            () => Self::Ecuador,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holiday {
    /// The day off: Ecuador's are already moved as its law says.
    pub date: Date,
    pub name: &'static str,
    pub whose: Whose,
}

impl Holiday {
    /// Like any other, for whoever draws them. Nobody can change it.
    pub fn event(&self) -> Event {
        let (start_at, end_at) = span(self.date, self.date);
        let (code, flag) = (self.whose.code(), self.whose.flag());
        Event {
            event_id: format!("{PREFIX}{code}:{}:{}", iso(self.date), self.name),
            kind: Kind::Holiday,
            title: format!("{flag} {}", self.name),
            all_day: true,
            start_at,
            end_at,
            start_date: Some(self.date),
            end_date: Some(self.date),
            created_by: "system".into(),
            ..Event::default()
        }
    }
}

/// Those of these dates are always real; an impossible one would be in no range.
fn on(year: i32, month: Month, day: u8) -> Date {
    Date::from_calendar_date(year, month, day).unwrap_or(Date::MIN)
}

/// Easter Sunday, by the anonymous algorithm.
fn easter(year: i32) -> Date {
    let a = year % 19;
    let (b, c) = (year / 100, year % 100);
    let (d, e) = (b / 4, b % 4);
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let (i, k) = (c / 4, c % 4);
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let sum = h + l - 7 * m + 114;
    let month = if sum / 31 == 3 {
        Month::March
    } else {
        Month::April
    };
    on(year, month, u8::try_from(sum % 31 + 1).unwrap_or(1))
}

/// Ecuador moves a holiday to make a long weekend (Ley de Feriados, 2016): Tuesday to the
/// Monday before; Wednesday and Thursday to that Friday; and off the weekend, to Friday or
/// Monday. `fixed`: New Year and Christmas only move off the weekend.
fn observed(date: Date, fixed: bool) -> Date {
    let by = match day_of_week(date) {
        6 => -1,
        0 => 1,
        _ if fixed => 0,
        2 => -1,
        3 => 2,
        4 => 1,
        _ => 0,
    };
    add_days(date, by)
}

/// The 2nd and the 3rd of November stay side by side.
fn november(year: i32) -> (Date, Date) {
    let second = on(year, Month::November, 2);
    let third = on(year, Month::November, 3);
    let (a, b) = match day_of_week(second) {
        2 | 5 => (-1, -1),
        3 | 0 => (1, 1),
        6 => (-1, 1),
        _ => (0, 0),
    };
    (add_days(second, a), add_days(third, b))
}

/// The `n`th of that weekday (0 is Sunday) of a month, from 1.
fn nth(year: i32, month: Month, weekday: u8, n: i64) -> Date {
    let first = on(year, month, 1);
    let until = (i64::from(weekday) - i64::from(day_of_week(first))).rem_euclid(7);
    add_days(first, until + 7 * (n - 1))
}

fn of_ecuador(year: i32) -> [(Date, &'static str); 11] {
    use Month::{August, December, January, May, October};
    let easter = easter(year);
    let (difuntos, cuenca) = november(year);
    [
        (observed(on(year, January, 1), true), "Año Nuevo"),
        (add_days(easter, -48), "Carnaval"),
        (add_days(easter, -47), "Carnaval"),
        (add_days(easter, -2), "Viernes Santo"),
        (observed(on(year, May, 1), false), "Día del Trabajo"),
        (observed(on(year, May, 24), false), "Batalla de Pichincha"),
        (
            observed(on(year, August, 10), false),
            "Primer Grito de Independencia",
        ),
        (
            observed(on(year, October, 9), false),
            "Independencia de Guayaquil",
        ),
        (difuntos, "Día de los Difuntos"),
        (cuenca, "Independencia de Cuenca"),
        (observed(on(year, December, 25), true), "Navidad"),
    ]
}

/// On their date: whether the day off is moved is each city's decree.
fn of_cities(year: i32) -> [(Date, &'static str); 5] {
    use Month::{April, December, July, November};
    [
        (on(year, April, 12), "Fundación de Cuenca · Cuenca"),
        (on(year, July, 25), "Fundación de Guayaquil · Guayaquil"),
        (on(year, November, 18), "Independencia de Loja · Loja"),
        (on(year, December, 6), "Fundación de Quito · Quito"),
        (on(year, December, 8), "Fundación de Loja · Loja"),
    ]
}

fn of_the_states(year: i32) -> [(Date, &'static str); 11] {
    use Month::{December, February, January, July, June, May, November, October, September};
    let last_of_may = on(year, May, 31);
    let back = (i64::from(day_of_week(last_of_may)) - 1).rem_euclid(7);
    [
        (on(year, January, 1), "New Year's Day"),
        (nth(year, January, 1, 3), "Martin Luther King Jr. Day"),
        (nth(year, February, 1, 3), "Presidents' Day"),
        (add_days(last_of_may, -back), "Memorial Day"),
        (on(year, June, 19), "Juneteenth"),
        (on(year, July, 4), "Independence Day"),
        (nth(year, September, 1, 1), "Labor Day"),
        (nth(year, October, 1, 2), "Columbus Day"),
        (on(year, November, 11), "Veterans Day"),
        (nth(year, November, 4, 4), "Thanksgiving"),
        (on(year, December, 25), "Christmas Day"),
    ]
}

/// All of them between two dates, both included, in order.
pub fn between(from: Date, to: Date) -> Vec<Holiday> {
    let mut found = Vec::new();
    // One of January may have been moved to the year before.
    for year in from.year()..=to.year().saturating_add(1) {
        let mut add = |whose: Whose, list: &[(Date, &'static str)]| {
            let inside = list.iter().filter(|(date, _)| (from..=to).contains(date));
            found.extend(inside.map(|&(date, name)| Holiday { date, name, whose }));
        };
        add(Whose::Ecuador, &of_ecuador(year));
        add(Whose::City, &of_cities(year));
        add(Whose::States, &of_the_states(year));
    }
    found.sort_by_key(|holiday| (holiday.date, holiday.whose));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::parse;

    fn day(text: &str) -> Date {
        parse(text).unwrap()
    }

    fn when(list: &[(Date, &'static str)], name: &str) -> String {
        iso(list.iter().find(|(_, it)| *it == name).unwrap().0)
    }

    #[test]
    fn easter_moves() {
        assert_eq!(easter(2026), day("2026-04-05"));
        assert_eq!(easter(2027), day("2027-03-28"));
    }

    #[test]
    fn ecuador_makes_long_weekends() {
        let of = of_ecuador(2026);
        for (name, date) in [
            ("Año Nuevo", "2026-01-01"),
            ("Carnaval", "2026-02-16"),
            ("Viernes Santo", "2026-04-03"),
            // Sunday the 24th.
            ("Batalla de Pichincha", "2026-05-25"),
            ("Primer Grito de Independencia", "2026-08-10"),
            ("Independencia de Guayaquil", "2026-10-09"),
            ("Día de los Difuntos", "2026-11-02"),
            ("Independencia de Cuenca", "2026-11-03"),
            ("Navidad", "2026-12-25"),
        ] {
            assert_eq!(when(&of, name), date, "{name}");
        }
        let of = of_ecuador(2027);
        for (name, date) in [
            // Saturday, Tuesday, then Tuesday and Wednesday together, and a Saturday.
            ("Día del Trabajo", "2027-04-30"),
            ("Primer Grito de Independencia", "2027-08-09"),
            ("Día de los Difuntos", "2027-11-01"),
            ("Independencia de Cuenca", "2027-11-02"),
            ("Navidad", "2027-12-24"),
        ] {
            assert_eq!(when(&of, name), date, "{name}");
        }
        // The New Year of 2028 is a Saturday: its day off is still in 2027.
        let last = between(day("2027-12-27"), day("2027-12-31"));
        assert_eq!(last[0].date, day("2027-12-31"));
        assert_eq!(last.len(), 1);
    }

    #[test]
    fn the_states_have_theirs() {
        let of = of_the_states(2026);
        for (name, date) in [
            ("Martin Luther King Jr. Day", "2026-01-19"),
            ("Presidents' Day", "2026-02-16"),
            ("Memorial Day", "2026-05-25"),
            ("Labor Day", "2026-09-07"),
            ("Columbus Day", "2026-10-12"),
            ("Thanksgiving", "2026-11-26"),
        ] {
            assert_eq!(when(&of, name), date, "{name}");
        }
    }

    #[test]
    fn a_month_has_all_of_them_in_order() {
        let found = between(day("2026-11-01"), day("2026-11-30"));
        let shown: Vec<String> = found
            .iter()
            .map(|it| format!("{} {}", it.whose.code(), iso(it.date)))
            .collect();
        assert_eq!(
            shown,
            [
                "EC 2026-11-02",
                "EC 2026-11-03",
                "US 2026-11-11",
                "LOCAL 2026-11-18",
                "US 2026-11-26"
            ]
        );
        let event = found[0].event();
        assert_eq!(event.title, "🇪🇨 Día de los Difuntos");
        assert_eq!(Whose::of(&event.event_id), Some(Whose::Ecuador));
        assert_eq!(Whose::of(&found[2].event().event_id), Some(Whose::States));
        assert_eq!(Whose::of("ev_123"), None);
    }
}
