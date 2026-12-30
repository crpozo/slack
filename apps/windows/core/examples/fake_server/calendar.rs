//! The company's calendar, invented: a series and meetings at once around today, vacations in
//! every state, a holiday, and the days each person has left. Whoever is signed in is an admin.

use std::collections::HashMap;

use serde_json::{Value, json};
use slack_core::apps::calendar::{Event, MAX_EVENT_DAYS, span, working_days};
use slack_core::apps::recurrence::{self, Rule};
use slack_core::dates::{add_days, company_date, day_of_week, days_between, iso, midnight, parse};
use slack_core::model::dm_members;
use time::Date;
use ulid::Ulid;

use super::apps::{App, Call, Reply};
use super::user_id;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
/// By law, for who has no other number.
const ALLOWANCE: i64 = 15;

pub struct Calendar {
    /// As the server has them; a series, once.
    events: Vec<Value>,
    /// By person and year.
    allowances: HashMap<(String, String), i64>,
}

/// `Err`: what was asked for can't be done, and why.
type Answer = Result<Reply, Reply>;

fn refused(status: u16, message: &str) -> Reply {
    Reply::refused(status, message)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn date(value: &Value, key: &str) -> Result<Date, Reply> {
    parse(text(value, key)).ok_or_else(|| refused(400, "expected YYYY-MM-DD"))
}

/// As the app reads it: the rules are the same.
fn read(event: &Value) -> Event {
    serde_json::from_value(event.clone()).unwrap_or_default()
}

fn new_id() -> String {
    format!("ev_{}", Ulid::new())
}

/// With what all of them have.
fn event(kind: &str, title: &str, by: usize, now: i64, rest: Value) -> Value {
    let mut event = json!({
        "eventId": new_id(), "type": kind, "title": title, "description": "", "allDay": false,
        "createdBy": user_id(by), "createdAt": now, "updatedAt": now,
    });
    put(&mut event, rest);
    event
}

fn put(event: &mut Value, fields: Value) {
    if let Value::Object(fields) = fields {
        for (name, value) in fields {
            event[name] = value;
        }
    }
}

/// Whole days, the last one included.
fn whole(from: Date, to: Date) -> Value {
    let (start_at, end_at) = span(from, to);
    json!({
        "allDay": true, "startAt": start_at, "endAt": end_at,
        "startDate": iso(from), "endDate": iso(to),
    })
}

fn people(ids: &[usize]) -> Value {
    ids.iter().map(|id| user_id(*id)).collect()
}

impl Calendar {
    pub fn new(now: i64) -> Self {
        let today = company_date(now);
        let day = |n: i64| add_days(today, n);
        let mut calendar = Self {
            events: Vec::new(),
            allowances: HashMap::from([((user_id(3), today.year().to_string()), 20)]),
        };
        let mut meeting = |title: &str, by: usize, with: &[usize], at: i64, minutes: i64| {
            let hours = json!({
                "startAt": at, "endAt": at + minutes * MINUTE, "participants": people(with),
            });
            calendar
                .events
                .push(event("meeting", title, by, now, hours));
            calendar.events.len() - 1
        };
        // Every weekday since three weeks ago, without yesterday's.
        let monday = add_days(today, -21 - (i64::from(day_of_week(today)) + 6) % 7);
        let standup = meeting("Daily", 0, &[0, 1, 2], midnight(monday) + 9 * HOUR, 15);
        let monthly = meeting(
            "Revisión de métricas",
            1,
            &[0, 1, 4],
            midnight(day(-40)) + 15 * HOUR,
            60,
        );
        // Three at once, and one with little time.
        let at = |n: i64, hours: i64| midnight(day(n)) + hours * HOUR;
        meeting("Diseño de la portada", 0, &[0, 2, 3], at(0, 10), 90);
        meeting(
            "Llamada con el cliente",
            2,
            &[0, 2],
            at(0, 10) + HOUR / 2,
            60,
        );
        meeting("Entrevista", 5, &[0, 5], at(0, 11), 45);
        meeting("Café con María José", 0, &[0, 2], at(0, 16), 5);
        meeting("Presupuesto de enero", 0, &[0, 7, 8], at(1, 11), 60);
        meeting("Retrospectiva", 1, &[0, 1, 2, 3, 4, 5], at(3, 14), 120);
        meeting("Migración nocturna", 0, &[0, 2], at(2, 21), 180);
        // The one of the card in #general.
        let review = meeting("Revisión del diseño", 1, &[0, 1], now + 3 * MINUTE, 30);
        calendar.events[review]["eventId"] = "ev1".into();
        calendar.events[review]["description"] = "Repasar la portada y los colores.".into();
        put(
            &mut calendar.events[standup],
            json!({
                "recurrence": { "freq": "weekly", "interval": 1, "byWeekday": [1, 2, 3, 4, 5] },
                "exceptions": [iso(day(-1))],
                "description": "Qué hicimos, qué haremos y qué nos frena.",
            }),
        );
        calendar.events[monthly]["recurrence"] = json!({ "freq": "monthly", "interval": 1 });

        let mut offsite = whole(day(5), day(6));
        offsite["participants"] = people(&[0, 1, 2, 3]);
        let offsite = event("meeting", "Jornada fuera de la oficina", 1, now, offsite);
        calendar.events.push(offsite);
        let holiday = whole(day(9), day(9));
        let holiday = event("holiday", "Puente de la empresa", 0, now, holiday);
        calendar.events.push(holiday);

        let mut vacation = |who: usize, from: i64, to: i64, status: &str, more: Value| {
            let (from, to) = (day(from), day(to));
            let mut fields = whole(from, to);
            put(
                &mut fields,
                json!({
                    "participants": people(&[who]), "status": status, "note": "",
                    "days": working_days(from, to, &[]),
                }),
            );
            put(&mut fields, more);
            let vacation = event("vacation", "Vacation", who, now, fields);
            calendar.events.push(vacation);
        };
        let decided = |note: &str| json!({ "decidedBy": user_id(1), "decisionNote": note });
        vacation(0, -60, -57, "approved", decided("¡Que descanses!"));
        vacation(0, -30, -29, "approved", json!({ "origin": "direct" }));
        vacation(0, -20, -14, "rejected", decided("Coincide con la entrega."));
        vacation(0, 14, 16, "pending", json!({ "note": "Viaje familiar" }));
        vacation(3, 1, 4, "approved", decided(""));
        vacation(
            4,
            7,
            11,
            "pending",
            json!({ "note": "La boda de mi hermana" }),
        );
        vacation(6, -3, 1, "pending", json!({}));
        vacation(9, 2, 2, "approved", json!({ "origin": "direct" }));
        calendar
    }

    fn at(&self, event_id: &str) -> Result<usize, Reply> {
        let mut events = self.events.iter();
        let found = events.position(|event| text(event, "eventId") == event_id);
        found.ok_or_else(|| refused(404, "Event not found"))
    }

    fn own_holidays(&self) -> Vec<(Date, Date)> {
        let events = self.events.iter();
        let holidays = events.filter(|event| event["type"] == "holiday").map(read);
        holidays
            .map(|event| (event.first_day(), event.last_day()))
            .collect()
    }

    fn vacations<'a>(&'a self, user_id: &'a str) -> impl Iterator<Item = &'a Value> {
        let events = self.events.iter();
        events
            .filter(move |event| event["type"] == "vacation" && event["participants"][0] == user_id)
    }

    fn balance(&self, user_id: &str, year: &str) -> Value {
        let sum = |status: &str| -> i64 {
            self.vacations(user_id)
                .filter(|it| it["status"] == status && text(it, "startDate").starts_with(year))
                .filter_map(|it| it["days"].as_i64())
                .sum()
        };
        let own = (user_id.to_owned(), year.to_owned());
        json!({
            "userId": user_id, "year": year,
            "allowance": self.allowances.get(&own).copied().unwrap_or(ALLOWANCE),
            "used": sum("approved"), "pending": sum("pending"),
        })
    }

    fn list(&self, call: &Call) -> Answer {
        let asked = |name: &str| call.query.get(name).and_then(|text| parse(text));
        let (Some(from), Some(to)) = (asked("from"), asked("to")) else {
            return Err(refused(400, "expected YYYY-MM-DD"));
        };
        if !(0..100).contains(&days_between(from, to)) {
            return Err(refused(
                400,
                "to must be on or after from, at most 100 days later",
            ));
        }
        let events = self.events.iter();
        let inside = events.filter(|event| !read(event).within(from, to).is_empty());
        Ok(Reply::ok(json!({ "events": inside.collect::<Vec<_>>() })))
    }

    /// The span and the rule of what is written, checked.
    fn times(body: &Value) -> Result<Value, Reply> {
        let mut fields = match body["allDay"] == true || body["type"] == "holiday" {
            true => {
                let (from, to) = (date(body, "startDate")?, date(body, "endDate")?);
                if !(0..MAX_EVENT_DAYS).contains(&days_between(from, to)) {
                    return Err(refused(
                        400,
                        "the end must be on or after the start, at most 31 days later",
                    ));
                }
                whole(from, to)
            }
            false => {
                let (start, end) = (body["startAt"].as_i64(), body["endAt"].as_i64());
                let (Some(start), Some(end)) = (start, end) else {
                    return Err(refused(400, "a meeting needs startAt and endAt"));
                };
                match end - start {
                    ..300_000 => return Err(refused(400, "a meeting lasts at least 5 minutes")),
                    86_400_001.. => return Err(refused(400, "a meeting lasts at most a day")),
                    _ => json!({ "allDay": false, "startAt": start, "endAt": end }),
                }
            }
        };
        if !body["recurrence"].is_null() {
            let rule: Rule = serde_json::from_value(body["recurrence"].clone())
                .map_err(|_| refused(400, "Invalid recurrence"))?;
            let first = match fields["startDate"].as_str().and_then(parse) {
                Some(first) => first,
                None => company_date(fields["startAt"].as_i64().unwrap_or_default()),
            };
            if let Some(problem) = recurrence::problem(&rule, first) {
                return Err(refused(400, problem));
            }
            fields["recurrence"] = body["recurrence"].clone();
        }
        Ok(fields)
    }

    fn create(&mut self, call: &Call) -> Answer {
        let body = call.body;
        let kind = text(body, "type");
        if kind == "vacation" {
            return self.create_vacation(call);
        }
        let title = text(body, "title").trim();
        if title.is_empty() {
            return Err(refused(400, "a title is required"));
        }
        let mut made = event(kind, title, super::ME, call.now, Self::times(body)?);
        made["description"] = body["description"].clone();
        if kind == "holiday" {
            return Ok(self.made(made, json!({})));
        }
        let channel_id = text(body, "channelId");
        let mut inside: Vec<String> = vec![user_id(super::ME)];
        match dm_members(channel_id) {
            Some((a, b)) => inside.extend([a.to_owned(), b.to_owned()]),
            None => {
                let invited = body["participants"].as_array().into_iter().flatten();
                inside.extend(invited.filter_map(|id| Some(id.as_str()?.to_owned())));
            }
        }
        inside.sort();
        inside.dedup();
        made["participants"] = json!(inside);
        if channel_id.is_empty() {
            return Ok(self.made(made, json!({})));
        }
        made["channelId"] = channel_id.into();
        let id = Ulid::new().to_string();
        let said = format!("📅 Meeting scheduled: {title}");
        let mut message = super::message(channel_id, &id, super::ME, call.now, &said);
        message["kind"] = "meeting".into();
        message["meeting"] = made.clone();
        message["clientId"] = body["clientId"].clone();
        let new = json!({
            "type": "message.new", "clientId": body["clientId"], "message": message,
        });
        let reply = self.made(made, json!({ "message": message }));
        Ok(reply.telling(new))
    }

    fn create_vacation(&mut self, call: &Call) -> Answer {
        let me = user_id(super::ME);
        let direct = call.body["direct"] == true;
        let (from, to) = (date(call.body, "startDate")?, date(call.body, "endDate")?);
        if !direct && from < company_date(call.now) {
            return Err(refused(400, "A vacation can't start in the past"));
        }
        let days = working_days(from, to, &self.own_holidays());
        if days == 0 {
            return Err(refused(400, "Those dates have no working days"));
        }
        let clash = self
            .vacations(&me)
            .any(|it| it["status"] != "rejected" && !read(it).within(from, to).is_empty());
        if clash {
            return Err(refused(
                400,
                "You already have vacation registered on those dates",
            ));
        }
        let year = from.year().to_string();
        let balance = self.balance(&me, &year);
        let number = |name: &str| balance[name].as_i64().unwrap_or_default();
        let left = number("allowance") - number("used") - number("pending");
        if days > left {
            return Err(refused(
                400,
                &format!("Those dates need {days} working days but you have {left} left in {year}"),
            ));
        }
        let mut fields = whole(from, to);
        put(
            &mut fields,
            json!({
                "participants": [me], "days": days, "note": call.body["note"],
                "status": if direct { "approved" } else { "pending" },
            }),
        );
        if direct {
            fields["origin"] = "direct".into();
        }
        let made = event("vacation", "Vacation", super::ME, call.now, fields);
        self.events.push(made.clone());
        let balance = self.balance(&me, &year);
        Ok(
            Reply::ok(json!({ "event": made, "balance": balance })).telling(json!({
                "type": "calendar.event_created", "event": made, "by": me,
            })),
        )
    }

    fn made(&mut self, event: Value, more: Value) -> Reply {
        self.events.push(event.clone());
        let mut body = json!({ "event": event });
        put(&mut body, more);
        Reply::ok(body).telling(json!({
            "type": "calendar.event_created", "event": event, "by": user_id(super::ME),
        }))
    }

    /// Keeps what an event is now, and tells everyone.
    fn changed(&mut self, at: usize, event: Value) -> Reply {
        self.events[at] = event.clone();
        Reply::ok(json!({ "event": event })).telling(json!({
            "type": "calendar.event_updated", "event": event, "by": user_id(super::ME),
        }))
    }

    fn update(&mut self, event_id: &str, call: &Call) -> Answer {
        let at = self.at(event_id)?;
        let mut event = self.events[at].clone();
        if event["type"] == "vacation" {
            return Err(refused(
                400,
                "A vacation request can't be edited: cancel it and request again",
            ));
        }
        if event["type"] == "meeting" && event["createdBy"] != user_id(super::ME).as_str() {
            return Err(refused(403, "Only the organizer can edit it"));
        }
        let mut body = call.body.clone();
        body["type"] = event["type"].clone();
        let times = Self::times(&body)?;
        for field in ["startDate", "endDate", "recurrence"] {
            if let Some(fields) = event.as_object_mut() {
                fields.remove(field);
            }
        }
        put(&mut event, times);
        event["title"] = body["title"].clone();
        event["description"] = body["description"].clone();
        event["updatedAt"] = call.now.into();
        if let Some(invited) = body["participants"].as_array() {
            let mut inside = vec![json!(user_id(super::ME))];
            inside.extend(invited.iter().cloned());
            event["participants"] = inside.into();
        }
        Ok(self.changed(at, event))
    }

    fn delete(&mut self, event_id: &str, call: &Call) -> Answer {
        let at = self.at(event_id)?;
        if let Some(date) = call.query.get("occurrence") {
            let mut event = self.events[at].clone();
            let mut cancelled = read(&event).exceptions;
            cancelled.extend(parse(date));
            cancelled.sort();
            cancelled.dedup();
            let cancelled: Vec<String> = cancelled.into_iter().map(iso).collect();
            event["exceptions"] = json!(cancelled);
            return Ok(self.changed(at, event));
        }
        self.events.remove(at);
        Ok(Reply::ok(Value::Null).telling(json!({
            "type": "calendar.event_deleted", "eventId": event_id, "by": user_id(super::ME),
        })))
    }

    fn decide(&mut self, event_id: &str, call: &Call) -> Answer {
        let at = self.at(event_id)?;
        let mut event = self.events[at].clone();
        if event["status"] != "pending" {
            let status = text(&event, "status");
            let message = format!("This request was already {status}");
            return Err(refused(409, &message));
        }
        put(
            &mut event,
            json!({
                "status": call.body["status"], "decisionNote": call.body["note"],
                "decidedBy": user_id(super::ME), "decidedAt": call.now, "updatedAt": call.now,
            }),
        );
        Ok(self.changed(at, event))
    }

    fn balances(&self, call: &Call) -> Answer {
        let this_year = company_date(call.now).year().to_string();
        let year = call.query.get("year").unwrap_or(&this_year);
        // Who has asked for nothing has no row, as in the real one.
        let everyone = (0..super::PEOPLE.len()).map(user_id);
        let known = everyone.filter(|id| self.vacations(id).next().is_some());
        let balances: Vec<Value> = known.map(|id| self.balance(&id, year)).collect();
        Ok(Reply::ok(json!({
            "year": year, "mine": self.balance(&user_id(super::ME), year), "balances": balances,
        })))
    }

    fn allow(&mut self, who: &str, year: &str, call: &Call) -> Answer {
        let allowance = call.body["allowance"].as_i64().unwrap_or_default();
        let balance = self.balance(who, year);
        let taken = balance["used"].as_i64().unwrap_or_default()
            + balance["pending"].as_i64().unwrap_or_default();
        if taken > allowance {
            return Err(refused(
                400,
                "The allowance can't be lower than the days already requested",
            ));
        }
        self.allowances
            .insert((who.to_owned(), year.to_owned()), allowance);
        Ok(Reply::ok(json!({ "balance": self.balance(who, year) })))
    }
}

impl App for Calendar {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["calendar", rest @ ..] = call.path else {
            return None;
        };
        let answer = match (call.method, rest) {
            ("GET", ["events"]) => self.list(call),
            ("POST", ["events"]) => self.create(call),
            ("PUT", ["events", event_id]) => self.update(event_id, call),
            ("DELETE", ["events", event_id]) => self.delete(event_id, call),
            ("PUT", ["vacations", event_id, "status"]) => self.decide(event_id, call),
            ("GET", ["balances"]) => self.balances(call),
            ("PUT", ["balances", who, year]) => self.allow(who, year, call),
            _ => return None,
        };
        Some(answer.unwrap_or_else(|refused| refused))
    }
}
