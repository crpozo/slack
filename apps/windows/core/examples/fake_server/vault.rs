//! The Vault of the invented server. There is no PIN at first: whoever comes chooses one, and
//! resetting one's own (as an admin) starts over. Five wrong ones close it for a minute.
//!
//! What the real one reads in a header it can't see here, so once it is open it answers to
//! anyone for fifteen minutes.

use serde_json::{Value, json};
use ulid::Ulid;

use super::apps::{App, Call, Reply};
use super::{ME, PEOPLE, message, text_of, user_id};

const MINUTE: i64 = 60_000;
const OPEN: i64 = 15 * MINUTE;
const CLOSED: i64 = MINUTE;
const TRIES: u32 = 5;

struct Kept {
    secret: Value,
    password: String,
}

pub struct Vault {
    pin: Option<String>,
    failures: u32,
    locked_until: i64,
    open_until: i64,
    secrets: Vec<Kept>,
}

impl Vault {
    pub fn new(now: i64) -> Self {
        let day = 24 * 60 * MINUTE;
        // Name, user, website, who saved it, who else sees it, its channel.
        let first: [(&str, &str, &str, usize, &[usize], &str); 8] = [
            (
                "Servidor de pruebas",
                "persona0",
                "https://pruebas.example.test/entrar",
                ME,
                &[1, 2],
                "ch_general",
            ),
            (
                "Panel de la página web",
                "admin@example.test",
                "https://panel.example.test/",
                1,
                &[ME],
                "ch_10",
            ),
            ("Clave de la API de pagos", "", "", ME, &[], "ch_12"),
            (
                "Una cuenta con un nombre larguísimo que no cabe en la columna y se corta en dos",
                "una.persona.con.un.correo.muy.largo@departamento.example.test",
                "https://un-dominio-bastante-largo.example.test/una/ruta/tambien/larga",
                3,
                &[ME, 1, 4, 5, 6],
                "ch_2",
            ),
            (
                "Wi-Fi de la oficina",
                "MindfulTech",
                "",
                2,
                &[ME, 1, 3, 4, 5, 6, 7],
                "ch_general",
            ),
            (
                "Diseño (biblioteca)",
                "diseno@example.test",
                "https://diseno.example.test/",
                5,
                &[ME],
                "ch_1",
            ),
            ("Base de datos (solo lectura)", "lector", "", 1, &[], "ch_2"),
            (
                "Correo de avisos",
                "avisos@example.test",
                "",
                4,
                &[2],
                "ch_19",
            ),
        ];
        let secrets = first.into_iter().enumerate();
        let secrets = secrets.map(|(ix, (name, user, website, by, others, channel_id))| {
            let mut secret = json!({
                // The first is the one of the card in #general.
                "secretId": if ix == 0 { "s1".to_owned() } else { format!("vs_inventado{ix}") },
                "channelId": channel_id,
                "name": name,
                "createdBy": user_id(by),
                "createdByName": PEOPLE[by],
                "allowedUserIds": others.iter().map(|it| user_id(*it)).collect::<Vec<_>>(),
                "createdAt": now - ix as i64 * 9 * day,
            });
            set(&mut secret, "username", user);
            set(&mut secret, "website", website);
            Kept {
                secret,
                password: match ix {
                    // Longer than its place in the list.
                    3 => "inventada-".repeat(12),
                    _ => format!("Inventada-{ix}#clave"),
                },
            }
        });
        Self {
            pin: None,
            failures: 0,
            locked_until: 0,
            open_until: 0,
            secrets: secrets.collect(),
        }
    }

    fn open(&mut self, now: i64) -> Value {
        self.failures = 0;
        // Fewer, to see it close without waiting.
        let seconds = std::env::var("FAKE_VAULT").ok();
        let seconds = seconds.and_then(|it| it.parse::<i64>().ok());
        self.open_until = now + seconds.map_or(OPEN, |it| it * 1000);
        json!({ "token": format!("inventado-{now}"), "expiresAt": self.open_until })
    }

    fn check(&mut self, call: &Call) -> Reply {
        let Some(pin) = &self.pin else {
            return refused(
                409,
                "PIN_NOT_SET",
                "Open the Vault to set your PIN first",
                Value::Null,
            );
        };
        if self.locked_until <= call.now {
            if self.locked_until > 0 {
                (self.locked_until, self.failures) = (0, 0);
            }
            if text_of(call.body, "pin") == pin {
                return Reply::ok(self.open(call.now));
            }
            self.failures += 1;
            if self.failures < TRIES {
                let left = TRIES - self.failures;
                let tries = if left == 1 { "try" } else { "tries" };
                let says = format!("Wrong PIN. {left} {tries} left before the Vault locks.");
                return refused(401, "PIN_WRONG", &says, Value::Null);
            }
            self.locked_until = call.now + CLOSED;
        }
        let says = "Too many wrong PINs. The Vault is locked for now.";
        refused(423, "PIN_LOCKED", says, self.locked_until.into())
    }

    fn find(&mut self, id: &str) -> Option<&mut Kept> {
        self.secrets
            .iter_mut()
            .find(|kept| text_of(&kept.secret, "secretId") == id)
    }

    fn save(&mut self, call: &Call) -> Reply {
        let mut secret = json!({
            "secretId": format!("vs_{}", Ulid::new()),
            "createdBy": user_id(ME),
            "createdByName": PEOPLE[ME],
            "createdAt": call.now,
        });
        write(&mut secret, call.body);
        self.secrets.push(Kept {
            secret: secret.clone(),
            password: text_of(call.body, "password").to_owned(),
        });
        let shared = call.body["share"] == true;
        let reply = Reply::ok(json!({ "secret": secret, "shared": shared }));
        match shared {
            true => reply.telling(card(&secret, text_of(call.body, "channelId"), call.now)),
            false => reply,
        }
    }
}

fn refused(status: u16, code: &str, says: &str, locked_until: Value) -> Reply {
    let mut reply = Reply::refused(status, says);
    reply.body["code"] = code.into();
    if !locked_until.is_null() {
        reply.body["lockedUntil"] = locked_until;
    }
    reply
}

/// What isn't there is absent, as in the real one.
fn set(secret: &mut Value, field: &str, text: &str) {
    match text.is_empty() {
        true => drop(secret.as_object_mut().and_then(|all| all.remove(field))),
        false => secret[field] = text.into(),
    }
}

fn write(secret: &mut Value, body: &Value) {
    for field in ["channelId", "name", "allowedUserIds"] {
        secret[field] = body[field].clone();
    }
    set(secret, "username", text_of(body, "username"));
    set(secret, "website", text_of(body, "website"));
}

/// The message that says it, in the conversation.
fn card(secret: &Value, channel_id: &str, now: i64) -> Value {
    let text = format!("🔒 Shared a Secret: {}", text_of(secret, "name"));
    let mut message = message(channel_id, &Ulid::new().to_string(), ME, now, &text);
    message["kind"] = "vault".into();
    message["vault"] = json!({ "secretId": secret["secretId"], "name": secret["name"] });
    for field in ["username", "website"] {
        if !secret[field].is_null() {
            message["vault"][field] = secret[field].clone();
        }
    }
    json!({ "type": "message.new", "message": message, "clientId": "" })
}

impl App for Vault {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let ["vault", path @ ..] = call.path else {
            return None;
        };
        // What works with it closed.
        match (call.method, path) {
            ("GET", ["pin"]) => {
                let locked = self.locked_until > call.now;
                let mut status = json!({ "hasPin": self.pin.is_some(), "passkeys": [],
                    "attemptsLeft": TRIES - self.failures.min(TRIES) });
                if locked {
                    status["lockedUntil"] = self.locked_until.into();
                }
                return Some(Reply::ok(status));
            }
            ("POST", ["pin"]) => {
                if self.pin.is_some() {
                    return Some(Reply::refused(409, "You already have a Vault PIN"));
                }
                self.pin = Some(text_of(call.body, "pin").to_owned());
                return Some(Reply::ok(self.open(call.now)));
            }
            ("POST", ["pin", "verify"]) => return Some(self.check(call)),
            ("DELETE", ["pin", person]) => {
                if *person == user_id(ME) {
                    (self.pin, self.open_until, self.locked_until) = (None, 0, 0);
                }
                return Some(Reply::ok(json!({ "reset": person })));
            }
            ("POST", []) => return Some(self.save(call)),
            _ => {}
        }
        if self.open_until <= call.now {
            let says = "The Vault is locked: enter your PIN";
            return Some(refused(401, "VAULT_LOCKED", says, Value::Null));
        }
        let gone = || Reply::refused(404, "Secret not found");
        Some(match (call.method, path) {
            ("GET", []) => {
                let secrets: Vec<&Value> = self.secrets.iter().map(|it| &it.secret).collect();
                Reply::ok(json!({ "secrets": secrets }))
            }
            ("POST", ["reveal", id]) => match self.find(id) {
                Some(kept) => {
                    Reply::ok(json!({ "secretId": id, "password": kept.password.clone() }))
                }
                None => gone(),
            },
            ("PUT", ["secrets", id]) => match self.find(id) {
                Some(kept) => {
                    write(&mut kept.secret, call.body);
                    kept.secret["updatedAt"] = call.now.into();
                    if let Some(password) = call.body["password"].as_str() {
                        kept.password = password.to_owned();
                    }
                    Reply::ok(json!({ "secret": kept.secret.clone() }))
                }
                None => gone(),
            },
            ("DELETE", ["secrets", id]) => {
                self.secrets
                    .retain(|kept| text_of(&kept.secret, "secretId") != *id);
                Reply::ok(json!({ "deleted": id }))
            }
            ("POST", ["secrets", id, "share"]) => {
                let channel_id = text_of(call.body, "channelId");
                if channel_id == "ch_4" {
                    // As if there were a client in "Campaña de otoño".
                    return Some(Reply::refused(
                        400,
                        "People from outside MindfulTech are in this channel: share the secret \
                         in a team channel",
                    ));
                }
                match self.find(id) {
                    Some(kept) => {
                        kept.secret["allowedUserIds"] = (1..PEOPLE.len()).map(user_id).collect();
                        let event = card(&kept.secret, channel_id, call.now);
                        Reply::ok(json!({ "secret": kept.secret.clone() })).telling(event)
                    }
                    None => gone(),
                }
            }
            _ => return None,
        })
    }
}
