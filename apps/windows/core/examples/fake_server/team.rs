//! The team of the invented server, as its admins see it.

use serde_json::{Value, json};
use ulid::Ulid;

use super::apps::{App, Call, Reply};
use super::{ME, PEOPLE, email, text_of, user_id};

pub struct Team {
    members: Vec<Value>,
}

impl Team {
    pub fn new(now: i64) -> Self {
        let members = PEOPLE.iter().enumerate().map(|(person, name)| {
            json!({
                "userId": user_id(person),
                "email": email(person),
                "displayName": name,
                "role": match person { 0..3 => "admin", 16 => "guest", _ => "member" },
                "status": match person { 14 => "invited", 15 => "disabled", _ => "active" },
                "createdAt": now - person as i64 * 86_400_000,
            })
        });
        Self {
            members: members.collect(),
        }
    }

    fn find(&mut self, id: &str) -> Option<&mut Value> {
        self.members
            .iter_mut()
            .find(|member| text_of(member, "userId") == id)
    }

    fn invite(&mut self, call: &Call) -> Reply {
        let email = text_of(call.body, "email").to_lowercase();
        let taken = |member: &Value| text_of(member, "email") == email;
        if self.members.iter().any(taken) {
            return Reply::refused(409, &format!("{email} already has an account"));
        }
        let name = match text_of(call.body, "displayName") {
            "" => email.split('@').next().unwrap_or_default().to_owned(),
            name => name.to_owned(),
        };
        let member = json!({ "userId": Ulid::new().to_string(), "email": email,
            "displayName": name, "role": call.body["role"], "status": "invited",
            "createdAt": call.now });
        self.members.push(member.clone());
        Reply::ok(json!({ "member": member }))
    }
}

impl App for Team {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["admin", "users", path @ ..] = call.path else {
            return None;
        };
        let missing = || Reply::refused(404, "No such account");
        Some(match (call.method, path) {
            ("GET", []) => Reply::ok(json!({ "members": self.members })),
            ("POST", []) => self.invite(call),
            // The last of the admins can't be changed here: to see a refusal.
            ("PUT" | "DELETE", [id, ..]) if *id == user_id(2) => {
                Reply::refused(409, "The team needs at least one admin")
            }
            ("PUT", [id, "role"]) => match self.find(id) {
                Some(member) => {
                    member["role"] = call.body["role"].clone();
                    Reply::ok(json!({ "member": member.clone() }))
                }
                None => missing(),
            },
            ("DELETE", [id]) if *id == user_id(ME) => {
                Reply::refused(409, "You can't remove yourself")
            }
            ("DELETE", [id]) => {
                self.members
                    .retain(|member| text_of(member, "userId") != *id);
                Reply {
                    status: 204,
                    ..Reply::ok(Value::Null)
                }
            }
            _ => return None,
        })
    }
}
