//! What the calendar knows so far: the events of the dates that were looked at, each once
//! however many times it is heard of, and the days of vacation left.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use time::Date;

use super::{Balance, Balances, Event, Kind, Status, days_off, holidays};
use crate::dates::add_days;

/// What an event of the server's changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    pub changed: bool,
    /// The days of vacation left have to be asked for again.
    pub days: bool,
}

#[derive(Debug, Default)]
pub struct Book {
    events: HashMap<String, Event>,
    /// The dates already here, both included.
    loaded: Vec<(Date, Date)>,
    /// Those on their way.
    asked: Vec<(Date, Date)>,
    /// After losing the connection: what was here and nobody has confirmed yet.
    doubtful: HashSet<String>,
    failed: bool,
    /// Of the year on screen.
    pub mine: Option<Balance>,
    /// Everyone's; empty for who isn't an admin.
    pub balances: Vec<Balance>,
}

impl Book {
    /// Whether these dates have to be asked for. If so, [`Self::answered`] goes after it.
    pub fn ask(&mut self, from: Date, to: Date) -> bool {
        let mut known = self.loaded.iter().chain(&self.asked);
        if known.any(|(start, end)| *start <= from && *end >= to) {
            return false;
        }
        self.asked.push((from, to));
        true
    }

    /// `None`: it couldn't be known. They will be asked for again when they are looked at.
    pub fn answered(&mut self, from: Date, to: Date, events: Option<Vec<Event>>) {
        if let Some(at) = self.asked.iter().position(|it| *it == (from, to)) {
            self.asked.remove(at);
        }
        match events {
            Some(events) => {
                self.loaded.push((from, to));
                events.into_iter().for_each(|event| self.put(event));
            }
            None => self.failed = true,
        }
        if self.asked.is_empty() {
            let gone = std::mem::take(&mut self.doubtful);
            if !std::mem::take(&mut self.failed) {
                self.events.retain(|id, _| !gone.contains(id));
            }
        }
    }

    /// Nothing was heard for a while: everything has to be asked for again. Meanwhile it
    /// goes on showing.
    pub fn doubt(&mut self) {
        self.loaded.clear();
        self.doubtful = self.events.keys().cloned().collect();
    }

    pub fn is_loading(&self) -> bool {
        !self.asked.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn get(&self, event_id: &str) -> Option<&Event> {
        self.events.get(event_id)
    }

    /// The event, or the meeting of a series, that an [`Event::key`] names.
    pub fn find(&self, key: &str) -> Option<Event> {
        let (event_id, date) = match key.split_once('@') {
            Some((event_id, date)) => (event_id, crate::dates::parse(date)),
            None => (key, None),
        };
        let event = self.get(event_id)?;
        Some(match date.filter(|_| event.recurrence.is_some()) {
            Some(date) => event.at(date),
            None => event.clone(),
        })
    }

    pub fn put(&mut self, event: Event) {
        self.doubtful.remove(&event.event_id);
        self.events.insert(event.event_id.clone(), event);
    }

    pub fn remove(&mut self, event_id: &str) -> Option<Event> {
        self.events.remove(event_id)
    }

    /// A `calendar.…` event of the server's. `me`, and whether I am an admin.
    pub fn hear(&mut self, kind: &str, push: &Value, me: &str, admin: bool) -> Heard {
        if kind == "calendar.event_deleted" {
            let gone = push["eventId"].as_str().and_then(|id| self.remove(id));
            return Heard {
                changed: gone.is_some(),
                days: gone.is_some_and(|event| event.kind == Kind::Vacation),
            };
        }
        if !matches!(kind, "calendar.event_created" | "calendar.event_updated") {
            return Heard::default();
        }
        let Ok(event) = serde_json::from_value::<Event>(push["event"].clone()) else {
            log::warn!("skipped a malformed event of the calendar");
            return Heard::default();
        };
        if !event.is_seen_by(me, admin) {
            let gone = self.remove(&event.event_id);
            return Heard {
                changed: gone.is_some(),
                days: false,
            };
        }
        let days = event.kind == Kind::Vacation && push["by"].as_str() != Some(me);
        self.put(event);
        Heard {
            changed: true,
            days,
        }
    }

    /// What is drawn between two dates, both included: the meetings of each series, and the
    /// holidays nobody wrote down. Not the requests that were refused.
    pub fn between(&self, from: Date, to: Date) -> Vec<Event> {
        let events = self.events.values();
        let drawn = events.filter(|event| event.status != Some(Status::Rejected));
        let mut all: Vec<Event> = drawn.flat_map(|event| event.within(from, to)).collect();
        let known = holidays::between(from, to);
        all.extend(known.iter().map(holidays::Holiday::event));
        all.sort_by(|a, b| {
            let order = |event: &Event| (event.kind.rank(), event.start_at);
            (order(a), &a.title, &a.event_id).cmp(&(order(b), &b.title, &b.event_id))
        });
        all
    }

    /// The holidays an admin wrote down: their first and last days.
    pub fn holidays(&self) -> Vec<(Date, Date)> {
        let events = self.events.values();
        let holidays = events.filter(|event| event.kind == Kind::Holiday);
        holidays
            .map(|event| (event.first_day(), event.last_day()))
            .collect()
    }

    /// The days nobody works here, weekends apart.
    pub fn days_off(&self, from: Date, to: Date) -> HashSet<Date> {
        days_off(&self.holidays(), from, to)
    }

    /// The vacations that start in a year, the latest first.
    pub fn vacations(&self, year: i32) -> Vec<&Event> {
        let of_year =
            |event: &&Event| event.kind == Kind::Vacation && event.first_day().year() == year;
        let mut found: Vec<&Event> = self.events.values().filter(of_year).collect();
        found.sort_by(|a, b| {
            let order = |event: &Event| event.first_day();
            (order(b), &a.event_id).cmp(&(order(a), &b.event_id))
        });
        found
    }

    pub fn set_balances(&mut self, balances: Balances) {
        self.mine = Some(balances.mine);
        self.balances = balances.balances;
    }

    /// One of them changed.
    pub fn set_balance(&mut self, balance: Balance) {
        let same = |it: &Balance| it.user_id == balance.user_id && it.year == balance.year;
        if self.mine.as_ref().is_some_and(same) {
            self.mine = Some(balance.clone());
        }
        match self.balances.iter().position(same) {
            Some(at) => self.balances[at] = balance,
            // Only an admin has a list.
            None if !self.balances.is_empty() => self.balances.push(balance),
            None => {}
        }
    }
}

/// The four quarters of a year: more dates than these aren't answered at once.
pub fn quarters(year: i32) -> Vec<(Date, Date)> {
    let starts = [1, 4, 7, 10].map(|month| {
        let month = time::Month::try_from(month).ok()?;
        Date::from_calendar_date(year, month, 1).ok()
    });
    let ends = Date::from_calendar_date(year.saturating_add(1), time::Month::January, 1).ok();
    let starts: Vec<Date> = starts.into_iter().chain([ends]).flatten().collect();
    let pairs = starts.windows(2);
    pairs.map(|pair| (pair[0], add_days(pair[1], -1))).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::{day, meeting, vacation};
    use super::*;
    use crate::apps::recurrence::{Frequency, Rule};

    fn balance(user_id: &str, pending: i64) -> Balance {
        Balance {
            pending,
            ..Balance::first(user_id, 2026)
        }
    }

    fn ids(events: &[Event]) -> Vec<String> {
        events.iter().map(Event::key).collect()
    }

    #[test]
    fn dates_are_asked_for_once() {
        let mut book = Book::default();
        let (from, to) = (day("2026-11-01"), day("2026-12-06"));
        assert!(book.ask(from, to));
        // On its way.
        assert!(!book.ask(from, to));
        book.answered(from, to, Some(vec![meeting("m", &["me"])]));
        assert!(!book.ask(day("2026-11-01"), day("2026-11-30")));
        assert!(!book.is_loading());

        assert!(book.ask(day("2027-01-01"), day("2027-01-31")));
        book.answered(day("2027-01-01"), day("2027-01-31"), None);
        assert!(book.ask(day("2027-01-01"), day("2027-01-31")));
    }

    #[test]
    fn what_went_while_nobody_heard_goes_when_all_is_known_again() {
        let mut book = Book::default();
        let (from, to) = (day("2026-11-01"), day("2026-11-30"));
        book.put(meeting("gone", &["me"]));
        book.put(meeting("stays", &["me"]));
        book.doubt();
        assert!(book.ask(from, to));
        // Made meanwhile, and heard of before the answer, which doesn't have it.
        book.put(meeting("new", &["me"]));
        assert!(book.get("gone").is_some());
        book.answered(from, to, Some(vec![meeting("stays", &["me"])]));
        assert!(book.get("gone").is_none());
        assert!(book.get("stays").is_some() && book.get("new").is_some());

        // Not if it couldn't be known.
        book.doubt();
        assert!(book.ask(from, to));
        book.answered(from, to, None);
        assert!(book.get("stays").is_some());
    }

    #[test]
    fn what_is_heard_is_only_what_one_may_see() {
        let mut book = Book::default();
        let created = |event: serde_json::Value| json!({ "event": event, "by": "ana" });
        let made = "calendar.event_created";
        let with_me = json!({ "eventId": "m", "type": "meeting", "title": "Standup",
            "startAt": 1, "endAt": 2, "participants": ["ana", "me"], "createdBy": "ana" });
        let heard = book.hear(made, &created(with_me.clone()), "me", false);
        assert_eq!((heard.changed, heard.days), (true, false));

        // Taken out of it.
        let mut without = with_me;
        without["participants"] = json!(["ana"]);
        book.hear("calendar.event_updated", &created(without), "me", false);
        assert!(book.is_empty());

        // Somebody else's request is for the admins.
        let request = json!({ "eventId": "v", "type": "vacation", "title": "Vacation",
            "startAt": 1, "endAt": 2, "startDate": "2026-11-02", "endDate": "2026-11-06",
            "allDay": true, "participants": ["ana"], "status": "pending", "days": 5,
            "createdBy": "ana" });
        assert!(
            !book
                .hear(made, &created(request.clone()), "me", false)
                .changed
        );
        let heard = book.hear(made, &created(request), "boss", true);
        assert_eq!((heard.changed, heard.days), (true, true));
        let gone = json!({ "eventId": "v", "by": "ana" });
        let heard = book.hear("calendar.event_deleted", &gone, "boss", true);
        assert_eq!((heard.changed, heard.days), (true, true));
        assert!(
            !book
                .hear("calendar.event_deleted", &gone, "boss", true)
                .changed
        );
    }

    #[test]
    fn a_series_is_drawn_as_its_meetings_with_the_holidays_first() {
        let mut series = meeting("s", &["me"]);
        series.start_at = crate::dates::midnight(day("2026-11-02")) + 10 * 3_600_000;
        series.end_at = series.start_at + 1_800_000;
        series.recurrence = Some(Rule {
            freq: Frequency::Weekly,
            interval: 1,
            by_weekday: vec![1, 3],
            ..Rule::default()
        });
        series.exceptions = vec![day("2026-11-09")];
        let mut book = Book::default();
        book.put(series);
        let mut refused = vacation("r", "me");
        refused.status = Some(Status::Rejected);
        book.put(refused);
        book.put(vacation("v", "me"));

        let drawn = book.between(day("2026-11-01"), day("2026-11-14"));
        let titles: Vec<&str> = drawn.iter().map(|it| it.title.as_str()).collect();
        assert_eq!(
            titles[..3],
            [
                "🇪🇨 Día de los Difuntos",
                "🇪🇨 Independencia de Cuenca",
                "🇺🇸 Veterans Day"
            ]
        );
        assert_eq!(
            ids(&drawn)[3..],
            ["v", "s@2026-11-02", "s@2026-11-04", "s@2026-11-11"]
        );
        let found = book.find("s@2026-11-04").unwrap();
        assert_eq!(found.occurrence, Some(day("2026-11-04")));
        assert_eq!(book.find("s").unwrap().occurrence, None);
        assert_eq!(book.vacations(2026).len(), 2);
    }

    #[test]
    fn a_changed_balance_goes_where_it_belongs() {
        let mut book = Book::default();
        book.set_balance(balance("me", 1));
        assert_eq!(book.mine, None);
        book.set_balances(Balances {
            mine: balance("me", 0),
            balances: vec![balance("ana", 0)],
        });
        book.set_balance(balance("ana", 2));
        book.set_balance(balance("me", 5));
        assert_eq!(book.mine, Some(balance("me", 5)));
        assert_eq!(book.balances, [balance("ana", 2), balance("me", 5)]);
    }

    #[test]
    fn a_year_in_quarters() {
        let quarters = quarters(2026);
        assert_eq!(quarters[0], (day("2026-01-01"), day("2026-03-31")));
        assert_eq!(quarters[3], (day("2026-10-01"), day("2026-12-31")));
        assert_eq!(quarters.len(), 4);
    }
}
