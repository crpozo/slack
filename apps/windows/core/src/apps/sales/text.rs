//! How sales writes its money and its days, and how it compares two companies.

use std::sync::LazyLock;

use regex::Regex;
use time::{Date, OffsetDateTime, Time};

use super::Account;
use crate::api::normalize_for_search;
use crate::apps::insights::day_label;
use crate::dates;

pub const DAY_MS: i64 = 86_400_000;

// --- Numbers -----------------------------------------------------------------------------

/// To the nearest whole one as JavaScript does: a half goes up, also below zero.
pub fn round(number: f64) -> f64 {
    // The sum takes the sign from a zero.
    (number + 0.5).floor() + 0.
}

pub fn cents(number: f64) -> f64 {
    round(number * 100.) / 100.
}

/// As the web writes it for Ecuador: `$84.000`, `$1.234,50`, `EUR 10`.
pub fn money(amount: f64, currency: &str) -> String {
    let known = currency.len() == 3 && currency.bytes().all(|b| b.is_ascii_alphabetic());
    if !known {
        return format!("{currency} {amount:.2}");
    }
    let decimals = if amount.fract() == 0. { 0 } else { 2 };
    let written = format!("{:.decimals$}", amount.abs());
    let (whole, cents) = written.split_once('.').unwrap_or((written.as_str(), ""));
    let mut text = match currency.to_ascii_uppercase().as_str() {
        "USD" => "$".to_owned(),
        // The sign takes the place of the space.
        other if amount < 0. => other.to_owned(),
        other => format!("{other}\u{a0}"),
    };
    if amount < 0. {
        text.push('-');
    }
    for (ix, digit) in whole.chars().enumerate() {
        if ix > 0 && (whole.len() - ix) % 3 == 0 {
            text.push('.');
        }
        text.push(digit);
    }
    if !cents.is_empty() {
        text.push(',');
        text.push_str(cents);
    }
    text
}

/// What is written for a number: with a point or a comma, and nothing is zero.
pub fn number(text: &str) -> f64 {
    let read = text.trim().replacen(',', ".", 1).parse().unwrap_or(0.);
    if f64::is_finite(read) { read } else { 0. }
}

// --- Days --------------------------------------------------------------------------------

/// The day of a moment, in UTC as the server counts them: `2026-11-20`.
pub fn utc_day(at: i64) -> String {
    dates::iso(utc(at).date())
}

fn utc(at: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(at.div_euclid(1000)).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// `2026-11-20T15:00:00.000Z`
pub fn iso_moment(at: i64) -> String {
    let (moment, ms) = (utc(at), at.rem_euclid(1000));
    let (hour, minute, second) = moment.to_hms();
    let day = dates::iso(moment.date());
    format!("{day}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// The moment of an ISO text; only a day is its midnight in UTC. `None`: it isn't one.
pub fn moment(text: &str) -> Option<i64> {
    let day = dates::parse(text.get(..10)?)?;
    let midnight = day.with_time(Time::MIDNIGHT).assume_utc().unix_timestamp() * 1000;
    let Some(rest) = text[10..].strip_prefix('T') else {
        return text[10..].is_empty().then_some(midnight);
    };
    let zone = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(zone);
    let mut parts = clock.splitn(3, ':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next()?.parse().ok()?;
    let second: f64 = parts.next().unwrap_or("0").parse().ok()?;
    if !(0..=24).contains(&hour) || !(0..60).contains(&minute) || !(0. ..61.).contains(&second) {
        return None;
    }
    let ahead = match zone.split_at_checked(1) {
        Some(("Z", "")) | None => 0,
        Some((sign, offset)) => {
            let (hours, minutes) = offset.split_once(':')?;
            let offset = hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?;
            if sign == "-" { -offset } else { offset }
        }
    };
    let minutes = hour * 60 + minute - ahead;
    Some(midnight + minutes * 60_000 + round(second * 1000.) as i64)
}

/// `20 nov 2026`
pub fn day(date: Date) -> String {
    format!("{} {}", day_label(date), date.year())
}

/// The same of `2026-11-20`; what isn't a day stays as it is, and nothing is a dash.
pub fn day_of(text: &str) -> String {
    match dates::parse(text) {
        Some(date) => day(date),
        None if text.is_empty() => "—".into(),
        None => text.to_owned(),
    }
}

/// `vie, 20 nov, 15:00`: a moment, already on the clock of whoever reads it.
pub fn day_and_time(date: Date, time: Time) -> String {
    let weekday = match dates::day_of_week(date) {
        0 => "dom",
        1 => "lun",
        2 => "mar",
        3 => "mié",
        4 => "jue",
        5 => "vie",
        _ => "sáb",
    };
    let (hour, minute) = (time.hour(), time.minute());
    format!("{weekday}, {}, {hour:02}:{minute:02}", day_label(date))
}

// --- A letter ----------------------------------------------------------------------------

/// The address that opens the mail program with a letter to nobody yet.
pub fn mailto(subject: &str, body: &str) -> String {
    let safe = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte);
    let escaped = |text: &str| {
        let bytes = text.bytes().map(|byte| match safe(byte) {
            true => char::from(byte).to_string(),
            false => format!("%{byte:02X}"),
        });
        bytes.collect::<String>()
    };
    let (subject, body) = (escaped(subject), escaped(body));
    format!("mailto:?subject={subject}&body={body}")
}

// --- Companies ---------------------------------------------------------------------------

/// Without accents or capitals, and with single spaces: how two texts are compared.
pub fn fold(text: &str) -> String {
    let words = normalize_for_search(text);
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What makes two companies the same: their site or, without it, the name without its legal
/// form.
pub fn company_key(name: &str, domain: &str) -> String {
    static LEGAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\b(s\.?a\.?s?|c\.?a\.?|cia\.?|ltda\.?|inc\.?|llc|corp\.?|s\.?r\.?l\.?|group|grupo)\b",
        )
        .expect("a constant")
    });
    let domain = domain.trim().to_lowercase();
    let site = domain
        .strip_prefix("https://")
        .or_else(|| domain.strip_prefix("http://"))
        .unwrap_or(&domain);
    let site = site.strip_prefix("www.").unwrap_or(site);
    let site = site.split('/').next().unwrap_or_default().trim();
    if !site.is_empty() {
        return format!("d:{site}");
    }
    let name = fold(name);
    let name = LEGAL.replace_all(&name, "");
    let letters = name.chars().filter(char::is_ascii_alphanumeric);
    format!("n:{}", letters.collect::<String>())
}

/// The keys of the companies that are already accounts.
pub struct Known(Vec<[String; 2]>);

impl Known {
    pub fn new<'a>(accounts: impl Iterator<Item = &'a Account>) -> Self {
        let keys = |it: &Account| [company_key(&it.name, &it.domain), company_key(&it.name, "")];
        Self(accounts.map(keys).collect())
    }

    pub fn has(&self, company: &str, domain: &str) -> bool {
        let keys = [company_key(company, domain), company_key(company, "")];
        let same = |known: &[String; 2]| known.iter().any(|key| keys.contains(key));
        self.0.iter().any(same)
    }
}

// --- Tables ------------------------------------------------------------------------------

/// A table as a .csv that Excel reads with its accents. No cell can start a formula.
pub fn csv(header: &[&str], rows: impl IntoIterator<Item = Vec<String>>) -> String {
    let cell = |text: &str| {
        let safe = match text.starts_with(['=', '+', '-', '@']) {
            true => format!("'{text}"),
            false => text.to_owned(),
        };
        match safe.contains(['"', ',', '\n']) {
            true => format!("\"{}\"", safe.replace('"', "\"\"")),
            false => safe,
        }
    };
    let mut lines = vec![
        header
            .iter()
            .map(|it| cell(it))
            .collect::<Vec<_>>()
            .join(","),
    ];
    for row in rows {
        lines.push(row.iter().map(|it| cell(it)).collect::<Vec<_>>().join(","));
    }
    format!("\u{feff}{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_as_the_web_writes_it() {
        for (amount, currency, written) in [
            (0., "USD", "$0"),
            (999., "USD", "$999"),
            (1000., "USD", "$1.000"),
            (1_234_567., "USD", "$1.234.567"),
            (-84_000., "USD", "$-84.000"),
            (1234.5, "USD", "$1.234,50"),
            (10., "EUR", "EUR\u{a0}10"),
            (-5., "EUR", "EUR-5"),
            (10., "U1D", "U1D 10.00"),
        ] {
            assert_eq!(money(amount, currency), written);
        }
        assert_eq!(number("12,5"), 12.5);
        assert_eq!(number("inf"), 0.);
        assert_eq!(number("hola"), 0.);
        assert_eq!(cents(-0.001).to_string(), "0");
    }

    #[test]
    fn a_moment_goes_and_comes_back() {
        let at = 1_795_186_800_123;
        assert_eq!(iso_moment(at), "2026-11-20T15:00:00.123Z");
        assert_eq!(moment("2026-11-20T15:00:00.123Z"), Some(at));
        assert_eq!(moment("2026-11-20T10:00:00.123-05:00"), Some(at));
        assert_eq!(moment("2026-11-20"), moment("2026-11-20T00:00Z"));
        assert_eq!(utc_day(at), "2026-11-20");
        for text in [
            "",
            "mañana a las 10",
            "2026-13-01",
            "2026-11-20 15",
            "2026-11-20T9Z",
        ] {
            assert_eq!(moment(text), None, "{text}");
        }
        assert_eq!(day_of("2026-09-05"), "5 sept 2026");
        assert_eq!(day_of(""), "—");
        let date = dates::parse("2026-11-20").unwrap();
        let time = Time::from_hms(9, 5, 0).unwrap();
        assert_eq!(day_and_time(date, time), "vie, 20 nov, 09:05");
    }

    #[test]
    fn a_letter_is_written_in_an_address() {
        let address = mailto("¿Qué tal?", "Hola & adiós\n");
        assert_eq!(
            address,
            "mailto:?subject=%C2%BFQu%C3%A9%20tal%3F&body=Hola%20%26%20adi%C3%B3s%0A"
        );
    }

    #[test]
    fn a_company_is_the_same_by_its_site_or_its_name() {
        let account = Account {
            name: "Farmacias Andina S.A.".into(),
            domain: "https://www.andina.test/".into(),
            ..Account::default()
        };
        let known = Known::new([&account].into_iter());
        assert!(known.has("FARMACIAS ANDINA", ""));
        assert!(known.has("Otra", "andina.test"));
        assert!(!known.has("Farmacias del Sur", ""));
        assert_eq!(company_key("Grupo Éxito Cía. Ltda.", ""), "n:exito");
    }

    #[test]
    fn a_table_cant_start_a_formula() {
        let rows = [vec!["=1+1".to_owned(), "x, \"y\"".to_owned()]];
        let table = csv(&["a", "b"], rows);
        assert_eq!(table, "\u{feff}a,b\n'=1+1,\"x, \"\"y\"\"\"");
    }
}
