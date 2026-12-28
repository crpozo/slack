//! Platform Insights: how the team uses the app, in numbers, and what the AI would improve
//! (packages/shared/src/platformInsights.ts). Only for its owners, who the server knows.

use std::collections::HashMap;

use reqwest::Method;
use serde::Deserialize;
use time::{Date, Month};

use crate::api::{Api, ApiError};
use crate::dates;
use crate::model::readable;

/// The page gives up waiting for a report after this long.
pub const WAIT_MS: i64 = 3 * 60_000;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Insights {
    pub report: Option<Report>,
    /// Another one is being written since then.
    pub generating_since: Option<i64>,
    /// The last attempt failed.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub generated_at: i64,
    pub metrics: Metrics,
    /// Absent if the AI couldn't write it: the numbers are still there.
    pub analysis: Option<Analysis>,
    pub analysis_error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Metrics {
    /// `YYYY-MM-DD`, the first day and the last.
    pub from: String,
    pub to: String,
    pub people: People,
    pub messages: Messages,
    pub channels: Channels,
    pub tasks: Tasks,
    pub calls: Calls,
    pub time: Hours,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct People {
    pub total: i64,
    pub active: i64,
    pub guests: i64,
    #[serde(deserialize_with = "readable")]
    pub list: Vec<PersonUse>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersonUse {
    pub name: String,
    pub role: String,
    pub messages: i64,
    pub active_days: i64,
    pub open_tasks: i64,
    pub tasks_done: i64,
    pub hours_logged: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Messages {
    pub total: i64,
    /// In the thirty days before these.
    pub previous: i64,
    pub in_direct_messages: i64,
    #[serde(deserialize_with = "readable")]
    pub per_day: Vec<DayCount>,
    pub per_hour: Vec<i64>,
    /// From Monday.
    pub per_weekday: Vec<i64>,
    pub outside_hours: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DayCount {
    pub date: String,
    pub count: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Channels {
    pub total: i64,
    pub active: i64,
    #[serde(deserialize_with = "readable")]
    pub list: Vec<ChannelUse>,
    /// Without a message in the period.
    pub quiet: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelUse {
    pub name: String,
    pub messages: i64,
    pub people: i64,
    pub last_message: Option<String>,
    pub has_externals: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tasks {
    pub boards: i64,
    pub open: i64,
    pub by_status: HashMap<String, i64>,
    pub created: i64,
    pub done: i64,
    pub unassigned: i64,
    pub stale: i64,
    pub median_days_to_done: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Calls {
    pub with_notes: i64,
    pub minutes: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hours {
    pub hours: f64,
    pub cost: Option<f64>,
    #[serde(deserialize_with = "readable")]
    pub by_channel: Vec<ChannelHours>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelHours {
    pub name: String,
    pub hours: f64,
    pub cost: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Analysis {
    pub summary: String,
    pub wins: Vec<String>,
    pub risks: Vec<String>,
    #[serde(deserialize_with = "readable")]
    pub recommendations: Vec<Recommendation>,
    pub questions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Recommendation {
    pub title: String,
    pub why: String,
    pub how: String,
    /// `alto`, `medio` or `bajo`.
    pub impact: String,
}

impl Api {
    /// Whether this person is one of its owners: only then is it listed among the apps.
    pub async fn insights_access(&self) -> Result<bool, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            allowed: bool,
        }
        let path = ["platform-insights", "access"];
        let answer: Answer = self.call(Method::GET, &path, &[], None).await?;
        Ok(answer.allowed)
    }

    pub async fn insights(&self) -> Result<Insights, ApiError> {
        self.call(Method::GET, &["platform-insights"], &[], None)
            .await
    }

    /// Asks for a new report. It takes about a minute: [`Self::insights`] says when it is.
    pub async fn write_insights(&self) -> Result<(), ApiError> {
        self.tell(Method::POST, &["platform-insights"], None).await
    }
}

impl Messages {
    /// `+20% vs. 30 días antes`
    pub fn change(&self) -> String {
        if self.previous <= 0 {
            return "sin periodo anterior".into();
        }
        let part = (self.total - self.previous) as f64 / self.previous as f64;
        // As JavaScript rounds: a half goes up, also below zero.
        let percent = (part * 100. + 0.5).floor() as i64;
        format!("{percent:+}% vs. 30 días antes")
    }
}

/// `2026-11-13` → `13 nov`
pub fn short_date(date: &str) -> String {
    dates::parse(date).map_or_else(|| date.to_owned(), day_label)
}

/// `13 nov`
pub fn day_label(date: Date) -> String {
    let month = match date.month() {
        Month::January => "ene",
        Month::February => "feb",
        Month::March => "mar",
        Month::April => "abr",
        Month::May => "may",
        Month::June => "jun",
        Month::July => "jul",
        Month::August => "ago",
        Month::September => "sept",
        Month::October => "oct",
        Month::November => "nov",
        Month::December => "dic",
    };
    format!("{} {month}", date.day())
}

/// Without decimals if it has none: `10`, `2.5`.
pub fn plain(number: f64) -> String {
    // `f64` is already written that way, but for the sign of zero.
    format!("{}", number + 0.)
}

/// As money is written in Spanish: `200`, `1234,5`, `12.345`.
pub fn spanish(number: f64) -> String {
    let rounded = format!("{:.3}", number.abs());
    let (whole, rest) = rounded.split_once('.').unwrap_or((rounded.as_str(), ""));
    let mut text = String::new();
    // Four digits go together.
    let grouped = whole.len() > 4;
    for (ix, digit) in whole.chars().enumerate() {
        if grouped && ix > 0 && (whole.len() - ix) % 3 == 0 {
            text.push('.');
        }
        text.push(digit);
    }
    let rest = rest.trim_end_matches('0');
    if !rest.is_empty() {
        text.push(',');
        text.push_str(rest);
    }
    match number < 0. {
        true => format!("-{text}"),
        false => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_report_is_read_even_with_something_missing() {
        let answer: Insights = serde_json::from_value(json!({ "report": {
            "generatedAt": 5,
            "metrics": {
                "from": "2026-10-15", "to": "2026-11-13", "days": 30,
                "people": { "total": 3, "active": 2, "guests": 1,
                    "list": [{ "name": "Ana", "hoursLogged": 1.5, "lastActive": null }, 7] },
                "messages": { "total": 60, "previous": 50, "perHour": [0, 3] },
                "tasks": { "byStatus": { "TODO": 3 }, "medianDaysToDone": null },
                "time": { "hours": 10, "cost": 200, "byChannel": [] },
            },
            "analysisError": "No se pudo.",
        } }))
        .unwrap();
        let report = answer.report.unwrap();
        assert_eq!(report.metrics.people.list.len(), 1);
        assert_eq!(report.metrics.people.list[0].hours_logged, 1.5);
        assert_eq!(report.metrics.messages.change(), "+20% vs. 30 días antes");
        assert_eq!(report.metrics.tasks.by_status["TODO"], 3);
        assert!(report.analysis.is_none());
        assert_eq!(answer.generating_since, None);
        // Nobody has asked for one yet.
        let none: Insights = serde_json::from_value(json!({ "report": null })).unwrap();
        assert!(none.report.is_none());
    }

    #[test]
    fn numbers_and_dates_in_spanish() {
        assert_eq!(short_date("2026-11-03"), "3 nov");
        assert_eq!(short_date("ayer"), "ayer");
        assert_eq!((plain(10.), plain(2.5)), ("10".into(), "2.5".into()));
        for (number, text) in [
            (0., "0"),
            (200., "200"),
            (1234.5, "1234,5"),
            (12_345., "12.345"),
            (1_234_567.891, "1.234.567,891"),
            (-12_345.25, "-12.345,25"),
        ] {
            assert_eq!(spanish(number), text);
        }
        let messages = |total, previous| Messages {
            total,
            previous,
            ..Messages::default()
        };
        assert_eq!(messages(40, 50).change(), "-20% vs. 30 días antes");
        assert_eq!(messages(50, 50).change(), "+0% vs. 30 días antes");
        assert_eq!(messages(5, 0).change(), "sin periodo anterior");
    }
}
