//! The apps of the invented server, a file each: their data and what they answer.

use std::collections::HashMap;

use serde_json::{Value, json};

/// A request to one of them.
pub struct Call<'a> {
    pub method: &'a str,
    /// What comes after `/api/`, in parts and unescaped.
    pub path: &'a [&'a str],
    pub query: &'a HashMap<String, String>,
    /// `Null` without one.
    pub body: &'a Value,
    pub now: i64,
}

pub struct Reply {
    pub status: u16,
    pub body: Value,
    /// What everyone hears of it through the socket.
    pub events: Vec<Value>,
}

impl Reply {
    pub fn ok(body: Value) -> Self {
        Self {
            status: 200,
            body,
            events: Vec::new(),
        }
    }

    pub fn refused(status: u16, message: &str) -> Self {
        Self {
            status,
            body: json!({ "message": message }),
            events: Vec::new(),
        }
    }

    pub fn telling(mut self, event: Value) -> Self {
        self.events.push(event);
        self
    }
}

pub trait App: Send {
    /// `None`: that address isn't its.
    fn answer(&mut self, call: &Call) -> Option<Reply>;
}

/// All of them, each with its first data.
pub fn all(now: i64) -> Vec<Box<dyn App>> {
    vec![
        Box::new(super::assistant::Assistant),
        Box::new(super::calendar::Calendar::new(now)),
        Box::new(super::insights::Insights::new(now)),
        Box::new(super::music::Music::new(now)),
        Box::new(super::news::News::new(now)),
        Box::new(super::notes::Notes::new(now)),
        Box::new(super::sales::Sales::new(now)),
        Box::new(super::skills::Skills::new(now)),
        Box::new(super::tasks::Tasks::new(now)),
        Box::new(super::team::Team::new(now)),
        Box::new(super::vault::Vault::new(now)),
    ]
}
