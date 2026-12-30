//! Two rooms: one with music and people, and one just opened.

use serde_json::{Value, json};

use super::apps::{App, Call, Reply};

pub struct Music {
    rooms: Vec<Value>,
    next: usize,
}

impl Music {
    pub fn new(now: i64) -> Self {
        let track = |n: usize, title: &str| {
            json!({ "id": format!("t{n}"), "videoId": "jNQXAC9IVRw", "title": title,
                "addedBy": super::user_id(1), "addedByName": super::PEOPLE[1] })
        };
        let person = |n: usize| json!({ "userId": super::user_id(n), "name": super::PEOPLE[n] });
        Self {
            rooms: vec![
                json!({ "roomId": "r1", "name": "Viernes de rock", "djId": super::user_id(1),
                    "djName": super::PEOPLE[1], "createdAt": now, "trackId": "t1", "playing": true,
                    "positionMs": 0, "at": now, "listeners": [person(1), person(3)],
                    "queue": [track(1, "Yo en el zoológico"), track(2, "La segunda, con un nombre larguísimo que no cabe en la línea"), track(3, "Otra más")] }),
                json!({ "roomId": "r2", "name": "Foco", "djId": super::user_id(super::ME),
                    "djName": super::PEOPLE[super::ME], "createdAt": now, "trackId": null,
                    "playing": false, "positionMs": 0, "at": now, "listeners": [], "queue": [] }),
            ],
            next: 10,
        }
    }

    fn told(room: &Value, now: i64, news: Option<&str>) -> Reply {
        Reply::ok(json!({ "room": room, "serverNow": now })).telling(json!({
            "type": "music.updated", "room": room, "news": news, "serverNow": now }))
    }
}

impl App for Music {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["music", rest @ ..] = call.path else {
            return None;
        };
        let now = call.now;
        let me = json!({ "userId": super::user_id(super::ME), "name": super::PEOPLE[super::ME] });
        if let ("GET", []) = (call.method, rest) {
            return Some(Reply::ok(json!({ "rooms": self.rooms, "serverNow": now })));
        }
        if let ("POST", []) = (call.method, rest) {
            self.next += 1;
            let room = json!({ "roomId": format!("r{}", self.next), "name": call.body["name"],
                "djId": me["userId"], "djName": me["name"], "createdAt": now, "trackId": null,
                "playing": false, "positionMs": 0, "at": now, "listeners": [me], "queue": [] });
            self.rooms.push(room.clone());
            return Some(Self::told(&room, now, Some("created")));
        }
        let at = self
            .rooms
            .iter()
            .position(|room| room["roomId"].as_str() == rest.first().copied());
        let Some(at) = at else {
            return Some(Reply::refused(404, "Esa sala ya no existe."));
        };
        if call.method == "DELETE" {
            let gone = self.rooms.remove(at)["roomId"].clone();
            return Some(
                Reply::ok(json!({ "removed": gone }))
                    .telling(json!({ "type": "music.updated", "removed": gone, "serverNow": now })),
            );
        }
        self.next += 1;
        let next = self.next;
        let room = &mut self.rooms[at];
        let position = |room: &Value| {
            let gone = now - room["at"].as_i64().unwrap_or(now);
            let was = room["positionMs"].as_i64().unwrap_or(0);
            if room["playing"] == true {
                was + gone
            } else {
                was
            }
        };
        let start = |room: &mut Value, id: Value| {
            room["playing"] = (!id.is_null()).into();
            room["trackId"] = id;
            room["positionMs"] = 0.into();
            room["at"] = now.into();
        };
        let people = room["listeners"].as_array_mut()?;
        match rest.get(1).copied() {
            Some("join") => {
                if !people.contains(&me) {
                    people.push(me);
                }
            }
            Some("leave") => people.retain(|it| *it != me),
            _ => match call.body["action"].as_str().unwrap_or_default() {
                "play" => {
                    room["playing"] = true.into();
                    room["at"] = now.into();
                }
                "pause" => {
                    room["positionMs"] = position(room).into();
                    room["playing"] = false.into();
                    room["at"] = now.into();
                }
                "seek" => {
                    room["positionMs"] = call.body["positionMs"].clone();
                    room["at"] = now.into();
                }
                "next" | "ended" => {
                    let queue = room["queue"].as_array()?.clone();
                    let on = queue.iter().position(|it| it["id"] == room["trackId"]);
                    let id = queue.get(on.map_or(0, |on| on + 1)).or(queue.first());
                    start(room, id.map_or(Value::Null, |it| it["id"].clone()));
                }
                "select" => start(room, call.body["trackId"].clone()),
                "add" => {
                    if !call.body["url"]
                        .as_str()
                        .is_some_and(|url| url.contains("youtu"))
                    {
                        return Some(Reply::refused(400, "Ese enlace no es de YouTube."));
                    }
                    let track = json!({ "id": format!("t{next}"), "videoId": "jNQXAC9IVRw",
                        "title": format!("Canción agregada {next}"), "addedBy": me["userId"],
                        "addedByName": me["name"] });
                    room["queue"].as_array_mut()?.push(track.clone());
                    if room["trackId"].is_null() {
                        start(room, track["id"].clone());
                    }
                }
                "remove" => {
                    let id = call.body["trackId"].clone();
                    room["queue"].as_array_mut()?.retain(|it| it["id"] != id);
                    if room["trackId"] == id {
                        let first = room["queue"][0]["id"].clone();
                        start(room, first);
                    }
                }
                "claim" => {
                    room["djId"] = me["userId"].clone();
                    room["djName"] = me["name"].clone();
                }
                "react" => {
                    let id = room["roomId"].clone();
                    return Some(
                        Reply::ok(json!({ "room": room, "serverNow": now })).telling(
                            json!({ "type": "music.updated", "serverNow": now, "reaction": {
                            "roomId": id, "userId": me["userId"], "name": me["name"],
                            "emoji": call.body["emoji"] } }),
                        ),
                    );
                }
                _ => return Some(Reply::refused(400, "Eso no se puede.")),
            },
        }
        Some(Self::told(room, now, None))
    }
}
