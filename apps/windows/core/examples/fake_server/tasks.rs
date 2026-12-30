//! The Task Manager's boards and tasks, and the hours of the channels. A board or a task
//! called `error` is refused, to see how that looks.

use std::collections::HashMap;

use serde_json::{Value, json};
use slack_core::dates;

use super::apps::{App, Call, Reply};
use super::{ME, PEOPLE, user_id};

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// The first one is the board of the project channel.
pub fn board_id(n: usize) -> String {
    format!("b_01KR{n:022}")
}

pub struct Tasks {
    boards: Vec<Value>,
    tasks: Vec<Value>,
    /// Of all the channels.
    hours: Vec<Value>,
    /// Channel, `rates` or `bill-rates`, and person.
    rates: HashMap<(String, String, String), f64>,
    /// Who reviews the hours of each channel.
    clients: HashMap<String, Value>,
    made: usize,
}

fn board(n: usize, name: &str, owner: usize, members: &[usize], at: i64) -> Value {
    let members: Vec<String> = members.iter().map(|person| user_id(*person)).collect();
    json!({ "boardId": board_id(n), "name": name, "ownerId": user_id(owner),
        "members": members, "createdAt": at })
}

fn task(n: usize, board: usize, title: &str, status: &str, at: i64, more: Value) -> Value {
    let mut task = json!({
        "taskId": format!("t_01KR{n:022}"), "boardId": board_id(board), "title": title,
        "description": "", "status": status, "assigneeId": null, "project": "", "notes": "",
        "attachments": [], "createdBy": user_id(n % 4), "createdAt": at, "updatedAt": at,
        "doneAt": null, "isArchived": false,
    });
    for (field, value) in more.as_object().into_iter().flatten() {
        task[field] = value.clone();
    }
    task
}

impl Tasks {
    pub fn new(now: i64) -> Self {
        let ago = |days: i64| now - days * DAY;
        let boards = vec![
            board(1, "Página web", ME, &[0, 1, 2, 3, 4], ago(80)),
            board(2, "Lanzamiento de la app 🚀", ME, &[0], ago(40)),
            board(3, "Contratación", 1, &[0, 1, 5], ago(30)),
            board(
                4,
                "Un tablero con un nombre tan largo que no cabe en su lista",
                2,
                &[0, 2],
                ago(10),
            ),
        ];
        let done = |days: i64| json!({ "doneAt": ago(days) });
        // One whose picture is in storage, and a file that isn't there any more.
        let picture = json!({ "key": "attachments/ch_general/inventado-1",
            "thumbKey": "attachments/ch_general/inventado-2", "name": "Portada.png",
            "size": 48_000, "contentType": "image/png" });
        let gone = json!({ "key": "attachments/b/perdido.png", "name": "Boceto perdido.png",
            "size": 1_200, "contentType": "image/png" });
        let pdf = json!({ "key": super::PDF_KEY, "name": "Presupuesto.pdf", "size": 88_064,
            "contentType": "application/pdf" });
        let mut tasks = vec![
            task(
                1,
                1,
                "Cambiar la foto de la portada",
                "TODO",
                ago(6),
                json!({ "project": "Portada", "assigneeId": user_id(ME),
                    "description": "La de la montaña, pero más clara.\nQue se lea el título.",
                    "notes": "El cliente la quiere antes del viernes.\n\nhttps://example.com/fotos",
                    "attachments": [picture, pdf, gone] }),
            ),
            task(
                2,
                1,
                "Un título bastante largo, de los que ocupan dos o tres líneas en una columna \
                 estrecha del tablero",
                "TODO",
                ago(5),
                json!({ "project": "Contenido", "assigneeId": user_id(3) }),
            ),
            task(
                3,
                1,
                "Corregir el pie de página",
                "TODO",
                ago(4),
                json!({ "ai": { "phase": "failed", "requestedBy": user_id(ME), "requestedAt": ago(1),
                    "summary": "No encontré el pie de página: ¿es el de la portada o el del blog?",
                    "runUrl": "https://github.com/example/repo/actions/runs/1" } }),
            ),
            task(
                4,
                1,
                "Formulario de contacto",
                "IN_PROGRESS",
                ago(3),
                json!({ "project": "Portada", "assigneeId": user_id(1),
                    "description": "Con validación y un aviso de «enviado»." }),
            ),
            task(
                5,
                1,
                "Traducir el menú al inglés",
                "IN_PROGRESS",
                ago(3),
                json!({ "ai": { "phase": "running", "requestedBy": user_id(ME),
                    "requestedAt": now - HOUR,
                    "runUrl": "https://github.com/example/repo/actions/runs/2" } }),
            ),
            task(6, 1, "Comprar el dominio", "DONE", ago(9), done(2)),
            task(
                7,
                1,
                "Botón de compartir",
                "DONE",
                ago(8),
                json!({ "doneAt": ago(1), "ai": { "phase": "done", "requestedBy": user_id(ME),
                    "requestedAt": ago(1), "summary": "Añadí el botón en cada artículo.\nCon \
                     prueba y todo." } }),
            ),
            task(8, 1, "Elegir los colores", "DONE", ago(30), done(12)),
            task(
                9,
                1,
                "Reunión de arranque",
                "DONE",
                ago(40),
                json!({ "doneAt": ago(33), "isArchived": true }),
            ),
            task(10, 3, "Publicar la oferta", "TODO", ago(9), json!({})),
            task(
                11,
                3,
                "Leer los currículums",
                "IN_PROGRESS",
                ago(7),
                json!({}),
            ),
        ];
        // Enough to scroll.
        tasks.extend((12..40).map(|n| {
            let title = format!("Revisar la página {}", n - 11);
            task(n, 1, &title, "TODO", ago(2) + n as i64, json!({}))
        }));
        let mut this = Self {
            boards,
            tasks,
            hours: Vec::new(),
            rates: HashMap::new(),
            clients: HashMap::new(),
            made: 100,
        };
        let work = [
            (0, ME, 150, "API de pagos"),
            (0, 1, 60, "Reunión con el cliente"),
            (1, 1, 480, "Maquetación de la portada, con sus tres tamaños"),
            (3, 3, 45, "Revisión de textos"),
            (9, 1, 300, "Formulario de contacto"),
            (32, ME, 240, "Instalación del servidor de pruebas"),
            (35, 5, 90, "Primeras ideas"),
        ];
        for channel_id in ["ch_1", "ch_2"] {
            for (days, person, minutes, what) in work {
                let date = dates::iso(dates::company_date(ago(days)));
                this.log(channel_id, person, &date, minutes, what, ago(days));
            }
            for (kind, person, rate) in [
                ("rates", ME, 20.),
                ("rates", 1, 15.5),
                ("bill-rates", 1, 40.),
            ] {
                let key = (channel_id.into(), kind.into(), user_id(person));
                this.rates.insert(key, rate);
            }
        }
        this
    }

    fn next(&mut self) -> usize {
        self.made += 1;
        self.made
    }

    fn board(&mut self, id: &str) -> Option<&mut Value> {
        self.boards.iter_mut().find(|board| board["boardId"] == id)
    }

    // --- Boards --------------------------------------------------------------------------

    fn create_board(&mut self, call: &Call) -> Reply {
        let name = call.body["name"].as_str().unwrap_or_default();
        if name.is_empty() || name == "error" {
            return Reply::refused(400, "Invalid request: name");
        }
        let made = board(self.next(), name, ME, &[ME], call.now);
        self.boards.push(made.clone());
        Reply::ok(json!({ "board": made }))
    }

    fn change_board(&mut self, id: &str, change: impl FnOnce(&mut Value)) -> Option<Reply> {
        let board = self.board(id)?;
        change(board);
        let board = board.clone();
        Some(
            Reply::ok(json!({ "board": board }))
                .telling(json!({ "type": "board.updated", "board": board })),
        )
    }

    fn delete_board(&mut self, id: &str) -> Reply {
        self.boards.retain(|board| board["boardId"] != id);
        self.tasks.retain(|task| task["boardId"] != id);
        Reply::ok(json!({})).telling(json!({ "type": "board.deleted", "boardId": id }))
    }

    // --- Tasks ---------------------------------------------------------------------------

    /// The event of a task, with what the board's own say.
    fn told(&mut self, kind: &str, task: Value) -> Reply {
        let id = task["boardId"].as_str().unwrap_or_default().to_owned();
        let name = self.board(&id).map(|board| board["name"].clone());
        Reply::ok(json!({ "task": task })).telling(json!({
            "type": kind, "boardId": id, "task": task, "by": user_id(ME), "boardName": name,
        }))
    }

    fn create_task(&mut self, board: &str, call: &Call) -> Reply {
        let title = call.body["title"].as_str().unwrap_or_default();
        if title.is_empty() || title == "error" {
            return Reply::refused(400, "Invalid request: title");
        }
        let mut made = task(self.next(), 0, title, "TODO", call.now, call.body.clone());
        made["boardId"] = board.into();
        made["createdBy"] = user_id(ME).into();
        self.tasks.push(made.clone());
        self.told("board.task_created", made)
    }

    fn change_task(&mut self, id: &str, call: &Call) -> Option<Reply> {
        if call.body["title"] == "error" {
            return Some(Reply::refused(400, "Invalid request: title"));
        }
        let task = self.tasks.iter_mut().find(|task| task["taskId"] == id)?;
        for (field, value) in call.body.as_object().into_iter().flatten() {
            if field == "status" && task["status"] != *value {
                let done = value == "DONE";
                task["doneAt"] = done.then_some(call.now).into();
                task["isArchived"] = false.into();
            }
            task[field] = value.clone();
        }
        task["updatedAt"] = call.now.into();
        let task = task.clone();
        Some(self.told("board.task_updated", task))
    }

    /// Queued, and it stays so: nobody works here.
    fn start_ai(&mut self, id: &str, call: &Call) -> Option<Reply> {
        let task = self.tasks.iter_mut().find(|task| task["taskId"] == id)?;
        task["ai"] = json!({ "phase": "queued", "requestedBy": user_id(ME),
            "requestedAt": call.now });
        let task = task.clone();
        Some(self.told("board.task_updated", task))
    }

    fn delete_task(&mut self, id: &str) -> Option<Reply> {
        let at = self.tasks.iter().position(|task| task["taskId"] == id)?;
        let task = self.tasks.remove(at);
        Some(Reply::ok(json!({})).telling(json!({
            "type": "board.task_deleted", "boardId": task["boardId"], "taskId": id,
        })))
    }

    // --- Hours ---------------------------------------------------------------------------

    fn log(
        &mut self,
        channel_id: &str,
        person: usize,
        date: &str,
        minutes: u64,
        what: &str,
        at: i64,
    ) {
        let id = format!("01KR{:022}", self.next());
        self.hours.push(json!({
            "entryId": id, "channelId": channel_id, "userId": user_id(person),
            "userName": PEOPLE[person], "date": date, "minutes": minutes, "description": what,
            "createdAt": at,
        }));
    }

    fn time_log(&self, channel_id: &str) -> Reply {
        let mine = |entry: &&Value| entry["channelId"] == channel_id;
        let mut entries: Vec<Value> = self.hours.iter().filter(mine).cloned().collect();
        entries.sort_by_key(|entry| {
            let day = entry["date"].as_str().unwrap_or_default().to_owned();
            std::cmp::Reverse((day, entry["createdAt"].as_i64()))
        });
        let rates = |kind: &str| -> Value {
            let own = self.rates.iter();
            let own = own.filter(|((channel, of, _), _)| channel == channel_id && of == kind);
            own.map(|((_, _, person), rate)| (person.clone(), json!(rate)))
                .collect()
        };
        Reply::ok(json!({
            "entries": entries, "rates": rates("rates"), "billRates": rates("bill-rates"),
            "clientIds": self.clients.get(channel_id).cloned().unwrap_or(json!([])),
        }))
    }

    fn hours(&mut self, channel_id: &str, rest: &[&str], call: &Call) -> Option<Reply> {
        let body = call.body;
        match (call.method, rest) {
            ("GET", []) => return Some(self.time_log(channel_id)),
            ("POST", []) => {
                let text = |name: &str| body[name].as_str().unwrap_or_default();
                let minutes = body["minutes"].as_u64().unwrap_or(0);
                if text("description") == "error" {
                    return Some(Reply::refused(400, "Invalid request: description"));
                }
                let (date, what) = (text("date"), text("description"));
                self.log(channel_id, ME, date, minutes, what, call.now);
            }
            ("DELETE", [_, entry_id]) => {
                self.hours.retain(|entry| entry["entryId"] != *entry_id);
            }
            ("PUT", ["clients"]) => {
                self.clients
                    .insert(channel_id.to_owned(), body["clientIds"].clone());
            }
            ("PUT", [kind, person]) => {
                let key = (
                    channel_id.to_owned(),
                    (*kind).to_owned(),
                    (*person).to_owned(),
                );
                match body["hourlyRate"].as_f64() {
                    Some(rate) if rate > 0. => self.rates.insert(key, rate),
                    _ => self.rates.remove(&key),
                };
            }
            _ => return None,
        }
        let changed = json!({ "type": "time.updated", "channelId": channel_id });
        Some(Reply::ok(json!({})).telling(changed))
    }
}

impl App for Tasks {
    fn answer(&mut self, call: &Call) -> Option<Reply> {
        match (call.method, call.path) {
            ("GET", ["boards"]) => Some(Reply::ok(json!({ "boards": self.boards }))),
            ("POST", ["boards"]) => Some(self.create_board(call)),
            ("PUT", ["boards", id]) => {
                if call.body["name"] == "error" {
                    return Some(Reply::refused(400, "Invalid request: name"));
                }
                self.change_board(id, |board| board["name"] = call.body["name"].clone())
            }
            ("DELETE", ["boards", id]) => Some(self.delete_board(id)),
            ("POST", ["boards", id, "members"]) => self.change_board(id, |board| {
                let new = call.body["userIds"].as_array().cloned();
                if let Some(members) = board["members"].as_array_mut() {
                    members.extend(new.unwrap_or_default());
                }
            }),
            // Whoever is invited turns out to be the last person of the list.
            ("POST", ["boards", id, "invites"]) => {
                let guest = user_id(PEOPLE.len() - 1);
                let mut reply = self.change_board(id, |board| {
                    if let Some(members) = board["members"].as_array_mut() {
                        members.retain(|member| *member != guest);
                        members.push(guest.clone().into());
                    }
                })?;
                reply.body["invited"] =
                    json!({ "userId": guest, "role": "guest", "created": true });
                Some(reply)
            }
            ("GET", ["boards", id, "tasks"]) => {
                let own = self.tasks.iter().filter(|task| task["boardId"] == *id);
                let own: Vec<&Value> = own.collect();
                Some(Reply::ok(json!({ "tasks": own })))
            }
            ("POST", ["boards", id, "tasks"]) => Some(self.create_task(id, call)),
            ("PUT", ["tasks", id]) => self.change_task(id, call),
            ("DELETE", ["tasks", id]) => self.delete_task(id),
            ("POST", ["tasks", id, "ai"]) => self.start_ai(id, call),
            (_, ["channels", channel_id, "time", rest @ ..]) => self.hours(channel_id, rest, call),
            _ => None,
        }
    }
}
