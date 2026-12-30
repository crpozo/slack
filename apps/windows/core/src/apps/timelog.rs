//! The hours of a channel: what each person did each day, and what it costs. The shapes and
//! rules of packages/shared/src/timelog.ts, in Spanish as the web writes them.

use std::collections::HashMap;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Date, Month};

use crate::api::{Api, ApiError};
use crate::dates;
use crate::model::{Channel, ChannelType, Role, readable};

/// A day's entry is at most this long.
const MAX_MINUTES: f64 = 24. * 60.;
pub const MAX_DESCRIPTION: usize = 500;

const WEEKDAYS: [&str; 7] = [
    "domingo",
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
];
const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

/// Dollars an hour, by person.
pub type Rates = HashMap<String, f64>;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeEntry {
    pub entry_id: String,
    pub user_id: String,
    /// What they were called then: someone from outside may be gone since.
    #[serde(default)]
    pub user_name: String,
    /// The day worked, `YYYY-MM-DD`.
    pub date: String,
    pub minutes: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeLog {
    /// The newest day first. Someone from outside gets only their own; the client, all.
    #[serde(deserialize_with = "readable")]
    pub entries: Vec<TimeEntry>,
    /// What the work costs. Only admins get them.
    #[serde(default)]
    pub rates: Rates,
    /// What the client pays for it. Admins and the client.
    #[serde(default)]
    pub bill_rates: Rates,
    /// The people from outside who review the hours. Only admins get them.
    #[serde(default)]
    pub client_ids: Vec<String>,
    /// This person is one of them: they can only look.
    #[serde(default)]
    pub client: bool,
}

/// Direct messages have no hours, and an archived channel takes no more.
pub fn can_log(channel: &Channel) -> bool {
    channel.kind != ChannelType::Dm && !channel.archived
}

pub fn can_delete(entry: &TimeEntry, user_id: &str, role: Role) -> bool {
    entry.user_id == user_id || role == Role::Admin
}

// --- How long ----------------------------------------------------------------------------

/// `2h 30m`, `45m`, `8h`
pub fn format_minutes(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

/// What someone wrote as a length of time, in minutes: `2`, `2.5`, `2,5`, `2h`, `2h 30m`,
/// `2:30`, `45m`, `90 min`. A number alone is hours.
pub fn parse_duration(text: &str) -> Option<u32> {
    let text = text.trim().to_lowercase().replacen(',', ".", 1);
    let hours = || decimal(&text).map(|hours| hours * 60.);
    let minutes = clock(&text).or_else(hours).or_else(|| units(&text))?;
    let minutes = minutes.round();
    (1. ..=MAX_MINUTES)
        .contains(&minutes)
        .then_some(minutes as u32)
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// `2.5`
fn decimal(text: &str) -> Option<f64> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    if !digits(whole) || !digits(part) {
        return None;
    }
    text.parse().ok()
}

/// `2:30`
fn clock(text: &str) -> Option<f64> {
    let (hours, minutes) = text.split_once(':')?;
    let shape = digits(hours) && hours.len() <= 2 && digits(minutes) && minutes.len() == 2;
    let (hours, minutes): (f64, f64) = (hours.parse().ok()?, minutes.parse().ok()?);
    (shape && minutes < 60.).then_some(hours * 60. + minutes)
}

/// `2h 30m`, or one of the two.
fn units(text: &str) -> Option<f64> {
    let minutes = |text: &str| {
        let (number, unit, rest) = measure(text)?;
        let right = matches!(unit, "m" | "min" | "minuto" | "minutos");
        let whole = right && rest.is_empty() && digits(number);
        whole.then(|| number.parse::<f64>().ok())?
    };
    let (number, unit, rest) = measure(text)?;
    if !matches!(unit, "h" | "hr" | "hrs" | "hora" | "horas") {
        return minutes(text);
    }
    let hours = decimal(number)? * 60.;
    match rest.is_empty() {
        true => Some(hours),
        false => Some(hours + minutes(rest)?),
    }
}

/// `2.5 h 30m` → `("2.5", "h", "30m")`
fn measure(text: &str) -> Option<(&str, &str, &str)> {
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, rest) = text.split_at(end);
    let rest = rest.trim_start();
    let end = rest.find(|c: char| !c.is_alphabetic());
    let (unit, rest) = rest.split_at(end.unwrap_or(rest.len()));
    Some((number, unit, rest.trim_start()))
}

// --- How much ----------------------------------------------------------------------------

/// What `minutes` cost at `rate` dollars an hour, to the cent.
pub fn cost_of(minutes: u32, rate: f64) -> f64 {
    cents(f64::from(minutes) / 60. * rate)
}

fn cents(amount: f64) -> f64 {
    (amount * 100.).round() / 100.
}

/// `$1.234,50`, as it is written in Ecuador.
pub fn money(amount: f64) -> String {
    let all = (amount.abs() * 100.).round() as u64;
    let whole = (all / 100).to_string();
    let mut grouped = String::new();
    for (ix, digit) in whole.chars().enumerate() {
        if ix > 0 && (whole.len() - ix).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(digit);
    }
    let sign = if amount < 0. && all > 0 { "-" } else { "" };
    format!("${sign}{grouped},{:02}", all % 100)
}

/// A rate as someone wrote it: `30`, `30.5`, `30,5`; nothing is 0. `None`: it isn't one.
pub fn parse_rate(text: &str) -> Option<f64> {
    let text = text.trim().replacen(',', ".", 1);
    if text.is_empty() {
        return Some(0.);
    }
    let rate: f64 = text.parse().ok()?;
    (rate.is_finite() && rate >= 0.).then(|| cents(rate))
}

/// A rate to go on writing it: `30`, `30.5`; empty if there is none.
pub fn write_rate(rate: f64) -> String {
    match rate > 0. {
        true => rate.to_string(),
        false => String::new(),
    }
}

/// The hours of one person.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonTime {
    pub user_id: String,
    pub user_name: String,
    pub minutes: u32,
    /// `None`: nobody has said it yet.
    pub rate: Option<f64>,
    pub cost: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub minutes: u32,
    /// Only of what has a rate.
    pub cost: f64,
    pub unpriced_minutes: u32,
    /// Whoever has more hours first.
    pub people: Vec<PersonTime>,
}

pub fn totals<'a>(entries: impl IntoIterator<Item = &'a TimeEntry>, rates: &Rates) -> Totals {
    let mut people: Vec<PersonTime> = Vec::new();
    for entry in entries {
        match people.iter_mut().find(|it| it.user_id == entry.user_id) {
            Some(person) => person.minutes += entry.minutes,
            None => people.push(PersonTime {
                user_id: entry.user_id.clone(),
                user_name: entry.user_name.clone(),
                minutes: entry.minutes,
                rate: rates.get(&entry.user_id).copied().filter(|rate| *rate > 0.),
                cost: 0.,
            }),
        }
    }
    for person in &mut people {
        person.cost = person.rate.map_or(0., |rate| cost_of(person.minutes, rate));
    }
    people.sort_by(|a, b| {
        let more = b.minutes.cmp(&a.minutes);
        more.then_with(|| a.user_name.cmp(&b.user_name))
    });
    let unpriced = people.iter().filter(|person| person.rate.is_none());
    Totals {
        minutes: people.iter().map(|person| person.minutes).sum(),
        cost: cents(people.iter().map(|person| person.cost).sum()),
        unpriced_minutes: unpriced.map(|person| person.minutes).sum(),
        people,
    }
}

/// The entries as a spreadsheet, the oldest first.
pub fn csv(
    entries: &[&TimeEntry],
    name_of: impl Fn(&TimeEntry) -> String,
    rates: &Rates,
) -> String {
    let mut entries = entries.to_vec();
    entries.sort_by(|a, b| {
        let day = a.date.cmp(&b.date);
        day.then_with(|| a.created_at.cmp(&b.created_at))
    });
    let heading = [
        "Fecha",
        "Persona",
        "Descripción",
        "Horas",
        "Tarifa (USD/h)",
        "Monto (USD)",
    ];
    let rows = entries.into_iter().map(|entry| {
        let rate = rates.get(&entry.user_id).copied().filter(|rate| *rate > 0.);
        let amount = |rate| format!("{:.2}", cost_of(entry.minutes, rate));
        [
            cell(&entry.date),
            cell(&name_of(entry)),
            cell(&entry.description),
            format!("{:.2}", f64::from(entry.minutes) / 60.),
            rate.map_or_else(String::new, |rate| format!("{rate:.2}")),
            rate.map_or_else(String::new, amount),
        ]
        .join(",")
    });
    let lines: Vec<String> = std::iter::once(heading.join(",")).chain(rows).collect();
    lines.join("\n")
}

fn cell(text: &str) -> String {
    // What starts like this is a formula to a spreadsheet.
    let safe = match text.starts_with(['=', '+', '-', '@']) {
        true => format!("'{text}"),
        false => text.to_owned(),
    };
    match safe.contains([',', '"', '\n']) {
        true => format!("\"{}\"", safe.replace('"', "\"\"")),
        false => safe,
    }
}

// --- When --------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Week,
    Month,
    LastMonth,
    All,
}

impl Period {
    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "Esta semana",
            Self::Month => "Este mes",
            Self::LastMonth => "Mes anterior",
            Self::All => "Todo",
        }
    }

    /// Whether `date` (`YYYY-MM-DD`) is in it, counted from `today`.
    pub fn has(self, date: &str, today: Date) -> bool {
        match self {
            Self::Week => date >= dates::iso(week_start(today)).as_str(),
            Self::Month => date.starts_with(&dates::iso(today)[..7]),
            Self::LastMonth => date.starts_with(&dates::iso(month_before(today))[..7]),
            Self::All => true,
        }
    }

    /// What it is called for the client: `diciembre de 2026`.
    pub fn name(self, today: Date) -> String {
        let month = |date: Date| format!("{} de {}", month_name(date.month()), date.year());
        match self {
            Self::Week => format!("semana del {}", day_name(week_start(today))),
            Self::Month => month(today),
            Self::LastMonth => month(month_before(today)),
            Self::All => "todo el proyecto".into(),
        }
    }
}

fn week_start(date: Date) -> Date {
    let since_monday = date.weekday().number_days_from_monday();
    dates::add_days(date, -i64::from(since_monday))
}

/// A day of the month before `date`'s.
fn month_before(date: Date) -> Date {
    dates::add_days(date, -i64::from(date.day()))
}

fn month_name(month: Month) -> &'static str {
    MONTHS[usize::from(u8::from(month)) - 1]
}

/// `lunes, 28 dic`
fn day_name(date: Date) -> String {
    let weekday = WEEKDAYS[usize::from(dates::day_of_week(date))];
    // As the web's: "sept", and three letters the others.
    let letters = if date.month() == Month::September {
        4
    } else {
        3
    };
    let month: String = month_name(date.month()).chars().take(letters).collect();
    format!("{weekday}, {} {month}", date.day())
}

/// `Hoy`, or `lunes, 28 dic`.
pub fn day_label(date: &str, today: Date) -> String {
    match dates::parse(date) {
        Some(day) if day == today => "Hoy".into(),
        Some(day) => day_name(day),
        None => date.to_owned(),
    }
}

/// The entries by their day, in the order they come.
pub fn by_day<'a>(entries: &[&'a TimeEntry]) -> Vec<(&'a str, Vec<&'a TimeEntry>)> {
    let mut days: Vec<(&str, Vec<&TimeEntry>)> = Vec::new();
    for &entry in entries {
        let date = entry.date.as_str();
        match days.iter_mut().find(|(day, _)| *day == date) {
            Some((_, list)) => list.push(entry),
            None => days.push((date, vec![entry])),
        }
    }
    days
}

// --- The requests ------------------------------------------------------------------------

impl Api {
    pub async fn time_log(&self, channel_id: &str) -> Result<TimeLog, ApiError> {
        let path = ["channels", channel_id, "time"];
        self.call(Method::GET, &path, &[], None).await
    }

    /// This person's own hours of a day.
    pub async fn log_time(
        &self,
        channel_id: &str,
        date: Date,
        minutes: u32,
        description: &str,
    ) -> Result<(), ApiError> {
        let path = ["channels", channel_id, "time"];
        let body = json!({
            "date": dates::iso(date), "minutes": minutes, "description": description,
        });
        self.tell(Method::POST, &path, Some(body)).await
    }

    pub async fn delete_time(
        &self,
        channel_id: &str,
        date: &str,
        entry_id: &str,
    ) -> Result<(), ApiError> {
        let path = ["channels", channel_id, "time", date, entry_id];
        self.tell(Method::DELETE, &path, None).await
    }

    /// What an hour of someone's work costs here; 0 is none. Admins.
    pub async fn set_time_rate(
        &self,
        channel_id: &str,
        user_id: &str,
        rate: f64,
    ) -> Result<(), ApiError> {
        let path = ["channels", channel_id, "time", "rates", user_id];
        self.put_time(&path, json!({ "hourlyRate": rate })).await
    }

    /// What the client pays for it. Admins.
    pub async fn set_bill_rate(
        &self,
        channel_id: &str,
        user_id: &str,
        rate: f64,
    ) -> Result<(), ApiError> {
        let path = ["channels", channel_id, "time", "bill-rates", user_id];
        self.put_time(&path, json!({ "hourlyRate": rate })).await
    }

    /// Who, from outside, reviews the hours. Admins.
    pub async fn set_time_clients(
        &self,
        channel_id: &str,
        client_ids: &[String],
    ) -> Result<(), ApiError> {
        let path = ["channels", channel_id, "time", "clients"];
        self.put_time(&path, json!({ "clientIds": client_ids }))
            .await
    }

    async fn put_time(&self, path: &[&str], body: Value) -> Result<(), ApiError> {
        self.tell(Method::PUT, path, Some(body)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        dates::parse(text).unwrap()
    }

    fn entry(user: &str, date: &str, minutes: u32, description: &str) -> TimeEntry {
        TimeEntry {
            entry_id: format!("{user}-{date}"),
            user_id: user.into(),
            user_name: user.into(),
            date: date.into(),
            minutes,
            description: description.into(),
            created_at: 1,
        }
    }

    #[test]
    fn a_length_of_time_in_all_the_ways_people_write_it() {
        for (text, minutes) in [
            ("2", 120),
            ("2.5", 150),
            ("2,5", 150),
            ("2h", 120),
            (" 2H 30m ", 150),
            ("2h30m", 150),
            ("1.5 horas", 90),
            ("2:30", 150),
            ("45m", 45),
            ("90 min", 90),
            ("24", 1440),
        ] {
            assert_eq!(parse_duration(text), Some(minutes), "{text}");
        }
        for text in [
            "", "0", "25", "2:75", "2h 30", "dos", "2.5m", "h", "1h 2h", "-1", "2.",
        ] {
            assert_eq!(parse_duration(text), None, "{text}");
        }
        assert_eq!(format_minutes(150), "2h 30m");
        assert_eq!(format_minutes(45), "45m");
        assert_eq!(format_minutes(480), "8h");
    }

    #[test]
    fn money_and_rates() {
        assert_eq!(money(0.), "$0,00");
        assert_eq!(money(1234.5), "$1.234,50");
        assert_eq!(money(1_234_567.8), "$1.234.567,80");
        assert_eq!(cost_of(150, 20.), 50.);
        assert_eq!(parse_rate("30,5"), Some(30.5));
        assert_eq!(parse_rate(" "), Some(0.));
        assert_eq!(parse_rate("-3"), None);
        assert_eq!(parse_rate("mucho"), None);
        assert_eq!((write_rate(30.), write_rate(0.)), ("30".into(), "".into()));
    }

    #[test]
    fn totals_by_person_and_what_has_no_rate() {
        let entries = [
            entry("leo", "2026-12-28", 60, "a"),
            entry("ana", "2026-12-28", 90, "b"),
            entry("ana", "2026-12-27", 60, "c"),
        ];
        let totals = totals(&entries, &Rates::from([("ana".into(), 40.)]));
        assert_eq!((totals.minutes, totals.unpriced_minutes), (210, 60));
        assert_eq!(totals.cost, 100.);
        assert_eq!(totals.people[0].user_id, "ana");
        let all: Vec<_> = entries.iter().collect();
        let days = by_day(&all);
        assert_eq!((days.len(), days[0].1.len()), (2, 2));
    }

    #[test]
    fn a_spreadsheet_with_no_formulas() {
        let entries = [
            entry("ana", "2026-12-28", 90, "Pagos, \"beta\""),
            entry("ana", "2026-12-27", 60, "=1+1"),
        ];
        let all: Vec<_> = entries.iter().collect();
        let rates = Rates::from([("ana".into(), 40.)]);
        assert_eq!(
            csv(&all, |it| it.user_name.clone(), &rates),
            "Fecha,Persona,Descripción,Horas,Tarifa (USD/h),Monto (USD)\n\
             2026-12-27,ana,'=1+1,1.00,40.00,40.00\n\
             2026-12-28,ana,\"Pagos, \"\"beta\"\"\",1.50,40.00,60.00"
        );
    }

    #[test]
    fn periods_in_spanish() {
        let today = day("2027-01-01");
        assert!(Period::Week.has("2026-12-28", today));
        assert!(!Period::Week.has("2026-12-27", today));
        assert!(Period::LastMonth.has("2026-12-05", today));
        assert!(!Period::Month.has("2026-12-31", today));
        assert_eq!(Period::Week.name(today), "semana del lunes, 28 dic");
        assert_eq!(Period::LastMonth.name(today), "diciembre de 2026");
        assert_eq!(day_label("2027-01-01", today), "Hoy");
        assert_eq!(day_label("2026-09-03", today), "jueves, 3 sept");
    }
}
