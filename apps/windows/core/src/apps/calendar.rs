//! The company's calendar: meetings, vacations with the days each person has left, and
//! holidays. The shapes and rules of packages/shared/src/calendar.ts.
//!
//! What lasts whole days is dates of the company, the same on any computer; what has an hour
//! is a moment, and is read on the clock of whoever looks.

mod book;
mod holidays;
mod layout;

use std::collections::HashSet;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use time::Date;

use super::recurrence::{self, Rule};
use crate::api::{Api, ApiError};
use crate::dates::{add_days, company_date, day_of_week, days_between, iso, midnight};
use crate::model::{Message, readable};

pub use book::{Book, Heard, quarters};
pub use holidays::Whose;
pub use layout::{Bar, Place, columns, lanes};

/// The days of vacation of a year, by law.
pub const DAYS_PER_YEAR: i64 = 15;
pub const MAX_ALLOWANCE: i64 = 60;
/// The longest of any of them.
pub const MAX_EVENT_DAYS: i64 = 31;
pub const MAX_TITLE: usize = 120;
pub const MAX_DESCRIPTION: usize = 2000;
pub const MAX_PARTICIPANTS: usize = 50;
pub const MAX_NOTE: usize = 500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Meeting,
    Vacation,
    Holiday,
}

impl Kind {
    /// Holidays go first in a day, then who is away, then the meetings.
    pub fn rank(self) -> u8 {
        match self {
            Self::Holiday => 0,
            Self::Vacation => 1,
            Self::Meeting => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Approved,
    Rejected,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending approval",
            Self::Approved => "Approved",
            Self::Rejected => "Rejected",
        }
    }
}

/// One of the calendar. A series is one, and each of its meetings a copy with its date.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub event_id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub all_day: bool,
    pub start_at: i64,
    /// Not included.
    pub end_at: i64,
    /// Of what lasts whole days, the first and the last.
    #[serde(default, with = "recurrence::day")]
    pub start_date: Option<Date>,
    #[serde(default, with = "recurrence::day")]
    pub end_date: Option<Date>,
    /// Who meets, the organizer too; of a vacation, only whose it is.
    #[serde(default)]
    pub participants: Vec<String>,
    #[serde(default)]
    pub created_by: String,

    /// Of a meeting: where its card was posted.
    #[serde(default)]
    pub channel_id: Option<String>,
    /// It repeats: its own dates are the first meeting's.
    #[serde(default)]
    pub recurrence: Option<Rule>,
    /// The dates of the series that were cancelled.
    #[serde(default, deserialize_with = "recurrence::day::list")]
    pub exceptions: Vec<Date>,
    /// This is the meeting of the series on that date.
    #[serde(skip)]
    pub occurrence: Option<Date>,

    /// Of a vacation, what follows.
    #[serde(default)]
    pub status: Option<Status>,
    /// Working days it takes.
    #[serde(default)]
    pub days: i64,
    #[serde(default)]
    pub note: String,
    /// `direct`: it was agreed outside the app, and nobody had to approve it.
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub decision_note: Option<String>,
}

/// From the first moment of a day to the last one of another.
pub fn span(first: Date, last: Date) -> (i64, i64) {
    (midnight(first), midnight(add_days(last, 1)))
}

impl Event {
    /// In the company.
    pub fn first_day(&self) -> Date {
        self.start_date
            .unwrap_or_else(|| company_date(self.start_at))
    }

    pub fn last_day(&self) -> Date {
        let ends = || company_date(self.start_at.max(self.end_at - 1));
        self.end_date.or(self.start_date).unwrap_or_else(ends)
    }

    /// Whose vacation it is.
    pub fn owner(&self) -> &str {
        self.participants.first().unwrap_or(&self.created_by)
    }

    pub fn is_direct(&self) -> bool {
        self.origin.as_deref() == Some("direct")
    }

    pub fn is_pending(&self) -> bool {
        self.status == Some(Status::Pending)
    }

    /// Holidays and approved vacations are everyone's; the rest of the vacations, their
    /// owner's and the admins'; a meeting, of who is in it.
    pub fn is_seen_by(&self, user_id: &str, admin: bool) -> bool {
        let inside = || self.participants.iter().any(|id| id == user_id);
        match self.kind {
            Kind::Holiday => true,
            Kind::Vacation => self.status == Some(Status::Approved) || admin || inside(),
            Kind::Meeting => inside(),
        }
    }

    /// Different for each meeting of a series: `ev_1@2026-12-28`.
    pub fn key(&self) -> String {
        match self.occurrence {
            Some(date) => format!("{}@{}", self.event_id, iso(date)),
            None => self.event_id.clone(),
        }
    }

    /// What it is called where it is drawn; `owner`: the name of whose it is.
    pub fn label(&self, owner: &str) -> String {
        match self.kind {
            Kind::Meeting if self.recurrence.is_some() => format!("↻ {}", self.title),
            Kind::Vacation if self.is_pending() => format!("{owner} · Vacation (pending)"),
            Kind::Vacation => format!("{owner} · Vacation"),
            _ => self.title.clone(),
        }
    }

    /// The meeting of this series on one of its dates, at the same hour and as long. (The
    /// company doesn't change its clocks.)
    pub fn at(&self, date: Date) -> Self {
        let mut it = self.clone();
        it.occurrence = Some(date);
        if let (true, Some(start), Some(end)) = (self.all_day, self.start_date, self.end_date) {
            let last = add_days(date, days_between(start, end));
            it.start_date = Some(date);
            it.end_date = Some(last);
            (it.start_at, it.end_at) = span(date, last);
            return it;
        }
        it.start_at = midnight(date) + self.start_at - midnight(self.first_day());
        it.end_at = it.start_at + self.end_at - self.start_at;
        it
    }

    /// What there is of it between two dates, both included: itself, or the meetings of a
    /// series.
    pub fn within(&self, from: Date, to: Date) -> Vec<Self> {
        let (start, end) = span(from, to);
        let inside = |it: &Self| it.end_at > start && it.start_at < end;
        let Some(rule) = &self.recurrence else {
            let inside = self.last_day() >= from && self.first_day() <= to;
            return inside.then(|| self.clone()).into_iter().collect();
        };
        // One may go on past midnight.
        let from = add_days(from, -1);
        let dates = recurrence::dates(self.first_day(), rule, from, to, &self.exceptions);
        let meetings = dates.into_iter().map(|date| self.at(date));
        meetings.filter(inside).collect()
    }

    /// The meeting that is on, or the next one; `None` once they are over.
    pub fn upcoming(&self, now: i64) -> Option<Self> {
        let Some(rule) = &self.recurrence else {
            return (self.end_at > now).then(|| self.clone());
        };
        let mut from = add_days(company_date(now), -1);
        for _ in 0..4 {
            let date = recurrence::next(self.first_day(), rule, from, &self.exceptions)?;
            let meeting = self.at(date);
            if meeting.end_at > now {
                return Some(meeting);
            }
            from = add_days(date, 1);
        }
        None
    }
}

// --- The days of vacation ----------------------------------------------------------------

/// Someone's days of a year.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Balance {
    pub user_id: String,
    pub year: String,
    pub allowance: i64,
    /// Approved.
    #[serde(default)]
    pub used: i64,
    /// Asked for, and kept meanwhile.
    #[serde(default)]
    pub pending: i64,
}

impl Balance {
    /// Of who hasn't asked for any.
    pub fn first(user_id: &str, year: i32) -> Self {
        Self {
            user_id: user_id.to_owned(),
            year: year.to_string(),
            allowance: DAYS_PER_YEAR,
            used: 0,
            pending: 0,
        }
    }

    pub fn left(&self) -> i64 {
        (self.allowance - self.used - self.pending).max(0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Balances {
    pub mine: Balance,
    /// Everyone's, for an admin.
    #[serde(default, deserialize_with = "readable")]
    pub balances: Vec<Balance>,
}

/// The holidays between two dates: Ecuador's, and the ones written down (`own`: their first
/// and last days). Nobody spends vacation on them.
pub fn days_off(own: &[(Date, Date)], from: Date, to: Date) -> HashSet<Date> {
    let known = holidays::between(from, to).into_iter();
    let known = known.filter(|holiday| holiday.whose == Whose::Ecuador);
    let mut days: HashSet<Date> = known.map(|holiday| holiday.date).collect();
    for (first, last) in own {
        days.extend(each_day((*first).max(from), (*last).min(to)));
    }
    days
}

/// Every day from one to another, both included.
pub fn each_day(from: Date, to: Date) -> impl Iterator<Item = Date> {
    (0..=days_between(from, to)).map(move |n| add_days(from, n))
}

/// How many days a vacation takes: from Monday to Friday, without the holidays.
pub fn working_days(from: Date, to: Date, own_holidays: &[(Date, Date)]) -> i64 {
    let off = days_off(own_holidays, from, to);
    let works = |day: &Date| !matches!(day_of_week(*day), 0 | 6) && !off.contains(day);
    each_day(from, to).filter(works).count() as i64
}

// --- What is written ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Whole days, the last one included.
    Days(Date, Date),
    /// From a moment to another.
    Hours(i64, i64),
}

/// What a form holds, to be sent.
#[derive(Clone, Debug, PartialEq)]
pub enum Draft {
    Meeting {
        title: String,
        description: String,
        when: When,
        /// `None`: those of the conversation it is made from.
        participants: Option<Vec<String>>,
        rule: Option<Rule>,
        /// Where its card goes.
        channel_id: Option<String>,
        /// Sent again, the same one is answered and not a second one.
        client_id: Option<String>,
    },
    Vacation {
        from: Date,
        to: Date,
        note: String,
        direct: bool,
    },
    Holiday {
        title: String,
        description: String,
        from: Date,
        to: Date,
    },
}

/// For [`Draft::Meeting`].
pub fn new_client_id() -> String {
    ulid::Ulid::new().to_string()
}

impl Draft {
    fn body(&self) -> Value {
        match self {
            Self::Meeting {
                title,
                description,
                when,
                participants,
                rule,
                channel_id,
                client_id,
            } => {
                let mut body = json!({
                    "type": "meeting", "title": title, "description": description,
                });
                match *when {
                    When::Days(from, to) => {
                        body["allDay"] = true.into();
                        body["startDate"] = iso(from).into();
                        body["endDate"] = iso(to).into();
                    }
                    When::Hours(start, end) => {
                        body["allDay"] = false.into();
                        body["startAt"] = start.into();
                        body["endAt"] = end.into();
                    }
                }
                if let Some(participants) = participants {
                    body["participants"] = json!(participants);
                }
                if let Some(rule) = rule {
                    body["recurrence"] = json!(rule);
                }
                if let Some(channel_id) = channel_id {
                    body["channelId"] = json!(channel_id);
                }
                if let Some(client_id) = client_id {
                    body["clientId"] = json!(client_id);
                }
                body
            }
            Self::Vacation {
                from,
                to,
                note,
                direct,
            } => {
                let mut body = json!({
                    "type": "vacation", "startDate": iso(*from), "endDate": iso(*to),
                    "note": note,
                });
                if *direct {
                    body["direct"] = true.into();
                }
                body
            }
            Self::Holiday {
                title,
                description,
                from,
                to,
            } => json!({
                "type": "holiday", "title": title, "description": description,
                "startDate": iso(*from), "endDate": iso(*to),
            }),
        }
    }

    /// The same, for one that exists. `repeated`: it was a series; without a rule now, only
    /// its first meeting stays.
    fn change(&self, repeated: bool) -> Value {
        let mut body = self.body();
        if let Some(fields) = body.as_object_mut() {
            // Its card stays where it was posted.
            for field in ["type", "channelId", "clientId"] {
                fields.remove(field);
            }
            if repeated && !fields.contains_key("recurrence") {
                fields.insert("recurrence".into(), Value::Null);
            }
        }
        body
    }
}

/// What the server answers to something new.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Created {
    pub event: Event,
    /// After a vacation: the days that are left.
    #[serde(default)]
    pub balance: Option<Balance>,
    /// Its card, if it was posted in a conversation.
    #[serde(default)]
    pub message: Option<Message>,
}

#[derive(Deserialize)]
struct One {
    event: Event,
}

impl Api {
    /// What there is between two dates, both included, at most a hundred days.
    pub async fn calendar_events(&self, from: Date, to: Date) -> Result<Vec<Event>, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(deserialize_with = "readable")]
            events: Vec<Event>,
        }
        let (from, to) = (iso(from), iso(to));
        let query = [("from", from.as_str()), ("to", to.as_str())];
        let path = ["calendar", "events"];
        let answer: Answer = self.call(Method::GET, &path, &query, None).await?;
        Ok(answer.events)
    }

    pub async fn calendar_create(&self, draft: &Draft) -> Result<Created, ApiError> {
        let path = ["calendar", "events"];
        self.call(Method::POST, &path, &[], Some(draft.body()))
            .await
    }

    /// A meeting or a holiday. `repeated`: it was a series.
    pub async fn calendar_update(
        &self,
        event_id: &str,
        draft: &Draft,
        repeated: bool,
    ) -> Result<Event, ApiError> {
        let path = ["calendar", "events", event_id];
        let body = Some(draft.change(repeated));
        let answer: One = self.call(Method::PUT, &path, &[], body).await?;
        Ok(answer.event)
    }

    /// Deletes a meeting or a holiday, or cancels a vacation: its days go back.
    pub async fn calendar_delete(&self, event_id: &str) -> Result<(), ApiError> {
        let path = ["calendar", "events", event_id];
        self.tell(Method::DELETE, &path, None).await
    }

    /// Cancels one meeting of a series; the rest stays.
    pub async fn calendar_cancel_one(&self, event_id: &str, date: Date) -> Result<Event, ApiError> {
        let (path, date) = (["calendar", "events", event_id], iso(date));
        let query = [("occurrence", date.as_str())];
        let answer: One = self.call(Method::DELETE, &path, &query, None).await?;
        Ok(answer.event)
    }

    /// An admin's answer to a request.
    pub async fn vacation_decide(
        &self,
        event_id: &str,
        approve: bool,
        note: &str,
    ) -> Result<Event, ApiError> {
        let path = ["calendar", "vacations", event_id, "status"];
        let status = if approve { "approved" } else { "rejected" };
        let body = Some(json!({ "status": status, "note": note }));
        let answer: One = self.call(Method::PUT, &path, &[], body).await?;
        Ok(answer.event)
    }

    pub async fn vacation_balances(&self, year: i32) -> Result<Balances, ApiError> {
        let (path, year) = (["calendar", "balances"], year.to_string());
        let query = [("year", year.as_str())];
        self.call(Method::GET, &path, &query, None).await
    }

    /// An admin's: how many days someone has in a year.
    pub async fn vacation_allow(
        &self,
        user_id: &str,
        year: i32,
        allowance: i64,
    ) -> Result<Balance, ApiError> {
        #[derive(Deserialize)]
        struct Answer {
            balance: Balance,
        }
        let year = year.to_string();
        let path = ["calendar", "balances", user_id, year.as_str()];
        let body = Some(json!({ "allowance": allowance }));
        let answer: Answer = self.call(Method::PUT, &path, &[], body).await?;
        Ok(answer.balance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::recurrence::Frequency;
    use crate::dates::parse;

    const HOUR: i64 = 3_600_000;

    pub(super) fn day(text: &str) -> Date {
        parse(text).unwrap()
    }

    pub(super) fn meeting(id: &str, people: &[&str]) -> Event {
        Event {
            event_id: id.into(),
            title: "Standup".into(),
            start_at: 1,
            end_at: 2,
            participants: people.iter().map(|id| (*id).to_owned()).collect(),
            created_by: people[0].into(),
            ..Event::default()
        }
    }

    pub(super) fn vacation(id: &str, owner: &str) -> Event {
        let (first, last) = (day("2026-11-02"), day("2026-11-06"));
        let (start_at, end_at) = span(first, last);
        Event {
            event_id: id.into(),
            kind: Kind::Vacation,
            title: "Vacation".into(),
            all_day: true,
            start_at,
            end_at,
            start_date: Some(first),
            end_date: Some(last),
            participants: vec![owner.into()],
            created_by: owner.into(),
            status: Some(Status::Pending),
            days: 3,
            ..Event::default()
        }
    }

    /// From 10:00 to 10:30, every weekday from Monday, October 26.
    fn standup() -> Event {
        let start = midnight(day("2026-10-26")) + 10 * HOUR;
        Event {
            start_at: start,
            end_at: start + HOUR / 2,
            recurrence: Some(Rule {
                freq: Frequency::Weekly,
                interval: 1,
                by_weekday: vec![1, 2, 3, 4, 5],
                ..Rule::default()
            }),
            ..meeting("ev", &["a", "b"])
        }
    }

    #[test]
    fn it_reads_what_the_server_sends() {
        let text = r#"{"eventId":"ev_1","type":"meeting","title":"Standup","description":"",
            "allDay":false,"startAt":10,"endAt":20,"participants":["a","b"],"createdBy":"a",
            "createdAt":1,"updatedAt":1,"recurrence":{"freq":"weekly","interval":1,
            "byWeekday":[1]},"exceptions":["2026-11-02"],"channelId":"ch_1"}"#;
        let event: Event = serde_json::from_str(text).unwrap();
        assert_eq!(event.exceptions, [day("2026-11-02")]);
        assert_eq!(event.label(""), "↻ Standup");
        let text = r#"{"eventId":"ev_2","type":"vacation","title":"Vacation","allDay":true,
            "startAt":10,"endAt":20,"startDate":"2026-11-02","endDate":"2026-11-06",
            "participants":["ana"],"status":"approved","days":3,"note":"","origin":"direct",
            "createdBy":"ana"}"#;
        let event: Event = serde_json::from_str(text).unwrap();
        assert!(event.is_direct() && !event.is_pending());
        assert_eq!(event.last_day(), day("2026-11-06"));
        assert_eq!(event.label("Ana"), "Ana · Vacation");
    }

    #[test]
    fn each_meeting_of_a_series_keeps_its_hour() {
        let week = standup().within(day("2026-10-26"), day("2026-11-01"));
        assert_eq!(week.len(), 5);
        let friday = &week[4];
        assert_eq!(friday.key(), "ev@2026-10-30");
        assert_eq!(friday.start_at, midnight(day("2026-10-30")) + 10 * HOUR);
        assert_eq!(friday.end_at - friday.start_at, HOUR / 2);

        let (first, last) = (day("2026-10-30"), day("2026-10-30"));
        let (start_at, end_at) = span(first, last);
        let whole = Event {
            all_day: true,
            start_date: Some(first),
            end_date: Some(last),
            start_at,
            end_at,
            recurrence: Some(Rule {
                freq: Frequency::Monthly,
                interval: 1,
                ..Rule::default()
            }),
            ..standup()
        };
        let november = whole.within(day("2026-11-01"), day("2026-11-30"));
        assert_eq!(november[0].end_date, Some(day("2026-11-30")));
        assert_eq!(november.len(), 1);
    }

    #[test]
    fn the_one_that_is_on_or_the_next() {
        let on = |event: &Event, date: &str, hours: i64| {
            let now = midnight(day(date)) + hours * HOUR / 4;
            event.upcoming(now).map(|it| it.key())
        };
        let mut series = standup();
        // 10:15, and Friday at 11:00.
        assert_eq!(on(&series, "2026-10-27", 41), Some("ev@2026-10-27".into()));
        assert_eq!(on(&series, "2026-10-30", 44), Some("ev@2026-11-02".into()));
        if let Some(rule) = &mut series.recurrence {
            rule.count = Some(2);
        }
        assert_eq!(on(&series, "2026-10-30", 44), None);
        series.recurrence = None;
        assert_eq!(on(&series, "2026-10-26", 0), Some("ev".into()));
        assert_eq!(on(&series, "2026-10-27", 0), None);
    }

    #[test]
    fn who_sees_what() {
        let mut event = vacation("v", "ana");
        assert!(event.is_seen_by("ana", false) && event.is_seen_by("boss", true));
        assert!(!event.is_seen_by("me", false));
        event.status = Some(Status::Approved);
        assert!(event.is_seen_by("me", false));
        // Not even an admin sees the meetings of others.
        assert!(!meeting("m", &["ana"]).is_seen_by("boss", true));
    }

    #[test]
    fn a_vacation_takes_working_days() {
        let days = |from, to, own: &[(Date, Date)]| working_days(day(from), day(to), own);
        // From Friday to Monday; then a week with two holidays of Ecuador.
        assert_eq!(days("2026-09-18", "2026-09-21", &[]), 2);
        assert_eq!(days("2026-11-02", "2026-11-06", &[]), 3);
        let own = [(day("2026-11-05"), day("2026-11-05"))];
        assert_eq!(days("2026-11-02", "2026-11-06", &own), 2);
        // Thanksgiving is the clients'.
        assert_eq!(days("2026-11-26", "2026-11-26", &[]), 1);
        assert_eq!(days("2026-11-07", "2026-11-08", &[]), 0);
        // Backwards.
        assert_eq!(days("2026-11-06", "2026-11-02", &own), 0);
        let balance = Balance {
            used: 9,
            pending: 8,
            ..Balance::first("me", 2026)
        };
        assert_eq!(balance.left(), 0);
    }

    #[test]
    fn what_is_sent() {
        let meeting = Draft::Meeting {
            title: "Standup".into(),
            description: String::new(),
            when: When::Hours(10, 20),
            participants: Some(vec!["ana".into()]),
            rule: None,
            channel_id: Some("ch_1".into()),
            client_id: None,
        };
        assert_eq!(
            meeting.body(),
            json!({ "type": "meeting", "title": "Standup", "description": "", "allDay": false,
                "startAt": 10, "endAt": 20, "participants": ["ana"], "channelId": "ch_1" })
        );
        assert_eq!(
            meeting.change(true),
            json!({ "title": "Standup", "description": "", "allDay": false, "startAt": 10,
                "endAt": 20, "participants": ["ana"], "recurrence": null })
        );
        assert_eq!(meeting.change(false).get("recurrence"), None);
        let vacation = Draft::Vacation {
            from: day("2026-10-05"),
            to: day("2026-10-08"),
            note: String::new(),
            direct: true,
        };
        assert_eq!(
            vacation.body(),
            json!({ "type": "vacation", "startDate": "2026-10-05", "endDate": "2026-10-08",
                "note": "", "direct": true })
        );
    }
}
