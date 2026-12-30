//! How AI News writes its dates, its numbers and its texts.

use std::ops::Range;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::Citation;
use crate::apps::insights::{day_label, spanish};
use crate::dates;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// How long an analysis usually takes.
const EXPECTED_MS: f64 = 90_000.;
/// A post's text longer than this is cut.
const CAPTION: usize = 220;

/// The start of a text, `units` long at most as JavaScript counts, which is how the server does.
pub(super) fn cut(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &text[..at];
        }
    }
    text
}

// --- Dates -------------------------------------------------------------------------------

/// `2026-10-28T11:48:00.000Z` as a moment. `None`: it isn't one.
pub fn moment_of(text: &str) -> Option<i64> {
    let (date, rest) = text.split_once('T')?;
    let (clock, zone) = rest.split_at(rest.find(['Z', '+', '-'])?);
    let mut parts = clock.split(':');
    let mut two = || parts.next()?.parse::<u8>().ok();
    let (hour, minute) = (two()?, two()?);
    let seconds: f64 = parts.next().unwrap_or("0").parse().ok()?;
    let at = dates::parse(date)?.with_hms(hour, minute, 0).ok()?;
    let ahead = match zone {
        "Z" => 0,
        _ => {
            let (hours, minutes) = zone[1..].split_once(':')?;
            let ahead = hours.parse::<i64>().ok()? * HOUR + minutes.parse::<i64>().ok()? * MINUTE;
            if zone.starts_with('-') { -ahead } else { ahead }
        }
    };
    Some(at.assume_utc().unix_timestamp() * 1000 + (seconds * 1000.) as i64 - ahead)
}

/// "Mié 28 oct 2026": the day of the analysis or, without one, today in the company.
pub fn date_label(day: Option<&str>, now: i64) -> String {
    let date = match day {
        None => dates::company_date(now),
        Some(day) => match dates::parse(day) {
            Some(date) => date,
            None => return day.to_owned(),
        },
    };
    let names = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];
    let weekday = names[usize::from(date.weekday().number_days_from_monday())];
    format!("{weekday} {} {}", day_label(date), date.year())
}

/// "28 nov 2026"
pub fn post_date(published_at: &str) -> String {
    moment_of(published_at).map_or_else(String::new, |at| {
        let date = dates::company_date(at);
        format!("{} {}", day_label(date), date.year())
    })
}

/// "hace un momento", "hace 12 min", "hace 3 h", "hace 2 d" and then "20 oct".
pub fn time_ago(published: Option<&str>, now: i64) -> Option<String> {
    let at = moment_of(published?)?;
    // The clock of whoever published it may be ahead.
    let ago = (now - at).max(0);
    Some(match ago {
        ..MINUTE => "hace un momento".into(),
        MINUTE..HOUR => format!("hace {} min", ago / MINUTE),
        HOUR..DAY => format!("hace {} h", ago / HOUR),
        _ if ago < 7 * DAY => format!("hace {} d", ago / DAY),
        _ => day_label(dates::company_date(at)),
    })
}

/// "Mon, Oct 26, 2026, 9:05 AM", on the company's clocks.
pub fn full_date(published: &str) -> Option<String> {
    let at = dates::company(moment_of(published)?);
    let weekday: String = at.weekday().to_string().chars().take(3).collect();
    let (month, clock) = (dates::short_month(at.month()), dates::clock(at.time()));
    Some(format!(
        "{weekday}, {month} {}, {}, {clock}",
        at.day(),
        at.year()
    ))
}

// --- Numbers -----------------------------------------------------------------------------

/// "950", "12,3 mil", "4,9 M"
pub fn compact(number: u64) -> String {
    let (unit, name) = match number {
        ..1_000 => return number.to_string(),
        1_000..1_000_000 => (1e3, "mil"),
        _ => (1e6, "M"),
    };
    let tenths = (number as f64 / unit * 10.).round() / 10.;
    format!("{} {name}", spanish(tenths))
}

/// "4:14"
pub fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// "1,5×"
pub fn rate_label(rate: f64) -> String {
    format!("{}×", spanish(rate))
}

/// How far along an analysis looks after this long, from 2 to 95: only its arrival ends it.
/// Fast at first and slower near what it usually takes, so that a slow one never looks stuck.
pub fn progress(elapsed_ms: i64) -> f64 {
    let part = 1. - (-1.8 * elapsed_ms as f64 / EXPECTED_MS).exp();
    (95. * part).clamp(2., 95.)
}

/// What it is probably doing then.
pub fn step(progress: f64) -> &'static str {
    match () {
        () if progress < 30. => "Leyendo las historias de hoy en cada medio…",
        () if progress < 60. => "Comparando las historias y buscando las tendencias…",
        () if progress < 85. => "Escribiendo el análisis con IA…",
        () => "Casi listo: revisando el análisis…",
    }
}

// --- Texts -------------------------------------------------------------------------------

/// A signed address without its signature: the same file is the same track.
pub fn track_of(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

/// What is read of a long text until all of it is asked for. `None`: it isn't long.
pub fn short_caption(caption: &str) -> Option<String> {
    let start = cut(caption, CAPTION);
    (start.len() < caption.len()).then(|| format!("{}…", start.trim_end()))
}

/// A trend's text without its marks, and where each `**key phrase**` is in it. One that isn't
/// closed stays as it was written.
pub fn highlight(text: &str) -> (String, Vec<Range<usize>>) {
    let (mut plain, mut marked) = (String::with_capacity(text.len()), Vec::new());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("**") {
        plain.push_str(before);
        match after.split_once("**") {
            Some((key, end)) if !key.is_empty() && !key.contains('*') => {
                let from = plain.len();
                plain.push_str(key);
                marked.push(from..plain.len());
                rest = end;
            }
            _ => {
                plain.push_str("**");
                rest = after;
            }
        }
    }
    plain.push_str(rest);
    (plain, marked)
}

static CITED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d{1,3})\]").expect("a fixed pattern"));

/// An answer's Markdown with each story it cites, `[3]`, as a link to it. A number that isn't
/// one of `sources` stays as it was written.
pub fn with_links(text: &str, sources: &[Citation]) -> String {
    let linked = CITED.replace_all(text, |found: &Captures| {
        let source = sources.iter().find(|it| it.n.to_string() == found[1]);
        match source.filter(|it| it.link.starts_with("https://")) {
            None => found[0].to_owned(),
            Some(source) => format!("[\\[{}\\]](<{}>)", source.n, escaped(&source.link)),
        }
    });
    linked.into_owned()
}

/// So that nothing in an address closes the link early.
fn escaped(link: &str) -> String {
    link.chars()
        .fold(String::with_capacity(link.len()), |mut out, c| {
            match c {
                '<' => out.push_str("%3C"),
                '>' => out.push_str("%3E"),
                '\\' => out.push_str("%5C"),
                c if c.is_whitespace() => out.push_str("%20"),
                c => out.push(c),
            }
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_spanish_and_in_the_company() {
        let at = |text: &str| moment_of(text).unwrap();
        assert_eq!(at("1970-01-02T00:00:01.500Z"), DAY + 1_500);
        assert_eq!(at("2026-10-28T07:00:00-05:00"), at("2026-10-28T12:00:00Z"));
        for odd in ["", "2026-10-28", "2026-10-28T12:00:00", "2026-13-01T00:00Z"] {
            assert_eq!(moment_of(odd), None, "{odd}");
        }
        assert_eq!(date_label(Some("2026-10-28"), 0), "Mié 28 oct 2026");
        // 01:00 in UTC is still the day before there.
        let early = at("2026-10-28T01:00:00Z");
        assert_eq!(date_label(None, early), "Mar 27 oct 2026");
        assert_eq!(post_date("2026-11-28T10:00:00.000Z"), "28 nov 2026");
        assert_eq!(
            full_date("2026-10-26T14:05:00Z").as_deref(),
            Some("Mon, Oct 26, 2026, 9:05 AM")
        );

        let now = at("2026-10-28T12:00:00Z");
        for (published, says) in [
            ("2026-10-28T11:59:30Z", "hace un momento"),
            ("2026-10-28T13:00:00Z", "hace un momento"),
            ("2026-10-28T11:48:00Z", "hace 12 min"),
            ("2026-10-28T10:00:00Z", "hace 2 h"),
            ("2026-10-26T12:00:00Z", "hace 2 d"),
            ("2026-10-01T12:00:00Z", "1 oct"),
        ] {
            assert_eq!(time_ago(Some(published), now).as_deref(), Some(says));
        }
        assert_eq!(time_ago(None, now), None);
    }

    #[test]
    fn numbers_as_they_are_read() {
        for (number, says) in [
            (950, "950"),
            (1_000, "1 mil"),
            (12_345, "12,3 mil"),
            (4_900_000, "4,9 M"),
        ] {
            assert_eq!(compact(number), says);
        }
        assert_eq!((clock(254.), clock(5.9)), ("4:14".into(), "0:05".into()));
        assert_eq!(
            (rate_label(1.), rate_label(1.25)),
            ("1×".into(), "1,25×".into())
        );
        assert_eq!(track_of("https://b/a.mp3?X-Amz=1"), "https://b/a.mp3");
    }

    #[test]
    fn the_bar_never_ends_by_itself() {
        assert_eq!(progress(0), 2.);
        assert!(progress(45_000) > 50.);
        assert!(progress(90_000) > progress(45_000) && progress(90_000) < 95.);
        assert!(progress(900_000) <= 95.);
        assert!(step(progress(0)).starts_with("Leyendo"));
        assert!(step(progress(900_000)).starts_with("Casi listo"));
    }

    #[test]
    fn key_phrases_are_marked_and_the_rest_is_text() {
        let (plain, marked) = highlight("Es por la **eficiencia** y los **modelos pequeños**.");
        assert_eq!(plain, "Es por la eficiencia y los modelos pequeños.");
        let marked: Vec<&str> = marked.into_iter().map(|at| &plain[at]).collect();
        assert_eq!(marked, ["eficiencia", "modelos pequeños"]);
        for whole in ["<b>x</b> **y", "", "2 * 3 **** 4"] {
            assert_eq!(highlight(whole), (whole.into(), Vec::new()));
        }
    }

    #[test]
    fn a_long_caption_is_cut_and_a_short_one_isnt() {
        // Cut in the space between two words, which goes too.
        let short = short_caption(&"uno ".repeat(60)).unwrap();
        assert!(short.ends_with("uno uno…"), "{short}");
        assert_eq!(short.chars().count(), CAPTION);
        assert_eq!(short_caption("Corta 🎉"), None);
        assert_eq!(cut("🎉🎉", 3), "🎉");
    }

    #[test]
    fn a_cited_story_is_a_link_and_other_numbers_arent() {
        let source = |n, link: &str| Citation {
            n,
            link: link.into(),
            ..Citation::default()
        };
        let sources = [
            source(2, "https://infoq.com/a?x=1&y=<2>"),
            source(3, "javascript:alert(1)"),
        ];
        assert_eq!(
            with_links("Agotada [2], [3] y [7].", &sources),
            r"Agotada [\[2\]](<https://infoq.com/a?x=1&y=%3C2%3E>), [3] y [7]."
        );
    }
}
