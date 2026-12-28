//! A stand-in for the real server, with invented people, to try the app by hand:
//!
//!   cargo run -p slack-core --example fake_server -- [port, 4310 by default]
//!
//! and the app with MINDFULTECH_SLACK_LOCAL=http://localhost:4310. It listens on
//! 127.0.0.1 only. Commands, one per line:
//!
//!   msg <text>       someone else writes in the last conversation opened
//!   burst <n>        n messages there, 50 ms apart
//!   drop             cuts every socket, without a close frame
//!   down <seconds>   the same, and refuses new ones for that long
//!   quit
//!
//! What it prints never includes a message or the token.

use std::collections::HashMap;
use std::io::BufRead;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;
use ulid::Ulid;

const PAGE: usize = 50;
/// Messages each conversation starts with: three pages.
const OLD: usize = 3 * PAGE;
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

/// The first one is who signs in, `ME`.
const PEOPLE: [&str; 17] = [
    "Lucía Ibáñez",
    "Íñigo Núñez",
    "María José Peña",
    "Zoë Ångström",
    "Andrés Muñoz",
    "Sofía Güell",
    "Tomás Cedeño",
    "Belén Áviles",
    "Óscar Ordóñez",
    "Renée Dupré",
    "Raúl Pazmiño",
    "Noemí Castaño",
    "Joaquín Yáñez",
    "Inés Zúñiga",
    "Martín Briceño",
    "Úrsula Saldaña",
    "Una persona con un nombre larguísimo que no cabe en la barra lateral",
];
const ME: usize = 0;

const CHANNELS: [&str; 24] = [
    "general",
    "Diseño",
    "Programación",
    "Atención al cliente",
    "Campaña de otoño 🍂",
    "Contratación",
    "Año nuevo 2027 🎉",
    "Administración",
    "Vídeos y animación",
    "Investigación",
    "Página web",
    "Aplicación móvil",
    "Presupuestos",
    "Logística",
    "Formación",
    "Señalética",
    "Traducción",
    "Relación con proveedores",
    "Métricas",
    "Ideas sueltas 💡",
    "Reunión semanal",
    "Anuncios",
    "Un canal con un nombre bastante largo",
    "Archivo de 2025",
];

const TEXTS: [&str; 14] = [
    "Listo, ya está subido.",
    "**Resumen de hoy**\n- Cerrado el diseño\n- Falta revisar el `login`\n- Mañana a las 10:00, reunión",
    "¿Alguien puede mirar https://example.com/informe/2026 cuando tenga un momento?",
    "Perfecto 👍 gracias, @Íñigo Núñez",
    "```rust\nlet total: u32 = años.iter().map(|año| año.días).sum();\nprintln!(\"{total}\");\n```",
    "He revisado el documento entero y creo que hay un par de cosas que cambiar antes de \
     enviarlo al cliente: el presupuesto de la segunda página no cuadra con el anexo y faltan \
     las fechas de entrega.",
    "Hoy vienen los niños 👨‍👩‍👧‍👦 y mañana jugamos con Ecuador 🇪🇨 ¡qué ilusión!",
    "🎉",
    "> El pingüino añoraba a la cigüeña.\n\n_Eso_ decía el cuento, ~~creo~~ seguro.",
    "1. Abrir la aplicación\n2. Iniciar sesión\n3. Escribir «¡Hola, señor Muñoz!»",
    "Yo me encargo 👩🏽‍💻 ❤️ 🏳️‍🌈",
    "¿Y si lo dejamos para el lunes?",
    "Sí.\nNo.\nBueno… ya veremos.",
    "La función `calcular_año()` está en [la documentación](https://example.com/docs).",
];

#[derive(Clone)]
enum Push {
    Event(String),
    /// Hang up without a word, like a network that goes away.
    Cut,
}

struct Channel {
    id: String,
    name: String,
    kind: &'static str,
    /// The other person of a DM.
    peer: Option<usize>,
    /// When the last of its first `OLD` messages was written.
    base: i64,
    last: i64,
}

struct World {
    started: i64,
    channels: Vec<Channel>,
    /// Everything written since the start, oldest first.
    written: Vec<Value>,
    /// Per channel, the last message the signed-in person has read.
    reads: HashMap<String, String>,
    /// The conversation whose history was asked for last.
    open: String,
    down_until: Option<Instant>,
    sockets: usize,
    push: broadcast::Sender<Push>,
}

type Shared = Arc<Mutex<World>>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let port: u16 = match std::env::args().nth(1) {
        Some(port) => port.parse()?,
        None => 4310,
    };
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    println!("fake server on http://localhost:{port}");

    let world: Shared = Arc::new(Mutex::new(World::new()));
    let mut commands = stdin_lines();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let world = Arc::clone(&world);
                tokio::spawn(async move {
                    // Not the error itself: it could quote the request, which has the token.
                    if answer(stream, port, &world).await.is_err() {
                        println!("a connection failed");
                    }
                });
            }
            // Without a stdin (or after its end) this branch just goes away.
            Some(line) = commands.recv() => {
                if !obey(&line, &world) {
                    return Ok(());
                }
            }
        }
    }
}

/// Reading stdin blocks: it gets its own thread.
fn stdin_lines() -> mpsc::UnboundedReceiver<String> {
    let (lines, receiver) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut line = Vec::new();
        while input
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            // Lossy: a pipe in another encoding shouldn't end the thread.
            let _ = lines.send(String::from_utf8_lossy(&line).trim().to_owned());
            line.clear();
        }
    });
    receiver
}

/// `false`: quit.
fn obey(line: &str, world: &Shared) -> bool {
    let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
    match command {
        "" => {}
        "msg" => {
            println!("msg");
            lock(world).someone_writes(rest);
        }
        "burst" => {
            let count: usize = rest.trim().parse().unwrap_or(10);
            println!("burst of {count}");
            let world = Arc::clone(world);
            tokio::spawn(async move {
                for n in 1..=count {
                    let text = format!("Mensaje {n} de {count}, ¡qué rápido! 🚀");
                    lock(&world).someone_writes(&text);
                    sleep(Duration::from_millis(50)).await;
                }
            });
        }
        "drop" => {
            println!("drop");
            lock(world).push(Push::Cut);
        }
        "down" => {
            let seconds: u64 = rest.trim().parse().unwrap_or(10);
            println!("down for {seconds} s");
            let mut world = lock(world);
            world.down_until = Some(Instant::now() + Duration::from_secs(seconds));
            world.push(Push::Cut);
        }
        "quit" => return false,
        _ => println!("unknown command: use msg, burst, drop, down or quit"),
    }
    true
}

async fn answer(stream: TcpStream, port: u16, world: &Shared) -> anyhow::Result<()> {
    // Only a look: the WebSocket handshake reads the request itself.
    let mut head = [0; 32];
    let read = stream.peek(&mut head).await?;
    let head = String::from_utf8_lossy(&head[..read]);
    match head.split([' ', '?']).nth(1) {
        Some("/ws") => {
            let down_until = lock(world).down_until;
            if down_until.is_some_and(|until| Instant::now() < until) {
                println!("socket refused");
                return respond(stream, "503 Service Unavailable", "{}").await;
            }
            serve(stream, world).await
        }
        Some("/config.json") => {
            println!("config.json");
            let config = json!({
                "wsUrl": format!("ws://127.0.0.1:{port}/ws"),
                "userPoolId": "us-east-1_LOCAL",
                "userPoolClientId": "local",
            });
            respond(stream, "200 OK", &config.to_string()).await
        }
        _ => respond(stream, "404 Not Found", "{}").await,
    }
}

async fn respond(mut stream: TcpStream, status: &str, body: &str) -> anyhow::Result<()> {
    // Hanging up with the request unread would reset the connection.
    let mut request = [0; 8192];
    let _ = stream.read(&mut request).await?;
    let length = body.len();
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {length}\r\n\
         connection: close\r\n\r\n{body}"
    );
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}

async fn serve(stream: TcpStream, world: &Shared) -> anyhow::Result<()> {
    stream.set_nodelay(true)?;
    let mut socket = accept_async(stream).await?;
    let mut pushes = {
        let mut world = lock(world);
        world.sockets += 1;
        println!("socket open ({} now)", world.sockets);
        world.push.subscribe()
    };
    'open: loop {
        tokio::select! {
            frame = socket.next() => match frame {
                Some(Ok(Message::Text(text))) => {
                    let events = lock(world).reply(&text);
                    for event in events {
                        if socket.send(Message::text(event.to_string())).await.is_err() {
                            break 'open;
                        }
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            },
            push = pushes.recv() => match push {
                Ok(Push::Event(event)) => {
                    if socket.send(Message::text(event)).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Ok(Push::Cut) | Err(RecvError::Closed) => break,
            },
        }
    }
    let mut world = lock(world);
    world.sockets -= 1;
    println!("socket closed ({} left)", world.sockets);
    Ok(())
}

fn lock(world: &Shared) -> MutexGuard<'_, World> {
    world.lock().unwrap()
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as i64
}

fn user_id(person: usize) -> String {
    format!("00000000-0000-4000-8000-{person:012}")
}

fn email(person: usize) -> String {
    format!("persona{person}@example.test")
}

fn text_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn message(channel_id: &str, id: &str, author: usize, at: i64, text: &str) -> Value {
    json!({
        "messageId": id,
        "channelId": channel_id,
        "sk": format!("{at}#{id}"),
        "userId": user_id(author),
        "userEmail": email(author),
        "text": text,
        "attachments": [],
        "createdAt": at,
    })
}

impl World {
    fn new() -> Self {
        let started = now();
        let channels = CHANNELS.iter().enumerate().map(|(c, name)| Channel {
            id: if c == 0 {
                "ch_general".into()
            } else {
                format!("ch_{c}")
            },
            name: (*name).into(),
            kind: if c % 3 == 1 { "private" } else { "public" },
            peer: None,
            base: 0,
            last: 0,
        });
        // `ME` has the lowest id, and a DM's id has its two people in order.
        let dms = (1..PEOPLE.len()).map(|peer| {
            let id = format!("dm_{}_{}", user_id(ME), user_id(peer));
            Channel {
                name: id.clone(),
                id,
                kind: "dm",
                peer: Some(peer),
                base: 0,
                last: 0,
            }
        });
        let mut channels: Vec<Channel> = channels.chain(dms).collect();
        for (c, channel) in channels.iter_mut().enumerate() {
            channel.base = started - (4 + 55 * c as i64) * MINUTE;
            channel.last = channel.base;
        }
        Self {
            started,
            channels,
            written: Vec::new(),
            reads: HashMap::new(),
            open: "ch_general".into(),
            down_until: None,
            sockets: 0,
            push: broadcast::channel(1024).0,
        }
    }

    fn push(&self, push: Push) {
        // It fails when nobody is connected, and that's fine.
        let _ = self.push.send(push);
    }

    fn push_event(&self, event: Value) {
        self.push(Push::Event(event.to_string()));
    }

    /// The events for whoever sent `frame`; the ones for everybody are pushed.
    fn reply(&mut self, frame: &str) -> Vec<Value> {
        let Ok(frame) = serde_json::from_str::<Value>(frame) else {
            return Vec::new();
        };
        let channel_id = text_of(&frame, "channelId");
        match (text_of(&frame, "action"), text_of(&frame, "op")) {
            ("channel", "list") => vec![self.channel_list()],
            ("user", "list") => vec![user_list(), self.user_prefs()],
            ("history", _) if frame["thread"].is_null() => {
                self.open = channel_id.into();
                vec![self.history(channel_id, frame["cursor"].as_str())]
            }
            ("message", _) => {
                let client_id = Some(text_of(&frame, "clientId"));
                self.write(channel_id, ME, text_of(&frame, "text"), client_id);
                Vec::new()
            }
            ("read", _) => {
                let sk = text_of(&frame, "sk");
                self.reads.insert(channel_id.into(), sk.into());
                self.push_event(json!({
                    "type": "channel.read",
                    "channelId": channel_id,
                    "userId": user_id(ME),
                    "sk": sk,
                    "at": now(),
                }));
                Vec::new()
            }
            ("ping", _) if frame["probe"] == true => vec![json!({ "type": "pong" })],
            _ => Vec::new(),
        }
    }

    fn channel_list(&self) -> Value {
        let channels: Vec<Value> = self
            .channels
            .iter()
            .enumerate()
            .map(|(c, channel)| self.channel_row(c, channel))
            .collect();
        let unread: HashMap<&str, usize> = self
            .channels
            .iter()
            .enumerate()
            .map(|(c, channel)| (channel.id.as_str(), self.unread(c, channel)))
            .collect();
        json!({ "type": "channel.list", "channels": channels, "unread": unread })
    }

    fn channel_row(&self, c: usize, channel: &Channel) -> Value {
        // What each person has read: everything, or all but the last few.
        let mark = |n: usize| {
            let read = old_message(channel, c, n, self.started);
            json!({ "sk": read["sk"], "at": read["createdAt"] })
        };
        let mine = match self.reads.get(&channel.id) {
            Some(sk) => json!({ "sk": sk, "at": now() }),
            None => mark(OLD - 1 - first_unread(c)),
        };
        let mut reads = json!({ user_id(ME): mine });
        let mut row = json!({
            "channelId": channel.id,
            "name": channel.name,
            "type": channel.kind,
            "createdBy": user_id(1),
            "createdAt": self.started - 90 * DAY + c as i64,
            "lastMessageAt": channel.last,
            "archived": c == CHANNELS.len() - 1,
        });
        if let Some(peer) = channel.peer {
            reads[user_id(peer)] = mark(OLD - 1 - peer % 3);
            row["members"] = json!([user_id(ME), user_id(peer)]);
        } else {
            reads[user_id(1)] = mark(OLD - 1);
            reads[user_id(2)] = mark(OLD - 5);
            row["topic"] = "Todo lo del proyecto, aquí".into();
            if channel.kind == "private" {
                row["members"] = (0..PEOPLE.len()).map(user_id).collect();
            }
        }
        row["reads"] = reads;
        row
    }

    fn unread(&self, c: usize, channel: &Channel) -> usize {
        let read = self.reads.get(&channel.id);
        let from_others = |message: &&Value| {
            text_of(message, "channelId") == channel.id
                && text_of(message, "userId") != user_id(ME)
                && read.is_none_or(|read| text_of(message, "sk") > read.as_str())
        };
        let old = if read.is_none() { first_unread(c) } else { 0 };
        // The server stops counting there too.
        (old + self.written.iter().filter(from_others).count()).min(100)
    }

    fn user_prefs(&self) -> Value {
        let pinned = &self.channels[CHANNELS.len()].id;
        json!({ "type": "user.prefs", "pinned": [pinned], "channelOrder": [] })
    }

    /// `cursor`: how many messages there are before the page asked for last.
    fn history(&self, channel_id: &str, cursor: Option<&str>) -> Value {
        let mut all: Vec<Value> = Vec::new();
        if let Some(c) = self.position(channel_id) {
            let channel = &self.channels[c];
            all.extend((0..OLD).map(|n| old_message(channel, c, n, self.started)));
            let written = self.written.iter().cloned();
            all.extend(written.filter(|message| text_of(message, "channelId") == channel_id));
        }
        let end: Option<usize> = cursor.and_then(|cursor| cursor.parse().ok());
        let end = end.unwrap_or(all.len()).min(all.len());
        let start = end.saturating_sub(PAGE);
        json!({
            "type": "history.page",
            "channelId": channel_id,
            "items": all[start..end],
            "nextCursor": (start > 0).then(|| start.to_string()),
        })
    }

    fn position(&self, channel_id: &str) -> Option<usize> {
        self.channels
            .iter()
            .position(|channel| channel.id == channel_id)
    }

    /// Someone who isn't the signed-in person: the other one, in a DM.
    fn someone_writes(&mut self, text: &str) {
        let peer = self
            .position(&self.open)
            .and_then(|c| self.channels[c].peer);
        let author = peer.unwrap_or(1 + self.written.len() / 3 % (PEOPLE.len() - 1));
        let channel_id = self.open.clone();
        self.write(&channel_id, author, text, None);
    }

    fn write(&mut self, channel_id: &str, author: usize, text: &str, client_id: Option<&str>) {
        // A retry of a message it already has: said again, not written again.
        let sent = client_id.and_then(|client_id| {
            let mut written = self.written.iter();
            written.find(|message| text_of(message, "clientId") == client_id)
        });
        let message = match sent {
            Some(message) => message.clone(),
            None => {
                let id = Ulid::new().to_string();
                let at = now();
                let mut message = message(channel_id, &id, author, at, text);
                message["clientId"] = client_id.unwrap_or(&id).into();
                if let Some(c) = self.position(channel_id) {
                    self.channels[c].last = at;
                }
                self.written.push(message.clone());
                message
            }
        };
        self.push_event(json!({
            "type": "message.new",
            "clientId": message["clientId"],
            "message": message,
        }));
    }
}

/// How many messages of the first ones wait in this channel.
fn first_unread(c: usize) -> usize {
    if c % 4 == 1 { 3 } else { 0 }
}

fn user_list() -> Value {
    let users: Vec<Value> = PEOPLE
        .iter()
        .enumerate()
        .map(|(person, name)| {
            json!({
                "userId": user_id(person),
                "email": email(person),
                "displayName": name,
                "role": if person < 3 { "admin" } else { "member" },
                "updatedAt": 0,
            })
        })
        .collect();
    let online: Vec<String> = (0..8).map(user_id).collect();
    json!({ "type": "user.list", "users": users, "online": online })
}

/// The `n`th of the messages a channel starts with, 0 the oldest. The last page
/// has one of each kind.
fn old_message(channel: &Channel, c: usize, n: usize, started: i64) -> Value {
    let back = OLD - 1 - n;
    // 17 minutes apart: the three pages span a couple of days.
    let at = channel.base - back as i64 * 17 * MINUTE;
    // Each person writes three in a row.
    let turn = n / 3;
    let author = match channel.peer {
        Some(peer) if turn % 2 == 1 => peer,
        Some(_) => ME,
        None => (c + turn) % PEOPLE.len(),
    };
    let id = format!("01K{:023}", c * OLD + n);
    let text = TEXTS[(c + n) % TEXTS.len()];
    let mut message = message(&channel.id, &id, author, at, text);
    match back {
        3 => {
            message["reactions"] = json!({
                "👍": [user_id(1), user_id(2)],
                "👨‍👩‍👧‍👦": [user_id(ME)],
            });
        }
        // Secrets last a day.
        5 if at > started - 20 * 60 * MINUTE => {
            message["text"] = "esto-es-un-secreto-inventado".into();
            message["isSecret"] = true.into();
            message["expiresAt"] = ((at + DAY) / 1000).into();
        }
        7 => {
            let original = old_message(channel, c, n - 3, started);
            let preview: String = text_of(&original, "text").chars().take(80).collect();
            message["text"] = "Sí, eso mismo quería decir yo.".into();
            message["replyTo"] = json!({
                "messageId": original["messageId"],
                "sk": original["sk"],
                "userId": original["userId"],
                "preview": preview,
                "hasAttachments": false,
            });
        }
        9 => {
            message["text"] = "Quedamos a las 11:00 (antes decía a las 10:00).".into();
            message["isEdited"] = true.into();
            message["editedAt"] = (at + MINUTE).into();
        }
        12 if channel.peer.is_none() => {
            message["kind"] = "system".into();
            message["text"] = format!("{} added {}", PEOPLE[1], PEOPLE[5]).into();
            message["userId"] = user_id(1).into();
            message["userEmail"] = email(1).into();
            message["system"] = json!({
                "event": "members_added",
                "userIds": [user_id(5)],
                "by": user_id(1),
            });
        }
        14 => {
            message["attachments"] = json!([{
                "key": "invented",
                "name": "Presupuesto del año 2027.pdf",
                "size": 482_133,
                "contentType": "application/pdf",
            }]);
        }
        16 => message["text"] = long_text().into(),
        _ => {}
    }
    message
}

/// About 4,000 characters.
fn long_text() -> String {
    let paragraph = "Después de la reunión de ayer quedó claro que el año que viene habrá que \
        reorganizar las áreas: diseño, programación y atención al cliente comparten demasiadas \
        tareas, y nadie sabe muy bien a quién preguntar. Propongo que cada proyecto tenga una \
        única persona responsable, que las decisiones se escriban aquí mismo y que revisemos \
        el resultado dentro de tres semanas, con números y sin prisas. ";
    let numbered = |n: usize| format!("**Punto {n}.** {paragraph}");
    (1..=10).map(numbered).collect::<Vec<_>>().join("\n\n")
}
