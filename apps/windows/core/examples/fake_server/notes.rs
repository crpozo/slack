//! The notes of the calls: ready, being written, failed, and from before they had a title. A
//! question that says `falla` is refused; what goes to a board is told to whoever has it open,
//! and forgotten.

use std::collections::HashMap;

use serde_json::{Value, json};
use slack_core::apps::notes::fold;

use super::apps::{App, Call, Reply};
use super::{ME, event_of, message, tasks, text_of, user_id};

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
const PAGE: usize = 12;
/// How many of the old ones are filed at once.
const SORTED: usize = 3;
/// Of the voice message of #general, which is in storage.
const VOICE: &str = "attachments/ch_general/inventado-7";

const WEB: &str = "Repasaron la **portada nueva** y las fechas de entrega. El cliente quiere ver \
    una versión antes del viernes.\n\n## Decisiones\n- La portada queda aprobada\n- El blog se \
    deja para enero\n\n## Tareas\n- **Íñigo**: enviar el presupuesto de la segunda página\n  \
    - con el anexo corregido\n- Cambiar la foto de la portada (Responsable: Lucía)\n- Preparar \
    la demo del viernes — Zoë\n- [ ] Pedir los textos definitivos al cliente\n- [x] Comprar el \
    dominio";
const ENGLISH: &str = "They went over the release and what is still open.\n\n**Action Items**\n\
    • María José: write the release notes\n• Book the demo room\n• Check the backups";
const SHORT: &str = "Una llamada corta para ponerse al día. Nada quedó pendiente.";
const MINUTES: &str = "# Portada y entregas\n\n## Lo que se habló\n\nÍñigo enseñó tres versiones \
    de la portada. Se quedaron con la segunda, con la foto más clara.\n\n| Qué | Cuándo |\n\
    | --- | --- |\n| Portada | viernes |\n| Blog | enero |\n\n## Acuerdos\n\n1. El presupuesto se \
    envía hoy.\n2. La demo es el viernes a las *10:00*.\n\n> «Que se lea el título» — el cliente";

pub struct Notes {
    /// The newest first.
    cards: Vec<Value>,
    /// The questions of each call.
    asked: HashMap<String, Vec<Value>>,
    made: usize,
}

/// The card of a call with `peer` that ended at `ended`, with what else its notes say.
fn card(n: usize, peer: usize, ended: i64, minutes: i64, more: Value) -> Value {
    let people = [user_id(ME), user_id(peer)];
    let channel_id = format!("dm_{}_{}", people[0], people[1]);
    let author = if n % 2 == 0 { ME } else { peer };
    let id = format!("01KN{n:022}");
    let mut card = message(&channel_id, &id, author, ended + 2000, "✨ AI call notes");
    let mut notes = json!({ "callId": format!("call-{n}"), "status": "ready", "summary": SHORT,
        "startedAt": ended - minutes * MINUTE, "endedAt": ended, "participants": people,
        "details": true });
    for (field, value) in more.as_object().into_iter().flatten() {
        notes[field] = value.clone();
    }
    card["kind"] = "ai_notes".into();
    card["aiNotes"] = notes;
    card
}

/// What the AI would say an old call was about.
fn sorted(n: usize) -> Value {
    let kinds = [
        (
            "client",
            "Dudas del cliente sobre la factura",
            "Facturación",
        ),
        ("project", "Avance de la página web", "Página web"),
        ("technical", "Copias de seguridad del servidor", "AWS"),
        ("team", "Uno a uno", "Vacaciones"),
        ("support", "El correo que no llegaba", "Correo"),
    ];
    let (category, title, tag) = kinds[n % kinds.len()];
    json!({ "category": category, "title": title, "topics": [tag] })
}

impl Notes {
    pub fn new(now: i64) -> Self {
        let sent = json!({ "boardId": tasks::board_id(1), "boardName": "Página web", "count": 3,
            "by": user_id(3), "at": now - DAY });
        // On none of this person's.
        let elsewhere = json!({ "boardId": "b_gone", "boardName": "Un tablero que ya no está",
            "count": 1, "by": user_id(ME), "at": now - 9 * DAY });
        let audio = json!({ "key": VOICE, "contentType": "audio/wav", "size": 96_044,
            "durationMs": 6000 });
        let mut cards = vec![
            card(
                1,
                1,
                now - MINUTE,
                12,
                json!({ "status": "pending", "summary": "" }),
            ),
            card(
                2,
                1,
                now - 5 * MINUTE,
                38,
                json!({ "summary": WEB, "category": "client", "topic": "Client Call",
                    "title": "Portada nueva y fechas de entrega", "audio": audio,
                    "topics": ["Portada", "Presupuesto", "Demo", "Blog", "Fechas"] }),
            ),
            card(
                3,
                4,
                now - 40 * MINUTE,
                9,
                json!({ "status": "pending", "summary": "" }),
            ),
            card(
                4,
                3,
                now - DAY,
                25,
                json!({ "summary": WEB, "category": "project", "topic": "Planning",
                    "title": "Un título bastante largo, de los que ocupan más de una línea en \
                        la tarjeta y también en el panel de la derecha cuando se abre",
                    "topics": ["Portada", "página web"], "sentToBoard": sent }),
            ),
            card(
                5,
                2,
                now - DAY - 90 * MINUTE,
                3,
                json!({ "status": "failed", "summary": "",
                    "error": "No se escuchó nada en esta llamada." }),
            ),
            card(
                6,
                2,
                now - 2 * DAY,
                64,
                json!({ "summary": ENGLISH, "category": "technical", "topic": "Daily Sync",
                    "title": "Release of the week", "topics": ["Release", "AWS"] }),
            ),
            card(
                7,
                5,
                now - 3 * DAY,
                7,
                json!({ "category": "team", "title": "Ponerse al día", "topics": [] }),
            ),
            card(
                8,
                1,
                now - 9 * DAY,
                31,
                json!({ "summary": WEB, "category": "sales", "topic": "Client Call",
                    "title": "Propuesta para el año que viene", "topics": ["Presupuesto"],
                    "sentToBoard": elsewhere }),
            ),
        ];
        // Enough to ask for more pages; every third one is from before they had a title.
        cards.extend((9..46).map(|n| {
            let ended = now - (n as i64 - 6) * 4 * DAY;
            let mut more = if n % 3 == 0 { json!({}) } else { sorted(n) };
            more["summary"] = if n % 2 == 0 { WEB } else { SHORT }.into();
            if n % 7 == 0 {
                more["topic"] = "Retro".into();
            }
            card(n, 1 + n % 6, ended, 5 + n as i64, more)
        }));
        Self {
            cards,
            asked: HashMap::new(),
            made: 0,
        }
    }

    fn page(&self, call: &Call) -> Reply {
        let topic = call.query.get("topic").map(|it| fold(it));
        let from = call.query.get("cursor").and_then(|it| it.parse().ok());
        let from: usize = from.unwrap_or(0);
        let filed = |card: &&Value| {
            let its = fold(text_of(&card["aiNotes"], "topic"));
            topic.as_ref().is_none_or(|topic| *topic == its)
        };
        let found: Vec<&Value> = self.cards.iter().filter(filed).collect();
        let page: Vec<&Value> = found.iter().copied().skip(from).take(PAGE).collect();
        let next = (from + PAGE < found.len()).then(|| (from + PAGE).to_string());
        Reply::ok(json!({ "notes": page, "nextCursor": next }))
    }

    fn topics(&self) -> Reply {
        let mut topics: Vec<(String, u32)> = Vec::new();
        for card in &self.cards {
            let topic = text_of(&card["aiNotes"], "topic");
            if topic.is_empty() {
                continue;
            }
            match topics.iter_mut().find(|(it, _)| fold(it) == fold(topic)) {
                Some((_, count)) => *count += 1,
                None => topics.push((topic.to_owned(), 1)),
            }
        }
        topics.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let topics = topics.iter();
        let topics = topics.map(|(topic, count)| json!({ "topic": topic, "count": count }));
        Reply::ok(json!({ "topics": topics.collect::<Vec<_>>() }))
    }

    /// The same card for whoever sees it.
    fn told(card: &Value) -> Value {
        let mut event = event_of("message.updated", card);
        event["text"] = card["text"].clone();
        event["aiNotes"] = card["aiNotes"].clone();
        event
    }

    fn sort(&mut self) -> Reply {
        let waits = |card: &&mut Value| {
            let notes = &card["aiNotes"];
            notes["status"] == "ready" && (notes["category"].is_null() || notes["title"].is_null())
        };
        let mut waiting: Vec<&mut Value> = self.cards.iter_mut().filter(waits).collect();
        let remaining = waiting.len().saturating_sub(SORTED);
        let mut events = Vec::new();
        for (n, card) in waiting.iter_mut().take(SORTED).enumerate() {
            let about = sorted(n + remaining);
            for (field, value) in about.as_object().into_iter().flatten() {
                card["aiNotes"][field] = value.clone();
            }
            events.push(Self::told(card));
        }
        let body = json!({ "classified": events.len(), "remaining": remaining });
        Reply {
            events,
            ..Reply::ok(body)
        }
    }

    fn find(&mut self, call_id: &str) -> Option<&mut Value> {
        let its = |card: &&mut Value| text_of(&card["aiNotes"], "callId") == call_id;
        self.cards.iter_mut().find(its)
    }

    fn file(&mut self, call_id: &str, call: &Call) -> Option<Reply> {
        let topic = text_of(call.body, "topic");
        if topic == "error" {
            return Some(Reply::refused(
                409,
                "The notes changed meanwhile. Try again.",
            ));
        }
        let card = self.find(call_id)?;
        match topic {
            "" => drop(card["aiNotes"].as_object_mut()?.remove("topic")),
            topic => card["aiNotes"]["topic"] = topic.into(),
        }
        let answer = json!({ "aiNotes": card["aiNotes"] });
        Some(Reply::ok(answer).telling(Self::told(card)))
    }

    fn detail(&mut self, call_id: &str) -> Option<Reply> {
        let questions = self.asked.get(call_id).cloned().unwrap_or_default();
        let card = self.find(call_id)?;
        // Enough to scroll.
        let lines = (0..400).map(|n| {
            let (who, said) = match n % 3 {
                0 => ("Lucía", "¿Y la portada, cómo va?"),
                1 => (
                    "Íñigo",
                    "Tengo tres versiones; *la segunda* es la que más me gusta.",
                ),
                _ => (
                    "Lucía",
                    "Perfecto, enséñamela y la enviamos hoy mismo al cliente.",
                ),
            };
            format!("[{:02}:{:02}] {who}: {said}", n * 6 / 60, n * 6 % 60)
        });
        let lines: Vec<String> = lines.collect();
        // One whose minutes couldn't be written.
        let minutes = (card["aiNotes"]["callId"] != "call-7").then_some(MINUTES);
        Some(Reply::ok(
            json!({ "callId": call_id, "rawTranscript": lines.join("\n"),
            "polishedText": minutes, "questions": questions }),
        ))
    }

    fn ask(&mut self, call_id: &str, call: &Call) -> Reply {
        let question = text_of(call.body, "question");
        if question == "falla" {
            return Reply::refused(
                502,
                "The question couldn't be answered right now. Try again.",
            );
        }
        let answered = json!({ "question": question, "askedAt": call.now,
            "answer": "Quedaron en dos cosas:\n\n- Íñigo envía el **presupuesto** hoy\n- La demo \
                es el viernes" });
        let asked = self.asked.entry(call_id.to_owned()).or_default();
        asked.push(answered.clone());
        Reply::ok(answered)
    }

    fn to_board(&mut self, board_id: &str, call: &Call) -> Reply {
        let sk = text_of(call.body, "sk");
        let its = |card: &&mut Value| text_of(card, "sk") == sk;
        let Some(card) = self.cards.iter_mut().find(its) else {
            return Reply::refused(404, "Notes not found");
        };
        let already = text_of(&card["aiNotes"]["sentToBoard"], "boardName");
        if !already.is_empty() {
            return Reply::refused(409, &format!("Already sent to {already}"));
        }
        let names = ["Página web", "Lanzamiento de la app 🚀", "Contratación"];
        let mut known = names.iter().enumerate();
        let known = known.find(|(ix, _)| tasks::board_id(ix + 1) == board_id);
        let name = known.map_or("Un tablero", |(_, name)| *name);
        let drafts = call.body["tasks"].as_array().cloned().unwrap_or_default();
        let made: Vec<Value> = drafts
            .into_iter()
            .enumerate()
            .map(|(ix, draft)| {
                self.made += 1;
                let at = call.now + ix as i64;
                json!({ "taskId": format!("t_01KN{:022}", self.made), "boardId": board_id,
                    "title": draft["title"], "description": draft["description"],
                    "status": "TODO", "assigneeId": draft["assigneeId"], "project": "",
                    "notes": "From ✨ AI call notes.", "attachments": [],
                    "createdBy": user_id(ME), "createdAt": at, "updatedAt": at, "doneAt": null,
                    "isArchived": false })
            })
            .collect();
        card["aiNotes"]["sentToBoard"] = json!({ "boardId": board_id, "boardName": name,
            "count": made.len(), "by": user_id(ME), "at": call.now });
        let mut events = vec![Self::told(card)];
        events.extend(made.iter().map(|task| {
            json!({ "type": "board.task_created", "boardId": board_id, "task": task,
                "by": user_id(ME), "boardName": name })
        }));
        Reply {
            status: 201,
            body: json!({ "tasks": made, "notes": card["aiNotes"] }),
            events,
        }
    }
}

impl App for Notes {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        let missing = || Reply::refused(404, "Notes not found");
        Some(match (call.method, call.path) {
            ("GET", ["notes"]) => self.page(call),
            ("GET", ["notes", "topics"]) => self.topics(),
            ("POST", ["notes", "classify"]) => self.sort(),
            ("PUT", ["notes", id, "topic"]) => self.file(id, call).unwrap_or_else(missing),
            ("GET", ["notes", id]) => self.detail(id).unwrap_or_else(missing),
            ("POST", ["notes", id, "ask"]) => self.ask(id, call),
            ("POST", ["boards", id, "tasks", "from-notes"]) => self.to_board(id, call),
            _ => return None,
        })
    }
}
